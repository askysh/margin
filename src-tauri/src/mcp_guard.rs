//! The one door from the MCP server to the meetings (D113).
//!
//! `open` checks a connection from the start, on every call, and keeps nothing from the call
//! before. It asks the wall (`wall::for_folder`, D107) for the folder, and adds what a
//! server needs on top:
//!
//! - The connection still has a record, and the folder still has the account of that record.
//! - No other folder is the same directory.
//! - A meeting is a normal file directly in the folder, with one name on disk. A link, a
//!   second name (hard link), a file in a subfolder and a hidden file are not meetings here.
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
use crate::{paths, placement, processing, wall};
use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What the client reads when the connection gets nothing, for every reason.
pub const NO_ACCESS: &str = "Margin gives no access on this connection now. Open Margin, then the settings of the folder, and connect Claude there.";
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
    pub summary: MeetingSummary,
    /// The speakers with a name (`speaker_map`).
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
    let others = store.folders.iter().filter(|f| f.id != folder.id).map(|f| root.join(&f.name));
    let hidden = store.dir(&root, &Place::Hidden).map_err(|_| "no hidden folder")?;
    if others.chain([hidden]).any(|other| processing::same_file(&other, &dir) || same_node(&other, &dir)) {
        return Err("two folders are the same directory");
    }
    if signed_in_elsewhere(&connection) {
        return Err("Claude Code is signed in to another account in the config folder of this connection");
    }
    let leaving = placement::waiting().into_iter().filter(|(_, place)| *place != Place::Folder(folder.id.clone())).map(|(file, _)| file).collect();
    Ok(Shelf { folder: folder.name.clone(), connection, dir, leaving })
}

/// Claude Code writes who is signed in to `.claude.json` of its config folder. The field is
/// not documented, so this only closes: when the file names another person, or when the
/// entry runs under another config folder. The record and the account of the folder stay the
/// wall.
fn signed_in_elsewhere(connection: &Connection) -> bool {
    if connection.program != Program::Code {
        return false;
    }
    let own = connection.config_dir.as_deref().map(PathBuf::from);
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let ran_from = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty());
    if ran_from.is_some_and(|used| real(Path::new(&used)) != real(&own.clone().unwrap_or_else(|| paths::home().join(".claude")))) {
        return true;
    }
    let file = connections::claude_json(connection.config_dir.as_deref());
    let Some(json) = std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { return false };
    let account = &json["oauthAccount"];
    let email = account["emailAddress"].as_str().is_some_and(|e| !e.eq_ignore_ascii_case(&connection.email));
    let org = matches!((account["organizationUuid"].as_str(), &connection.org_id), (Some(now), Some(then)) if now != then);
    email || org
}

/// A meeting file of the folder that passed the checks.
struct Found {
    path: PathBuf,
    stamp: Stamp,
}

impl Shelf {
    fn files(&self) -> Vec<Found> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return vec![] };
        entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                if name.starts_with('.') || !name.ends_with(".md") {
                    return None;
                }
                let path = self.dir.join(name);
                let meta = std::fs::symlink_metadata(&path).ok()?;
                if !meta.is_file() || crate::fsutil::is_link(&meta) || second_name(&meta) || self.leaving.iter().any(|l| processing::same_file(l, &path)) {
                    return None;
                }
                Some(Found { stamp: stamp(&meta), path })
            })
            .collect()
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
        let inside = path.canonicalize().ok()?.parent() == Some(self.dir.as_path());
        (meta.is_file() && !open_has_second_name(&file) && inside && still_there(path, &meta)).then_some(file)
    }

    /// The whole text of a listed file, if it is still one for an agent.
    pub fn text(&self, path: &str) -> Option<String> {
        let mut bytes = Vec::new();
        self.file(Path::new(path))?.read_to_end(&mut bytes).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        for_agents(&text).then_some(text)
    }

    fn listed(&self, path: &Path) -> Option<Listed> {
        let head = head(&mut self.file(path)?)?;
        if !for_agents(&head) {
            return None;
        }
        let summary = library::summarize_text(path, &head)?;
        let named = library::speaker_map(&library::frontmatter(&head).0).into_iter().filter(|(label, name)| label != name).map(|(_, name)| name).collect();
        Some(Listed { summary, named })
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

    /// The one meeting with this id. The id is the name of the file without `.md`.
    pub fn meeting(&self, id: &str, cache: &mut Cache) -> Option<Listed> {
        self.meetings(cache).into_iter().find(|m| id_of(&m.summary) == id)
    }
}

pub fn id_of(meeting: &MeetingSummary) -> String {
    Path::new(&meeting.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Core's rule for agent programs: a restricted meeting is left out. A value that nobody
/// knows is restricted too.
fn for_agents(content: &str) -> bool {
    let (fm, _) = library::frontmatter(content);
    fm.get("sensitivity").is_none_or(|v| v.as_str() == Some("normal"))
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

/// A file with a second name (hard link) can be a meeting of another folder.
#[cfg(unix)]
fn second_name(meta: &Metadata) -> bool {
    std::os::unix::fs::MetadataExt::nlink(meta) != 1
}

/// Windows gives the number of names only for an open file (`open_has_second_name`).
#[cfg(not(unix))]
fn second_name(_meta: &Metadata) -> bool {
    false
}

#[cfg(unix)]
fn open_has_second_name(file: &File) -> bool {
    file.metadata().map_or(true, |m| second_name(&m))
}

#[cfg(windows)]
fn open_has_second_name(file: &File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for the life of `file`, and `info` is the struct to fill.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
    ok == 0 || info.nNumberOfLinks != 1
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

#[cfg(unix)]
fn same_node(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino()))
}

#[cfg(not(unix))]
fn same_node(_a: &Path, _b: &Path) -> bool {
    false
}
