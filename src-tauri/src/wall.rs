//! The wall between Claude accounts (D107). Every start of `claude` in Margin asks here
//! first, and gets a `Grant` or a refusal.
//!
//! A grant names the one directory that the run may read and the one account that it runs
//! as. It is made from the place of the meeting file at that moment, never from a stored
//! copy. Not sorted and Hidden never give a grant.
//!
//! The account is a `CLAUDE_CONFIG_DIR` of the `claude` CLI. The CLI keeps one sign-in per
//! config directory: in the file `.credentials.json` there, or on macOS in a Keychain entry
//! that belongs to the directory. Margin never opens either. It asks
//! `claude auth status --json` who is signed in, and compares that with the identity from the
//! day the user chose the account. A run also starts without the environment variables that
//! would beat the sign-in, such as `ANTHROPIC_API_KEY`.
//!
//! The text of a meeting can hold `@/path/to/file`, and Claude Code puts the content of such a
//! file in the prompt. `RESTRICTED` holds it to the working directory, `DISABLE_ATTACHMENTS`
//! turns it off, and `without_mentions` breaks the text itself. `SAFE_MODE` keeps the hooks,
//! plugins and CLAUDE.md of the account out of the run. A CLI that does not know these
//! modes does not run behind the wall.
//!
//! Until the first folder exists, the wall is off: a grant then is the whole meetings folder
//! and the CLI's own sign-in, as in the versions before folders.

use crate::appname::APP_NAME;
use crate::folders::{self, ClaudeChoice, Place, Store};
use crate::{chat, fsutil, library, moves, paths, summaries};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What one `claude` run may use.
#[derive(Debug, Clone, PartialEq)]
pub struct Grant {
    /// The working directory: the only place that the run may read.
    pub dir: PathBuf,
    /// Names the folder and the account. An Ask conversation holds for one scope only. ""
    /// while the wall is off.
    pub scope: String,
    /// `None` only while the wall is off.
    account: Option<ClaudeChoice>,
    folder_name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// The user gave no account to this place. Nothing is wrong, so nothing is said when
    /// Margin wanted to run by itself.
    NoClaude(String),
    /// Something changed, and the user must look at it.
    Problem(String),
}

impl Refusal {
    pub fn message(self) -> String {
        match self {
            Refusal::NoClaude(m) | Refusal::Problem(m) => m,
        }
    }
}

/// The grant for a run about the meeting at `path`.
pub fn for_meeting(path: &Path) -> Result<Grant, Refusal> {
    let store = folders::load();
    let root = library::output_dir();
    if !store.started {
        check_restricted(path)?;
        return Ok(everything(root));
    }
    match store.real_place(&root, path) {
        Place::Folder(id) => for_folder_in(&store, &root, &id).and_then(|grant| check_restricted(path).map(|()| grant)),
        Place::Hidden => Err(Refusal::NoClaude("This meeting is hidden, so no Claude account can read it.".into())),
        Place::NotSorted => Err(Refusal::NoClaude("This meeting is in no folder, so no Claude account can read it. Move it to a folder that has one.".into())),
    }
}

/// Claude never gets a meeting with `sensitivity: restricted`, with folders and without (D113).
pub fn check_restricted(path: &Path) -> Result<(), Refusal> {
    let marked = header(path)?.is_some_and(|text| library::is_restricted(&text));
    if marked || crate::voicenote::waiting_for_mark().iter().any(|p| crate::processing::same_file(p, path)) {
        return Err(Refusal::NoClaude(concat!("This meeting is marked “sensitivity: restricted”, so ", app_name!(), " does not give it to Claude. Ollama on this computer can write its summary. Choose it in Settings → Summaries.").into()));
    }
    Ok(())
}

/// Ask lets Claude read every file in its directory, and nothing holds back one of them. So
/// one restricted meeting there stops Ask, also in a hidden directory such as `.trash`.
pub fn check_none_restricted(dir: &Path) -> Result<(), Refusal> {
    let (notes, blind) = folders::notes_below(dir);
    for path in notes.iter().filter(|path| !is_copy_of_a_meeting(path)) {
        if header(path)?.is_some_and(|text| library::is_restricted(&text)) {
            let name = path.strip_prefix(dir).unwrap_or(path).display().to_string();
            return Err(Refusal::NoClaude(format!("“{}” is marked “sensitivity: restricted”. In Ask, Claude can read every file beside it. Hide that meeting, move it to a folder with No Claude or delete it, then ask again.", name.trim_end_matches(".md"))));
        }
    }
    // Core still writes a meeting that gets the mark when it is ready.
    if crate::voicenote::waiting_for_mark().iter().any(|p| p.is_file() && inside(p, dir)) {
        return Err(Refusal::NoClaude(concat!(app_name!(), " still finishes a meeting that is marked “sensitivity: restricted”. In Ask, Claude can read every file beside it. Ask again when it is done.").into()));
    }
    match blind {
        // Claude runs as the same user, so it cannot read that place either.
        Some(e) if !matches!(e.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound) => Err(Refusal::Problem(format!("{APP_NAME} could not look for restricted meetings ({e})."))),
        _ => Ok(()),
    }
}

fn inside(path: &Path, dir: &Path) -> bool {
    matches!((path.canonicalize(), dir.canonicalize()), (Ok(path), Ok(dir)) if path.starts_with(&dir))
}

/// `.name.md.pre-resummarize.1.bak` beside `name.md`. The meeting itself says if Claude may have
/// it, so an old copy does not stop Ask after the user took the mark away.
fn is_copy_of_a_meeting(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix('.'));
    name.and_then(|n| n.split_once(".md.")).is_some_and(|(meeting, _)| path.with_file_name(format!("{meeting}.md")).is_file())
}

/// The start of the file, with the whole frontmatter. `None` when the file is gone or has no
/// frontmatter.
fn header(path: &Path) -> Result<Option<String>, Refusal> {
    use std::io::{BufRead, BufReader};
    let read = || -> std::io::Result<Option<String>> {
        let mut lines = BufReader::new(std::fs::File::open(path)?).split(b'\n');
        let mut out = Vec::new();
        while let Some(line) = lines.next().transpose()? {
            let first = out.is_empty();
            let mark = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&line).starts_with(b"---");
            if first && !mark {
                return Ok(None);
            }
            out.extend_from_slice(&line);
            out.push(b'\n');
            if !first && mark {
                break;
            }
        }
        Ok((!out.is_empty()).then(|| String::from_utf8_lossy(&out).into_owned()))
    };
    match read() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Refusal::Problem(format!("{APP_NAME} could not read “{}” to see if Claude may have it ({e}).", path.file_name().unwrap_or_default().to_string_lossy()))),
        Ok(text) => Ok(text),
    }
}

/// The grant for a run about a whole folder.
pub fn for_folder(id: &str) -> Result<Grant, Refusal> {
    for_folder_in(&folders::load(), &library::output_dir(), id)
}

/// The grant for a run about all meetings. There is none once folders exist: one run has one
/// account, and the folders can have different ones.
pub fn for_all() -> Result<Grant, Refusal> {
    if folders::load().started {
        return Err(Refusal::NoClaude("Choose a folder to ask about. Each folder has its own Claude account.".into()));
    }
    Ok(everything(library::output_dir()))
}

fn everything(root: PathBuf) -> Grant {
    Grant { dir: root, scope: String::new(), account: None, folder_name: String::new() }
}

fn for_folder_in(store: &Store, root: &Path, id: &str) -> Result<Grant, Refusal> {
    let folder = store.folder(id).map_err(Refusal::Problem)?;
    let name = &folder.name;
    let Some(choice) = &folder.claude else {
        return Err(Refusal::NoClaude(format!("No Claude account can read “{name}”. Choose one in the settings of the folder.")));
    };
    let problem = |m: String| Refusal::Problem(m);
    let dir = root.join(name);
    folders::real_dir(&dir).map_err(problem)?;
    let real = dir.canonicalize().map_err(|e| problem(format!("Couldn't open the folder “{name}”: {e}")))?;
    if real.display().to_string() != choice.dir {
        return Err(problem(format!("“{name}” is in another place than when you chose its Claude account. Choose the account again in the settings of the folder.")));
    }
    if let Some(twin) = store.twin_of(root, id) {
        return Err(problem(format!("“{name}” and “{}” are the same folder on the disk. Delete one of them in {APP_NAME}.", twin.name)));
    }
    check_files(&real).map_err(|why| problem(format!("{APP_NAME} did not start Claude for “{name}”. {why}")))?;
    Ok(Grant { scope: format!("{id}|{}", fingerprint(choice)), dir, account: Some(choice.clone()), folder_name: name.clone() })
}

fn fingerprint(choice: &ClaudeChoice) -> String {
    let text = format!("{}\n{}\n{}", choice.config_dir.as_deref().unwrap_or(""), choice.email.to_lowercase(), choice.org_id.as_deref().unwrap_or(""));
    minutes_core::policy_fs::content_sha256_hex(text.as_bytes())[..16].to_string()
}

/// Everything in `dir` is in `dir` only: no link leads out of it or nowhere, and no file has
/// a second name that can be in another folder. What cannot be checked is refused.
fn check_files(dir: &Path) -> Result<(), String> {
    let name = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let blind = |path: &Path, e: std::io::Error| format!("It could not check “{}” for links ({e}).", name(path));
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).map_err(|e| blind(&next, e))? {
            let path = entry.map_err(|e| blind(&next, e))?.path();
            let meta = match std::fs::symlink_metadata(&path) {
                // A file that a save replaced in this moment.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                other => other.map_err(|e| blind(&path, e))?,
            };
            if fsutil::is_link(&meta) {
                if !path.canonicalize().is_ok_and(|target| target.starts_with(dir)) {
                    return Err(format!("“{}” is a link to a place outside of the folder, and Claude could read that place. Remove the link.", name(&path)));
                }
            } else if meta.is_dir() {
                stack.push(path);
            } else {
                match fsutil::names_of_file(&path).and_then(|n| Ok(n > 1 && !is_audio(&path)?)) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(blind(&path, e)),
                    Ok(true) => return Err(format!("“{}” is a hard link: the same file is also in another place. Replace it with a copy.", name(&path))),
                    Ok(false) => {}
                }
            }
        }
    }
    Ok(())
}

/// Core makes a second name for a recording while it saves it, and audio holds no text to
/// read. The content decides and not the name: a meeting can have the name of a recording.
fn is_audio(path: &Path) -> std::io::Result<bool> {
    let mut head = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(path)?, 32), &mut head)?;
    Ok(starts_as_audio(&head))
}

/// The first bytes of the types that a recording can have: WAV, m4a and MOV, Ogg (Opus too),
/// MP3 and raw AAC. Each test needs a byte that no text file has in that place.
fn starts_as_audio(head: &[u8]) -> bool {
    match head {
        // The size of the chunk after "WAVE" has zeros in it.
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', rest @ ..] => rest.contains(&0),
        // First the size of the box. It is under 16 MB, also for a long recording.
        [0, _, _, _, b'f', b't', b'y', b'p', ..] | [0, _, _, _, b'm', b'o', b'o', b'v', ..] | [0, _, _, _, b'w', b'i', b'd', b'e', ..] => true,
        [b'O', b'g', b'g', b'S', 0, ..] => true,
        [b'I', b'D', b'3', 2..=4, 0, flags, size @ ..] => flags & 0x0f == 0 && size.len() >= 4 && size[..4].iter().all(|b| *b < 0x80),
        // A frame of MP3 (layer III) or of AAC (ADTS). FF FE is the start of UTF-16 text.
        [0xff, sync, ..] => sync & 0xe6 == 0xe2 || sync & 0xf6 == 0xf0,
        _ => false,
    }
}

// ---------------------------------------------------------------- the summary engine

/// What writes the summaries. Core knows more engines than Settings offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Engine {
    Off,
    Claude,
    Ollama,
    /// Another value in a config that the user edited. Only while the wall is off.
    Other,
}

/// The engine of the config. With folders, only the ones that the wall knows run: "auto", and
/// a config with no engine, let core look for any agent CLI by itself.
pub fn engine(cfg: &minutes_core::config::Config) -> Result<Engine, Refusal> {
    match cfg.summarization.engine.as_str() {
        "none" => Ok(Engine::Off),
        "agent" => Ok(Engine::Claude),
        "ollama" => Ok(Engine::Ollama),
        other if folders::load().started => {
            Err(Refusal::Problem(format!("{APP_NAME} can't keep your folders apart with the summary engine “{other}”. Choose Claude or Ollama in Settings → Summaries.")))
        }
        _ => Ok(Engine::Other),
    }
}

/// May Ollama have the meeting at `path`? A place that no Claude account may read stays on
/// this computer. So Ollama must run here, with a model that runs here too.
pub fn check_ollama(cfg: &minutes_core::config::Config, path: &Path) -> Result<(), Refusal> {
    // The mark comes first. The wall can give another reason, such as a link in the folder, and
    // a cloud model takes the text off this computer.
    let restricted = check_restricted(path).is_err();
    if !restricted && !matches!(for_meeting(path), Err(Refusal::NoClaude(_))) {
        return Ok(());
    }
    let what = if restricted { "A meeting that is marked “sensitivity: restricted” stays on this computer. Change Ollama to summarize it." } else { "A meeting that no Claude account may read stays on this computer. Move it to a folder that has an account, or change Ollama." };
    let refuse = |why: &str| Err(Refusal::NoClaude(format!("{why} {what}")));
    let (url, model) = (&cfg.summarization.ollama_url, &cfg.summarization.ollama_model);
    if !is_this_computer(url) {
        return refuse("Ollama is on another computer.");
    }
    if ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"].iter().any(|p| [p.to_string(), p.to_lowercase()].iter().any(|n| std::env::var_os(n).is_some_and(|v| !v.is_empty()))) {
        return refuse("A proxy is set, so the text could leave this computer on its way to Ollama.");
    }
    match summaries::ollama_runs_here(url, model) {
        Some(true) => Ok(()),
        Some(false) => refuse(&format!("“{model}” is a cloud model.")),
        None => refuse("Ollama did not say where its model runs."),
    }
}

/// Can a run that nobody clicked start for the meeting at `path` now? Not when the place has no
/// Claude, which is a choice, and not while its account is signed out or is another one.
pub fn ready(cfg: &minutes_core::config::Config, path: &Path) -> bool {
    match engine(cfg) {
        Ok(Engine::Claude) => match for_meeting(path) {
            Ok(grant) if grant.is_open() && !crate::claude_job::starts_claude(cfg) => true,
            Ok(grant) => claude_bin().is_some_and(|bin| if grant.is_open() { chat::signed_in(&bin) != Some(false) } else { grant.check_identity(&bin).is_ok() }),
            Err(_) => false,
        },
        Ok(Engine::Ollama) => check_ollama(cfg, path).is_ok(),
        Ok(Engine::Other) => check_restricted(path).is_ok(),
        Ok(Engine::Off) | Err(_) => false,
    }
}

/// A plain loopback address and nothing else. The form is strict on purpose: two programs can
/// read an unusual address in two ways.
fn is_this_computer(url: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)^http://(localhost|127\.\d{1,3}\.\d{1,3}\.\d{1,3}|\[::1\])(:\d{1,5})?/?$").unwrap());
    re.is_match(url.trim())
}

// ---------------------------------------------------------------- the prompt

/// The text with each `@path` broken by a space, so that no version of the CLI reads it as a
/// file to attach. A name such as `@Maya:` and an address such as `maya@example.com` stay.
pub fn without_mentions(prompt: &str) -> String {
    let mut out = String::with_capacity(prompt.len());
    let mut before: Option<char> = None;
    for (i, c) in prompt.char_indices() {
        out.push(c);
        let starts = c == '@' && before.is_none_or(|b| !b.is_alphanumeric());
        let word = prompt[i + c.len_utf8()..].split(ends_a_word).next().unwrap_or_default();
        if starts && (word.starts_with(['"', '\'', '~', '.']) || word.contains(['/', '\\', '.'])) {
            out.push(' ');
        }
        before = Some(c);
    }
    out
}

/// The white space of JavaScript, in which the CLI is written. Rust also counts U+0085, and
/// there the CLI reads on. A character that only JavaScript counts makes a word longer here.
/// The text then gets one space more, which does no harm.
fn ends_a_word(c: char) -> bool {
    c.is_whitespace() && c != '\u{85}'
}

// ---------------------------------------------------------------- the process

/// Variables that name an account, a key, a provider or a server for the CLI, or that a
/// Claude Code session gives to the programs it starts. All of them go, by their prefix, so
/// a new one is covered too. The path to Git Bash on Windows stays: the CLI needs it.
fn steers_claude(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    (name.starts_with("ANTHROPIC") || name.starts_with("CLAUDE")) && name != "CLAUDE_CODE_GIT_BASH_PATH"
}

/// The modes of the CLI that hold a run to its folder. All three are in "Environment
/// variables" in the documentation of Claude Code. `check_cli` makes sure that the CLI knows
/// them.
const MODES: [&str; 3] = ["CLAUDE_CODE_RESTRICTED", "CLAUDE_CODE_SAFE_MODE", "CLAUDE_CODE_DISABLE_ATTACHMENTS"];

fn use_account(command: &mut Command, config_dir: Option<&str>) {
    account_env(command, config_dir);
    for mode in MODES {
        command.env(mode, "1");
    }
}

/// The environment of an account alone, for `claude mcp add` and `claude mcp remove`
/// (connect.rs). They run no model and read no meeting, and the safe mode could keep the
/// CLI away from the MCP settings that they change.
pub(crate) fn account_env(command: &mut Command, config_dir: Option<&str>) {
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_none_or(steers_claude) {
            command.env_remove(&name);
        }
    }
    if let Some(dir) = config_dir {
        command.env("CLAUDE_CONFIG_DIR", dir);
    }
}

/// A CLI from before the restricted mode (2.1.248) ignores the variables above.
fn check_cli(bin: &str) -> Result<(), String> {
    if chat::knows_the_safe_modes(bin) {
        return Ok(());
    }
    Err(concat!("Your Claude Code is too old to keep folders apart, so ", app_name!(), " did not use it. Run `claude update`, then try again.").into())
}

impl Grant {
    /// The wall is off: the run uses whatever sign-in the CLI has, as before folders.
    pub fn is_open(&self) -> bool {
        self.account.is_none()
    }

    /// Give `command` the account of this grant.
    pub fn apply(&self, command: &mut Command) {
        if let Some(choice) = &self.account {
            use_account(command, choice.config_dir.as_deref());
        }
    }

    /// Ask the CLI who is signed in, right before a run. Anything but the chosen identity
    /// stops the run. There is no other account to fall back to.
    pub fn check_identity(&self, bin: &str) -> Result<(), String> {
        let Some(choice) = &self.account else { return Ok(()) };
        check_choice(bin, choice, &self.folder_name)
    }

    /// The account and the name of the folder, for the process that checks them again.
    pub fn choice(&self) -> Option<(ClaudeChoice, String)> {
        self.account.clone().map(|a| (a, self.folder_name.clone()))
    }

    /// The folder's id. "" while the wall is off.
    pub fn folder_id(&self) -> &str {
        self.scope.split('|').next().unwrap_or_default()
    }
}

/// Give `command` the account of a choice that `Grant::choice` handed on.
pub fn apply_choice(command: &mut Command, choice: &ClaudeChoice) {
    use_account(command, choice.config_dir.as_deref());
}

pub fn check_choice(bin: &str, choice: &ClaudeChoice, folder: &str) -> Result<(), String> {
    check_cli(bin)?;
    match who(bin, choice.config_dir.as_deref()) {
        Who::Account(a) if a.email.eq_ignore_ascii_case(&choice.email) && a.org_id == choice.org_id => Ok(()),
        Who::Account(a) => Err(format!(
            "“{folder}” uses {}, but Claude is now signed in as {}. {APP_NAME} did not use it. Choose the account again in the settings of the folder.",
            label(&choice.email, choice.org_name.as_deref()),
            label(&a.email, a.org_name.as_deref())
        )),
        Who::SignedOut => Err(format!("Claude is signed out of {}, the account of “{folder}”. {}", choice.email, sign_in_hint(choice.config_dir.as_deref()))),
        Who::Unclear(why) => Err(format!("{why} So {APP_NAME} did not use Claude for “{folder}”.")),
    }
}

/// The `claude` program for a run behind the wall. A hand-edited config can name another
/// agent CLI. That one knows nothing about Claude accounts, so it is not used here.
pub fn claude_bin() -> Option<String> {
    let is_claude = |p: &str| Path::new(p).file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("claude"));
    chat::claude_bin().filter(|p| is_claude(p)).or_else(summaries::find_claude)
}

// ---------------------------------------------------------------- who is signed in

#[derive(Debug, Clone, PartialEq)]
struct Account {
    email: String,
    org_id: Option<String>,
    org_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Who {
    Account(Account),
    SignedOut,
    /// The CLI gave no answer that names one Claude account.
    Unclear(String),
}

fn who(bin: &str, config_dir: Option<&str>) -> Who {
    let out = chat::run_quick(bin, &["auth", "status", "--json"], |command| use_account(command, config_dir));
    match out {
        Some(out) => read_status(&out, config_dir),
        None => Who::Unclear("Claude Code did not say which account is signed in.".into()),
    }
}

fn read_status(json: &str, config_dir: Option<&str>) -> Who {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Who::Unclear("Claude Code did not say which account is signed in. Run `claude update`, then try again.".into());
    };
    // Newer versions name the directory they used. It must be the one Margin asked for.
    if let (Some(used), Some(asked)) = (v["configDirectory"].as_str(), config_dir) {
        let real = |p: &str| Path::new(p).canonicalize().unwrap_or_else(|_| PathBuf::from(p));
        if real(used) != real(asked) {
            return Who::Unclear("Claude Code used another config folder than the one of this account.".into());
        }
    }
    if v["loggedIn"].as_bool() != Some(true) {
        return Who::SignedOut;
    }
    // A key or a cloud provider beats the sign-in, and has no person behind it to show.
    if v["authMethod"].as_str().is_some_and(|m| m != "claude.ai") || v["apiKeySource"].as_str().is_some_and(|s| s != "none") {
        return Who::Unclear(concat!("This Claude Code config uses an API key or another provider, so ", app_name!(), " can't tell whose account it is.").into());
    }
    let text = |key: &str| v[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    match text("email") {
        Some(email) => Who::Account(Account { email, org_id: text("orgId"), org_name: text("orgName") }),
        None => Who::Unclear("Claude Code did not say which account is signed in. Run `claude update`, then try again.".into()),
    }
}

pub(crate) fn label(email: &str, org: Option<&str>) -> String {
    org.filter(|o| !o.contains(email)).map_or_else(|| email.to_string(), |o| format!("{email} ({o})"))
}

/// The command that signs in, for the user to run. The CLI does the sign-in in the browser.
fn sign_in_command(config_dir: Option<&str>) -> String {
    match config_dir {
        None => "claude auth login".into(),
        Some(dir) if cfg!(windows) => format!("$env:CLAUDE_CONFIG_DIR='{}'; claude auth login", dir.replace('\'', "''")),
        Some(dir) => format!("CLAUDE_CONFIG_DIR='{}' claude auth login", dir.replace('\'', r"'\''")),
    }
}

fn sign_in_hint(config_dir: Option<&str>) -> String {
    let terminal = if cfg!(windows) { "PowerShell" } else { "Terminal" };
    format!("Open {terminal}, run `{}`, then try again.", sign_in_command(config_dir))
}

// ---------------------------------------------------------------- the accounts on this computer

#[derive(Debug, Clone, Serialize)]
pub struct AccountView {
    /// `null` is the CLI's own default sign-in.
    pub config_dir: Option<String>,
    pub email: Option<String>,
    pub org_name: Option<String>,
    /// "ok" | "signed-out" | "unclear"
    pub state: &'static str,
    pub message: Option<String>,
    pub sign_in: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Accounts {
    pub installed: bool,
    pub accounts: Vec<AccountView>,
    /// The command that adds one more account.
    pub add: String,
}

/// Each config directory of the CLI that Margin finds, with the account the CLI reports.
pub fn accounts() -> Accounts {
    let home = paths::home();
    let add = sign_in_command(Some(&free_dir(&home).display().to_string()));
    let Some(bin) = claude_bin() else { return Accounts { installed: false, accounts: vec![], add } };
    let mut dirs: Vec<Option<String>> = vec![None];
    dirs.extend(config_dirs(&home, &folders::load()).into_iter().map(Some));
    let accounts = std::thread::scope(|scope| {
        let asks: Vec<_> = dirs.iter().map(|dir| scope.spawn(|| view(who(&bin, dir.as_deref()), dir.clone()))).collect();
        asks.into_iter().filter_map(|a| a.join().ok()).collect()
    });
    Accounts { installed: true, accounts, add }
}

fn view(who: Who, config_dir: Option<String>) -> AccountView {
    let sign_in = sign_in_command(config_dir.as_deref());
    let (state, account, message) = match who {
        Who::Account(a) => ("ok", Some(a), None),
        Who::SignedOut => ("signed-out", None, Some("Signed out.".to_string())),
        Who::Unclear(why) => ("unclear", None, Some(why)),
    };
    let (email, org_name) = account.map_or((None, None), |a| (Some(a.email), a.org_name));
    AccountView { config_dir, email, org_name, state, message, sign_in }
}

/// `~/.claude-work` and the like, when the CLI has used them, then the ones a folder uses
/// and the ones added by hand. The default `~/.claude` is not in the list. The list of accounts
/// and the look for a copied entry (connections.rs) both use this. A link that leads nowhere
/// counts too, so that the look for a copy sees it.
pub fn config_dirs(home: &Path, store: &Store) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.to_lowercase().starts_with(".claude") && !n.eq_ignore_ascii_case(".claude")))
        .map(|e| e.path())
        .filter(|p| p.is_dir() && [".claude.json", ".credentials.json"].iter().any(|f| p.join(f).symlink_metadata().is_ok()))
        .map(|p| p.display().to_string())
        .collect();
    out.extend(store.folders.iter().filter_map(|f| f.claude.as_ref()?.config_dir.clone()));
    out.extend(store.claude_dirs.iter().cloned());
    out.sort();
    out.dedup();
    out
}

fn free_dir(home: &Path) -> PathBuf {
    (2..100).map(|n| home.join(format!(".claude-{n}"))).find(|p| !p.exists()).unwrap_or_else(|| home.join(".claude-new"))
}

/// A config directory that Margin did not find by itself.
pub fn add_config_dir(dir: &str) -> Result<(), String> {
    let path = PathBuf::from(dir);
    if !path.is_absolute() || !path.is_dir() {
        return Err("Choose a folder.".into());
    }
    if !(path.join(".claude.json").is_file() || path.join(".credentials.json").is_file()) {
        return Err("Claude Code has not used this folder as a config folder yet.".into());
    }
    folders::edit(|store| {
        if !store.claude_dirs.iter().any(|d| d == dir) {
            store.claude_dirs.push(dir.to_string());
        }
        Ok(())
    })
}

/// What the user picked for a folder.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Pick {
    pub config_dir: Option<String>,
}

/// Set the account of a folder. The identity is the one that the CLI reports now, so the
/// user has seen it in the list. `None` is "No Claude".
pub fn choose(folder: &str, pick: Option<Pick>) -> Result<(), String> {
    let Some(pick) = pick else { return moves::set_claude(folder, None) };
    let bin = claude_bin().ok_or(chat::NOT_INSTALLED)?;
    check_cli(&bin)?;
    let account = match who(&bin, pick.config_dir.as_deref()) {
        Who::Account(a) => a,
        Who::SignedOut => return Err(format!("This account is signed out. {}", sign_in_hint(pick.config_dir.as_deref()))),
        Who::Unclear(why) => return Err(why),
    };
    let store = folders::load();
    let dir = store.dir(&library::output_dir(), &Place::Folder(folder.into()))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't open the folder: {e}"))?;
    folders::real_dir(&dir)?;
    let dir = dir.canonicalize().map_err(|e| e.to_string())?.display().to_string();
    moves::set_claude(folder, Some(ClaudeChoice { config_dir: pick.config_dir, email: account.email, org_id: account.org_id, org_name: account.org_name, dir }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::tests::folder;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-wall-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Work")).unwrap();
        std::fs::create_dir_all(dir.join("Personal")).unwrap();
        dir
    }

    fn choice(root: &Path, name: &str, email: &str) -> Option<ClaudeChoice> {
        let dir = root.join(name).canonicalize().unwrap().display().to_string();
        Some(ClaudeChoice { config_dir: Some(format!("/c/{name}")), email: email.into(), org_id: Some("o1".into()), org_name: None, dir })
    }

    fn store(root: &Path) -> Store {
        let mut work = folder("w", "Work", &[]);
        work.claude = choice(root, "Work", "maya@example.com");
        let mut personal = folder("p", "Personal", &[]);
        personal.claude = choice(root, "Personal", "maya@example.org");
        Store { started: true, folders: vec![work, personal, folder("n", "Notes", &[])], ..Store::default() }
    }

    #[test]
    fn a_grant_is_one_folder_and_one_account() {
        let root = temp("grant");
        let s = store(&root);
        let work = for_folder_in(&s, &root, "w").unwrap();
        let personal = for_folder_in(&s, &root, "p").unwrap();
        assert_eq!((work.dir.clone(), work.account.clone().unwrap().email), (root.join("Work"), "maya@example.com".into()));
        assert_eq!((personal.dir.clone(), personal.account.clone().unwrap().email), (root.join("Personal"), "maya@example.org".into()));
        assert_ne!(work.scope, personal.scope);
        assert!(!work.is_open());
        assert!(matches!(for_folder_in(&s, &root, "n"), Err(Refusal::NoClaude(_))));
        assert!(matches!(for_folder_in(&s, &root, "gone"), Err(Refusal::Problem(_))));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_folder_in_another_place_needs_a_new_choice() {
        let root = temp("moved-root");
        let mut s = store(&root);
        s.folders[0].claude.as_mut().unwrap().dir = "/somewhere/else/Work".into();
        assert!(matches!(for_folder_in(&s, &root, "w"), Err(Refusal::Problem(m)) if m.contains("another place")));
        std::fs::remove_dir_all(root).ok();
    }

    /// A junction on Windows needs no right, a symlink on the other systems neither.
    fn link(to: &Path, at: &Path) {
        #[cfg(windows)]
        assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).args([at, to].map(|p| p.to_string_lossy().replace('/', "\\"))).stdout(std::process::Stdio::null()).status().unwrap().success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, at).unwrap();
    }

    #[test]
    fn a_link_that_leads_out_of_the_folder_stops_the_run() {
        let root = temp("links");
        let s = store(&root);
        std::fs::create_dir_all(root.join("Work/sub/deep")).unwrap();
        link(&root.join("Work/sub"), &root.join("Work/inside"));
        assert!(for_folder_in(&s, &root, "w").is_ok(), "a link inside the folder is fine");
        link(&root.join("Personal"), &root.join("Work/sub/deep/out"));
        assert!(matches!(for_folder_in(&s, &root, "w"), Err(Refusal::Problem(m)) if m.contains("“out” is a link")));
        // The folder itself is a link.
        std::fs::remove_dir_all(root.join("Personal")).unwrap();
        link(&root.join("Work"), &root.join("Personal"));
        assert!(matches!(for_folder_in(&s, &root, "p"), Err(Refusal::Problem(_))));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_meeting_counts_where_it_really_is() {
        let root = temp("real");
        let s = store(&root);
        std::fs::write(root.join("Personal/a.md"), "x").unwrap();
        std::fs::create_dir_all(root.join("Hidden")).unwrap();
        std::fs::write(root.join("Hidden/h.md"), "x").unwrap();
        std::fs::write(root.join("n.md"), "x").unwrap();
        let place = |p: &str| s.real_place(&root, &root.join(p));
        assert_eq!(place("Personal/a.md"), Place::Folder("p".into()));
        assert_eq!(place("Work/../Personal/a.md"), Place::Folder("p".into()));
        assert_eq!(place("Hidden/h.md"), Place::Hidden);
        assert_eq!(place("n.md"), Place::NotSorted);
        assert_eq!(place("Work/missing.md"), Place::NotSorted, "a file that is not there has no folder");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_file_with_a_second_name_stops_the_run() {
        let root = temp("hard-links");
        let s = store(&root);
        std::fs::write(root.join("Personal/a.md"), "x").unwrap();
        std::fs::write(root.join("Work/w.wav"), b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0").unwrap();
        std::fs::hard_link(root.join("Work/w.wav"), root.join("w.wav")).unwrap();
        assert!(for_folder_in(&s, &root, "w").is_ok(), "core does this with audio");
        for name in ["a.txt", "a.wav", "a.mov", "a.m4a"] {
            std::fs::hard_link(root.join("Personal/a.md"), root.join("Work").join(name)).unwrap();
            assert!(matches!(for_folder_in(&s, &root, "w"), Err(Refusal::Problem(m)) if m.contains("hard link")), "{name}");
            std::fs::remove_file(root.join("Work").join(name)).unwrap();
        }
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn audio_is_known_by_its_content() {
        for audio in [
            &b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0"[..],
            b"\0\0\0\x1cftypM4A \0\0\0\0",
            b"\0\0\0\x14ftypqt  \0\0\0\0",
            b"\0\0\0\x08wide\0\0\0\0mdat",
            b"OggS\0\x02\0\0\0\0\0\0",
            b"ID3\x04\0\0\0\0\x01\x23\0\0",
            b"\xff\xfb\x90\x64\0\0\0\0\0\0\0\0",
            b"\xff\xf1\x50\x80\x2e\x7f\xfc\0\0\0\0\0",
        ] {
            assert!(starts_as_audio(audio), "{audio:?}");
        }
        for text in [&b"---\ntitle: x"[..], b"RIFF 1234 WAVE", b"RIFFplanWAVE and more", b"OggS is a type", b"ID3 tags, and", b"    ftyp and more", b"\xff\xfe-\0-\0-\0\n\0t\0", b"\xef\xbb\xbf---\ntitle", b"RIFF", b""] {
            assert!(!starts_as_audio(text), "{text:?}");
        }
    }

    /// Each type that Margin stores beside a meeting (audiofile.rs). A new type needs a line
    /// here, or a hard link of core stops every run in that folder.
    #[test]
    fn each_type_that_margin_stores_is_known_as_audio() {
        let root = temp("stored");
        let wav = root.join("a.wav");
        crate::audiofile::tests::write_wav(&wav, 1.0, 1);
        let samples = [
            ("wav", std::fs::read(&wav).unwrap()),
            ("m4a", include_bytes!("../testdata/tone.m4a").to_vec()),
            ("mp3", b"\xff\xfb\x90\x64\0\0\0\0\0\0\0\0".to_vec()),
            ("ogg", include_bytes!("../testdata/tone16.opus").to_vec()),
        ];
        assert_eq!(samples.each_ref().map(|(ext, _)| *ext), crate::audiofile::STORED);
        for (ext, bytes) in &samples {
            assert!(starts_as_audio(&bytes[..32.min(bytes.len())]), "{ext}");
        }
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn two_folders_with_one_directory_give_no_grant() {
        let root = temp("twins");
        let mut s = store(&root);
        s.folders[1].name = "Work/../Work".into();
        assert!(matches!(for_folder_in(&s, &root, "w"), Err(Refusal::Problem(m)) if m.contains("same folder")));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_path_after_an_at_sign_is_broken_and_a_name_is_not() {
        for (from, to) in [
            ("see @/m/Personal/p.md", "see @ /m/Personal/p.md"),
            ("@../p.md", "@ ../p.md"),
            ("(@~/x", "(@ ~/x"),
            ("@C:\\m\\p.md", "@ C:\\m\\p.md"),
            ("@\"my notes.md\"", "@ \"my notes.md\""),
            ("@notes.md", "@ notes.md"),
            ("\u{915}\u{93f}@x", "\u{915}\u{93f}@x"),
            ("- [ ] @Maya: send it to maya@example.com", "- [ ] @Maya: send it to maya@example.com"),
            ("@", "@"),
            // The CLI does not end a word there.
            ("@x\u{85}/../p.md", "@ x\u{85}/../p.md"),
            ("@x\u{a0}/../p.md", "@x\u{a0}/../p.md"),
        ] {
            assert_eq!(without_mentions(from), to);
        }
    }

    #[test]
    fn only_a_plain_loopback_address_is_this_computer() {
        for here in ["http://localhost:11434", "http://127.0.0.1:11434/", "http://127.1.2.3", "http://[::1]:11434", "HTTP://LOCALHOST"] {
            assert!(is_this_computer(here), "{here}");
        }
        for not in ["https://ollama.com", "http://192.168.1.5:11434", "http://localhost.example.com", "http://localhost@example.com", "http://example.com#localhost", "http://127.0.0.1.example.com", "http://127.0.0.1:11434@example.com", "http://localhost:11434/v1/../x", "http://0.0.0.0:11434", "localhost:11434", ""] {
            assert!(!is_this_computer(not), "{not}");
        }
    }

    #[test]
    fn the_status_must_name_one_claude_account() {
        let ok = r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"maya@example.com","orgId":"o1","orgName":"Example"}"#;
        assert_eq!(read_status(ok, None), Who::Account(Account { email: "maya@example.com".into(), org_id: Some("o1".into()), org_name: Some("Example".into()) }));
        assert_eq!(read_status(r#"{"loggedIn":false,"authMethod":"none"}"#, None), Who::SignedOut);
        for unclear in [
            "",
            "Not JSON",
            // What Claude Code 2.1.358 prints with a key in the environment.
            r#"{"loggedIn":true,"authMethod":"api_key","apiProvider":"firstParty","apiKeySource":"ANTHROPIC_API_KEY"}"#,
            r#"{"loggedIn":true,"authMethod":"claude.ai","email":"maya@example.com","apiKeySource":"apiKeyHelper"}"#,
            r#"{"loggedIn":true,"authMethod":"third_party","email":"maya@example.com"}"#,
            r#"{"loggedIn":true,"authMethod":"claude.ai"}"#,
            r#"{"loggedIn":true,"authMethod":"claude.ai","email":" "}"#,
        ] {
            assert!(matches!(read_status(unclear, None), Who::Unclear(_)), "{unclear}");
        }
        let other = r#"{"loggedIn":true,"authMethod":"claude.ai","email":"maya@example.com","configDirectory":"/home/m/.claude"}"#;
        assert!(matches!(read_status(other, Some("/home/m/.claude-work")), Who::Unclear(_)), "the CLI used another directory");
        assert!(matches!(read_status(other, Some("/home/m/.claude")), Who::Account(_)));
    }

    /// The calls of core that start an agent are in the two functions that run behind a
    /// grant, and nowhere else. A new one must go through this module too.
    #[test]
    fn every_start_of_claude_is_behind_a_grant() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(src).unwrap().flatten().filter(|e| e.path().is_file()) {
            // A checkout on Windows can have CRLF.
            let text = std::fs::read_to_string(entry.path()).unwrap().replace("\r\n", "\n");
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap().split("pub(crate) mod tests").next().unwrap();
            for call in ["resummarize_meeting(", "refine_title(", "map_speakers", "run_agent_prompt", "summarize_with_template", "Command::new(bin)", "Command::new(&order.claude)", "Command::new(&claude)"] {
                for _ in code.lines().filter(|l| l.contains(call) && !l.trim_start().starts_with("//")) {
                    found.push(format!("{} {call}", entry.file_name().to_string_lossy()));
                }
            }
        }
        found.sort();
        // chat.rs: the question, and the short `--help` and `auth status`. claude_job.rs: the
        // relay, which stands between core and `claude` with folders, and the holder, which starts
        // the question of chat.rs on Windows. connect.rs: only
        // `claude mcp add` and `claude mcp remove`, which send nothing to a model.
        assert_eq!(found, ["chat.rs Command::new(bin)", "chat.rs Command::new(bin)", "claude_job.rs Command::new(&claude)", "claude_job.rs Command::new(&order.claude)", "connect.rs Command::new(bin)", "summaries.rs refine_title(", "summaries.rs resummarize_meeting("]);
    }

    #[test]
    fn variables_that_choose_an_account_do_not_reach_claude() {
        for name in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL", "ANTHROPIC_PROFILE", "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX", "CLAUDE_CONFIG_DIR", "CLAUDECODE", "anthropic_api_key"] {
            assert!(steers_claude(name), "{name}");
        }
        for name in ["PATH", "HOME", "CLAUDE_CODE_GIT_BASH_PATH", "MARGIN_HOME"] {
            assert!(!steers_claude(name), "{name}");
        }
    }

    #[test]
    fn config_folders_that_claude_used_are_found() {
        let home = temp("home");
        for (dir, file) in [(".claude", ".credentials.json"), (".claude-work", ".claude.json"), (".claude_b", ".claude.json"), (".Claude-C", ".claude.json"), (".claude-empty", "x"), ("other", ".claude.json")] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
            std::fs::write(home.join(dir).join(file), "{}").unwrap();
        }
        let found = config_dirs(&home, &Store { claude_dirs: vec!["/by/hand".into()], ..Store::default() });
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(found.contains(&home.join(".claude-work").display().to_string()) && found.contains(&"/by/hand".to_string()));
        assert_eq!(free_dir(&home), home.join(".claude-2"));
        std::fs::remove_dir_all(home).ok();
    }
}
