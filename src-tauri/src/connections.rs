//! The connections between one folder and one Claude program (D113).
//!
//! A connection has a random id. The entry that Margin puts in Claude's settings starts
//! `margin --mcp --connection <id>`, and the id is all that the entry says. The record of the
//! id is in `folders.json`, with the account that the folder had at that moment. The record
//! is the permission: without it, or with another account on the folder, an entry that stays
//! behind gets nothing.
//!
//! An id that ended is also in `mcp-dead/`, and stays dead there. So an old `folders.json`
//! that a backup or a sync brings back does not give it access again. A Reset does not
//! remove that list, and ends every connection from before it.
//!
//! The time of the last read is in a small file of its own. The server is another process
//! than the app, so it must not write `folders.json`.

use crate::folders::{self, Folder, Store};
use chrono::{DateTime, Utc};
use crate::{paths, wall};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Program {
    /// Claude Code. Margin knows the account: the config folder has one sign-in.
    Code,
    /// Claude Desktop. Margin cannot see who is signed in there.
    Desktop,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    /// The folder's id.
    pub folder: String,
    pub program: Program,
    /// The name of the entry in the program's settings.
    pub entry: String,
    /// The account of the folder when the user connected. For Claude Code, the entry is in
    /// the settings of `config_dir`.
    pub config_dir: Option<String>,
    pub email: String,
    #[serde(default)]
    pub org_id: Option<String>,
    pub created: String,
}

impl Connection {
    /// True when the folder still has the account that the user saw at the click.
    pub fn fits(&self, folder: &Folder) -> bool {
        folder.claude.as_ref().is_some_and(|c| c.config_dir == self.config_dir && c.email.eq_ignore_ascii_case(&self.email) && c.org_id == self.org_id)
    }
}

/// 32 hex characters. The id is not a password: a program that can run Margin can read the
/// files too. It names one record, and it is new each time.
pub fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let random = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    let text = format!("{}-{}-{:?}-{}", random(), std::process::id(), std::time::SystemTime::now(), random());
    minutes_core::policy_fs::content_sha256_hex(text.as_bytes())[..32].to_string()
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// ---------------------------------------------------------------- the dead ids

/// The file in the list that ends every connection made before the time in it.
const ALL_BEFORE: &str = "all-before";

fn dead_dir() -> PathBuf {
    paths::app_root().join("mcp-dead")
}

fn write_dead(name: &str, text: &str) -> Result<(), String> {
    let write = || {
        std::fs::create_dir_all(dead_dir())?;
        crate::fsutil::write_atomic(&dead_dir().join(name), text.as_bytes(), Some(0o600))
    };
    write().map_err(|e: std::io::Error| format!("Couldn't end the connection: {e}"))
}

/// This id never works again.
pub fn bury(id: &str) -> Result<(), String> {
    if valid_id(id) { write_dead(id, "") } else { Ok(()) }
}

/// Each id in a text, whatever its form: `folders.json` can be damaged.
pub fn bury_named_in(text: &[u8]) -> Result<(), String> {
    let words = text.split(|b| !b.is_ascii_alphanumeric()).filter_map(|w| std::str::from_utf8(w).ok());
    words.filter(|w| valid_id(w)).try_for_each(bury)
}

/// No connection that exists now works again.
pub fn bury_all() -> Result<(), String> {
    write_dead(ALL_BEFORE, &after_reset().to_rfc3339())
}

fn end_of_all() -> Result<Option<DateTime<Utc>>, String> {
    match std::fs::read_to_string(dead_dir().join(ALL_BEFORE)) {
        Ok(text) => DateTime::parse_from_rfc3339(text.trim()).map(|t| Some(t.to_utc())).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Now, or right after the last Reset when the clock was put back since.
pub fn after_reset() -> DateTime<Utc> {
    let now = Utc::now();
    match end_of_all() {
        Ok(Some(end)) if end >= now => end + chrono::Duration::microseconds(1),
        _ => now,
    }
}

/// What cannot be looked up counts as dead.
pub fn is_dead(connection: &Connection) -> bool {
    if !valid_id(&connection.id) || !matches!(dead_dir().join(&connection.id).try_exists(), Ok(false)) {
        return true;
    }
    match end_of_all() {
        Ok(None) => false,
        Ok(Some(end)) => DateTime::parse_from_rfc3339(&connection.created).map_or(true, |made| made.to_utc() <= end),
        Err(_) => true,
    }
}

// ---------------------------------------------------------------- the records

pub fn find<'a>(store: &'a Store, id: &str) -> Option<&'a Connection> {
    store.connections.iter().find(|c| c.id == id && valid_id(id))
}

pub fn add(connection: Connection) -> Result<(), String> {
    folders::edit(|store| {
        let folder = store.folder(&connection.folder)?;
        if let Some(other) = other_desktop(store, &connection) {
            return Err(two_accounts(&other.name, &folder.name));
        }
        store.connections.push(connection);
        Ok(())
    })
}

/// Claude Desktop has one sign-in at a time. The folder that is connected there already with
/// another account than this connection: one account would read both.
pub fn other_desktop<'a>(store: &'a Store, connection: &Connection) -> Option<&'a Folder> {
    if connection.program != Program::Desktop {
        return None;
    }
    let same = |c: &Connection| c.email.eq_ignore_ascii_case(&connection.email) && c.org_id == connection.org_id;
    let others = store.connections.iter().filter(|c| c.program == Program::Desktop && c.folder != connection.folder && !same(c));
    others.filter_map(|c| store.folder(&c.folder).ok().filter(|f| c.fits(f))).next()
}

/// Refuse a second folder in Claude Desktop that has another account, before the click does
/// anything. `add` looks again, together with the write.
pub fn check_new(folder_id: &str, program: Program, choice: &folders::ClaudeChoice) -> Result<(), String> {
    let store = folders::load();
    let wanted = Connection {
        id: String::new(),
        folder: folder_id.to_string(),
        program,
        entry: String::new(),
        config_dir: choice.config_dir.clone(),
        email: choice.email.clone(),
        org_id: choice.org_id.clone(),
        created: String::new(),
    };
    match other_desktop(&store, &wanted) {
        Some(other) => Err(two_accounts(&other.name, &store.folder(folder_id)?.name)),
        None => Ok(()),
    }
}

fn two_accounts(connected: &str, folder: &str) -> String {
    format!(
        "Claude Desktop is connected to “{connected}”, and that folder has another Claude account. Claude Desktop has one sign-in at a time, so one account would read both folders. Disconnect Claude Desktop in the settings of “{connected}” first, or connect Claude Code to “{folder}”."
    )
}

/// Kill the id. From this moment its entry gets nothing, also when the record comes back. The
/// record can be missing now, in an older `folders.json`, so the id is buried in every case.
pub fn remove(id: &str) -> Result<(), String> {
    bury(id)?;
    folders::edit(|store| {
        store.connections.retain(|c| c.id != id);
        Ok(())
    })?;
    if valid_id(id) {
        let _ = std::fs::remove_file(reads_dir().join(id));
    }
    Ok(())
}

/// The settings file of Claude Code for a config folder. `None` is the CLI's own default,
/// which keeps the file beside `~/.claude`, not in it.
pub fn claude_json(config_dir: Option<&str>) -> PathBuf {
    config_dir.map_or_else(paths::home, PathBuf::from).join(".claude.json")
}

/// Every config folder of Claude Code that Margin knows: the default one (`None`), `~/.claude`
/// when it has a settings file of its own, and the ones in the list of accounts.
pub fn claude_dirs(store: &Store) -> Vec<Option<String>> {
    let home = paths::home();
    let default = home.join(".claude");
    let own = default.join(".claude.json").symlink_metadata().is_ok().then(|| default.display().to_string());
    std::iter::once(None).chain(own.into_iter().chain(wall::config_dirs(&home, store)).map(Some)).collect()
}

/// The MCP entries of a Claude Code settings file, of every scope: the project (`None` for
/// the user scope), the name and the entry.
pub fn entries(settings: &Value) -> Vec<(Option<&str>, &str, &Value)> {
    fn of<'a>(project: Option<&'a str>, servers: &'a Value) -> impl Iterator<Item = (Option<&'a str>, &'a str, &'a Value)> {
        servers.as_object().into_iter().flatten().map(move |(name, entry)| (project, name.as_str(), entry))
    }
    let projects = settings["projects"].as_object().into_iter().flatten();
    of(None, &settings["mcpServers"]).chain(projects.flat_map(|(project, at)| of(Some(project.as_str()), &at["mcpServers"]))).collect()
}

/// Why this connection is not safe because of another Claude config: the id is in one that is
/// not its own. That is a copy of a config folder, an import from Claude Desktop, or one file
/// that two accounts share by a link. Another account could then read the folder.
///
/// This looks for the id in the text and not for an entry of a known form. The id is 32 random
/// characters, so it is nowhere by chance. A file that is there and cannot be read is a doubt.
pub fn elsewhere(store: &Store, connection: &Connection) -> Option<&'static str> {
    let own = match connection.program {
        Program::Code => claude_json(connection.config_dir.as_deref()),
        Program::Desktop => crate::connect::desktop_file(),
    };
    // Two spellings of one config folder have one sign-in. Two folders with one file have two.
    let place = |file: &Path| file.parent().map(|dir| dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()));
    let mut files: Vec<PathBuf> = claude_dirs(store).iter().map(|dir| claude_json(dir.as_deref())).collect();
    files.extend(crate::connect::desktop_files());
    for file in files.iter().filter(|file| place(file) != place(&own)) {
        match std::fs::read(file) {
            Ok(bytes) if has_text(&bytes, &connection.id) => return Some("The entry is also in another Claude config."),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Some(concat!(app_name!(), " could not read another Claude config, to look for a copy of the entry.")),
        }
    }
    None
}

/// The zeros of UTF-16 do not hide a text.
fn has_text(bytes: &[u8], text: &str) -> bool {
    let plain: Vec<u8> = bytes.iter().copied().filter(|b| *b != 0).collect();
    plain.windows(text.len()).any(|w| w.eq_ignore_ascii_case(text.as_bytes()))
}

pub fn reads_dir() -> PathBuf {
    paths::app_root().join("mcp-reads")
}

/// Note that the connection read something now.
pub fn mark_read(id: &str) {
    if !valid_id(id) {
        return;
    }
    let dir = reads_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = crate::fsutil::write_atomic(&dir.join(id), chrono::Utc::now().to_rfc3339().as_bytes(), Some(0o600));
}

pub fn last_read(id: &str) -> Option<String> {
    valid_id(id).then(|| std::fs::read_to_string(reads_dir().join(id)).ok()).flatten().map(|s| s.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_found_in_every_form_of_a_file() {
        let id = "0123456789abcdef0123456789abcdef";
        let line = format!("margin --mcp --connection {id}");
        let wide: Vec<u8> = line.encode_utf16().flat_map(u16::to_le_bytes).collect();
        for bytes in [line.clone().into_bytes(), format!("\u{feff}{{\"args\":[\"sh -c '{line}'\"]}}").into_bytes(), wide, id.to_uppercase().into_bytes()] {
            assert!(has_text(&bytes, id));
        }
        assert!(!has_text(&id.as_bytes()[1..], id) && !has_text(b"", id));
    }

    #[test]
    fn an_id_is_new_each_time() {
        let ids: std::collections::HashSet<String> = (0..200).map(|_| new_id()).collect();
        assert_eq!(ids.len(), 200);
        assert!(ids.iter().all(|i| valid_id(i)));
        for bad in ["", "abc", "../../folders", "A".repeat(32).as_str(), "g".repeat(32).as_str(), "a".repeat(33).as_str()] {
            assert!(!valid_id(bad), "{bad}");
        }
    }
}
