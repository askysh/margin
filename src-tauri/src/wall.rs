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
//! Until the first folder exists, the wall is off: a grant then is the whole meetings folder
//! and the CLI's own sign-in, as in the versions before folders.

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
        return Ok(everything(root));
    }
    match real_place(&store, &root, path) {
        Place::Folder(id) => for_folder_in(&store, &root, &id),
        Place::Hidden => Err(Refusal::NoClaude("This meeting is hidden, so no Claude account can read it.".into())),
        Place::NotSorted => Err(Refusal::NoClaude("This meeting is in no folder, so no Claude account can read it. Move it to a folder that has one.".into())),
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

/// The place by the real location of the file, so a link in a folder counts as the place
/// that it leads to.
fn real_place(store: &Store, root: &Path, path: &Path) -> Place {
    match (root.canonicalize(), path.canonicalize()) {
        (Ok(root), Ok(path)) => store.place_of(&root, &path),
        _ => Place::NotSorted,
    }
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
    if let Some(link) = link_out_of(&real) {
        return Err(problem(format!("“{name}” has a link to a place outside of it ({link}). Claude could read that place, so Margin does not start it. Remove the link.")));
    }
    Ok(Grant { scope: format!("{id}|{}", fingerprint(choice)), dir, account: Some(choice.clone()), folder_name: name.clone() })
}

fn fingerprint(choice: &ClaudeChoice) -> String {
    let text = format!("{}\n{}\n{}", choice.config_dir.as_deref().unwrap_or(""), choice.email.to_lowercase(), choice.org_id.as_deref().unwrap_or(""));
    minutes_core::policy_fs::content_sha256_hex(text.as_bytes())[..16].to_string()
}

/// The first link in `dir` that leads out of it, or that leads nowhere.
fn link_out_of(dir: &Path) -> Option<String> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).ok()?.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if fsutil::is_link(&meta) {
                if !path.canonicalize().is_ok_and(|target| target.starts_with(dir)) {
                    return Some(entry.file_name().to_string_lossy().into_owned());
                }
            } else if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    None
}

// ---------------------------------------------------------------- the process

/// Variables that name an account, a key, a provider or a server for the CLI, or that a
/// Claude Code session gives to the programs it starts. All of them go, by their prefix, so
/// a new one is covered too. The path to Git Bash on Windows stays: the CLI needs it.
fn steers_claude(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    (name.starts_with("ANTHROPIC") || name.starts_with("CLAUDE")) && name != "CLAUDE_CODE_GIT_BASH_PATH"
}

pub(crate) fn use_account(command: &mut Command, config_dir: Option<&str>) {
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_none_or(steers_claude) {
            command.env_remove(&name);
        }
    }
    if let Some(dir) = config_dir {
        command.env("CLAUDE_CONFIG_DIR", dir);
    }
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
        let folder = &self.folder_name;
        match who(bin, choice.config_dir.as_deref()) {
            Who::Account(a) if a.email.eq_ignore_ascii_case(&choice.email) && a.org_id == choice.org_id => Ok(()),
            Who::Account(a) => Err(format!(
                "“{folder}” uses {}, but Claude is now signed in as {}. Margin sent nothing. Choose the account again in the settings of the folder.",
                label(&choice.email, choice.org_name.as_deref()),
                label(&a.email, a.org_name.as_deref())
            )),
            Who::SignedOut => Err(format!("Claude is signed out of {}, the account of “{folder}”. {}", choice.email, sign_in_hint(choice.config_dir.as_deref()))),
            Who::Unclear(why) => Err(format!("{why} So Margin did not use Claude for “{folder}”.")),
        }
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
        return Who::Unclear("This Claude Code config uses an API key or another provider, so Margin can't tell whose account it is.".into());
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
/// and the ones added by hand. The default `~/.claude` is not in the list.
fn config_dirs(home: &Path, store: &Store) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(".claude") && n != ".claude"))
        .map(|e| e.path())
        .filter(|p| p.is_dir() && (p.join(".claude.json").is_file() || p.join(".credentials.json").is_file()))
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
        assert!(matches!(for_folder_in(&s, &root, "w"), Err(Refusal::Problem(m)) if m.contains("out")));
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
        let place = |p: &str| real_place(&s, &root, &root.join(p));
        assert_eq!(place("Personal/a.md"), Place::Folder("p".into()));
        assert_eq!(place("Work/../Personal/a.md"), Place::Folder("p".into()));
        assert_eq!(place("Hidden/h.md"), Place::Hidden);
        assert_eq!(place("n.md"), Place::NotSorted);
        assert_eq!(place("Work/missing.md"), Place::NotSorted, "a file that is not there has no folder");
        std::fs::remove_dir_all(root).ok();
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
            let text = std::fs::read_to_string(entry.path()).unwrap();
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap().split("pub(crate) mod tests").next().unwrap();
            for call in ["resummarize_meeting(", "refine_title(", "map_speakers", "run_agent_prompt", "summarize_with_template", "Command::new(bin)"] {
                for _ in code.lines().filter(|l| l.contains(call) && !l.trim_start().starts_with("//")) {
                    found.push(format!("{} {call}", entry.file_name().to_string_lossy()));
                }
            }
        }
        found.sort();
        // chat.rs: the question, and the short `--help` and `auth status`. connect.rs: only
        // `claude mcp add` and `claude mcp remove`, which send nothing to a model.
        assert_eq!(found, ["chat.rs Command::new(bin)", "chat.rs Command::new(bin)", "connect.rs Command::new(bin)", "summaries.rs refine_title(", "summaries.rs resummarize_meeting("]);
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
        for (dir, file) in [(".claude", ".credentials.json"), (".claude-work", ".claude.json"), (".claude-empty", "x"), ("other", ".claude.json")] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
            std::fs::write(home.join(dir).join(file), "{}").unwrap();
        }
        let found = config_dirs(&home, &Store { claude_dirs: vec!["/by/hand".into()], ..Store::default() });
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.contains(&home.join(".claude-work").display().to_string()) && found.contains(&"/by/hand".to_string()));
        assert_eq!(free_dir(&home), home.join(".claude-2"));
        std::fs::remove_dir_all(home).ok();
    }
}
