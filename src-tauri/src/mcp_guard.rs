//! The one door from the MCP server to the meetings (D113).
//!
//! `open` checks a connection from the start, on every call, and keeps nothing from the call
//! before. It asks the wall (`wall::for_folder`, D107) for the folder, and adds what a
//! server needs on top:
//!
//! - The connection still has a record, and the folder still has the account of that record.
//! - A meeting is a normal file in the folder, at any depth, with one name on disk. A link,
//!   a second name (hard link) and a hidden file or directory are not meetings here.
//! - A meeting that waits to move to another place counts as gone.
//! - A meeting with `sensitivity: restricted`, or a value that Margin does not know, is not
//!   for an agent.
//!
//! An id from Claude is never made into a path. It is compared with the names of the files
//! that passed the checks, letter for letter.
//!
//! A refusal says nothing about folders, files or titles. The reason goes to the caller for
//! its log, and holds no names either.

use crate::connections::{self, Connection, Program};
use crate::folders::{self, Place};
use crate::library::{self, MeetingSummary};
use crate::people::Source;
use crate::{paths, placement, processing, wall};
use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What the client reads when the connection gets nothing, for every reason.
pub const NO_ACCESS: &str = concat!(app_name!(), " gives no access on this connection now. Open ", app_name!(), ", then the settings of the folder, and connect Claude there.");
/// What the client reads for every id that is not a meeting of the folder.
pub const NO_MEETING: &str = "There is no meeting with that id here. Get the ids from list_meetings or search_meetings.";

/// The folder of one connection, as it is at this moment.
pub struct Shelf {
    pub connection: Connection,
    /// The folder's own name.
    pub folder: String,
    /// Where the folder really is.
    dir: PathBuf,
    /// Meetings that are in the folder and wait to move out of it.
    leaving: Vec<PathBuf>,
}

/// What a file looked like when it was read, to know it again. A file that took the name of
/// another one differs.
#[derive(Debug, Clone, PartialEq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    node: (u64, u64, i64),
}

/// A meeting of the folder, as the server lists it.
#[derive(Debug, Clone)]
pub struct Listed {
    /// The path below the folder, without `.md`. A meeting directly in the folder has the
    /// name of its file.
    pub id: String,
    pub summary: MeetingSummary,
    /// The speakers with a sure name in `speaker_map`. A guess is not one of the people.
    named: Vec<String>,
}

impl Listed {
    /// The invited people, and the speakers that Margin knows by name.
    pub fn people(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for name in self.summary.people.iter().chain(&self.named) {
            if !out.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                out.push(name);
            }
        }
        out
    }
}

/// List entries by file, for the life of the server. `None` is a file that is no meeting.
#[derive(Default)]
pub struct Cache(HashMap<PathBuf, (Stamp, Option<Listed>)>);

/// `Err` holds the reason for a log. The client gets `NO_ACCESS`.
pub fn open(connection_id: &str) -> Result<Shelf, &'static str> {
    let store = folders::load();
    if !store.started {
        return Err("there are no folders");
    }
    let connection = connections::find(&store, connection_id).ok_or("no record of this connection")?.clone();
    let folder = store.folder(&connection.folder).map_err(|_| "the folder is gone")?;
    if !connection.fits(folder) {
        return Err("the folder has another Claude account than at the click, or none");
    }
    let grant = wall::for_folder(&folder.id).map_err(|_| "the wall gives no grant for the folder")?;
    folders::real_dir(&grant.dir).map_err(|_| "the folder is not a normal folder")?;
    let dir = grant.dir.canonicalize().map_err(|_| "the folder cannot be opened")?;
    let root = library::output_dir();
    let real_root = root.canonicalize().map_err(|_| "the meetings folder cannot be opened")?;
    if dir.parent() != Some(real_root.as_path()) {
        return Err("the folder is not directly in the meetings folder");
    }
    // The wall refuses two folders of one directory. Hidden is not in its list.
    if crate::fsutil::same_dir(&dir, &store.dir(&root, &Place::Hidden).map_err(|_| "no hidden folder")?) {
        return Err("the folder is the directory of the hidden meetings");
    }
    if let Some(doubt) = doubt(&store, &connection) {
        return Err(doubt);
    }
    if runs_elsewhere(&connection) {
        return Err("the entry runs under another config folder");
    }
    let leaving = placement::waiting().into_iter().filter(|(_, place)| *place != Place::Folder(folder.id.clone())).map(|(file, _)| file).collect();
    Ok(Shelf { folder: folder.name.clone(), connection, dir, leaving })
}

/// What the Claude settings files say against a connection. The app shows it too.
///
/// Claude Code writes who is signed in to `.claude.json` of its config folder. The field is
/// not documented, so it only closes, when it names another person. The record and the
/// account of the folder stay the wall.
pub fn doubt(store: &folders::Store, connection: &Connection) -> Option<&'static str> {
    if let Some(doubt) = connections::elsewhere(store, connection) {
        return Some(doubt);
    }
    if connections::other_desktop(store, connection).is_some() {
        return Some("Claude Desktop is also connected to a folder that has another Claude account.");
    }
    if connection.program != Program::Code {
        return None;
    }
    let json = match sign_in_file(&connections::claude_json(connection.config_dir.as_deref())) {
        Ok(json) => json?,
        Err(()) => return Some(concat!(app_name!(), " could not read who is signed in to Claude Code.")),
    };
    let account = &json["oauthAccount"];
    let email = account["emailAddress"].as_str().is_some_and(|e| !e.eq_ignore_ascii_case(&connection.email));
    let org = matches!((account["organizationUuid"].as_str(), &connection.org_id), (Some(now), Some(then)) if now != then);
    (email || org).then_some("Claude Code is signed in to another account there.")
}

/// The settings of Claude Code. `None` when there is no file. Claude Code can write the file at
/// this moment, so a file that is not whole gets two more looks.
fn sign_in_file(file: &Path) -> Result<Option<serde_json::Value>, ()> {
    for wait in [40, 80, 0] {
        match std::fs::read(file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => {}
            Ok(bytes) => {
                if let Ok(json) = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)) {
                    return Ok(Some(json));
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
    }
    Err(())
}

/// Claude Code can hand its config folder to the programs it starts. When it does, it must
/// be the one of the connection.
fn runs_elsewhere(connection: &Connection) -> bool {
    let Some(used) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty() && connection.program == Program::Code) else { return false };
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let own = connection.config_dir.as_deref().map_or_else(|| paths::home().join(".claude"), PathBuf::from);
    real(Path::new(&used)) != real(&own)
}

/// A meeting file of the folder that passed the checks.
struct Found {
    path: PathBuf,
    stamp: Stamp,
}

impl Shelf {
    fn files(&self) -> Vec<Found> {
        // `files_below` follows no link and enters no hidden directory.
        folders::files_below(&self.dir)
            .into_iter()
            .filter_map(|path| {
                let meta = std::fs::symlink_metadata(&path).ok()?;
                if !meta.is_file() || second_name(&path) || self.leaving.iter().any(|l| processing::same_file(l, &path)) {
                    return None;
                }
                Some(Found { stamp: stamp(&meta), path })
            })
            .collect()
    }

    fn id_of(&self, path: &Path) -> Option<String> {
        let below = path.strip_prefix(&self.dir).ok()?.to_str()?.strip_suffix(".md")?;
        Some(below.replace(std::path::MAIN_SEPARATOR, "/"))
    }

    /// Open `path` and check the file that is open, not the name: between the look and the
    /// read, another program can put a link or a second name there.
    fn file(&self, path: &Path) -> Option<File> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let file = options.open(path).ok()?;
        let meta = file.metadata().ok()?;
        let inside = path.canonicalize().ok()?.starts_with(&self.dir);
        (meta.is_file() && !second_name(path) && inside && still_there(path, &meta)).then_some(file)
    }

    /// The whole text of a listed file, if it is still one for an agent. What was on the screen
    /// is not for an agent (D222).
    pub fn text(&self, path: &str) -> Option<String> {
        let mut bytes = Vec::new();
        self.file(Path::new(path))?.read_to_end(&mut bytes).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        (!library::is_restricted(&text)).then(|| crate::capturelog::without_screens(text))
    }

    fn listed(&self, path: &Path) -> Option<Listed> {
        let head = head(&mut self.file(path)?)?;
        if library::is_restricted(&head) {
            return None;
        }
        let summary = library::summarize_text(path, &head)?;
        let named = library::speaker_map(&library::frontmatter(&head).0).into_iter().filter(|n| n.label != n.name && n.source != Source::Guess).map(|n| n.name).collect();
        Some(Listed { id: self.id_of(path)?, summary, named })
    }

    /// The meetings of the folder, newest first.
    pub fn meetings(&self, cache: &mut Cache) -> Vec<Listed> {
        let mut fresh = HashMap::new();
        for found in self.files() {
            let listed = match cache.0.remove(&found.path) {
                Some((stamp, listed)) if stamp == found.stamp && stamp.modified.is_some() => listed,
                _ => self.listed(&found.path),
            };
            fresh.insert(found.path, (found.stamp, listed));
        }
        let mut order: Vec<MeetingSummary> = fresh.values().filter_map(|(_, l)| Some(l.as_ref()?.summary.clone())).collect();
        library::newest_first(&mut order);
        let meetings = order.iter().filter_map(|m| fresh.get(Path::new(&m.path))?.1.clone()).collect();
        cache.0 = fresh;
        meetings
    }

    /// The one meeting with this id, letter for letter.
    pub fn meeting(&self, id: &str, cache: &mut Cache) -> Option<Listed> {
        self.meetings(cache).into_iter().find(|m| m.id == id)
    }
}

/// The start of the file: the frontmatter and the first lines of the body.
fn head(file: &mut File) -> Option<String> {
    const HEAD: u64 = 16 * 1024;
    let mut bytes = Vec::new();
    Read::by_ref(file).take(HEAD).read_to_end(&mut bytes).ok()?;
    let cut = bytes.len() as u64 == HEAD;
    let closed = !bytes.starts_with(b"---") || bytes[3..].windows(4).any(|w| w == b"\n---");
    if cut && !closed {
        file.read_to_end(&mut bytes).ok()?;
    }
    Some(match String::from_utf8(bytes) {
        Ok(text) => text,
        // Cut inside a character of more than one byte.
        Err(e) => {
            let valid = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).ok()?
        }
    })
}

#[cfg(unix)]
fn stamp(meta: &Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    Stamp { len: meta.len(), modified: meta.modified().ok(), node: (meta.dev(), meta.ino(), meta.ctime() * 1_000_000_000 + meta.ctime_nsec()) }
}

#[cfg(not(unix))]
fn stamp(meta: &Metadata) -> Stamp {
    let created = meta.created().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i64);
    Stamp { len: meta.len(), modified: meta.modified().ok(), node: (0, 0, created) }
}

/// A file with a second name (hard link) can be a meeting of another folder. What cannot be
/// counted is refused.
fn second_name(path: &Path) -> bool {
    crate::fsutil::names_of_file(path).map_or(true, |names| names != 1)
}

/// The name still leads to the file that is open.
#[cfg(unix)]
fn still_there(path: &Path, open: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| (m.dev(), m.ino()) == (open.dev(), open.ino()))
}

#[cfg(not(unix))]
fn still_there(path: &Path, _open: &Metadata) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !crate::fsutil::is_link(&m))
}
