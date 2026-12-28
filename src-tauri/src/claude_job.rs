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
//! While the wall is off, a run uses the sign-in and the arguments of core, as before folders.
//! It has its own process too, also for Ollama. So the first Hide can stop it at once (D133).
//! The worker that transcribes cannot be stopped, or its work is lost. It gets the script too,
//! and that relay starts nothing once the wall is on.

use crate::wall::{Engine, Grant};
use crate::{chat, corecfg, extras, folders, paths, summaries};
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
pub const HOLD_FLAG: &str = "--claude-hold";
/// The lock of the runs that started before the wall and have no folder (locks.rs).
const BEFORE_WALL: &str = "before-wall";
/// Held while the wall waits to start. A process that has more meetings to do starts no other.
const WALL_WAITS: &str = "wall-waits";
/// The lock of a worker that sends nothing to another program once the wall is on.
const SAFE_WORKER: &str = "safe-worker";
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
    /// The script that starts the relay. Core takes it for `claude`. None when the config
    /// names another engine.
    claude: Option<String>,
}

/// What a relay needs to know. It holds no secret.
#[derive(Debug, Serialize, Deserialize)]
struct Order {
    claude: String,
    /// The account and the name of its folder. None: the run is from before the wall, and it
    /// ends when the wall is on.
    account: Option<(folders::ClaudeChoice, String)>,
    /// This file is there while the run may go on. None for the worker.
    go: Option<PathBuf>,
}

impl Order {
    fn go_on(&self) -> Result<(), String> {
        let ended = self.go.as_ref().is_some_and(|go| !go.exists()) || (self.account.is_none() && folders::load().started);
        if ended { Err(concat!(app_name!(), " stopped this run.").into()) } else { Ok(()) }
    }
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
    /// A recording that starts stops this run, and it does not start again.
    gives_way: bool,
    gave_way: AtomicBool,
    child: Mutex<Option<Handle>>,
    go: Mutex<Option<PathBuf>>,
}

struct Handle {
    #[cfg(windows)]
    job: Arc<crate::win::Job>,
    /// Open while the run may go on. The child stops `claude` and itself when it closes.
    #[cfg(windows)]
    _input: std::io::PipeWriter,
    #[cfg(unix)]
    _input: std::process::ChildStdin,
}

fn runs() -> &'static Mutex<HashMap<String, Arc<Run>>> {
    static RUNS: OnceLock<Mutex<HashMap<String, Arc<Run>>>> = OnceLock::new();
    RUNS.get_or_init(Default::default)
}

pub const STOPPED_FOR_RECORDING: &str = "A recording started, so the summary waits.";

thread_local! {
    static GIVES_WAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The runs of this thread stop when a recording starts. For the summary queue: nobody waits
/// for its runs, but the user waits for a Summarize click.
pub fn give_way_to_recordings() {
    GIVES_WAY.set(true);
}

/// The recorder calls this after `is_recording` is true. A run that is registered later finds
/// the recording by itself (`run`).
pub fn stop_for_recording() {
    let all: Vec<Arc<Run>> = runs().lock().unwrap_or_else(|e| e.into_inner()).values().filter(|run| run.gives_way).cloned().collect();
    for run in all {
        run.gave_way.store(true, Ordering::SeqCst);
        stop(&run);
    }
}

/// A run is registered, or a summary step is not over.
pub fn any_run() -> bool {
    !runs().lock().unwrap_or_else(|e| e.into_inner()).is_empty() || summaries::any_running()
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
    let run = Arc::new(Run { gives_way: GIVES_WAY.get(), ..Run::default() });
    let key = key_of(path);
    runs().lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), run.clone());
    Registered { key, run, _lock: crate::locks::share(&crate::locks::of_meeting(path)) }
}

/// Something that is right only without folders goes on. `None` inside: the disk has no locks.
pub struct BeforeWall(#[allow(dead_code)] Option<crate::locks::Held>);

/// For a run with no folder. While one runs in any Margin, the wall does not start.
/// `None` with folders.
pub fn before_wall() -> Option<BeforeWall> {
    if folders::load().started {
        return None;
    }
    let held = crate::locks::share(BEFORE_WALL);
    // The wall can have started while this waited for the lock.
    (!folders::load().started).then_some(BeforeWall(held))
}

/// Somebody waits in `stop_for_wall`.
pub fn wall_waits() -> bool {
    !crate::locks::is_free(WALL_WAITS)
}

/// Before the wall starts: nothing that Margin started so far may go on to send a meeting.
/// The caller holds `moves::gate`, and keeps the answer until the wall is saved, so nothing new
/// starts.
pub fn stop_for_wall() -> Result<Option<crate::locks::Held>, String> {
    // A worker of an older version, or one with a program that Margin cannot hold back.
    if minutes_core::jobs::worker_active() && crate::locks::is_free(SAFE_WORKER) {
        return Err(concat!(app_name!(), " is still finishing a meeting. Try again when it is done.").into());
    }
    let all: Vec<Arc<Run>> = runs().lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
    all.iter().for_each(|run| stop(run));
    let started = Instant::now();
    while !runs().lock().unwrap_or_else(|e| e.into_inner()).is_empty() || summaries::any_running() {
        if started.elapsed() > LET_GO {
            return Err(concat!(app_name!(), " couldn't stop a summary. Try again in a moment.").into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _waits = crate::locks::share(WALL_WAITS);
    if let Some(held) = crate::locks::alone_within(BEFORE_WALL, LET_GO.saturating_sub(started.elapsed())) {
        return Ok(held);
    }
    Err(if crate::aftermeeting::runs() {
        concat!(app_name!(), " is still running your command after a meeting. Try again when it is done.")
    } else {
        concat!(app_name!(), " is still writing a summary or the knowledge wiki. Try again when it is done.")
    }
    .into())
}

fn stop(run: &Run) {
    run.stopped.store(true, Ordering::SeqCst);
    stop_child(run);
}

/// Stop the run about this meeting, and wait until it let go of the file.
pub fn stop_for_move(path: &Path) -> Result<(), String> {
    let key = key_of(path);
    let run = runs().lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
    match run {
        Some(run) => stop(&run),
        // A run that is about to end.
        None if summaries::is_running_file(path) => {}
        None => return check_others(path),
    }
    let started = Instant::now();
    while runs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(&key) || summaries::is_running_file(path) {
        if started.elapsed() > LET_GO {
            return Err(concat!(app_name!(), " couldn't stop this meeting's summary. Try again in a moment.").into());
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
    Err(concat!("Another ", app_name!(), " is working on this meeting. Try again when it's done.").into())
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

/// Run one job as the account of `grant`, or with the engine of the config when there is none:
/// before the wall, and for Ollama. The identity is checked last, so nothing of the meeting is
/// read before it is right.
pub fn run(registered: &Registered, grant: Option<&Grant>, path: &Path, kind: Kind) -> Outcome {
    let run = &registered.run;
    if run.gave_way.load(Ordering::SeqCst) || (run.gives_way && crate::recorder::recorder().is_recording()) {
        return Outcome::Failed(STOPPED_FOR_RECORDING.into());
    }
    crate::ollama_proxy::note_use(&corecfg::load());
    let result = start(run, grant, path, kind);
    crate::ollama_proxy::let_go_while_recording(any_run);
    if run.gave_way.load(Ordering::SeqCst) {
        return match result {
            // It was ready before the stop, and the file has it.
            Ok(Answer { applied, title, error: None }) => Outcome::Done { applied, title },
            _ => Outcome::Failed(STOPPED_FOR_RECORDING.into()),
        };
    }
    if run.stopped.load(Ordering::SeqCst) {
        return Outcome::Interrupted;
    }
    match result {
        Ok(Answer { error: Some(error), .. }) => {
            // Core wraps what the relay said in its own words. Ask once more for the plain ones.
            let changed = grant.and_then(|grant| grant.check_identity(&crate::wall::claude_bin()?).err());
            Outcome::Failed(changed.unwrap_or(error))
        }
        Err(error) => Outcome::Failed(error),
        Ok(answer) => Outcome::Done { applied: answer.applied, title: answer.title },
    }
}

fn start(run: &Run, grant: Option<&Grant>, path: &Path, kind: Kind) -> Result<Answer, String> {
    let dir = work_dir()?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = Command::new(&exe);
    command.arg(FLAG).current_dir(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let claude = match grant {
        Some(grant) => {
            let claude = crate::wall::claude_bin().ok_or(chat::NOT_INSTALLED)?;
            grant.check_identity(&claude)?;
            let account = grant.choice().ok_or("A summary for a folder needs its account.")?;
            grant.apply(&mut command);
            Some((claude, Some(account)))
        }
        None if starts_claude(&corecfg::load()) => Some((crate::wall::claude_bin().ok_or(chat::NOT_INSTALLED)?, None)),
        None => None,
    };
    let relay = match claude {
        Some((claude, account)) => {
            let (relay, go) = (relay_script()?, go_file()?);
            *run.go.lock().unwrap_or_else(|e| e.into_inner()) = Some(go.clone());
            give_order(&mut command, &exe, &Order { claude, account, go: Some(go) })?;
            Some(relay.display().to_string())
        }
        None => None,
    };
    #[cfg(windows)]
    let (mut child, job) = crate::win::start_in_job(&command, false).map_err(|e| format!("Couldn't start the summary: {e}"))?;
    #[cfg(unix)]
    let mut child = command.spawn().map_err(|e| format!("Couldn't start the summary: {e}"))?;
    let mut input = child.stdin.take().ok_or("The summary process has no input.")?;
    let output = child.stdout.take().ok_or("The summary process has no output.")?;
    let request = serde_json::to_string(&Request { kind, path: path.to_path_buf(), claude: relay }).map_err(|e| e.to_string())?;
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

/// The engine of the config is the `claude` program. A config that the user edited can name
/// another agent CLI.
pub(crate) fn starts_claude(cfg: &minutes_core::config::Config) -> bool {
    let program = cfg.summarization.agent_command.trim();
    let name = Path::new(program).file_stem().and_then(|s| s.to_str()).unwrap_or("claude");
    crate::wall::engine(cfg) == Ok(Engine::Claude) && name.eq_ignore_ascii_case("claude")
}

fn give_order(command: &mut Command, exe: &Path, order: &Order) -> Result<(), String> {
    command.env(RELAY_EXE, exe).env(RELAY_ORDER, serde_json::to_string(order).map_err(|e| e.to_string())?);
    Ok(())
}

fn relay_dir() -> PathBuf {
    paths::state_dir().join("claude-relay")
}

/// The script that core starts as `claude`.
fn relay_script() -> Result<PathBuf, String> {
    // Core looks at the name to know what kind of agent it is. The path of Margin comes from
    // the environment, so nothing in it can change the script.
    let (name, text) = if cfg!(windows) { ("claude.cmd", format!("@\"%{RELAY_EXE}%\" {RELAY_FLAG} %*\r\n")) } else { ("claude", format!("#!/bin/sh\nexec \"${RELAY_EXE}\" {RELAY_FLAG} \"$@\"\n")) };
    let script = relay_dir().join(name);
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(relay_dir())?;
        if std::fs::read(&script).ok().as_deref() != Some(text.as_bytes()) {
            crate::fsutil::write_atomic(&script, text.as_bytes(), Some(0o700))?;
        }
        Ok(())
    };
    write().map_err(|e| format!("Couldn't prepare the summary: {e}"))?;
    Ok(script)
}

/// A new file that says "go on".
fn go_file() -> Result<PathBuf, String> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let go = relay_dir().join(format!("{}-{}.go", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&go, b"").map_err(|e| format!("Couldn't prepare the summary: {e}"))?;
    Ok(go)
}

// ---------------------------------------------------------------- the worker

/// Before the wall, core's worker asks `claude` who the speakers are (processing.rs
/// `worker_config`). Give it the script in place of `claude`.
pub fn order_for_worker(worker: &mut Command) {
    let cfg = corecfg::load();
    if folders::load().started || !starts_claude(&cfg) {
        return;
    }
    let mut give = || give_order(worker, &std::env::current_exe().map_err(|e| e.to_string())?, &Order { claude: crate::wall::claude_bin().ok_or(chat::NOT_INSTALLED)?, account: None, go: None });
    if let Err(error) = give() {
        tracing::info!(error, "the worker asks no Claude for the names of speakers");
    }
}

/// In the worker: the script, when Margin gave it an order.
pub fn script_in_worker() -> Option<PathBuf> {
    std::env::var_os(RELAY_ORDER)?;
    relay_script().ok()
}

/// Held by the worker while it runs, when the wall may start meanwhile. `cfg` is the config
/// that it gives to core.
pub fn safe_worker(cfg: &minutes_core::config::Config) -> Option<crate::locks::Held> {
    let relayed = script_in_worker().is_some_and(|script| cfg.summarization.agent_command == script.display().to_string());
    let sends_nothing = cfg.summarization.agent_command == crate::processing::no_claude();
    let quiet = !cfg.knowledge.enabled;
    ((relayed || sends_nothing) && quiet).then(|| crate::locks::share(SAFE_WORKER)).flatten()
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

/// The config, with the script as `claude` when the app gave one.
fn config(request: &Request) -> minutes_core::config::Config {
    let mut cfg = corecfg::load();
    if let Some(claude) = &request.claude {
        cfg.summarization.engine = "agent".into();
        cfg.summarization.agent_command = claude.clone();
    }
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
        // The system itself, not `pgrep`: that fails where its helper service is out of reach,
        // and its empty answer reads as "no children".
        let mut pids = [0 as libc::pid_t; 64];
        // SAFETY: the buffer and its size in bytes belong together.
        let found = unsafe { libc::proc_listchildpids(std::process::id() as libc::pid_t, pids.as_mut_ptr().cast(), std::mem::size_of_val(&pids) as libc::c_int) };
        let left: Vec<i32> = pids.iter().take(found.max(0) as usize).copied().filter(|p| *p > 1).collect();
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

// ---------------------------------------------------------------- the holder, on Windows

/// A command that starts Margin with `--claude-hold`, which starts `claude` as `command` says
/// (D136). The holder is an `.exe` that is in the job from its first moment, and `claude` is in
/// the job because its parent is. `claude` is a `.cmd` file for many people, and only the
/// standard library has the rules to write the arguments for one.
#[cfg(windows)]
pub fn held(command: &Command) -> std::io::Result<Command> {
    let mut holder = Command::new(std::env::current_exe()?);
    holder.arg(HOLD_FLAG).arg(command.get_program()).args(command.get_args());
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => holder.env(name, value),
            None => holder.env_remove(name),
        };
    }
    if let Some(dir) = command.get_current_dir() {
        holder.current_dir(dir);
    }
    Ok(holder)
}

/// `margin --claude-hold <program> <arguments>`: the input, the output and the exit code of
/// `claude` are those of this process.
#[cfg(windows)]
pub fn hold() -> i32 {
    let mut args = std::env::args_os().skip(2);
    let Some(claude) = args.next() else { return 2 };
    let started = chat::start_quietly(Command::new(&claude).args(args)).and_then(|mut child| child.wait());
    match started {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("Couldn't start Claude: {error}");
            1
        }
    }
}

// ---------------------------------------------------------------- the relay

/// What `claude` gets for a summary or a title behind the wall: no tools, no MCP servers, none
/// of the account's own settings. Core's arguments are not used.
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
    order.go_on()?;
    let mut command = Command::new(&order.claude);
    match &order.account {
        Some((account, folder)) => {
            prompt = crate::wall::without_mentions(&String::from_utf8_lossy(&prompt)).into_bytes();
            crate::wall::check_choice(&order.claude, account, folder)?;
            crate::wall::apply_choice(&mut command, account);
            command.args(RELAY_ARGS);
        }
        // After the program and the flag come the arguments of core.
        None => drop(command.args(std::env::args_os().skip(2))),
    }
    command.env_remove(RELAY_ORDER).env_remove(RELAY_EXE).stdin(Stdio::piped());
    // The worker can be killed, and nothing else ends what it started.
    #[cfg(windows)]
    crate::win::take_children_along().map_err(|e| format!("Couldn't start Claude: {e}"))?;
    let mut child = chat::start_quietly(&mut command).map_err(|e| format!("Couldn't start Claude: {e}"))?;
    let mut input = child.stdin.take().ok_or("Claude has no input.")?;
    // The last look before the text goes out.
    if let Err(stopped) = order.go_on() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(stopped);
    }
    let sent = std::thread::spawn(move || input.write_all(&prompt));
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        // Nobody stops the relay of the worker, so it looks for itself.
        if let Err(stopped) = order.go_on() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(stopped);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if let Ok(Err(error)) = sent.join() {
        return Err(format!("Claude did not take the whole text: {error}"));
    }
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_stops_only_the_runs_that_give_way() {
        let place = |name: &str| std::env::temp_dir().join(format!("margin-give-way-{name}-{}.md", std::process::id()));
        let click = register(&place("click"));
        let queued = std::thread::spawn(move || {
            give_way_to_recordings();
            register(&place("queue"))
        });
        let queued = queued.join().unwrap();
        stop_for_recording();
        assert!(!click.run.stopped.load(Ordering::SeqCst), "the user waits for this one");
        // Not `Interrupted`, which starts the run again.
        assert_eq!(run(&queued, None, Path::new("/m/a.md"), Kind::Summary), Outcome::Failed(STOPPED_FOR_RECORDING.into()));
    }

    /// A merge reads all meetings of a person, so it must not end after the first folder is there.
    #[test]
    fn the_wall_waits_for_a_change_to_the_wiki() {
        let mut cfg = minutes_core::config::Config::default();
        assert!(summaries::wiki_open(&cfg).is_none(), "the wiki is off");
        cfg.knowledge.enabled = true;
        let change = summaries::wiki_open(&cfg).expect("no folders");
        assert!(crate::locks::alone_within(BEFORE_WALL, Duration::ZERO).is_none());
        drop(change);
        let starts = crate::locks::alone_within(BEFORE_WALL, LET_GO).expect("nothing runs");
        let next = std::thread::spawn(move || summaries::wiki_open(&cfg).is_some());
        std::thread::sleep(Duration::from_millis(200));
        assert!(!next.is_finished(), "a change that comes now waits for the wall, and looks again");
        drop(starts);
        assert!(next.join().unwrap());
    }
}
