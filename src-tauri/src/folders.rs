//! The user's folders for meetings (D107).
//!
//! A folder is a real subfolder of the meetings folder, with the same name. So the place of
//! a meeting file is the one answer to "which folder is it in", and Obsidian shows the same
//! folders. The settings of a folder (its colour, its rules and its Claude account) are in
//! Margin's own `folders.json`, never in a meeting file.
//!
//! - A meeting directly in the meetings folder, or in a subfolder that Margin does not know,
//!   is **Not sorted**.
//! - A meeting in the subfolder `Hidden` is **Hidden**.
//! - Everything below a folder belongs to that folder, at any depth.
//!
//! `started` turns the wall on (wall.rs). It is false until the first folder or the first
//! hidden meeting, and it never goes back to false by itself. A second file, `state/wall`,
//! says the same. So a `folders.json` that is missing or cannot be read counts as started
//! with no folders: then no Claude account can read anything.

use crate::appname::APP_NAME;
use crate::{library, paths};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The id, and the file system name, of the place for hidden meetings.
pub const HIDDEN: &str = "hidden";
pub const HIDDEN_DIR: &str = "Hidden";
/// The colours that a folder can have. `src/folders.ts` and `tokens.css` have the same list.
pub const COLORS: &[&str] = &["clay", "blue", "green", "plum", "gold", "slate"];
const MAX_NAME: usize = 60;
const MAX_RULES: usize = 50;

/// The Claude account of a folder, as the CLI named it when the user chose it. The choice
/// holds for this identity and this directory only (wall.rs checks both).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaudeChoice {
    /// `CLAUDE_CONFIG_DIR` for this account. `None` is the CLI's own default sign-in.
    pub config_dir: Option<String>,
    pub email: String,
    #[serde(default)]
    pub org_id: Option<String>,
    #[serde(default)]
    pub org_name: Option<String>,
    /// The folder on disk that the choice was made for.
    pub dir: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    /// Also the name of the subfolder.
    pub name: String,
    pub color: String,
    /// `@example.com` or `maya@example.com`, in lower case.
    #[serde(default)]
    pub rules: Vec<String>,
    /// `None` is "No Claude", the default.
    #[serde(default)]
    pub claude: Option<ClaudeChoice>,
    /// Its meetings show on the home page of All meetings (D140). It is only for the look, and
    /// the wall never reads it. A file from before this field has it on.
    #[serde(default = "on")]
    pub on_home: bool,
}

fn on() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub started: bool,
    pub folders: Vec<Folder>,
    /// File name in `Hidden` → where it came from, for Unhide: the folder's id, then `|`, then
    /// the date of the meeting. Another meeting can get the same file name later.
    pub hidden_from: BTreeMap<String, String>,
    /// Claude config folders that the user added by hand.
    pub claude_dirs: Vec<String>,
    /// The Claude programs that may read a folder (connections.rs, D113).
    pub connections: Vec<crate::connections::Connection>,
}

// ---------------------------------------------------------------- the file

fn store_path() -> PathBuf {
    paths::app_root().join("folders.json")
}

/// Says that the wall started, beside `folders.json` and not in it.
pub fn marker_path() -> PathBuf {
    paths::state_dir().join("wall")
}

pub fn load() -> Store {
    let mut store = load_from(&store_path(), &marker_path());
    // An old copy of the file can come back with a connection that ended since.
    store.connections.retain(|c| !crate::connections::is_dead(c));
    store
}

fn load_from(path: &Path, marker: &Path) -> Store {
    let mut store = read_from(path);
    // Anything that only the wall can have written counts as the wall.
    let signs = !store.folders.is_empty() || !store.hidden_from.is_empty() || !matches!(marker.try_exists(), Ok(false));
    store.started |= signs;
    store
}

fn read_from(path: &Path) -> Store {
    match std::fs::read(path) {
        Ok(bytes) => parse(&bytes).unwrap_or_else(|error| {
            tracing::error!(%error, "folders.json is not readable; no Claude account can read any meeting");
            // Keep the bytes: the next save replaces the file.
            let _ = std::fs::copy(path, path.with_extension("json.unreadable"));
            closed()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Store::default(),
        Err(error) => {
            tracing::error!(%error, "folders.json cannot be opened; no Claude account can read any meeting");
            closed()
        }
    }
}

/// `started` must be there. serde also reads a struct from a list, and fills in what is
/// missing, so `[]` or `{}` would else count as "no folders yet" and open the wall.
fn parse(bytes: &[u8]) -> Result<Store, String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if !value["started"].is_boolean() {
        return Err("no `started` value".into());
    }
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// The wall is on, and no folder has an account.
fn closed() -> Store {
    Store { started: true, ..Store::default() }
}

fn save(store: &Store) -> Result<(), String> {
    // The marker comes first. A crash in between then closes the wall, and does not open it.
    if store.started && !marker_path().exists() {
        let text = b"Margin keeps folders apart for Claude (DECISIONS.md D107). Do not delete this file.\n";
        std::fs::create_dir_all(paths::state_dir()).and_then(|()| crate::fsutil::write_atomic(&marker_path(), text, Some(0o600))).map_err(|e| format!("Couldn't save your folders: {e}"))?;
    }
    let json = serde_json::to_vec_pretty(store).map_err(|e| e.to_string())?;
    crate::fsutil::write_atomic(&store_path(), &json, Some(0o600)).map_err(|e| format!("Couldn't save your folders: {e}"))
}

/// One change at a time, from load to save, in all Margin processes.
fn editing() -> (MutexGuard<'static, ()>, Option<crate::locks::Held>) {
    static EDIT: Mutex<()> = Mutex::new(());
    (EDIT.lock().unwrap_or_else(|e| e.into_inner()), crate::locks::wait("folders"))
}

/// Load, change and save as one step.
pub fn edit<T>(change: impl FnOnce(&mut Store) -> Result<T, String>) -> Result<T, String> {
    let _one = editing();
    let mut store = load();
    let before: Vec<String> = store.connections.iter().map(|c| c.id.clone()).collect();
    let out = change(&mut store)?;
    // First the list of dead ids, so that no crash in between leaves an id that can return.
    for id in before.iter().filter(|id| !store.connections.iter().any(|c| c.id == **id)) {
        crate::connections::bury(id)?;
    }
    save(&store)?;
    Ok(out)
}

/// Reset. Call it while the marker is still there: when `folders.json` is gone, only the
/// marker says that the wall is on. With the meetings kept, their subfolders stay on disk, so
/// the folders stay too, but with no Claude account and no rule. A reset must not open a folder
/// to an account.
///
/// A Reset that deletes the meetings can leave some: Margin lists only one level of a
/// subfolder that it does not know. So the wall stays on while a subfolder has a note in it,
/// and the folders with nothing left go.
pub fn reset(keep_meetings: bool) {
    let _one = editing();
    let store = load();
    let _ = std::fs::remove_dir_all(crate::connections::reads_dir());
    // Also the ids that this file does not name: it can be lost, and come back later.
    // And each id that it names, because the clock can have changed since the click.
    let files = [store_path(), store_path().with_extension("json.unreadable")];
    let named = files.iter().filter_map(|f| std::fs::read(f).ok()).try_for_each(|text| crate::connections::bury_named_in(&text));
    if let Err(error) = crate::connections::bury_all().and(named) {
        tracing::error!(%error, "a connection from before the Reset can work again with an old folders.json");
    }
    let root = library::output_dir();
    if !store.started || !(keep_meetings || notes_left(&root)) {
        let _ = std::fs::remove_file(store_path());
        let _ = std::fs::remove_file(marker_path());
        return;
    }
    let stays = |f: &Folder| keep_meetings || has_notes(&root.join(&f.name));
    let folders = store.folders.into_iter().filter(stays).map(|f| Folder { rules: vec![], claude: None, ..f }).collect();
    let kept = Store { started: true, folders, hidden_from: store.hidden_from, claude_dirs: vec![], connections: vec![] };
    if let Err(error) = save(&kept) {
        tracing::error!(%error, "could not write folders.json at Reset");
    }
}

/// True when a subfolder of the meetings folder has a note in it, at any depth. What cannot be
/// read counts as one.
fn notes_left(root: &Path) -> bool {
    match std::fs::read_dir(root) {
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        Ok(entries) => entries.into_iter().any(|entry| match entry.and_then(|e| Ok((e.file_type()?, e.path()))) {
            Ok((kind, path)) => kind.is_dir() && has_notes(&path),
            Err(_) => true,
        }),
    }
}

fn has_notes(dir: &Path) -> bool {
    let (notes, blind) = notes_below(dir);
    !notes.is_empty() || blind.is_some_and(|e| e.kind() != std::io::ErrorKind::NotFound)
}

// ---------------------------------------------------------------- places

/// Where a meeting is.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    NotSorted,
    Hidden,
    Folder(String),
}

impl Place {
    /// What the UI and the pending marker call it: a folder id, "hidden" or "".
    pub fn id(&self) -> &str {
        match self {
            Place::NotSorted => "",
            Place::Hidden => HIDDEN,
            Place::Folder(id) => id,
        }
    }

    pub fn from_id(id: &str) -> Place {
        match id {
            "" => Place::NotSorted,
            HIDDEN => Place::Hidden,
            id => Place::Folder(id.to_string()),
        }
    }
}

impl Store {
    pub fn folder(&self, id: &str) -> Result<&Folder, String> {
        self.folders.iter().find(|f| f.id == id).ok_or_else(|| "That folder is gone.".to_string())
    }

    fn folder_mut(&mut self, id: &str) -> Result<&mut Folder, String> {
        self.folders.iter_mut().find(|f| f.id == id).ok_or_else(|| "That folder is gone.".to_string())
    }

    /// The directory of a place under `root`.
    pub fn dir(&self, root: &Path, place: &Place) -> Result<PathBuf, String> {
        Ok(match place {
            Place::NotSorted => root.to_path_buf(),
            Place::Hidden => root.join(HIDDEN_DIR),
            Place::Folder(id) => root.join(&self.folder(id)?.name),
        })
    }

    /// The place of the meeting file `path`, from the first directory below `root`. File
    /// systems on macOS and Windows ignore the case of a name, so this does too. It reads
    /// no disk: for the list. `real_place` is for a decision about an account.
    pub fn place_of(&self, root: &Path, path: &Path) -> Place {
        top_dir(root, path).map_or(Place::NotSorted, |name| self.place_named(&name))
    }

    /// The place that a directory of the meetings folder is.
    pub fn place_named(&self, name: &str) -> Place {
        if !self.started {
            return Place::NotSorted;
        }
        if same_name(name, HIDDEN_DIR) {
            return Place::Hidden;
        }
        self.folders.iter().find(|f| same_name(&f.name, name)).map_or(Place::NotSorted, |f| Place::Folder(f.id.clone()))
    }

    /// The place by the real location of the file, so a link in a folder counts as the place
    /// that it leads to. It compares directories, not names.
    pub fn real_place(&self, root: &Path, path: &Path) -> Place {
        let (Ok(root), Ok(path)) = (root.canonicalize(), path.canonicalize()) else { return Place::NotSorted };
        let Some(top) = top_dir(&root, &path).map(|name| root.join(name)) else { return Place::NotSorted };
        if !self.started {
            return Place::NotSorted;
        }
        if crate::fsutil::same_dir(&top, &root.join(HIDDEN_DIR)) {
            return Place::Hidden;
        }
        self.folders.iter().find(|f| crate::fsutil::same_dir(&top, &root.join(&f.name))).map_or(Place::NotSorted, |f| Place::Folder(f.id.clone()))
    }

    /// Another folder that is the same directory as the one of `id`.
    pub fn twin_of(&self, root: &Path, id: &str) -> Option<&Folder> {
        let own = root.join(&self.folder(id).ok()?.name);
        self.folders.iter().find(|f| f.id != id && crate::fsutil::same_dir(&own, &root.join(&f.name)))
    }
}

/// The name of the first directory between `root` and the file.
fn top_dir(root: &Path, path: &Path) -> Option<String> {
    let mut parts = path.parent()?.strip_prefix(root).ok()?.components();
    parts.next().map(|c| c.as_os_str().to_string_lossy().into_owned())
}

/// Every Markdown file below a folder, at any depth. It follows no link and enters no hidden
/// directory, such as `.obsidian`.
pub fn files_below(dir: &Path) -> Vec<PathBuf> {
    let (mut out, mut stack) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else { continue };
            if name.starts_with('.') || kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(entry.path());
            } else if name.ends_with(".md") {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    out
}

/// Every file below a folder that can hold the text of a meeting, for the question "is anything
/// there that Claude could read". `files_below` lists what the app shows. This also enters
/// hidden directories, such as the `.trash` of Obsidian, and has the hidden copies that core
/// and Margin make (`.name.md.pre-resummarize.1.bak`, `.minutes-artifact-1.tmp`). The second
/// part is the first error, when a part of the folder could not be read.
pub fn notes_below(dir: &Path) -> (Vec<PathBuf>, Option<std::io::Error>) {
    let (mut out, mut stack, mut blind) = (Vec::new(), vec![dir.to_path_buf()], None);
    while let Some(next) = stack.pop() {
        let mut look = || -> std::io::Result<()> {
            for entry in std::fs::read_dir(&next)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if entry.file_type()?.is_dir() {
                    stack.push(entry.path());
                } else if name.ends_with(".md") || name.contains(".md.") || name.starts_with(".minutes-artifact-") {
                    out.push(entry.path());
                }
            }
            Ok(())
        };
        if let Err(e) = look() {
            blind.get_or_insert(e);
        }
    }
    out.sort();
    (out, blind)
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Fill in the folder of each meeting. A meeting that core still finishes shows the folder
/// that waits for it (placement.rs).
pub fn tag(meetings: &mut [library::MeetingSummary]) {
    let store = load();
    if !store.started {
        return;
    }
    let root = library::output_dir();
    let waiting = crate::placement::waiting();
    for m in meetings {
        let path = Path::new(&m.path);
        let place = waiting
            .iter()
            .find(|(out, _)| crate::processing::same_file(out, path))
            .map(|(_, place)| place.clone())
            .unwrap_or_else(|| store.place_of(&root, path));
        m.folder = place.id().to_string();
    }
}

// ---------------------------------------------------------------- names and rules

/// Names that Windows keeps for devices. A synced folder must work on both systems.
const DEVICE_NAMES: &[&str] = &["con", "prn", "aux", "nul"];
/// Names that Margin or core use in the meetings folder, or that the sidebar shows.
const TAKEN: &[&str] = &["all meetings", "not sorted", "hidden", "memos"];

/// The name as a file system on macOS and on Windows takes it, or why not.
pub fn check_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the folder a name.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("Keep the name under {MAX_NAME} characters."));
    }
    if let Some(c) = name.chars().find(|c| c.is_control() || r#"/\:*?"<>|"#.contains(*c)) {
        return Err(if c.is_control() { "A folder name can't have line breaks.".into() } else { format!("A folder name can't have {c}") });
    }
    if name.starts_with('.') || name.ends_with('.') {
        return Err("A folder name can't start or end with a dot.".into());
    }
    let lower = name.to_lowercase();
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    let port = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit()));
    if DEVICE_NAMES.contains(&stem) || port("com") || port("lpt") {
        return Err(format!("Windows can't use the name “{name}”. Choose another."));
    }
    if TAKEN.contains(&lower.as_str()) || library::SKIP_DIRS.contains(&lower.as_str()) {
        return Err(format!("{APP_NAME} uses the name “{name}” itself. Choose another."));
    }
    Ok(name.to_string())
}

/// `example.com`, `@example.com` or `Maya@Example.com` → the stored form, or why not.
pub fn check_rule(rule: &str) -> Result<String, String> {
    let rule = rule.trim().to_lowercase();
    let (who, domain) = rule.split_once('@').unwrap_or(("", &rule));
    let domain_ok = domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && domain.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-');
    if !domain_ok || who.contains(char::is_whitespace) {
        return Err(format!("“{rule}” is not an email domain or an address. Use @example.com or maya@example.com."));
    }
    Ok(format!("{who}@{domain}"))
}

fn check_rules(store: &Store, own_id: &str, rules: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for rule in rules.iter().filter(|r| !r.trim().is_empty()) {
        let rule = check_rule(rule)?;
        if let Some(other) = store.folders.iter().find(|f| f.id != own_id && f.rules.contains(&rule)) {
            return Err(format!("“{}” already takes meetings with {rule}.", other.name));
        }
        if !out.contains(&rule) {
            out.push(rule);
        }
    }
    if out.len() > MAX_RULES {
        return Err(format!("A folder can have {MAX_RULES} rules at most."));
    }
    Ok(out)
}

fn rule_matches(rule: &str, email: &str) -> bool {
    match rule.strip_prefix('@') {
        Some(domain) => email.rsplit_once('@').is_some_and(|(_, d)| d.eq_ignore_ascii_case(domain)),
        None => email.eq_ignore_ascii_case(rule),
    }
}

/// The one folder whose rules match one of these addresses. `None` when no folder matches,
/// and also when two do: Margin does not guess between two accounts.
pub fn match_rules(store: &Store, emails: &[String]) -> Option<String> {
    let mut hits = store.folders.iter().filter(|f| f.rules.iter().any(|r| emails.iter().any(|e| rule_matches(r, e.trim()))));
    match (hits.next(), hits.next()) {
        (Some(one), None) => Some(one.id.clone()),
        _ => None,
    }
}

/// True when these addresses match a folder that is not `id`.
pub fn matches_other(store: &Store, emails: &[String], id: &str) -> bool {
    store.folders.iter().any(|f| f.id != id && f.rules.iter().any(|r| emails.iter().any(|e| rule_matches(r, e.trim()))))
}

// ---------------------------------------------------------------- changes

fn new_id(store: &Store) -> String {
    let mut n = chrono::Utc::now().timestamp_millis();
    loop {
        let id = format!("f{n:x}");
        if !store.folders.iter().any(|f| f.id == id) {
            return id;
        }
        n += 1;
    }
}

fn check_free(store: &Store, own_id: &str, name: &str) -> Result<(), String> {
    match store.folders.iter().find(|f| f.id != own_id && same_name(&f.name, name)) {
        Some(f) => Err(format!("You already have a folder named “{}”.", f.name)),
        None => Ok(()),
    }
}

/// A folder must be a real directory in the meetings folder. A link would put its meetings,
/// and what an account can read, somewhere else. Margin's own files are not in it: the job
/// records there name the people of the meetings of every folder (D105).
pub fn real_dir(dir: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("Couldn't open the folder “{}”: {e}", file_name(dir)))?;
    if !meta.is_dir() || crate::fsutil::is_link(&meta) {
        return Err(format!("“{}” in your meetings folder is not a normal folder.", file_name(dir)));
    }
    if let (Ok(own), Ok(dir)) = (paths::app_root().canonicalize(), dir.canonicalize()) {
        if own.starts_with(&dir) || dir.starts_with(&own) {
            return Err(format!("{APP_NAME} keeps its own files in “{}”. Choose another name.", file_name(&dir)));
        }
    }
    Ok(())
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn check_color(color: &str) -> Result<String, String> {
    COLORS.contains(&color).then(|| color.to_string()).ok_or_else(|| format!("Unknown color {color}"))
}

/// Make a folder. A subfolder with this name that is already there is used as it is: after a
/// Reset, on a second computer, or one that the user made in Obsidian. It starts with no
/// Claude account in every case.
pub fn create(name: &str, color: &str) -> Result<Folder, String> {
    let root = library::output_dir();
    if crate::homenotes::is_gone(&root) {
        return Err(format!("Your meetings folder, {}, is not there. Choose the folder on the start page first.", root.display()));
    }
    check_name(name)?;
    start()?;
    edit(|store| {
        let name = check_name(name)?;
        check_free(store, "", &name)?;
        let dir = root.join(&name);
        std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make the folder: {e}"))?;
        real_dir(&dir)?;
        let name = own_directory(store, "", &root, &name)?;
        let folder = Folder { id: new_id(store), name, color: check_color(color)?, rules: vec![], claude: None, on_home: true };
        store.folders.push(folder.clone());
        Ok(folder)
    })
}

/// The name that the disk has for the directory `name`. Refused when the directory is one
/// that a folder or Margin itself has already under another spelling: two folders with one
/// directory would give two accounts the same meetings.
fn own_directory(store: &Store, own_id: &str, root: &Path, name: &str) -> Result<String, String> {
    let dir = root.join(name);
    if let Some(f) = store.folders.iter().find(|f| f.id != own_id && crate::fsutil::same_dir(&dir, &root.join(&f.name))) {
        return Err(format!("“{name}” is the same folder on the disk as “{}”. Choose another name.", f.name));
    }
    let reserved = library::SKIP_DIRS.iter().copied().chain([HIDDEN_DIR, "memos"]);
    if reserved.into_iter().any(|taken| crate::fsutil::same_dir(&dir, &root.join(taken))) {
        return Err(format!("{APP_NAME} uses the name “{name}” itself. Choose another."));
    }
    let on_disk = std::fs::read_dir(root).map_err(|e| e.to_string())?.flatten().filter(|e| crate::fsutil::same_dir(&e.path(), &dir)).find_map(|e| e.file_name().into_string().ok());
    Ok(on_disk.unwrap_or_else(|| name.to_string()))
}

/// Turn the wall on, at the first folder or the first hidden meeting. The caller asked the
/// user first.
pub fn start() -> Result<(), String> {
    // No Ask answer starts between the last one that stops here and the wall.
    let _gate = crate::moves::gate();
    if load().started {
        return Ok(());
    }
    // A private call must be hidden at once, so this does not wait for a job or a summary. A
    // summary stops, and what the worker starts for Claude looks for the wall first (D133).
    let _nothing_runs = crate::claude_job::stop_for_wall()?;
    crate::chat::stop_everything()?;
    if !crate::locks::is_free(&crate::locks::of_folder("")) {
        return Err(concat!("Another ", app_name!(), " is still answering a question in Ask. Try again when it is done.").into());
    }
    edit(|store| {
        store.started = true;
        Ok(())
    })
}

pub fn set_color(id: &str, color: &str) -> Result<(), String> {
    edit(|store| {
        store.folder_mut(id)?.color = check_color(color)?;
        Ok(())
    })
}

/// Show the meetings of a folder on the home page of All meetings, or leave them out. The
/// Claude account and the connections stay as they are.
pub fn set_on_home(id: &str, on: bool) -> Result<(), String> {
    edit(|store| {
        store.folder_mut(id)?.on_home = on;
        Ok(())
    })
}

pub fn set_rules(id: &str, rules: &[String]) -> Result<(), String> {
    edit(|store| {
        let rules = check_rules(store, id, rules)?;
        store.folder_mut(id)?.rules = rules;
        Ok(())
    })
}

/// The caller stopped every run in the folder (moves.rs `rename_folder`). The directory
/// moves in one step, or not at all.
pub fn rename_dir(id: &str, name: &str) -> Result<(PathBuf, PathBuf), String> {
    let root = library::output_dir();
    edit(|store| {
        let name = check_name(name)?;
        check_free(store, id, &name)?;
        let folder = store.folder_mut(id)?;
        let (from, to) = (root.join(&folder.name), root.join(&name));
        if to.exists() && !crate::fsutil::same_dir(&from, &to) {
            return Err(format!("There is already something named “{name}” in your meetings folder."));
        }
        if from.exists() && from != to {
            real_dir(&from)?;
            crate::fsutil::rename_patient(&from, &to).map_err(|e| format!("Couldn't rename the folder: {e}. Close programs that use it, then try again."))?;
        }
        let name = own_directory(store, id, &root, &name)?;
        let to = root.join(&name);
        let folder = store.folder_mut(id)?;
        folder.name = name;
        // The account choice follows the directory that Margin itself renamed.
        if let (Some(choice), Ok(dir)) = (folder.claude.as_mut(), to.canonicalize()) {
            choice.dir = dir.display().to_string();
        }
        Ok((from, to))
    })
}

/// The folders, as (id, name), whose Claude account was chosen for another place on the disk
/// than `root` gives now. The wall lets no account read them (wall.rs).
pub fn moved_accounts(root: &Path) -> Vec<(String, String)> {
    let moved = |f: &&Folder| f.claude.as_ref().is_some_and(|c| root.join(&f.name).canonicalize().map_or(true, |dir| dir.display().to_string() != c.dir));
    load().folders.iter().filter(moved).map(|f| (f.id.clone(), f.name.clone())).collect()
}

/// Take the folder out of the list. Its files are the caller's (moves.rs `delete_folder`).
pub fn forget(id: &str) -> Result<(), String> {
    edit(|store| {
        store.folder(id)?;
        store.folders.retain(|f| f.id != id);
        store.hidden_from.retain(|_, from| from.split('|').next() != Some(id));
        store.connections.retain(|c| c.folder != id);
        Ok(())
    })
}

pub fn set_claude(id: &str, choice: Option<ClaudeChoice>) -> Result<(), String> {
    edit(|store| {
        let folder = store.folder_mut(id)?;
        let changed = folder.claude != choice;
        folder.claude = choice;
        // A connection was made for the old account. It does not move to the new one.
        if changed {
            store.connections.retain(|c| c.folder != id);
        }
        Ok(())
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn folder(id: &str, name: &str, rules: &[&str]) -> Folder {
        Folder { id: id.into(), name: name.into(), color: "clay".into(), rules: rules.iter().map(|r| r.to_string()).collect(), claude: None, on_home: true }
    }

    fn two() -> Store {
        Store {
            started: true,
            folders: vec![folder("w", "Work", &["@example.com"]), folder("p", "Personal", &["daniel@example.org", "@example.net"])],
            ..Store::default()
        }
    }

    fn emails(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn one_matching_folder_wins_and_two_give_none() {
        let s = two();
        assert_eq!(match_rules(&s, &emails(&["maya@example.com", "sam@example.info"])).as_deref(), Some("w"));
        assert_eq!(match_rules(&s, &emails(&["Daniel@Example.ORG"])).as_deref(), Some("p"), "case does not count");
        assert_eq!(match_rules(&s, &emails(&["maya@example.com", "daniel@example.org"])), None, "two folders match");
        assert_eq!(match_rules(&s, &emails(&["sam@example.info"])), None);
        assert_eq!(match_rules(&s, &[]), None);
    }

    #[test]
    fn a_domain_rule_matches_that_domain_only() {
        let s = two();
        for near in ["maya@notexample.com", "maya@mail.example.com", "maya@example.com.evil.test", "@example.com@evil.test", "example.com"] {
            assert_eq!(match_rules(&s, &emails(&[near])), None, "{near}");
        }
        // An address rule is that address, not its domain.
        assert_eq!(match_rules(&s, &emails(&["maya@example.org"])), None);
    }

    #[test]
    fn rules_are_cleaned_or_refused() {
        assert_eq!(check_rule(" Example.com ").unwrap(), "@example.com");
        assert_eq!(check_rule("@example.com").unwrap(), "@example.com");
        assert_eq!(check_rule("Maya@Example.com").unwrap(), "maya@example.com");
        for bad in ["example", "@", "maya@", "a b@example.com", "x@y@example.com", "@.com", "@example.", "@exa mple.com"] {
            assert!(check_rule(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn two_folders_cannot_have_the_same_rule() {
        let s = two();
        assert!(check_rules(&s, "p", &emails(&["example.com"])).unwrap_err().contains("Work"));
        assert_eq!(check_rules(&s, "w", &emails(&["example.com", "", "@example.com"])).unwrap(), ["@example.com"]);
    }

    #[test]
    fn a_name_must_work_on_both_file_systems() {
        assert_eq!(check_name("  Work & side projects ").unwrap(), "Work & side projects");
        assert_eq!(check_name("\u{915}\u{93e}\u{92e}").unwrap(), "\u{915}\u{93e}\u{92e}");
        for bad in ["", "  ", "a/b", "a\\b", "a:b", "what?", ".secret", "Work.", "con", "Aux.old", "COM1", "lpt9", "Hidden", "not sorted", "Memos", "archive", "failed-captures", "a\nb", "com¹x/"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_name("Company").is_ok() && check_name("Comet").is_ok());
        assert!(check_name(&"x".repeat(61)).is_err());
    }

    #[test]
    fn the_place_comes_from_the_directory() {
        let s = two();
        let root = Path::new(if cfg!(windows) { r"C:\m" } else { "/m" });
        let at = |rel: &str| s.place_of(root, &root.join(rel));
        assert_eq!(at("a.md"), Place::NotSorted);
        assert_eq!(at("Work/a.md"), Place::Folder("w".into()));
        assert_eq!(at("work/a.md"), Place::Folder("w".into()));
        assert_eq!(at("Hidden/a.md"), Place::Hidden);
        assert_eq!(at("memos/a.md"), Place::NotSorted, "a folder that Margin does not know");
        assert_eq!(at("Work/sub/deep/a.md"), Place::Folder("w".into()), "everything below a folder is in it");
        assert_eq!(at("Hidden/sub/a.md"), Place::Hidden);
        assert_eq!(at("memos/Work/a.md"), Place::NotSorted, "only the first directory counts");
        assert_eq!(s.place_of(root, &root.join("../other/a.md")), Place::NotSorted);
        // Before the first folder, nothing is in a folder, and nothing is hidden.
        assert_eq!(Store::default().place_of(root, &root.join("Hidden/a.md")), Place::NotSorted);
    }

    #[test]
    fn a_look_for_notes_goes_into_hidden_places() {
        let dir = std::env::temp_dir().join(format!("margin-notes-below-{}", std::process::id()));
        for at in ["a.md", "deep/er/b.MD", ".trash/c.md", ".d.md", ".a.md.pre-resummarize.17.bak", ".a.md.margin-tmp-1-2", ".minutes-artifact-0f.tmp", "a.wav", "note.txt"] {
            std::fs::create_dir_all(dir.join(at).parent().unwrap()).unwrap();
            std::fs::write(dir.join(at), "x").unwrap();
        }
        assert_eq!(notes_below(&dir).0.len(), 7, "{:?}", notes_below(&dir));
        assert!(notes_left(&dir), "in deep and in .trash");
        std::fs::remove_dir_all(dir.join("deep")).unwrap();
        std::fs::remove_dir_all(dir.join(".trash")).unwrap();
        assert!(!notes_left(&dir), "a note in the meetings folder itself does not count");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!notes_left(&dir) && !has_notes(&dir));
    }

    #[test]
    fn a_file_from_before_the_home_switch_has_it_on() {
        let old = r#"{"started": true, "folders": [{"id": "w", "name": "Work", "color": "clay", "rules": ["@example.com"],
            "claude": {"config_dir": null, "email": "maya@example.com", "dir": "/m/Work"}}]}"#;
        let mut store = parse(old.as_bytes()).unwrap();
        assert!(store.folders[0].on_home);
        assert_eq!(store.folders[0].claude.as_ref().unwrap().email, "maya@example.com", "the account stays");
        store.folders[0].on_home = false;
        assert_eq!(parse(&serde_json::to_vec(&store).unwrap()).unwrap(), store, "off is saved");
    }

    #[test]
    fn a_file_that_cannot_be_read_closes_the_wall() {
        let dir = std::env::temp_dir().join(format!("margin-folders-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, marker) = (dir.join("folders.json"), dir.join("wall"));
        let load_from = |file: &Path| super::load_from(file, &marker);
        assert_eq!(load_from(&file), Store::default(), "no file: the wall is not on yet");
        std::fs::write(&marker, "x").unwrap();
        assert_eq!(load_from(&file), closed(), "the file is gone, and the marker is there");
        std::fs::write(&file, r#"{"started": false}"#).unwrap();
        assert!(load_from(&file).started, "the marker wins");
        std::fs::remove_file(&marker).unwrap();
        std::fs::write(&file, serde_json::to_vec(&Store { started: false, ..two() }).unwrap()).unwrap();
        assert!(load_from(&file).started, "a file with folders is always the wall");
        for bad in ["", "{", "[]", "{}", r#"{"started": "yes"}"#] {
            std::fs::write(&file, bad).unwrap();
            let s = load_from(&file);
            assert!(s.started && s.folders.is_empty(), "{bad:?}");
        }
        std::fs::write(&file, serde_json::to_vec(&two()).unwrap()).unwrap();
        assert_eq!(load_from(&file), two());
        std::fs::remove_dir_all(dir).ok();
    }
}
