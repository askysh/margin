//! Ask: chat with Claude about one meeting or about all of them (DECISIONS.md, "Chat").
//!
//! Each question runs the user's own `claude` CLI headless (`claude -p`), with the meetings
//! folder as its working directory. It gets read-only tools (Read, Grep, Glob) and the
//! "dontAsk" permission mode, so it can read inside that folder and nothing else, and it
//! can never write or run commands. Answers stream to the UI as `chat-delta` events.
//! Follow-up questions resume the same Claude session.
//!
//! One conversation per meeting, plus one across all meetings, is kept as JSON under
//! `state/chat/`. Reset wipes `state/`, so it clears these too.
//!
//! With folders (D107), each question gets a grant from wall.rs: one folder as the working
//! directory, and the Claude account of that folder. A conversation then is about a meeting
//! or about a folder. It belongs to one folder and one account (`Thread::scope`). When that
//! changes, Claude gets nothing from before: no session, and no earlier turn.

use crate::appname::APP_NAME;
use crate::wall::{self, Grant};
use crate::{corecfg, events, library, paths, people, summaries};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A question that takes longer than this is stopped.
const TURN_LIMIT: Duration = Duration::from_secs(300);
/// The meeting file is put in the first prompt whole, up to this many bytes.
const MEETING_CONTEXT_BYTES: usize = 200_000;
/// The "all meetings" prompt lists at most this many meetings.
const INDEX_LIMIT: usize = 300;
const TOOLS: &str = "Read,Grep,Glob";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Source {
    pub path: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub text: String,
    #[serde(default)]
    pub sources: Vec<Source>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub stopped: bool,
    pub at: String,
}

/// What a question is about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum About<'a> {
    Meeting(&'a str),
    /// A folder's id.
    Folder(&'a str),
    All,
}

impl<'a> About<'a> {
    pub fn of(meeting: Option<&'a str>, folder: Option<&'a str>) -> Self {
        match (meeting, folder) {
            (Some(path), _) => About::Meeting(path),
            (None, Some(id)) => About::Folder(id),
            (None, None) => About::All,
        }
    }

    fn meeting(&self) -> Option<&'a str> {
        match self {
            About::Meeting(path) => Some(path),
            _ => None,
        }
    }

    fn grant(&self) -> Result<Grant, wall::Refusal> {
        let grant = match self {
            About::Meeting(path) => wall::for_meeting(Path::new(path)),
            About::Folder(id) => wall::for_folder(id),
            About::All => wall::for_all(),
        }?;
        wall::check_none_restricted(&grant.dir)?;
        Ok(grant)
    }
}

/// One conversation. `meeting` is None for the conversation across all meetings, or across
/// a folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Thread {
    pub key: String,
    pub meeting: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub messages: Vec<Message>,
    /// The folder and the account that this conversation went to (`Grant::scope`), "" for
    /// one from before folders.
    #[serde(default)]
    pub scope: String,
    /// The messages before this one went to another folder or account. Claude never sees
    /// them again. The user does.
    #[serde(default)]
    pub fresh_from: usize,
    /// The rest is live state, not saved.
    #[serde(skip_deserializing)]
    pub running: bool,
    #[serde(skip_deserializing)]
    pub partial: String,
    #[serde(skip_deserializing)]
    pub activity: Option<String>,
    #[serde(skip_deserializing)]
    pub elapsed_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Readiness {
    pub ready: bool,
    /// "not-installed" | "not-signed-in" | "too-old" | "no-claude" | "account"
    pub problem: Option<&'static str>,
    pub message: Option<String>,
}

/// Payload of `chat-delta` (the answer so far) and `chat-activity` (what Claude is doing).
#[derive(Debug, Clone, Serialize)]
struct KeyedText<'a> {
    key: &'a str,
    text: &'a str,
}

// ---------------------------------------------------------------- storage

fn chat_dir() -> PathBuf {
    paths::state_dir().join("chat")
}

pub fn key_for(about: About) -> String {
    let hash = |text: &str| minutes_core::policy_fs::content_sha256_hex(text.as_bytes())[..20].to_string();
    match about {
        About::All => "all".into(),
        About::Meeting(path) => format!("m-{}", hash(path)),
        About::Folder(id) => format!("f-{}", hash(id)),
    }
}

fn thread_file(key: &str) -> PathBuf {
    chat_dir().join(format!("{key}.json"))
}

fn empty_thread(about: About) -> Thread {
    Thread {
        key: key_for(about),
        meeting: about.meeting().map(String::from),
        scope: String::new(),
        fresh_from: 0,
        session_id: None,
        messages: Vec::new(),
        running: false,
        partial: String::new(),
        activity: None,
        elapsed_secs: 0,
    }
}

fn read_saved(about: About) -> Thread {
    let key = key_for(about);
    std::fs::read(thread_file(&key))
        .ok()
        .and_then(|b| serde_json::from_slice::<Thread>(&b).ok())
        .filter(|t| t.key == key)
        .unwrap_or_else(|| empty_thread(about))
}

fn save(thread: &Thread) -> Result<(), String> {
    std::fs::create_dir_all(chat_dir()).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(thread).map_err(|e| e.to_string())?;
    crate::fsutil::write_atomic(&thread_file(&thread.key), &bytes, Some(0o600)).map_err(|e| format!("Couldn't save the chat: {e}"))
}

/// The saved conversation, plus the answer in progress when Claude is still writing.
pub fn load(about: About) -> Thread {
    // `finish` saves the answer and leaves the list under this lock. Take it before the file
    // is read, so the answer is in one of the two.
    let map = running().lock().unwrap();
    let mut thread = read_saved(about);
    if let Some(run) = map.get(&thread.key) {
        thread.running = true;
        thread.partial = run.partial.lock().unwrap().clone();
        thread.activity = run.activity.lock().unwrap().clone();
        thread.elapsed_secs = run.started.elapsed().as_secs();
    } else if thread.messages.last().is_some_and(|m| m.role == Role::User) {
        // Margin quit while Claude was answering.
        thread.messages.push(assistant_message(String::new(), vec![], Some(concat!("No answer: ", app_name!(), " closed before Claude finished.").into()), false));
    }
    thread
}

/// Stop any answer in progress and forget the conversation.
pub fn clear(about: About) -> Result<(), String> {
    let key = key_for(about);
    stop_key(&key, true);
    match std::fs::remove_file(thread_file(&key)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Couldn't clear the chat: {e}")),
        _ => Ok(()),
    }
}

/// Stop the answer that is running, and wait until its process ended and it is saved. A move
/// calls this: on Windows a folder cannot be renamed while `claude` runs in it.
pub fn stop_and_wait(about: About) -> Result<(), String> {
    stop_keys(&[key_for(about)])
}

/// The wall starts: an answer that began without it can still read every folder.
pub fn stop_everything() -> Result<(), String> {
    let keys: Vec<String> = running().lock().unwrap().keys().cloned().collect();
    stop_keys(&keys)
}

/// Stop every answer that can read this folder: about the folder, or about a meeting in it.
/// The caller holds `moves::gate`, so no new one starts.
pub fn stop_folder(id: &str) -> Result<(), String> {
    let keys: Vec<String> = running().lock().unwrap().iter().filter(|(_, run)| is_scope_of(&run.scope, id)).map(|(key, _)| key.clone()).collect();
    stop_keys(&keys)?;
    if crate::locks::is_free(&crate::locks::of_folder(id)) {
        return Ok(());
    }
    Err(concat!("Another ", app_name!(), " is still answering a question about this folder. Try again when it's done.").into())
}

fn is_scope_of(scope: &str, folder: &str) -> bool {
    scope.split_once('|').is_some_and(|(id, _)| id == folder)
}

fn stop_keys(keys: &[String]) -> Result<(), String> {
    for key in keys {
        stop_key_now(key);
    }
    let started = Instant::now();
    let any = || keys.iter().any(|key| running().lock().unwrap().contains_key(key));
    while any() {
        // Longer than a slow `auth status`, which a turn waits for before it starts Claude.
        if started.elapsed() > Duration::from_secs(12) {
            return Err(concat!(app_name!(), " couldn't stop an answer in Ask. Try again in a moment.").into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

/// A meeting left this folder. With `--resume`, Claude gets every earlier turn again, also
/// the text that it read in them. So each conversation of the folder starts new: Claude gets
/// no session and no earlier turn. The user still sees them.
pub fn end_sessions(folder: &str) {
    for entry in std::fs::read_dir(chat_dir()).into_iter().flatten().flatten() {
        let Some(mut thread) = std::fs::read(entry.path()).ok().and_then(|b| serde_json::from_slice::<Thread>(&b).ok()) else { continue };
        if !is_scope_of(&thread.scope, folder) {
            continue;
        }
        thread.session_id = None;
        thread.fresh_from = thread.messages.len();
        if let Err(error) = save(&thread) {
            tracing::warn!(%error, "could not end an Ask conversation; it is deleted");
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The conversation follows a meeting that moved. The next question compares its scope.
pub fn moved(from: &str, to: &str) {
    let mut thread = read_saved(About::Meeting(from));
    let _ = std::fs::remove_file(thread_file(&thread.key));
    if thread.messages.is_empty() {
        return;
    }
    thread.key = key_for(About::Meeting(to));
    thread.meeting = Some(to.to_string());
    if let Err(error) = save(&thread) {
        tracing::warn!(%error, "an Ask conversation did not follow its meeting");
    }
}

/// What a conversation says in place of a part that was about a meeting in the Trash.
pub const ANSWER_GONE: &str = concat!("This answer used a meeting that is now in the Trash, so ", app_name!(), " removed it.");
pub const QUESTION_GONE: &str = "This question named a meeting that is now in the Trash.";

/// Take what a meeting in the Trash put into a conversation (D122): each answer that has it
/// as a source or names it, and each question that names it. `is_source` says that a source
/// is the meeting, and `names` that a text names it. True when something went.
fn redact(thread: &mut Thread, is_source: &dyn Fn(&str) -> bool, names: &dyn Fn(&str) -> bool) -> bool {
    let mut changed = false;
    for message in &mut thread.messages {
        let cites = message.sources.iter().any(|s| is_source(&s.path));
        if !cites && !names(&message.text) {
            continue;
        }
        let gone = match message.role {
            Role::User => QUESTION_GONE,
            Role::Assistant => ANSWER_GONE,
        };
        message.text = gone.into();
        message.sources.clear();
        changed = true;
    }
    if changed {
        // Claude's own session has the old text: the next question starts a new one.
        thread.session_id = None;
        thread.fresh_from = thread.messages.len();
    }
    changed
}

/// Every conversation in `dir`, after a meeting went to the Trash. An answer that runs on a
/// conversation that changes is stopped first, or its save would bring the old text back.
pub fn forget_meeting(dir: &Path, is_source: &dyn Fn(&str) -> bool, names: &dyn Fn(&str) -> bool) -> std::io::Result<()> {
    let read = |file: &Path| std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<Thread>(&b).ok());
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for file in entries.flatten().map(|e| e.path()).filter(|f| f.extension().is_some_and(|x| x == "json")) {
        let Some(mut thread) = read(&file) else { continue };
        if thread.meeting.as_deref().is_some_and(is_source) {
            std::fs::remove_file(&file)?;
            continue;
        }
        if !redact(&mut thread, is_source, names) {
            continue;
        }
        if stop_keys(std::slice::from_ref(&thread.key)).is_ok() {
            let Some(mut now) = read(&file) else { continue };
            redact(&mut now, is_source, names);
            thread = now;
        }
        let bytes = serde_json::to_vec_pretty(&thread)?;
        crate::fsutil::write_atomic(&file, &bytes, Some(0o600))?;
    }
    Ok(())
}

/// Reset: stop every answer in progress so none is saved after state/ is wiped.
pub fn forget_all() {
    let keys: Vec<String> = running().lock().unwrap().keys().cloned().collect();
    for key in keys {
        stop_key(&key, true);
    }
    let _ = std::fs::remove_dir_all(chat_dir());
}

fn assistant_message(text: String, sources: Vec<Source>, error: Option<String>, stopped: bool) -> Message {
    Message { role: Role::Assistant, text, sources, error, stopped, at: now() }
}

fn now() -> String {
    chrono::Local::now().to_rfc3339()
}

// ---------------------------------------------------------------- claude CLI

/// The `claude` binary: the one chosen in Settings → Summaries, else the one Margin finds.
pub fn claude_bin() -> Option<String> {
    let configured = corecfg::load().summarization.agent_command;
    let configured = configured.trim();
    if Path::new(configured).is_absolute() && summaries::is_executable(Path::new(configured)) {
        return Some(configured.to_string());
    }
    summaries::find_claude()
}

/// Flags this `claude` understands, from its `--help` (cached per binary).
#[derive(Debug, Clone, Copy, Default)]
struct Features {
    confinable: bool,
    safe_mode: bool,
    no_slash: bool,
    no_chrome: bool,
    /// `--restricted` also holds the file tools to the working directory.
    restricted: bool,
}

fn features(bin: &str) -> Features {
    type Cache = HashMap<(String, Option<std::time::SystemTime>), Features>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    // An update replaces the program, and so does a step back to an old version.
    let key = (bin.to_string(), std::fs::metadata(bin).and_then(|m| m.modified()).ok());
    if let Some(f) = cache.lock().unwrap().get(&key) {
        return *f;
    }
    let help = run_quick(bin, &["--help"], |_| {}).unwrap_or_default();
    let f = features_from_help(&help);
    if f.confinable {
        cache.lock().unwrap().insert(key, f);
    }
    f
}

/// The CLI has the restricted and the safe mode (Claude Code 2.1.248 or later), so it also
/// knows the variables for them (wall.rs `MODES`).
pub fn knows_the_safe_modes(bin: &str) -> bool {
    let f = features(bin);
    f.confinable && f.restricted && f.safe_mode
}

fn features_from_help(help: &str) -> Features {
    Features {
        confinable: help.contains("--tools") && help.contains("dontAsk") && help.contains("--resume"),
        safe_mode: help.contains("--safe-mode"),
        no_slash: help.contains("--disable-slash-commands"),
        no_chrome: help.contains("--no-chrome"),
        restricted: help.contains("--restricted"),
    }
}

/// Start a program with a console. On Windows no console window opens.
pub(crate) fn start_quietly(command: &mut Command) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    return crate::win::start_quietly(command);
    #[cfg(unix)]
    command.spawn()
}

/// Run a short `claude` subcommand with a 5 s limit.
pub(crate) fn run_quick(bin: &str, args: &[&str], prepare: impl FnOnce(&mut Command)) -> Option<String> {
    let mut command = Command::new(bin);
    prepare(&mut command);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = start_quietly(&mut command).ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    Some(reader.join().unwrap_or_default())
}

/// Some(true/false) from `claude auth status --json`; None when this version can't say.
pub(crate) fn signed_in(bin: &str) -> Option<bool> {
    let out = run_quick(bin, &["auth", "status", "--json"], |_| {})?;
    let value: serde_json::Value = serde_json::from_str(&out).ok()?;
    value.get("loggedIn")?.as_bool()
}

pub const NOT_INSTALLED: &str = "Ask needs Claude Code. Install it from claude.com/claude-code, then try again.";
#[cfg(not(windows))]
pub const NOT_SIGNED_IN: &str = "Claude isn't signed in. Open Terminal, run `claude`, sign in, then try again.";
#[cfg(not(windows))]
pub const TOO_OLD: &str = "Your Claude Code is too old for Ask. Run `claude update` in Terminal, then try again.";
#[cfg(windows)]
pub const NOT_SIGNED_IN: &str = "Claude isn't signed in. Open Windows Terminal, run `claude`, sign in, then try again.";
#[cfg(windows)]
pub const TOO_OLD: &str = "Your Claude Code is too old for Ask. Run `claude update` in Windows Terminal, then try again.";

pub fn readiness(about: About) -> Readiness {
    let problem = |p, m: &str| Readiness { ready: false, problem: Some(p), message: Some(m.into()) };
    let grant = match about.grant() {
        Ok(grant) => grant,
        Err(wall::Refusal::NoClaude(m)) => return problem("no-claude", &m),
        Err(wall::Refusal::Problem(m)) => return problem("account", &m),
    };
    let Some(bin) = bin_for(&grant) else { return problem("not-installed", NOT_INSTALLED) };
    if !features(&bin).confinable {
        return problem("too-old", TOO_OLD);
    }
    if !grant.is_open() {
        return match grant.check_identity(&bin) {
            Ok(()) => Readiness { ready: true, problem: None, message: None },
            Err(m) => problem("account", &m),
        };
    }
    match signed_in(&bin) {
        Some(false) => problem("not-signed-in", NOT_SIGNED_IN),
        _ => Readiness { ready: true, problem: None, message: None },
    }
}

fn bin_for(grant: &Grant) -> Option<String> {
    if grant.is_open() { claude_bin() } else { wall::claude_bin() }
}

/// The command line for one turn. Only read-only tools exist in the session, and
/// "dontAsk" denies anything that would need a permission prompt, which includes reading
/// outside the working directory.
fn claude_args(f: Features, resume: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = ["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]
        .map(String::from)
        .to_vec();
    if f.safe_mode {
        args.push("--safe-mode".into());
    }
    if f.restricted {
        args.push("--restricted".into());
    }
    args.extend(["--setting-sources", "", "--strict-mcp-config", "--mcp-config", r#"{"mcpServers":{}}"#].map(String::from));
    // No --allowedTools: a bare "Read" rule would also approve reads outside the folder.
    args.extend(["--tools", TOOLS, "--permission-mode", "dontAsk"].map(String::from));
    args.extend(["--disallowedTools", "Bash,Edit,Write,NotebookEdit,WebFetch,WebSearch,Task"].map(String::from));
    if f.no_slash {
        args.push("--disable-slash-commands".into());
    }
    if f.no_chrome {
        args.push("--no-chrome".into());
    }
    args.extend(["--system-prompt".to_string(), system_prompt()]);
    if let Some(id) = resume {
        args.extend(["--resume".to_string(), id.to_string()]);
    }
    args
}

fn system_prompt() -> String {
    let name = corecfg::load().identity.name.unwrap_or_else(|| "the user".into());
    let today = chrono::Local::now().format("%A %-d %B %Y");
    format!(
        "You are Ask, the assistant inside {APP_NAME}, a meeting notepad. You talk with {name}. \
Today is {today}.\n\
The working folder holds {name}'s meetings as Markdown files. Each has YAML frontmatter (title, date, attendees), \
then sections such as `## Summary`, `## Notes` ({name}'s own notes, typed during the meeting) and `## Transcript` \
(lines like `[Speaker 1:23] text`). In call recordings, lines labelled You or MICROPHONE are {name}; Them or SYSTEM \
are the other people. A line can have a voice and its side, `[SPEAKER_0 1:23] [MICROPHONE] text`: it is the same person \
as the other lines of that side when the side has one voice.\n\
You can only read: use Grep, Glob and Read in this folder. Never ask to run commands or edit files.\n\
Answer from the meetings only. If they don't contain the answer, say so in one sentence. Be brief and concrete: \
short paragraphs or bullet lists (no tables), no preamble, no closing offers. Quote people only when it helps. \
When you write a draft (an email, a message), make it ready to paste.\n\
When you use a meeting, cite it once as a Markdown link to its file name, for example \
[Launch sync](2026-11-05-launch-sync.md). Don't cite line numbers."
    )
}

// ---------------------------------------------------------------- prompts

/// `path` as Claude sees it from its working directory. A file outside of it has no such
/// name, and only its file name is given.
fn relative(root: &Path, path: &str) -> String {
    Path::new(path).strip_prefix(root).map(|p| p.display().to_string()).unwrap_or_else(|_| Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn meeting_prompt(root: &Path, path: &str, question: &str) -> Result<String, String> {
    // What was on the screen is not for Claude (D222).
    let content = crate::capturelog::without_screens(crate::fsutil::read_meeting(path).map_err(|e| format!("Couldn't open the meeting: {e}"))?);
    let body = truncate(&content, MEETING_CONTEXT_BYTES);
    let more = if body.len() < content.len() { "\n(The file is longer than this. Read it for the rest.)" } else { "" };
    let file = relative(root, path);
    Ok(format!(
        "{name} is looking at one meeting, `{file}`. Its whole file is below, so you don't need to read it. \
Read other meetings only if the question needs them.{who}\n\n<meeting file=\"{file}\">\n{body}\n</meeting>{more}\n\nQuestion: {question}",
        name = user_name(),
        who = who_is_who(&content),
    ))
}

/// The names that the meeting view shows for the labels of the file, so an answer names the
/// same people as the app (D106). Empty when the file already has every name.
fn who_is_who(content: &str) -> String {
    let (turns, map) = library::transcript_of(content);
    let list: Vec<String> = people::speakers(&turns, &map)
        .iter()
        .filter(|s| s.labels != [s.display.clone()])
        .map(|s| format!("- {} = {}{}", s.display, s.labels.join(", "), if s.unsure { " (it is not known who said these lines)" } else { "" }))
        .collect();
    if list.is_empty() {
        return String::new();
    }
    format!(" The app shows these names for the labels in the transcript. Use the names, never the labels:\n{}", list.join("\n"))
}

/// The list holds only the meetings in the working directory, so a title of another folder
/// never leaves the computer with it.
fn folder_prompt(grant: &Grant, question: &str) -> String {
    let inside = |m: &library::MeetingSummary| grant.is_open() || Path::new(&m.path).starts_with(&grant.dir);
    let meetings: Vec<library::MeetingSummary> = library::list().into_iter().filter(inside).collect();
    let index: Vec<String> = meetings
        .iter()
        .take(INDEX_LIMIT)
        .map(|m| format!("- {} · {} · {}", m.date.as_deref().map(|d| truncate(d, 10)).unwrap_or("no date"), m.title, relative(&grant.dir, &m.path)))
        .collect();
    let more = if meetings.len() > INDEX_LIMIT { format!("\n(and {} older meetings)", meetings.len() - INDEX_LIMIT) } else { String::new() };
    format!(
        "{name} is asking about all their meetings. These are the meetings in this folder, newest first \
(date · title · file):\n{}{more}\n\nUse Grep to find what you need, then Read the relevant files.\n\nQuestion: {question}",
        index.join("\n"),
        name = user_name(),
    )
}

fn user_name() -> String {
    corecfg::load().identity.name.unwrap_or_else(|| "The user".into())
}

/// Used when the Claude session can't be resumed: start a new one with the recent turns.
fn replay_prompt(thread: &Thread, first: String) -> String {
    let recent: Vec<String> = thread.messages[thread.fresh_from.min(thread.messages.len())..]
        .iter()
        .rev()
        .skip(1)
        .take(8)
        .rev()
        .filter(|m| !m.text.trim().is_empty())
        .map(|m| format!("{}: {}", if m.role == Role::User { "User" } else { "Assistant" }, truncate(&m.text, 4000)))
        .collect();
    if recent.is_empty() {
        return first;
    }
    format!("[Earlier in this conversation]\n{}\n\n[Now]\n{first}", recent.join("\n"))
}

// ---------------------------------------------------------------- stream-json

/// What a line of `claude --output-format stream-json` means for the UI.
#[derive(Debug, PartialEq)]
enum Update {
    Text,
    Tool { name: String, path: Option<String> },
    Thinking,
}

/// Turn state built up from stream-json lines. Pure, so it can be tested with captured
/// output.
#[derive(Debug, Default)]
struct Stream {
    session_id: Option<String>,
    /// Text of the assistant message being written. A message that ends in a tool call is
    /// preamble ("Let me look"), so a new message replaces it.
    text: String,
    read_paths: Vec<String>,
    /// Set by the final `result` line: Ok(answer) or Err(reason).
    result: Option<Result<String, String>>,
    auth_failed: bool,
    resume_failed: bool,
}

impl Stream {
    fn feed(&mut self, line: &str) -> Vec<Update> {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return vec![] };
        if let Some(id) = v["session_id"].as_str() {
            self.session_id.get_or_insert_with(|| id.to_string());
        }
        match v["type"].as_str() {
            Some("stream_event") => self.event(&v["event"]),
            Some("assistant") => self.assistant(&v),
            Some("result") => {
                self.result(&v);
                vec![]
            }
            _ => vec![],
        }
    }

    fn event(&mut self, e: &serde_json::Value) -> Vec<Update> {
        match e["type"].as_str() {
            Some("message_start") if !self.text.is_empty() => {
                self.text.clear();
                vec![Update::Text]
            }
            Some("content_block_start") if e["content_block"]["type"] == "thinking" => vec![Update::Thinking],
            Some("content_block_delta") => match e["delta"]["text"].as_str() {
                Some(t) if e["delta"]["type"] == "text_delta" => {
                    self.text.push_str(t);
                    vec![Update::Text]
                }
                _ => vec![],
            },
            _ => vec![],
        }
    }

    fn assistant(&mut self, v: &serde_json::Value) -> Vec<Update> {
        if v["error"] == "authentication_failed" {
            self.auth_failed = true;
        }
        let mut out = Vec::new();
        for block in v["message"]["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("tool_use") => {
                    // Text before a tool call is preamble ("Let me look"): hide it.
                    if !self.text.is_empty() {
                        self.text.clear();
                        out.push(Update::Text);
                    }
                    let name = block["name"].as_str().unwrap_or_default().to_string();
                    let path = block["input"]["file_path"].as_str().map(String::from);
                    if name == "Read" {
                        if let Some(p) = &path {
                            self.read_paths.push(p.clone());
                        }
                    }
                    out.push(Update::Tool { name, path });
                }
                // Without partial messages, text arrives only here.
                Some("text") if self.text.is_empty() => {
                    self.text = block["text"].as_str().unwrap_or_default().to_string();
                    out.push(Update::Text);
                }
                _ => {}
            }
        }
        out
    }

    fn result(&mut self, v: &serde_json::Value) {
        let text = v["result"].as_str().unwrap_or_default().to_string();
        if v["is_error"].as_bool() == Some(false) {
            self.result = Some(Ok(if text.trim().is_empty() { self.text.clone() } else { text }));
            return;
        }
        if v["subtype"] == "error_during_execution" && v["num_turns"].as_u64() == Some(0) {
            self.resume_failed = true;
        }
        if text.contains("Not logged in") || text.contains("/login") {
            self.auth_failed = true;
        }
        let reason = if text.trim().is_empty() { v["subtype"].as_str().unwrap_or("error").replace('_', " ") } else { text };
        self.result = Some(Err(reason));
    }
}

// ---------------------------------------------------------------- running turns

struct Running {
    #[cfg(unix)]
    pgid: Mutex<Option<i32>>,
    /// Windows: the Job Object that holds `claude` and every process it starts.
    #[cfg(windows)]
    job: Mutex<Option<Arc<crate::win::Job>>>,
    /// The scope of its grant, "" before the wall.
    scope: String,
    /// Tells the other Margin processes that this folder is in use (locks.rs).
    lock: Mutex<Option<crate::locks::Held>>,
    cancelled: AtomicBool,
    /// Set by Clear and Reset: don't save this turn when it ends.
    discard: AtomicBool,
    partial: Mutex<String>,
    activity: Mutex<Option<String>>,
    started: Instant,
}

fn running() -> &'static Mutex<HashMap<String, Arc<Running>>> {
    static R: OnceLock<Mutex<HashMap<String, Arc<Running>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

pub fn stop(about: About) {
    stop_key(&key_for(about), false);
}

fn stop_key(key: &str, discard: bool) {
    let run = {
        let map = running().lock().unwrap();
        let Some(run) = map.get(key).cloned() else { return };
        // Under the map lock, so `finish` either saves before this or sees the flag.
        if discard {
            run.discard.store(true, Ordering::SeqCst);
        }
        run
    };
    run.cancelled.store(true, Ordering::SeqCst);
    kill_group(&run);
}

/// The meeting moves: Claude gets no time to end by itself, because it still reads its input.
fn stop_key_now(key: &str) {
    let Some(run) = running().lock().unwrap().get(key).cloned() else { return };
    run.cancelled.store(true, Ordering::SeqCst);
    kill_at_once(&run);
}

#[cfg(windows)]
fn kill_at_once(run: &Running) {
    kill_group(run);
}

#[cfg(unix)]
fn kill_at_once(run: &Running) {
    if let Some(pgid) = *run.pgid.lock().unwrap() {
        // SAFETY: killpg only sends a signal, to the group that `run_claude` made.
        unsafe { libc::killpg(pgid, libc::SIGKILL) };
    }
}

/// Windows: stop the job, which is `claude` and every process it started. Windows has no
/// SIGTERM for a process tree, so there is no gentle first step.
#[cfg(windows)]
fn kill_group(run: &Running) {
    if let Some(job) = run.job.lock().unwrap().as_ref() {
        job.terminate();
    }
}

/// SIGTERM the process group, then SIGKILL it if it is still there a moment later.
#[cfg(unix)]
fn kill_group(run: &Running) {
    let Some(pgid) = *run.pgid.lock().unwrap() else { return };
    unsafe { libc::killpg(pgid, libc::SIGTERM) };
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        unsafe { libc::killpg(pgid, libc::SIGKILL) };
    });
}

/// Ask a question. Returns at once with the question added; the answer streams as
/// `chat-delta` / `chat-activity` events and ends with `chat-done` (the saved thread).
pub fn send(about: About, question: &str) -> Result<Thread, String> {
    let question = question.trim();
    if question.is_empty() {
        return Err("Type a question first.".into());
    }
    if let Some(path) = about.meeting() {
        library::ensure_inside_output(Path::new(path))?;
    }
    let ready = readiness(about);
    if !ready.ready {
        return Err(ready.message.unwrap_or_default());
    }
    // From here to the entry in the running list, no meeting moves. So the grant below is for
    // the folder that the meeting is in when the turn starts, and a later move finds the turn.
    let gate = crate::moves::gate();
    let grant = about.grant().map_err(wall::Refusal::message)?;
    let bin = bin_for(&grant).ok_or(NOT_INSTALLED)?;
    let mut thread = read_saved(about);
    let run = Arc::new(Running {
        #[cfg(unix)]
        pgid: Mutex::new(None),
        #[cfg(windows)]
        job: Mutex::new(None),
        scope: grant.scope.clone(),
        lock: Mutex::new(crate::locks::share(&crate::locks::of_folder(grant.folder_id()))),
        cancelled: AtomicBool::new(false),
        discard: AtomicBool::new(false),
        partial: Mutex::new(String::new()),
        activity: Mutex::new(Some("Thinking…".into())),
        started: Instant::now(),
    });
    {
        let mut map = running().lock().unwrap();
        if map.contains_key(&thread.key) {
            return Err("Claude is still answering. Stop it first.".into());
        }
        map.insert(thread.key.clone(), run.clone());
    }
    drop(gate);
    if thread.scope != grant.scope {
        thread.scope = grant.scope.clone();
        thread.session_id = None;
        thread.fresh_from = thread.messages.len();
    }
    thread.messages.push(Message { role: Role::User, text: question.into(), sources: vec![], error: None, stopped: false, at: now() });
    if let Err(e) = save(&thread) {
        run.lock.lock().unwrap().take();
        running().lock().unwrap().remove(&thread.key);
        return Err(e);
    }
    let first = match about.meeting() {
        Some(path) => meeting_prompt(&grant.dir, path, question),
        None => Ok(folder_prompt(&grant, question)),
    };
    let reply = thread.clone();
    let question = question.to_string();
    std::thread::spawn(move || {
        let outcome = first.and_then(|first| answer(&bin, &grant, &thread, &question, first, &run));
        finish(thread, outcome, &grant.dir, &run);
    });
    Ok(Thread { running: true, activity: Some("Thinking…".into()), ..reply })
}

struct Outcome {
    stream: Stream,
    timed_out: bool,
    stderr: String,
}

/// Run the turn: resume the session when there is one, and start over with the recent
/// turns if Claude no longer has it.
fn answer(bin: &str, grant: &Grant, thread: &Thread, question: &str, first: String, run: &Running) -> Result<Outcome, String> {
    let mut f = features(bin);
    // Without folders, the command stays the one it was before them.
    f.restricted &= !grant.is_open();
    // A meeting can name a file with "@", and Claude Code would put it in the prompt.
    let safe = |text: String| if grant.is_open() { text } else { wall::without_mentions(&text) };
    let question = &safe(question.to_string());
    if let Some(id) = &thread.session_id {
        let out = run_claude(bin, grant, &claude_args(f, Some(id)), question, &thread.key, run)?;
        if !(out.stream.resume_failed && out.stream.text.is_empty()) || run.cancelled.load(Ordering::SeqCst) {
            return Ok(out);
        }
        tracing::info!("chat: session {id} not found; starting a new one");
    }
    let prompt = safe(if thread.session_id.is_some() { replay_prompt(thread, first) } else { first });
    run_claude(bin, grant, &claude_args(f, None), &prompt, &thread.key, run)
}

fn run_claude(bin: &str, grant: &Grant, args: &[String], prompt: &str, key: &str, run: &Running) -> Result<Outcome, String> {
    grant.check_identity(bin)?;
    if run.cancelled.load(Ordering::SeqCst) {
        return Ok(Outcome { stream: Stream::default(), timed_out: false, stderr: String::new() });
    }
    let mut command = Command::new(bin);
    grant.apply(&mut command);
    command
        .args(args)
        .current_dir(&grant.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    let mut child = {
        use std::os::unix::process::CommandExt;
        let child = command.process_group(0).spawn().map_err(|e| format!("Couldn't start Claude: {e}"))?;
        *run.pgid.lock().unwrap() = Some(child.id() as i32);
        child
    };
    #[cfg(windows)]
    let mut child = {
        let (child, job) = crate::claude_job::held(&command).and_then(|command| crate::win::start_in_job(&command, true)).map_err(|e| format!("Couldn't start Claude: {e}"))?;
        *run.job.lock().unwrap() = Some(job);
        child
    };
    // A stop that came before the process was known finds it here, before it gets the text.
    let stopped = run.cancelled.load(Ordering::SeqCst);
    if stopped {
        kill_at_once(run);
    }
    if let Some(mut stdin) = child.stdin.take().filter(|_| !stopped) {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let stderr = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = e.read_to_string(&mut s);
            s
        })
    });
    let timed_out = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    watchdog(*run.pgid.lock().unwrap(), done.clone(), timed_out.clone());
    #[cfg(windows)]
    watchdog(run.job.lock().unwrap().clone(), done.clone(), timed_out.clone());
    let stream = read_stream(child.stdout.take(), &grant.dir, key, run);
    done.store(true, Ordering::SeqCst);
    let _ = child.wait();
    let stderr = stderr.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok(Outcome { stream, timed_out: timed_out.load(Ordering::SeqCst), stderr })
}

/// Windows: stop the job when a turn runs longer than the limit.
#[cfg(windows)]
fn watchdog(job: Option<Arc<crate::win::Job>>, done: Arc<AtomicBool>, timed_out: Arc<AtomicBool>) {
    let Some(job) = job else { return };
    std::thread::spawn(move || {
        let start = Instant::now();
        while !done.load(Ordering::SeqCst) {
            if start.elapsed() > TURN_LIMIT {
                timed_out.store(true, Ordering::SeqCst);
                job.terminate();
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

#[cfg(unix)]
fn watchdog(pgid: Option<i32>, done: Arc<AtomicBool>, timed_out: Arc<AtomicBool>) {
    let Some(pgid) = pgid else { return };
    std::thread::spawn(move || {
        let start = Instant::now();
        while !done.load(Ordering::SeqCst) {
            if start.elapsed() > TURN_LIMIT {
                timed_out.store(true, Ordering::SeqCst);
                unsafe { libc::killpg(pgid, libc::SIGKILL) };
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

fn read_stream(stdout: Option<impl Read>, root: &Path, key: &str, run: &Running) -> Stream {
    let mut stream = Stream::default();
    let Some(stdout) = stdout else { return stream };
    let titles = Titles(root.to_path_buf(), OnceLock::new());
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        for update in stream.feed(&line) {
            match update {
                Update::Text => {
                    *run.partial.lock().unwrap() = stream.text.clone();
                    events::emit("chat-delta", KeyedText { key, text: &stream.text });
                }
                Update::Thinking => set_activity(key, run, "Thinking…".into()),
                Update::Tool { name, path } => set_activity(key, run, tool_activity(&name, path.as_deref(), &titles)),
            }
        }
    }
    stream
}

fn set_activity(key: &str, run: &Running, text: String) {
    events::emit("chat-activity", KeyedText { key, text: &text });
    *run.activity.lock().unwrap() = Some(text);
}

fn tool_activity(name: &str, path: Option<&str>, titles: &Titles) -> String {
    match (name, path) {
        ("Read", Some(p)) => match titles.title(p) {
            Some(t) => format!("Reading “{t}”…"),
            None => "Reading a meeting…".into(),
        },
        _ => "Searching your meetings…".into(),
    }
}

/// Meeting titles by path, read once per turn when first needed. The first field is the
/// working directory of the turn.
struct Titles(PathBuf, OnceLock<HashMap<PathBuf, String>>);

impl Titles {
    fn title(&self, path: &str) -> Option<String> {
        let map = self.1.get_or_init(|| {
            library::list().into_iter().map(|m| (canonical(Path::new(&m.path)), m.title)).collect()
        });
        map.get(&canonical(&resolve(&self.0, path))).cloned()
    }
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn resolve(root: &Path, path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

/// Save the answer (or the error) and tell the UI the turn is over.
fn finish(mut thread: Thread, outcome: Result<Outcome, String>, root: &Path, run: &Running) {
    let stopped = run.cancelled.load(Ordering::SeqCst);
    let message = match outcome {
        Ok(out) => {
            if let Some(id) = &out.stream.session_id {
                thread.session_id = Some(id.clone());
            }
            reply(out, stopped, root, thread.meeting.as_deref())
        }
        Err(e) => assistant_message(String::new(), vec![], Some(e), false),
    };
    thread.messages.push(message);
    // Save before leaving the running map, so a load never sees the question without
    // its answer. Clear and Reset set `discard` under the same lock.
    {
        let mut map = running().lock().unwrap();
        run.lock.lock().unwrap().take();
        if run.discard.load(Ordering::SeqCst) {
            map.remove(&thread.key);
            return;
        }
        if let Err(e) = save(&thread) {
            tracing::warn!("chat not saved: {e}");
        }
        map.remove(&thread.key);
    }
    events::emit("chat-done", &thread);
}

fn reply(out: Outcome, stopped: bool, root: &Path, meeting: Option<&str>) -> Message {
    let Outcome { stream, timed_out, stderr } = out;
    let text = match &stream.result {
        Some(Ok(answer)) => answer.clone(),
        _ => stream.text.clone(),
    };
    let sources = sources(root, &stream.read_paths, &text, meeting);
    if stopped {
        return assistant_message(stream.text, sources, None, true);
    }
    let error = if timed_out {
        Some(concat!("Claude took more than 5 minutes, so ", app_name!(), " stopped it. Try a narrower question.").into())
    } else if stream.auth_failed {
        Some(NOT_SIGNED_IN.into())
    } else {
        match &stream.result {
            Some(Ok(_)) => None,
            Some(Err(reason)) => Some(format!("Claude couldn't answer: {reason}")),
            None => Some(format!("Claude stopped without answering.{}", last_line(&stderr))),
        }
    };
    assistant_message(text, sources, error, false)
}

fn last_line(stderr: &str) -> String {
    stderr.lines().rev().find(|l| !l.trim().is_empty()).map(|l| format!(" ({})", truncate(l.trim(), 200))).unwrap_or_default()
}

/// The meetings an answer used: files Claude read, files the answer links to, and the
/// meeting the chat is about. Only real meeting files in the folder count.
fn sources(root: &Path, read_paths: &[String], answer: &str, meeting: Option<&str>) -> Vec<Source> {
    let mut wanted: Vec<PathBuf> = meeting.map(PathBuf::from).into_iter().collect();
    wanted.extend(read_paths.iter().map(|p| resolve(root, p)));
    wanted.extend(cited_files(answer).iter().map(|p| resolve(root, p)));
    let library: Vec<(PathBuf, library::MeetingSummary)> =
        library::list().into_iter().map(|m| (canonical(Path::new(&m.path)), m)).collect();
    let mut out: Vec<Source> = Vec::new();
    for want in wanted {
        let want = canonical(&want);
        if let Some((_, m)) = library.iter().find(|(p, _)| *p == want) {
            if !out.iter().any(|s| s.path == m.path) {
                out.push(Source { path: m.path.clone(), title: m.title.clone() });
            }
        }
    }
    out
}

/// `.md` file names an answer mentions, as link targets or in backticks.
fn cited_files(answer: &str) -> Vec<String> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?:\]\(|`)([^)`\s]+?\.md)(?::\d+)?[)`]").unwrap());
    re.captures_iter(answer).map(|c| c[1].replace("%20", " ")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_meeting_in_the_trash_leaves_no_text_in_a_conversation() {
        let dir = std::env::temp_dir().join(format!("margin-chat-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let message = |role, text: &str, sources: &[&str]| Message {
            role,
            text: text.into(),
            sources: sources.iter().map(|p| Source { path: (*p).into(), title: if p.contains("zebra") { "Zebra launch review" } else { "Weekly sync" }.into() }).collect(),
            error: None,
            stopped: false,
            at: now(),
        };
        let mut thread = empty_thread(About::All);
        thread.session_id = Some("s1".into());
        thread.messages = vec![
            message(Role::User, "What did I promise this week?", &[]),
            message(Role::Assistant, "You promised the pangolin clause.", &["/m/zebra.md", "/m/b.md"]),
            message(Role::User, "Say more about the Zebra launch review", &[]),
            message(Role::Assistant, "In the Zebra launch review there is more.", &[]),
            message(Role::User, "And the weekly sync?", &[]),
            message(Role::Assistant, "It was short.", &["/m/b.md"]),
        ];
        let file = dir.join("all.json");
        std::fs::write(&file, serde_json::to_vec(&thread).unwrap()).unwrap();
        let own = dir.join("m-own.json");
        let mut about = empty_thread(About::Meeting("/m/zebra.md"));
        about.messages = vec![message(Role::User, "hi", &[])];
        std::fs::write(&own, serde_json::to_vec(&about).unwrap()).unwrap();

        forget_meeting(&dir, &|p| p == "/m/zebra.md", &|t| t.to_lowercase().contains("zebra launch review")).unwrap();

        assert!(!own.exists(), "the conversation about the meeting is gone");
        let saved: Thread = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let texts: Vec<&str> = saved.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["What did I promise this week?", ANSWER_GONE, QUESTION_GONE, ANSWER_GONE, "And the weekly sync?", "It was short."]);
        assert_eq!((saved.session_id, saved.fresh_from), (None, 6));
        let written = std::fs::read_to_string(&file).unwrap();
        for secret in ["Zebra", "zebra", "pangolin"] {
            assert!(!written.contains(secret), "{secret}: {written}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_question_about_a_meeting_uses_the_names_of_the_view() {
        let file = "---\ntitle: T\n---\n\n## Transcript\n\n[SPEAKER_0 0:00] [MICROPHONE] hi\n[SPEAKER_2 0:05] [SYSTEM] hello\n[SYSTEM 0:09] yes\n[MICROPHONE 0:12] ok\n";
        let text = who_is_who(file);
        assert!(text.ends_with(":\n- You = SPEAKER_0, MICROPHONE\n- Speaker 1 = SPEAKER_2, SYSTEM"), "{text}");
        assert_eq!(who_is_who("---\ntitle: T\n---\n\n## Transcript\n\n[Priya 0:00] hi\n"), "");
    }

    const REAL: &str = r#"{"type":"system","subtype":"init","cwd":"/m","session_id":"s-1","tools":["Glob","Grep","Read"]}
{"type":"stream_event","event":{"type":"message_start","message":{"role":"assistant"}}}
{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Let me look."}}}
{"type":"assistant","message":{"content":[{"type":"text","text":"Let me look."},{"type":"tool_use","name":"Read","input":{"file_path":"/m/2026-11-05-launch.md"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","content":"..."}]}}
{"type":"stream_event","event":{"type":"message_start","message":{"role":"assistant"}}}
{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}}
{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"You'll build "}}}
{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"the settings screen."}}}
{"type":"result","subtype":"success","is_error":false,"num_turns":2,"result":"You'll build the settings screen.","session_id":"s-1"}"#;

    fn feed_all(s: &str) -> (Stream, Vec<Update>) {
        let mut stream = Stream::default();
        let updates = s.lines().flat_map(|l| stream.feed(l)).collect();
        (stream, updates)
    }

    #[test]
    fn stream_keeps_only_the_final_message_text() {
        let (s, updates) = feed_all(REAL);
        assert_eq!(s.session_id.as_deref(), Some("s-1"));
        assert_eq!(s.text, "You'll build the settings screen.");
        assert_eq!(s.result, Some(Ok("You'll build the settings screen.".into())));
        assert_eq!(s.read_paths, vec!["/m/2026-11-05-launch.md"]);
        assert!(updates.contains(&Update::Thinking));
        assert!(updates.contains(&Update::Tool { name: "Read".into(), path: Some("/m/2026-11-05-launch.md".into()) }));
    }

    #[test]
    fn stream_detects_sign_in_and_lost_sessions() {
        let (s, _) = feed_all(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Not logged in · Please run /login"}]},"error":"authentication_failed"}
{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}"#,
        );
        assert!(s.auth_failed);
        assert!(matches!(s.result, Some(Err(_))));
        let (s, _) = feed_all(r#"{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,"session_id":"x"}"#);
        assert!(s.resume_failed);
        assert_eq!(s.result, Some(Err("error during execution".into())));
    }

    #[test]
    fn args_are_read_only_and_confined() {
        let f = features_from_help("--tools  --resume  dontAsk --safe-mode --disable-slash-commands");
        assert!(f.confinable && f.safe_mode && f.no_slash && !f.no_chrome);
        let args = claude_args(f, Some("abc"));
        let after = |flag: &str| args[args.iter().position(|a| a == flag).unwrap() + 1].clone();
        assert_eq!(after("--tools"), "Read,Grep,Glob");
        assert_eq!(after("--permission-mode"), "dontAsk");
        assert_eq!(after("--setting-sources"), "");
        assert_eq!(after("--resume"), "abc");
        assert!(args.contains(&"--safe-mode".to_string()) && args.contains(&"--strict-mcp-config".to_string()));
        assert!(!features_from_help("--resume --allowedTools").confinable);
    }

    #[test]
    fn finds_cited_files() {
        let a = "See [Launch](2026-11-05-launch.md) and `memos/idea.md:12`, not foo.md.";
        assert_eq!(cited_files(a), vec!["2026-11-05-launch.md", "memos/idea.md"]);
    }

    #[test]
    fn keys_are_stable_and_distinct() {
        assert_eq!(key_for(About::All), "all");
        assert_eq!(key_for(About::Meeting("/a.md")), key_for(About::Meeting("/a.md")));
        assert_ne!(key_for(About::Meeting("/a.md")), key_for(About::Meeting("/b.md")));
        assert!(key_for(About::Meeting("/a.md")).starts_with("m-"));
        assert_ne!(key_for(About::Folder("w")), key_for(About::Folder("p")));
    }

    #[test]
    fn turns_from_another_folder_are_never_sent_again() {
        let said = |text: &str| Message { role: Role::User, text: text.into(), sources: vec![], error: None, stopped: false, at: now() };
        let mut thread = empty_thread(About::Meeting("/a.md"));
        thread.messages = vec![said("private plan"), said("private answer"), said("new one"), said("new answer"), said("now")];
        assert!(replay_prompt(&thread, "Q".into()).contains("private plan"));
        thread.fresh_from = 2;
        let prompt = replay_prompt(&thread, "Q".into());
        assert!(!prompt.contains("private") && prompt.contains("new answer"), "{prompt}");
        thread.fresh_from = 4;
        assert_eq!(replay_prompt(&thread, "Q".into()), "Q", "the first question in the new folder");
        // A saved file from before folders has neither field.
        let old: Thread = serde_json::from_str(r#"{"key":"all","meeting":null,"session_id":"s","messages":[]}"#).unwrap();
        assert_eq!((old.scope.as_str(), old.fresh_from), ("", 0));
    }

    #[test]
    fn a_question_about_a_meeting_leaves_out_the_text_of_the_screen() {
        let path = std::env::temp_dir().join(format!("margin-chat-screens-{}.md", std::process::id()));
        let prompt = |screens: &str| {
            std::fs::write(&path, format!("---\ntitle: T\n---\n\n## Notes\n\n- mine\n\n## Screens\n\n{screens}\n\n## Transcript\n\n[Priya 0:00] hi\n")).unwrap();
            meeting_prompt(path.parent().unwrap(), &path.display().to_string(), "Q").unwrap()
        };
        let old = prompt(&format!("![Screen at 10:32](T.screens/103215.png)\n\n> {}", "secret ".repeat(MEETING_CONTEXT_BYTES / 7)));
        let own = prompt("Two screens in the room.");
        std::fs::remove_file(&path).unwrap();
        assert!(!old.contains("secret") && !old.contains("## Screens"));
        assert!(old.contains("- mine") && old.contains("[Priya 0:00] hi"));
        assert!(!old.contains("Read it for the rest"), "Claude would find the section in the file");
        assert!(own.contains("Two screens in the room."), "a section that the user wrote stays");
    }

    #[test]
    fn a_file_outside_the_folder_is_named_without_its_place() {
        let root = Path::new("/m/Work");
        assert_eq!(relative(root, "/m/Work/a.md"), "a.md");
        assert_eq!(relative(root, "/m/Personal/b.md"), "b.md");
    }
}
