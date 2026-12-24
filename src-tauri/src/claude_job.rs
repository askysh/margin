//! Runs a summary or a title in a process of its own, as one Claude account (D107).
//!
//! minutes-core starts `claude` itself, and it takes the account from the environment. The
//! environment belongs to the whole process, so two accounts cannot run side by side in the
//! app, and a change of it would reach every thread. So Margin starts its own binary again
//! with `--claude-job`, gives that process the environment of the grant (wall.rs), and core
//! runs there. Three more things follow:
//!
//! - The working directory of `claude` is a folder that holds the summary instructions and
//!   nothing else. `claude` gets no tools, so the text of the prompt is all it gets.
//! - A move can stop the run at once (`stop_for_move`).
//! - The run ends with the app: the child stops `claude` when its input closes.
//!
//! Core sends a long meeting in parts, with one start of `claude` for each. So core does not
//! start `claude` itself: the agent command in the child is a small script named `claude`
//! that starts Margin with `--claude-relay`. The relay asks again who is signed in, breaks
//! each `@path` in the text, and starts the real `claude` with Margin's own flags. This
//! happens for every part, and a part does not go out after the run was stopped.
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
pub const RELAY_FLAG: &str = "--claude-relay";
/// The lock of the runs that started before the wall and have no folder (locks.rs).
pub const BEFORE_WALL: &str = "before-wall";
/// The environment of a relay: the program to start, and the order (`Order`) for it.
const RELAY_EXE: &str = "MARGIN_RELAY_EXE";
const RELAY_ORDER: &str = "MARGIN_RELAY_ORDER";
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
    /// The script that starts the relay. Core takes it for `claude`.
    claude: String,
}

/// What a relay needs to know. It holds no secret.
#[derive(Debug, Serialize, Deserialize)]
struct Order {
    claude: String,
    account: crate::folders::ClaudeChoice,
    folder: String,
    /// This file is there while the run may go on.
    go: PathBuf,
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
    go: Mutex<Option<PathBuf>>,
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
    /// For the other Margin processes (locks.rs).
    _lock: Option<crate::locks::Held>,
}

impl Drop for Registered {
    fn drop(&mut self) {
        // Another run about the same meeting can have taken the entry.
        let mut runs = runs().lock().unwrap_or_else(|e| e.into_inner());
        if runs.get(&self.key).is_some_and(|run| Arc::ptr_eq(run, &self.run)) {
            runs.remove(&self.key);
        }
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
    Registered { key, run, _lock: crate::locks::share(&crate::locks::of_meeting(path)) }
}

/// For a run in the app process with no folder. While one runs, in any Margin, the wall does
/// not start (`folders::start`). `None` with folders, where only a local Ollama runs here.
pub fn before_wall() -> Option<crate::locks::Held> {
    (!crate::folders::load().started).then(|| crate::locks::share(BEFORE_WALL)).flatten()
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
        None => return check_others(path),
    }
    let started = Instant::now();
    while runs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(&key) || summaries::is_running_file(path) {
        if started.elapsed() > LET_GO {
            return Err("Margin couldn't stop this meeting's summary. Try again in a moment.".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    check_others(path)
}

/// Another Margin process with this data can run something about the meeting too.
fn check_others(path: &Path) -> Result<(), String> {
    if crate::locks::becomes_free(&crate::locks::of_meeting(path)) {
        return Ok(());
    }
    Err("Another Margin is working on this meeting. Try again when it's done.".into())
}

fn stop_child(run: &Run) {
    // First the relay loses its leave to send. Then the processes go.
    if let Some(go) = run.go.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = std::fs::remove_file(go);
    }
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
        Ok(Answer { error: Some(error), .. }) => {
            // Core wraps what the relay said in its own words. Ask once more for the plain ones.
            let changed = crate::wall::claude_bin().and_then(|bin| grant.check_identity(&bin).err());
            Outcome::Failed(changed.unwrap_or(error))
        }
        Err(error) => Outcome::Failed(error),
        Ok(answer) => Outcome::Done { applied: answer.applied, title: answer.title },
    }
}

fn start(run: &Run, grant: &Grant, path: &Path, kind: Kind) -> Result<Answer, String> {
    let claude = crate::wall::claude_bin().ok_or(chat::NOT_INSTALLED)?;
    let dir = work_dir()?;
    grant.check_identity(&claude)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (account, folder) = grant.choice().ok_or("A summary in its own process needs a folder.")?;
    let (relay, go) = relay_files()?;
    *run.go.lock().unwrap_or_else(|e| e.into_inner()) = Some(go.clone());
    let order = serde_json::to_string(&Order { claude, account, folder, go }).map_err(|e| e.to_string())?;
    let mut command = Command::new(&exe);
    command.arg(FLAG).current_dir(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    grant.apply(&mut command);
    command.env(RELAY_EXE, &exe).env(RELAY_ORDER, order);
    #[cfg(windows)]
    let (mut child, job) = crate::win::spawn_in_job(&mut command).map_err(|e| format!("Couldn't start the summary: {e}"))?;
    #[cfg(unix)]
    let mut child = command.spawn().map_err(|e| format!("Couldn't start the summary: {e}"))?;
    let mut input = child.stdin.take().ok_or("The summary process has no input.")?;
    let output = child.stdout.take().ok_or("The summary process has no output.")?;
    let request = serde_json::to_string(&Request { kind, path: path.to_path_buf(), claude: relay.display().to_string() }).map_err(|e| e.to_string())?;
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
    stop_child(run);
    let _ = child.wait();
    answer.ok_or_else(|| "The summary process ended without an answer.".into())
}

/// The script that core starts as `claude`, and a new file that says "go on".
fn relay_files() -> Result<(PathBuf, PathBuf), String> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // Core looks at the name to know what kind of agent it is. The path of Margin comes from
    // the environment, so nothing in it can change the script.
    let (name, text) = if cfg!(windows) { ("claude.cmd", format!("@\"%{RELAY_EXE}%\" {RELAY_FLAG}\r\n")) } else { ("claude", format!("#!/bin/sh\nexec \"${RELAY_EXE}\" {RELAY_FLAG}\n")) };
    let dir = paths::state_dir().join("claude-relay");
    let (script, go) = (dir.join(name), dir.join(format!("{}-{}.go", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst))));
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        if std::fs::read(&script).ok().as_deref() != Some(text.as_bytes()) {
            crate::fsutil::write_atomic(&script, text.as_bytes(), Some(0o700))?;
        }
        std::fs::write(&go, b"")
    };
    write().map_err(|e| format!("Couldn't prepare the summary: {e}"))?;
    Ok((script, go))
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
/// group of this process. Core can start the next part in this moment, so look again until
/// no group is left.
#[cfg(unix)]
fn stop_children() {
    for _ in 0..20 {
        let mut pgrep = Command::new("/usr/bin/pgrep");
        let Ok(child) = pgrep.args(["-P", &std::process::id().to_string()]).stdout(Stdio::piped()).spawn() else { return };
        let own = child.id() as i32;
        let Ok(out) = child.wait_with_output() else { return };
        let left: Vec<i32> = String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.trim().parse().ok()).filter(|p| *p > 1 && *p != own).collect();
        if left.is_empty() {
            return;
        }
        for pid in left {
            // SAFETY: killpg only sends a signal, to the group that core made for this child.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ---------------------------------------------------------------- the relay

/// What `claude` gets for a summary or a title: no tools, no MCP servers, none of the
/// account's own settings. Core's arguments are not used.
const RELAY_ARGS: [&str; 13] =
    ["-p", "--safe-mode", "--restricted", "--setting-sources", "", "--strict-mcp-config", "--mcp-config", r#"{"mcpServers":{}}"#, "--tools", "", "--output-format", "text", "-"];

/// `margin --claude-relay`: one start of `claude` for core. The prompt comes in and the answer
/// goes out as they are, except for `@path`.
pub fn relay() -> i32 {
    match relay_once() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

fn relay_once() -> Result<i32, String> {
    let order: Order = std::env::var(RELAY_ORDER).ok().and_then(|o| serde_json::from_str(&o).ok()).ok_or("Margin gave no order for this run.")?;
    let mut prompt = Vec::new();
    std::io::Read::read_to_end(&mut std::io::stdin(), &mut prompt).map_err(|e| e.to_string())?;
    let prompt = crate::wall::without_mentions(&String::from_utf8_lossy(&prompt));
    let go_on = || if order.go.exists() { Ok(()) } else { Err("Margin stopped this run.".to_string()) };
    go_on()?;
    crate::wall::check_choice(&order.claude, &order.account, &order.folder)?;
    let mut command = Command::new(&order.claude);
    crate::wall::apply_choice(&mut command, &order.account);
    command.args(RELAY_ARGS).env_remove(RELAY_ORDER).env_remove(RELAY_EXE).stdin(Stdio::piped());
    #[cfg(windows)]
    crate::win::no_window(&mut command);
    let mut child = command.spawn().map_err(|e| format!("Couldn't start Claude: {e}"))?;
    let mut input = child.stdin.take().ok_or("Claude has no input.")?;
    // The last look before the text goes out.
    if let Err(stopped) = go_on() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(stopped);
    }
    let sent = input.write_all(prompt.as_bytes());
    drop(input);
    let status = child.wait().map_err(|e| e.to_string())?;
    sent.map_err(|e| format!("Claude did not take the whole text: {e}"))?;
    Ok(status.code().unwrap_or(1))
}
