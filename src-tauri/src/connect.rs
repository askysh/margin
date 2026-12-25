//! "Connect Claude" in the settings of a folder (D113): put the entry for the MCP server in
//! a Claude program, and take it out.
//!
//! - Claude Code: its own command, `claude mcp add --scope user`, with the config folder of
//!   the folder's account. Margin knows the account, and checks it at the click.
//! - Claude Desktop: `claude_desktop_config.json`. Margin changes one member, keeps every
//!   other byte, and keeps a copy of the file from before (jsonedit.rs). It cannot see who
//!   is signed in there.
//!
//! The record of a connection (connections.rs) is the permission, not the entry. So the
//! record goes first at Disconnect, and an entry that cannot be removed does nothing.
//!
//! It also finds an old `minutes` entry, which reads meeting files without any of this, and
//! removes it when the user asks.

use crate::appname::APP_NAME;
use crate::connections::{self, Connection, Program};
use crate::folders::{self, ClaudeChoice};
use crate::{fsutil, jsonedit, mcp, mcp_guard, paths, wall};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DESKTOP_FILE: &str = "claude_desktop_config.json";
/// The package of Claude Desktop on Windows, which keeps its own copy of the roaming data.
#[cfg(windows)]
const DESKTOP_PACKAGE: &str = "Claude_pzs8sxrjxfjjc";

// ---------------------------------------------------------------- what the folder has

#[derive(Debug, Serialize)]
pub struct Link {
    pub id: String,
    /// The account of the folder at the click.
    pub account: String,
    pub last_read: Option<String>,
    /// Why the program gets nothing, although the record is there.
    pub problem: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ProgramState {
    pub installed: bool,
    pub link: Option<Link>,
}

#[derive(Debug, Serialize)]
pub struct State {
    pub code: ProgramState,
    pub desktop: ProgramState,
    /// The Store package on Windows: a Claude program cannot start it (D113).
    pub store_build: bool,
}

pub fn state(folder_id: &str) -> Result<State, String> {
    let store = folders::load();
    let folder = store.folder(folder_id)?;
    let program = |program: Program, installed: bool| {
        let link = store.connections.iter().find(|c| c.folder == folder.id && c.program == program && c.fits(folder)).map(|c| Link {
            id: c.id.clone(),
            account: folder.claude.as_ref().map(|a| wall::label(&a.email, a.org_name.as_deref())).unwrap_or_default(),
            last_read: connections::last_read(&c.id),
            problem: match mcp_guard::doubt(&store, c) {
                Some(doubt) => Some(format!("{doubt} {APP_NAME} gives it nothing. Disconnect, then connect again.")),
                None => entry_of(c).is_none().then(|| "The entry is gone from Claude's settings. Disconnect, then connect again.".to_string()),
            },
        });
        ProgramState { installed, link }
    };
    Ok(State {
        code: program(Program::Code, wall::claude_bin().is_some()),
        desktop: program(Program::Desktop, desktop_installed()),
        store_build: store_build(),
    })
}

fn store_build() -> bool {
    #[cfg(windows)]
    return crate::win::is_packaged();
    #[cfg(not(windows))]
    false
}

// ---------------------------------------------------------------- the click

/// What a click will do, for the user to read first.
#[derive(Debug, Serialize)]
pub struct Plan {
    pub steps: Vec<String>,
    /// What Margin cannot check. The user must confirm it.
    pub warning: Option<String>,
}

fn choice_of(folder_id: &str) -> Result<(String, ClaudeChoice), String> {
    let store = folders::load();
    let folder = store.folder(folder_id)?;
    let choice = folder.claude.clone().ok_or_else(|| format!("No Claude account can read “{}”. Choose one first.", folder.name))?;
    Ok((folder.name.clone(), choice))
}

pub fn plan(folder_id: &str, program: Program) -> Result<Plan, String> {
    let (name, choice) = choice_of(folder_id)?;
    connections::check_new(folder_id, program, &choice)?;
    let account = wall::label(&choice.email, choice.org_name.as_deref());
    let reach = format!("Claude can then list, search and read the meetings in “{name}”. It cannot change them, and it cannot read another folder.");
    let leaves = "What Claude reads leaves this computer and goes to Anthropic.".to_string();
    Ok(match program {
        Program::Code => Plan {
            steps: vec![format!("{APP_NAME} adds its server to Claude Code for {account} (claude mcp add, user scope)."), reach, leaves],
            warning: None,
        },
        Program::Desktop => Plan {
            steps: vec![
                format!("{APP_NAME} adds its server to {DESKTOP_FILE} and keeps a copy of the file from before."),
                reach,
                leaves,
                "Then quit Claude Desktop and open it again.".into(),
            ],
            warning: Some(format!("{APP_NAME} cannot see which account Claude Desktop uses. Whoever is signed in there can read “{name}”, not only {account}.")),
        },
    })
}

pub fn connect(folder_id: &str, program: Program) -> Result<(), String> {
    if store_build() {
        return Err(concat!("A Claude app cannot start the Microsoft Store version of ", app_name!(), " yet.").into());
    }
    // The wall first: a folder without its account gets no entry (wall.rs).
    let grant = wall::for_folder(folder_id).map_err(wall::Refusal::message)?;
    let (name, choice) = choice_of(folder_id)?;
    connections::check_new(folder_id, program, &choice)?;
    let exe = server_exe()?;
    let bin = match program {
        Program::Code => {
            let bin = wall::claude_bin().ok_or("Claude Code is not installed. Get it from claude.com/claude-code.")?;
            grant.check_identity(&bin)?;
            Some(bin)
        }
        Program::Desktop => None,
    };
    // One connection for each folder and program: the old one goes first.
    for old in of_folder(folder_id).into_iter().filter(|c| c.program == program) {
        connections::remove(&old.id)?;
        remove_entry(&old)?;
    }
    let id = connections::new_id();
    let connection = Connection {
        entry: free_name(&name, &id, program, choice.config_dir.as_deref())?,
        id,
        folder: folder_id.to_string(),
        program,
        config_dir: choice.config_dir,
        email: choice.email,
        org_id: choice.org_id,
        created: connections::after_reset().to_rfc3339(),
    };
    let args = vec![mcp::FLAG.to_string(), mcp::CONNECTION_FLAG.to_string(), connection.id.clone()];
    // A sandbox (MARGIN_HOME) gives the server the same folder.
    let env = std::env::var("MARGIN_HOME").ok().filter(|v| !v.is_empty());
    connections::add(connection.clone())?;
    let added = match bin {
        Some(bin) => {
            let mut words: Vec<String> = ["mcp", "add", "--scope", "user", &connection.entry].map(String::from).to_vec();
            if let Some(home) = &env {
                words.extend(["-e".into(), format!("MARGIN_HOME={home}")]);
            }
            words.push("--".into());
            words.push(exe);
            words.extend(args);
            run_claude(&bin, &words, None, |command| wall::account_env(command, connection.config_dir.as_deref()))
        }
        None => {
            let mut entry = json!({ "command": exe, "args": args });
            if let Some(home) = &env {
                entry["env"] = json!({ "MARGIN_HOME": home });
            }
            change_desktop(|text| jsonedit::set(text, &connection.entry, &entry))
        }
    };
    if let Err(error) = added {
        let _ = connections::remove(&connection.id);
        return Err(format!("{APP_NAME} did not connect Claude. {error}"));
    }
    // Two accounts can share one settings file. Then the entry just went to both.
    if let Some(doubt) = mcp_guard::doubt(&folders::load(), &connection) {
        let _ = connections::remove(&connection.id);
        let _ = remove_entry(&connection);
        return Err(format!("{APP_NAME} did not connect Claude. {doubt}"));
    }
    Ok(())
}

/// The path that the entry starts. It must stay where it is.
fn server_exe() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't find the Margin program: {e}"))?;
    let text = exe.to_str().ok_or(concat!("The path of ", app_name!(), " has characters that Claude cannot take."))?;
    if cfg!(target_os = "macos") && (text.contains("/AppTranslocation/") || text.starts_with("/Volumes/")) {
        return Err(concat!("Move ", app_name!(), " to the Applications folder, open it from there, then connect.").into());
    }
    Ok(text.to_string())
}

fn of_folder(folder_id: &str) -> Vec<Connection> {
    folders::load().connections.into_iter().filter(|c| c.folder == folder_id).collect()
}

/// `margin-work`, or with four letters of the id when that name is taken.
fn free_name(folder: &str, id: &str, program: Program, config_dir: Option<&str>) -> Result<String, String> {
    let mut slug = String::new();
    for c in folder.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(40);
    let slug = slug.trim_end_matches('-');
    let name = format!("margin-{}", if slug.is_empty() { "folder" } else { slug });
    let taken = match program {
        // A file that Claude Code cannot read is one that its command refuses too.
        Program::Code => code_servers(config_dir).unwrap_or_default(),
        Program::Desktop => desktop_servers()?,
    };
    Ok(if taken.contains_key(&name) { format!("{name}-{}", &id[..4]) } else { name })
}

// ---------------------------------------------------------------- disconnect

/// Kill the id, then take the entry out. `Ok(Some)` says that the entry is still there.
pub fn disconnect(connection_id: &str) -> Result<Option<String>, String> {
    let connection = folders::load().connections.into_iter().find(|c| c.id == connection_id);
    // The id dies first, also when this `folders.json` has no record of it.
    connections::remove(connection_id)?;
    let Some(connection) = connection else { return Ok(None) };
    Ok(remove_entry(&connection).err().map(|why| format!("Claude can no longer read the folder. The entry “{}” stays in Claude's settings and does nothing: {why}", connection.entry)))
}

/// Take out the entries of connections that are already dead: the folder changed its
/// account, or it is gone. A failure leaves an entry that does nothing.
pub fn remove_dead(connections: &[Connection]) {
    let alive = folders::load().connections;
    for dead in connections.iter().filter(|c| !alive.iter().any(|a| a.id == c.id)) {
        let _ = connections::remove(&dead.id);
        if let Err(error) = remove_entry(dead) {
            tracing::warn!(%error, "a Claude entry of a dead connection stays");
        }
    }
}

pub fn connections_of(folder_id: &str) -> Vec<Connection> {
    of_folder(folder_id)
}

/// The entry of a connection, when it is still the one Margin made.
fn entry_of(connection: &Connection) -> Option<Value> {
    let servers = match connection.program {
        Program::Code => code_servers(connection.config_dir.as_deref()).ok()?,
        Program::Desktop => desktop_servers().ok()?,
    };
    let entry = servers.get(&connection.entry)?;
    entry["args"].as_array()?.iter().any(|a| a.as_str() == Some(connection.id.as_str())).then(|| entry.clone())
}

fn remove_entry(connection: &Connection) -> Result<(), String> {
    if entry_of(connection).is_none() {
        // Gone already, or someone else's by now.
        return Ok(());
    }
    match connection.program {
        Program::Code => {
            let bin = wall::claude_bin().ok_or("Claude Code is not installed.")?;
            let words = ["mcp", "remove", "--scope", "user", &connection.entry].map(String::from);
            run_claude(&bin, &words, None, |command| wall::account_env(command, connection.config_dir.as_deref()))
        }
        Program::Desktop => change_desktop(|text| jsonedit::remove(text, &connection.entry)),
    }
}

/// `claude mcp add` or `claude mcp remove`: both only change the settings of Claude Code.
fn run_claude(bin: &str, args: &[String], dir: Option<&Path>, prepare: impl FnOnce(&mut Command)) -> Result<(), String> {
    let mut command = Command::new(bin);
    prepare(&mut command);
    // Not a project folder, unless the entry belongs to one.
    command.args(args).current_dir(dir.map_or_else(paths::app_root, Path::to_path_buf)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    crate::win::no_window(&mut command);
    let mut child = command.spawn().map_err(|e| format!("Couldn't start Claude Code: {e}"))?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut text);
            }
            text
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Claude Code did not answer in time.".into());
            }
        }
    };
    if status.success() {
        return Ok(());
    }
    let said = format!("{}\n{}", err.join().unwrap_or_default(), out.join().unwrap_or_default());
    let line = said.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("It gave no reason.");
    Err(format!("Claude Code said: {line}"))
}

// ---------------------------------------------------------------- the settings files

/// The `mcpServers` of Claude Code's user scope. A missing file has none.
fn code_servers(config_dir: Option<&str>) -> Result<Map<String, Value>, String> {
    jsonedit::servers(&read_text(&connections::claude_json(config_dir))?.unwrap_or_default())
}

fn read_text(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Couldn't read {}: {e}", path.display())),
    }
}

/// Where Claude Desktop can keep its config file, the place that it uses now first. On
/// Windows, the packaged version has a place of its own, and the other version can have left
/// a file in the normal one.
fn desktop_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    return vec![paths::home().join("Library/Application Support/Claude")];
    #[cfg(windows)]
    {
        let folder = |name: &str, fallback: &str| std::env::var_os(name).map(PathBuf::from).unwrap_or_else(|| paths::home().join(fallback));
        let packaged = folder("LOCALAPPDATA", "AppData/Local").join("Packages").join(DESKTOP_PACKAGE);
        let normal = folder("APPDATA", "AppData/Roaming").join("Claude");
        return if packaged.is_dir() { vec![packaged.join("LocalCache/Roaming/Claude"), normal] } else { vec![normal] };
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    vec![paths::home().join(".config/Claude")]
}

fn desktop_dir() -> PathBuf {
    desktop_dirs().remove(0)
}

/// Every config file of Claude Desktop, for the look for a copied entry.
pub fn desktop_files() -> Vec<PathBuf> {
    desktop_dirs().into_iter().map(|dir| dir.join(DESKTOP_FILE)).collect()
}

pub fn desktop_file() -> PathBuf {
    desktop_dir().join(DESKTOP_FILE)
}

fn desktop_installed() -> bool {
    let apps = [PathBuf::from("/Applications/Claude.app"), paths::home().join("Applications/Claude.app")];
    desktop_dir().is_dir() || (cfg!(target_os = "macos") && apps.iter().any(|a| a.is_dir()))
}

fn desktop_servers() -> Result<Map<String, Value>, String> {
    let path = desktop_file();
    jsonedit::servers(&read_text(&path)?.unwrap_or_default()).map_err(|e| format!("{} was not changed. {e}", path.display()))
}

/// Change the config file of Claude Desktop: one atomic write, with a copy of the old file.
/// A file that cannot be read or parsed stays as it is. When Claude Desktop saved the file
/// since Margin read it, Margin starts again with the new one. A save in the moment between
/// the last look and the rename is still lost (D113).
fn change_desktop(change: impl Fn(&str) -> Result<String, String>) -> Result<(), String> {
    let path = desktop_file();
    let failed = |to: &Path, e: std::io::Error| format!("Couldn't write {}: {e}", to.display());
    std::fs::create_dir_all(desktop_dir()).map_err(|e| e.to_string())?;
    for _ in 0..8 {
        let old = read_text(&path)?;
        let new = change(old.as_deref().unwrap_or_default()).map_err(|e| format!("{} was not changed. {e}", path.display()))?;
        if old.as_deref() == Some(new.as_str()) {
            return Ok(());
        }
        if let Some(old) = &old {
            // The file can hold keys of other servers, so the copy is private.
            let copy = path.with_file_name(format!("{DESKTOP_FILE}.margin-backup"));
            fsutil::write_atomic(&copy, old.as_bytes(), Some(0o600)).map_err(|e| failed(&copy, e))?;
        }
        // A save of Claude Desktop that is on its way now lands before the last look.
        std::thread::sleep(Duration::from_millis(50));
        // A config that is a link, as dotfile tools make it, stays a link.
        let real = path.canonicalize().unwrap_or_else(|_| path.clone());
        if fsutil::write_if_same(&real, old.as_deref().map(str::as_bytes), new.as_bytes()).map_err(|e| failed(&real, e))? {
            return Ok(());
        }
    }
    Err("Claude Desktop changes its settings all the time now. Quit it, then try again.".into())
}

// ---------------------------------------------------------------- the old entry

/// Where an old `minutes` entry is. `key` names it for the removal.
#[derive(Debug, Serialize)]
pub struct OldEntry {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Found {
    program: Program,
    config_dir: Option<String>,
    /// For an entry of one project of Claude Code (local scope).
    project: Option<String>,
    name: String,
}

/// The server of the open-source Minutes project, by its name or its command. It reads
/// meeting files with no folder checks.
fn is_minutes(name: &str, entry: &Value) -> bool {
    let words: Vec<&str> = entry["args"].as_array().into_iter().flatten().chain([&entry["command"]]).filter_map(Value::as_str).collect();
    let margin = words.contains(&mcp::FLAG) && words.contains(&mcp::CONNECTION_FLAG);
    !margin && (name.eq_ignore_ascii_case("minutes") || words.iter().any(|w| w.contains("minutes-mcp")))
}

fn find_old() -> Vec<Found> {
    let mut found = Vec::new();
    for config_dir in connections::claude_dirs(&folders::load()) {
        let Ok(Some(text)) = read_text(&connections::claude_json(config_dir.as_deref())) else { continue };
        let Ok(settings) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { continue };
        for (project, name, _) in connections::entries(&settings).into_iter().filter(|(_, name, entry)| is_minutes(name, entry)) {
            found.push(Found { program: Program::Code, config_dir: config_dir.clone(), project: project.map(String::from), name: name.to_string() });
        }
    }
    for (name, _) in desktop_servers().unwrap_or_default().iter().filter(|(name, entry)| is_minutes(name, entry)) {
        found.push(Found { program: Program::Desktop, config_dir: None, project: None, name: name.clone() });
    }
    found
}

pub fn old_entries() -> Vec<OldEntry> {
    find_old()
        .into_iter()
        .map(|f| {
            let place = match (f.program, &f.config_dir) {
                (Program::Desktop, _) => "Claude Desktop".to_string(),
                (Program::Code, None) => "Claude Code".into(),
                (Program::Code, Some(dir)) => format!("Claude Code ({dir})"),
            };
            let project = f.project.as_ref().map(|p| format!(", project {p}")).unwrap_or_default();
            OldEntry { label: format!("“{}” in {place}{project}", f.name), key: serde_json::to_string(&f).unwrap_or_default() }
        })
        .collect()
}

/// Remove one entry that `old_entries` listed, when the user asked for it.
pub fn remove_old(key: &str) -> Result<(), String> {
    let entry = find_old().into_iter().find(|f| serde_json::to_string(f).ok().as_deref() == Some(key)).ok_or("That entry is gone.")?;
    match entry.program {
        Program::Desktop => change_desktop(|text| jsonedit::remove(text, &entry.name)),
        Program::Code => {
            let bin = wall::claude_bin().ok_or("Claude Code is not installed.")?;
            let scope = if entry.project.is_some() { "local" } else { "user" };
            if entry.project.as_ref().is_some_and(|p| !Path::new(p).is_dir()) {
                return Err("The project folder of that entry is gone, so no Claude Code session starts it.".into());
            }
            let words = ["mcp", "remove", "--scope", scope, &entry.name].map(String::from);
            run_claude(&bin, &words, entry.project.as_deref().map(Path::new), |command| wall::account_env(command, entry.config_dir.as_deref()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_server_is_known_by_name_or_command_and_margin_is_not() {
        let old = json!({ "command": "npx", "args": ["-y", "minutes-mcp"] });
        assert!(is_minutes("minutes", &old) && is_minutes("meetings", &old) && is_minutes("Minutes", &json!({ "command": "x" })));
        assert!(!is_minutes("minutes", &json!({ "command": "/a/margin", "args": ["--mcp", "--connection", "ab"] })));
        assert!(!is_minutes("notes", &json!({ "command": "npx", "args": ["other-mcp"] })));
    }
}
