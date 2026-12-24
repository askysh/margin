//! The connections between one folder and one Claude program (D113).
//!
//! A connection has a random id. The entry that Margin puts in Claude's settings starts
//! `margin --mcp --connection <id>`, and the id is all that the entry says. The record of the
//! id is in `folders.json`, with the account that the folder had at that moment. The record
//! is the permission: without it, or with another account on the folder, an entry that stays
//! behind gets nothing.
//!
//! The time of the last read is in a small file of its own. The server is another process
//! than the app, so it must not write `folders.json`.

use crate::folders::{self, Folder, Store};
use crate::paths;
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

pub fn find<'a>(store: &'a Store, id: &str) -> Option<&'a Connection> {
    store.connections.iter().find(|c| c.id == id && valid_id(id))
}

pub fn add(connection: Connection) -> Result<(), String> {
    folders::edit(|store| {
        store.folder(&connection.folder)?;
        store.connections.push(connection);
        Ok(())
    })
}

/// Kill the id. From this moment its entry gets nothing.
pub fn remove(id: &str) -> Result<(), String> {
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

/// Every config folder of Claude Code that Margin knows: the default one (`None`),
/// `~/.claude` when it has a file of its own, `~/.claude-*`, and those of the folders and the
/// settings.
pub fn claude_dirs(store: &Store) -> Vec<Option<String>> {
    let mut dirs: Vec<String> = std::fs::read_dir(paths::home())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n == ".claude" || n.starts_with(".claude-")) && e.path().join(".claude.json").is_file())
        .map(|e| e.path().display().to_string())
        .collect();
    dirs.extend(store.folders.iter().filter_map(|f| f.claude.as_ref()?.config_dir.clone()));
    dirs.extend(store.claude_dirs.iter().cloned());
    dirs.sort();
    dirs.dedup();
    std::iter::once(None).chain(dirs.into_iter().map(Some)).collect()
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

/// True when an entry with this connection's id is in a Claude Code config that is not its
/// own: a copy of a config folder, or an import from Claude Desktop. Another account could
/// then read the folder.
pub fn entry_elsewhere(store: &Store, connection: &Connection) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let own = (connection.program == Program::Code).then(|| real(&claude_json(connection.config_dir.as_deref())));
    claude_dirs(store).iter().any(|dir| {
        let file = claude_json(dir.as_deref());
        if Some(real(&file)) == own {
            return false;
        }
        let Some(settings) = std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return false };
        entries(&settings).iter().any(|(_, _, entry)| entry["args"].as_array().is_some_and(|a| a.iter().any(|a| a.as_str() == Some(connection.id.as_str()))))
    })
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
    fn an_id_is_new_each_time() {
        let ids: std::collections::HashSet<String> = (0..200).map(|_| new_id()).collect();
        assert_eq!(ids.len(), 200);
        assert!(ids.iter().all(|i| valid_id(i)));
        for bad in ["", "abc", "../../folders", "A".repeat(32).as_str(), "g".repeat(32).as_str(), "a".repeat(33).as_str()] {
            assert!(!valid_id(bad), "{bad}");
        }
    }
}
