//! Runs a summary or a title in a process of its own, as one Claude account (D107).
//!
//! minutes-core starts `claude` itself, and it takes the account from the environment. The
//! environment belongs to the whole process, so two accounts cannot run side by side in the
//! app, and a change of it would reach every thread. So Margin starts its own binary again
//! with `--claude-job`, gives that process the environment of the grant (wall.rs), and core
//! runs there. Three more things follow:
//!
//! - The working directory of `claude` is a folder that holds the summary instructions and
//!   nothing else. Core gives `claude` no tools, so the text of the prompt is all it gets.
//! - A move can stop the run at once (`stop_for_move`).
//! - The run ends with the app: the child stops `claude` when its input closes.
//!
//! While the wall is off, summaries run in the app process, as before folders.

use crate::wall::Grant;
use crate::{chat, corecfg, extras, paths, summaries};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const FLAG: &str = "--claude-job";
/// Marks the one line of the child's output that is the answer.
const ANSWER: &str = "margin-claude-job ";
/// How long a move waits for a stopped run to let go of the meeting.
const LET_GO: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Summary,
    Title,
}

#[derive(Debug, Serialize, Deserialize)]
struct Request {
    kind: Kind,
    path: PathBuf,
    claude: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Answer {
    /// The summary was written, or the title that the model gave.
    applied: bool,
    title: Option<String>,
    error: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done { applied: bool, title: Option<String> },
    /// The meeting moves, or its folder got another account. Look up the folder again.
    Interrupted,
    Failed(String),
}

// ---------------------------------------------------------------- the app's side

/// A run that a move can stop. It is registered from the moment its folder was looked up.
#[derive(Default)]
pub struct Run {
    stopped: AtomicBool,
    child: Mutex<Option<Handle>>,
}

struct Handle {
    #[cfg(windows)]
    job: Arc<crate::win::Job>,
    /// Open while the run may go on. The child stops `claude` and itself when it closes.
    _input: std::process::ChildStdin,
}

fn runs() -> &'static Mutex<HashMap<String, Arc<Run>>> {
    static RUNS: OnceLock<Mutex<HashMap<String, Arc<Run>>>> = OnceLock::new();
    RUNS.get_or_init(Default::default)
}

/// Takes the run out of the list when it ends.
pub struct Registered {
    key: String,
    run: Arc<Run>,
}

impl Drop for Registered {
    fn drop(&mut self) {
        runs().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.key);
    }
}

/// One key per file, whatever spelling of the path the caller has.
fn key_of(path: &Path) -> String {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf()).display().to_string()
}

/// Call this while holding `moves::gate`, after the grant.
pub fn register(path: &Path) -> Registered {
    let run = Arc::new(Run::default());
    let key = key_of(path);
    runs().lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), run.clone());
    Registered { key, run }
}

/// Stop the run about this meeting, and wait until it let go of the file. A summary that
/// runs in the app process (Ollama, or from before the first folder) cannot be stopped.
pub fn stop_for_move(path: &Path) -> Result<(), String> {
    let key = key_of(path);
    let run = runs().lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
    match run {
        Some(run) => {
            run.stopped.store(true, Ordering::SeqCst);
            stop_child(&run);
        }
        None if summaries::is_running_file(path) => return Err("Margin is writing this meeting's summary. Try again when it's done.".into()),
        None => return Ok(()),
    }
    let started = Instant::now();
    while runs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(&key) || summaries::is_running_file(path) {
        if started.elapsed() > LET_GO {
            return Err("Margin couldn't stop this meeting's summary. Try again in a moment.".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

fn stop_child(run: &Run) {
    if let Some(handle) = run.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
        #[cfg(windows)]
        handle.job.terminate();
        // Closes the input.
        drop(handle);
    }
}

/// Run one job as the account of `grant`. The identity is checked last, so nothing of the
/// meeting is read before it is right.
pub fn run(registered: &Registered, grant: &Grant, path: &Path, kind: Kind) -> Outcome {
    let run = &registered.run;
    let result = start(run, grant, path, kind);
    if run.stopped.load(Ordering::SeqCst) {
        return Outcome::Interrupted;
    }
    match result {
        Ok(Answer { error: Some(error), .. }) | Err(error) => Outcome::Failed(error),
        Ok(answer) => Outcome::Done { applied: answer.applied, title: answer.title },
    }
}

fn start(run: &Run, grant: &Grant, path: &Path, kind: Kind) -> Result<Answer, String> {
    let claude = crate::wall::claude_bin().ok_or(chat::NOT_INSTALLED)?;
    let dir = work_dir()?;
    grant.check_identity(&claude)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = Command::new(exe);
    command.arg(FLAG).current_dir(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    grant.apply(&mut command);
    #[cfg(windows)]
    let (mut child, job) = crate::win::spawn_in_job(&mut command).map_err(|e| format!("Couldn't start the summary: {e}"))?;
    #[cfg(unix)]
    let mut child = command.spawn().map_err(|e| format!("Couldn't start the summary: {e}"))?;
    let mut input = child.stdin.take().ok_or("The summary process has no input.")?;
    let output = child.stdout.take().ok_or("The summary process has no output.")?;
    let request = serde_json::to_string(&Request { kind, path: path.to_path_buf(), claude }).map_err(|e| e.to_string())?;
    {
        // A stop that came before this lock finds no child to stop, so look here again.
        let mut slot = run.child.lock().unwrap_or_else(|e| e.into_inner());
        if !run.stopped.load(Ordering::SeqCst) {
            let _ = writeln!(input, "{request}");
        }
        *slot = Some(Handle {
            #[cfg(windows)]
            job,
            _input: input,
        });
    }
    if run.stopped.load(Ordering::SeqCst) {
        stop_child(run);
    }
    let answer = BufReader::new(output).lines().map_while(Result::ok).find_map(|line| serde_json::from_str::<Answer>(line.strip_prefix(ANSWER)?).ok());
    let _ = run.child.lock().unwrap_or_else(|e| e.into_inner()).take();
    let _ = child.wait();
    answer.ok_or_else(|| "The summary process ended without an answer.".into())
}

/// The working directory of the runs: only the summary instructions are in it, because core
/// looks for them there.
fn work_dir() -> Result<PathBuf, String> {
    let dir = paths::state_dir().join("claude-run");
    let copy = || -> std::io::Result<()> {
        let templates = dir.join(".minutes/templates");
        std::fs::create_dir_all(&templates)?;
        let (from, to) = (extras::template_path(), templates.join(format!("{}.md", extras::TEMPLATE_SLUG)));
        match std::fs::read(from) {
            Ok(bytes) if std::fs::read(&to).ok().as_ref() == Some(&bytes) => Ok(()),
            Ok(bytes) => crate::fsutil::write_atomic(&to, &bytes, Some(0o600)),
            Err(_) => match std::fs::remove_file(to) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        }
    };
    copy().map_err(|e| format!("Couldn't prepare the summary: {e}"))?;
    Ok(dir)
}

// ---------------------------------------------------------------- the child's side

/// `margin --claude-job`: one request on the first line of the input, one answer.
pub fn child() -> i32 {
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return 2;
    }
    let Ok(request) = serde_json::from_str::<Request>(&line) else { return 2 };
    // The app closes the input to stop the run, and the system closes it when the app ends.
    std::thread::spawn(|| {
        let mut rest = String::new();
        let _ = std::io::stdin().read_line(&mut rest);
        #[cfg(unix)]
        stop_children();
        std::process::exit(3);
    });
    let answer = match request.kind {
        Kind::Summary => summary(&request),
        Kind::Title => title(&request),
    };
    let answer = answer.unwrap_or_else(|error| Answer { error: Some(error), ..Answer::default() });
    println!("{ANSWER}{}", serde_json::to_string(&answer).unwrap_or_default());
    0
}

/// The config with `claude` as the engine, and the program that the app checked.
fn config(request: &Request) -> minutes_core::config::Config {
    let mut cfg = corecfg::load();
    cfg.summarization.engine = "agent".into();
    cfg.summarization.agent_command = request.claude.clone();
    cfg
}

fn summary(request: &Request) -> Result<Answer, String> {
    let report = summaries::resummarize(&request.path, &config(request)).map_err(|e| e.to_string())?;
    Ok(Answer { applied: report.applied, ..Answer::default() })
}

fn title(request: &Request) -> Result<Answer, String> {
    Ok(Answer { title: summaries::ask_title(&request.path, &config(request))?, ..Answer::default() })
}

/// Core puts `claude` in a process group of its own, so the app cannot stop it with the
/// group of this process.
#[cfg(unix)]
fn stop_children() {
    let Ok(out) = Command::new("/usr/bin/pgrep").args(["-P", &std::process::id().to_string()]).output() else { return };
    for pid in String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.trim().parse::<i32>().ok()).filter(|p| *p > 1) {
        // SAFETY: killpg only sends a signal, to the group that core made for this child.
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
}
