//! Reloads when another app changes a meeting file (D211).
//!
//! Obsidian, a sync client (Google Drive, iCloud) or the minutes CLI can change a meeting
//! while Margin shows it. This watches the meetings folder with `notify`, waits until a
//! file has been quiet for a moment, and sends the `meetings-changed` event. The page then
//! reads the library again, and the open meeting too, or asks first when it has unsaved
//! notes.
//!
//! Margin's own saves must not come back as a change, or a save would reload the view
//! and the view would save again. `fsutil::write_atomic` records the hash of every file it
//! writes (`note_written`), and a change whose file still has that hash is dropped. A hash,
//! not a time window: Drive can rewrite the file a second after Margin's save, and that
//! change must still reach the page.

use serde::Serialize;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The event the page listens for.
pub const MEETINGS_CHANGED: &str = "meetings-changed";

/// A file must be quiet this long before its change is sent. A sync client writes a file
/// in several steps, and an editor saves with a temp file and a rename.
const QUIET: Duration = Duration::from_millis(600);
/// A file that changes without pause (a sync of a large file) is still sent after this.
const LONGEST_WAIT: Duration = Duration::from_secs(3);
/// How often the watcher checks that the meetings folder in the settings is the one it
/// watches.
const FOLDER_CHECK: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MeetingsChanged {
    /// Meeting files that exist and changed, or are new.
    pub changed: Vec<String>,
    /// Meeting files that are gone.
    pub removed: Vec<String>,
}

impl MeetingsChanged {
    fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.removed.is_empty()
    }
}

/// Collects paths, and hands each one out once it has been quiet for `quiet`, or waited
/// `longest` since its first event.
pub struct Debouncer {
    quiet: Duration,
    longest: Duration,
    /// Path to (first event, last event).
    pending: HashMap<PathBuf, (Instant, Instant)>,
}

impl Debouncer {
    pub fn new(quiet: Duration, longest: Duration) -> Self {
        Self { quiet, longest, pending: HashMap::new() }
    }

    pub fn push(&mut self, path: PathBuf, now: Instant) {
        self.pending.entry(path).and_modify(|(_, last)| *last = now).or_insert((now, now));
    }

    /// The paths that are due at `now`, sorted, and no longer pending.
    pub fn due(&mut self, now: Instant) -> Vec<PathBuf> {
        let mut due: Vec<PathBuf> = self
            .pending
            .iter()
            .filter(|(_, (first, last))| now.duration_since(*last) >= self.quiet || now.duration_since(*first) >= self.longest)
            .map(|(p, _)| p.clone())
            .collect();
        for p in &due {
            self.pending.remove(p);
        }
        due.sort();
        due
    }
}

/// A path the watcher reports: a Markdown file that the library lists, not hidden, not in
/// a folder that the library skips. Margin's temp files (`.<name>.margin-tmp-…`) are hidden, so they never
/// count, only the file they become.
pub fn is_meeting_path(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return false };
    if path.extension().and_then(|e| e.to_str()) != Some("md") {
        return false;
    }
    let parts: Vec<&str> = rel.components().filter_map(|c| c.as_os_str().to_str()).collect();
    if parts.is_empty() || parts.iter().any(|p| p.starts_with('.')) {
        return false;
    }
    // The library reads one folder level deep (memos/), as `library::collect` does.
    match parts.len() {
        1 => true,
        2 => !crate::library::SKIP_DIRS.contains(&parts[0]),
        _ => false,
    }
}

/// The meeting paths of one `notify` event. Access and metadata-only events are left out:
/// opening a file in Quick Look or a Spotlight scan is not a change.
pub fn event_paths(root: &Path, event: &::notify::Event) -> Vec<PathBuf> {
    use ::notify::event::{EventKind, ModifyKind};
    match event.kind {
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_)) | EventKind::Other => return vec![],
        _ => {}
    }
    event.paths.iter().filter(|p| is_meeting_path(root, p)).cloned().collect()
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// The last content Margin wrote to each file, as a hash.
fn written() -> &'static Mutex<HashMap<PathBuf, u64>> {
    static WRITTEN: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();
    WRITTEN.get_or_init(Default::default)
}

/// Bounds the table. A session writes few files, so this only guards a very long one.
const WRITTEN_MAX: usize = 4096;

/// Margin wrote `bytes` to `path`. Called by `fsutil::write_atomic` after the rename, and
/// after core rewrites a meeting inside Margin (a summary).
pub fn note_written(path: &Path, bytes: &[u8]) {
    let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut table = written().lock().unwrap_or_else(|e| e.into_inner());
    if table.len() >= WRITTEN_MAX && !table.contains_key(&key) {
        table.clear();
    }
    table.insert(key, hash_bytes(bytes));
}

/// Names the content of a file, so a view can say which content it loaded.
pub(crate) fn revision(bytes: &[u8]) -> String {
    format!("{:016x}", hash_bytes(bytes))
}

/// Reads the file and records it as Margin's own write.
pub fn note_written_file(path: &Path) {
    if let Ok(bytes) = std::fs::read(path) {
        note_written(path, &bytes);
    }
}

/// True when the file holds exactly what Margin wrote last.
pub(crate) fn is_own_write(path: &Path, bytes: &[u8]) -> bool {
    let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    written().lock().unwrap_or_else(|e| e.into_inner()).get(&key) == Some(&hash_bytes(bytes))
}

/// Margin's write to `path` took in a change another app made just before it. The watcher
/// drops that file's event, because the file now holds Margin's own write, so the open view
/// would never show the other change. Margin says it itself.
pub(crate) fn announce_outside_change(path: &Path) {
    let change = MeetingsChanged { changed: vec![path.display().to_string()], removed: Vec::new() };
    crate::events::emit(MEETINGS_CHANGED, &change);
}

/// Sorts due paths into the event, dropping Margin's own writes.
pub fn classify(due: Vec<PathBuf>) -> MeetingsChanged {
    let mut out = MeetingsChanged::default();
    for path in due {
        match std::fs::read(&path) {
            Ok(bytes) if is_own_write(&path, &bytes) => {}
            Ok(_) => out.changed.push(path.display().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => out.removed.push(path.display().to_string()),
            // A file that cannot be read now (a sync client holds it) is read by the page
            // later. It still changed.
            Err(_) => out.changed.push(path.display().to_string()),
        }
    }
    out
}

/// Starts the watcher thread. It follows the meetings folder in the settings.
pub fn start() {
    let spawned = std::thread::Builder::new().name("margin-fswatch".into()).spawn(run);
    if let Err(error) = spawned {
        tracing::warn!(%error, "the meetings folder is not watched; changes from other apps show on the next focus");
    }
}

fn watch(root: &Path, tx: std::sync::mpsc::Sender<::notify::Result<::notify::Event>>) -> Option<::notify::RecommendedWatcher> {
    use ::notify::Watcher;
    let mut watcher = match ::notify::recommended_watcher(tx) {
        Ok(w) => w,
        Err(error) => {
            tracing::warn!(%error, "could not start the folder watcher");
            return None;
        }
    };
    match watcher.watch(root, ::notify::RecursiveMode::Recursive) {
        Ok(()) => Some(watcher),
        Err(error) => {
            tracing::warn!(%error, folder = %root.display(), "could not watch the meetings folder");
            None
        }
    }
}

/// FSEvents reports real paths (`/private/var/…`, a link resolved), so events are matched
/// against the real path of the folder.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn run() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut configured = crate::library::output_dir();
    let mut root = real(&configured);
    let mut watcher = watch(&root, tx.clone());
    let mut debouncer = Debouncer::new(QUIET, LONGEST_WAIT);
    let mut checked = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(150)) {
            Ok(Ok(event)) => {
                let now = Instant::now();
                // The page knows meetings by the path that the library lists, under the
                // folder as the settings write it.
                for path in event_paths(&root, &event) {
                    let listed = path.strip_prefix(&root).map(|rel| configured.join(rel)).unwrap_or(path);
                    debouncer.push(listed, now);
                }
            }
            Ok(Err(error)) => tracing::debug!(%error, "folder watcher error"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        let change = classify(debouncer.due(Instant::now()));
        if !change.is_empty() {
            tracing::info!(changed = change.changed.len(), removed = change.removed.len(), "meeting files changed on disk");
            crate::events::emit(MEETINGS_CHANGED, &change);
            crate::meaning::index_in_background();
        }
        if checked.elapsed() >= FOLDER_CHECK {
            checked = Instant::now();
            let now_configured = crate::library::output_dir();
            // A folder created after launch (setup chooses it) is watched once it exists.
            if now_configured != configured || (watcher.is_none() && now_configured.is_dir()) {
                configured = now_configured;
                root = real(&configured);
                // The old watch stops before the new one starts.
                drop(watcher.take());
                watcher = watch(&root, tx.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::notify::event::{AccessKind, CreateKind, DataChange, EventKind, MetadataKind, ModifyKind, RemoveKind, RenameMode};

    #[test]
    fn a_path_is_sent_once_it_has_been_quiet() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut d = Debouncer::new(ms(600), ms(3000));
        let a = PathBuf::from("/m/a.md");
        d.push(a.clone(), t0);
        d.push(a.clone(), t0 + ms(400));
        assert!(d.due(t0 + ms(700)).is_empty(), "the second event restarts the wait");
        assert_eq!(d.due(t0 + ms(1000)), vec![a.clone()]);
        assert!(d.due(t0 + ms(5000)).is_empty(), "sent once");
    }

    #[test]
    fn a_path_that_never_goes_quiet_is_sent_after_the_longest_wait() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut d = Debouncer::new(ms(600), ms(3000));
        let a = PathBuf::from("/m/a.md");
        let mut t = t0;
        while t < t0 + ms(2900) {
            d.push(a.clone(), t);
            assert!(d.due(t).is_empty());
            t += ms(300);
        }
        d.push(a.clone(), t0 + ms(3000));
        assert_eq!(d.due(t0 + ms(3000)), vec![a]);
    }

    #[test]
    fn several_paths_come_out_sorted_and_each_on_its_own_clock() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut d = Debouncer::new(ms(600), ms(3000));
        d.push(PathBuf::from("/m/b.md"), t0);
        d.push(PathBuf::from("/m/a.md"), t0);
        d.push(PathBuf::from("/m/c.md"), t0 + ms(500));
        assert_eq!(d.due(t0 + ms(700)), vec![PathBuf::from("/m/a.md"), PathBuf::from("/m/b.md")]);
        assert_eq!(d.due(t0 + ms(1100)), vec![PathBuf::from("/m/c.md")]);
    }

    #[test]
    fn only_visible_meeting_files_count() {
        let root = Path::new("/m");
        assert!(is_meeting_path(root, Path::new("/m/2026-12-01-standup.md")));
        assert!(is_meeting_path(root, Path::new("/m/memos/idea.md")));
        assert!(!is_meeting_path(root, Path::new("/m/.2026-12-01-standup.md.margin-tmp-1-0")), "Margin's temp file");
        assert!(!is_meeting_path(root, Path::new("/m/.hidden.md")));
        assert!(!is_meeting_path(root, Path::new("/m/.obsidian/workspace.md")));
        assert!(!is_meeting_path(root, Path::new("/m/a.wav")));
        assert!(!is_meeting_path(root, Path::new("/m/archive/old.md")), "a folder the library skips");
        assert!(is_meeting_path(root, Path::new("/m/archive.md")), "a file named like a skipped folder");
        assert!(!is_meeting_path(root, Path::new("/m/memos/deep/x.md")), "deeper than the library reads");
        assert!(!is_meeting_path(root, Path::new("/elsewhere/a.md")));
    }

    fn event(kind: EventKind, paths: &[&str]) -> ::notify::Event {
        let mut e = ::notify::Event::new(kind);
        for p in paths {
            e = e.add_path(PathBuf::from(p));
        }
        e
    }

    #[test]
    fn events_map_to_meeting_paths() {
        let root = Path::new("/m");
        let data = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        assert_eq!(event_paths(root, &event(data, &["/m/a.md"])), vec![PathBuf::from("/m/a.md")]);
        let rename = EventKind::Modify(ModifyKind::Name(RenameMode::Both));
        assert_eq!(
            event_paths(root, &event(rename, &["/m/.a.md.margin-tmp-1-0", "/m/a.md"])),
            vec![PathBuf::from("/m/a.md")],
            "an atomic save is a change of the file it replaces"
        );
        assert_eq!(event_paths(root, &event(EventKind::Create(CreateKind::File), &["/m/new.md"])).len(), 1);
        assert_eq!(event_paths(root, &event(EventKind::Remove(RemoveKind::File), &["/m/gone.md"])).len(), 1);
        assert!(event_paths(root, &event(EventKind::Access(AccessKind::Any), &["/m/a.md"])).is_empty());
        assert!(event_paths(root, &event(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)), &["/m/a.md"])).is_empty());
    }

    #[test]
    fn margins_own_write_is_dropped_and_anyone_elses_is_sent() {
        let dir = std::env::temp_dir().join(format!("margin-fswatch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let own = dir.join("own.md");
        crate::fsutil::write_atomic(&own, b"# mine\n", None).unwrap();
        let other = dir.join("other.md");
        std::fs::write(&other, b"# theirs\n").unwrap();
        let gone = dir.join("gone.md");
        let change = classify(vec![own.clone(), other.clone(), gone.clone()]);
        assert_eq!(change.changed, vec![other.display().to_string()]);
        assert_eq!(change.removed, vec![gone.display().to_string()]);
        // Another app changes the file after Margin's save: that is a change again.
        std::fs::write(&own, b"# mine, edited in Obsidian\n").unwrap();
        assert_eq!(classify(vec![own.clone()]).changed, vec![own.display().to_string()]);
        // A write by core inside Margin, recorded after it, is Margin's own.
        note_written_file(&own);
        assert!(classify(vec![own.clone()]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_watcher_sees_an_outside_write_and_not_its_own_temp_file() {
        let dir = std::env::temp_dir().join(format!("margin-fswatch-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = watch(&root, tx).expect("watcher");
        // FSEvents starts delivering a moment after the watch begins.
        std::thread::sleep(Duration::from_millis(300));
        crate::fsutil::write_atomic(&root.join("own.md"), b"mine", None).unwrap();
        std::fs::write(root.join("outside.md"), b"theirs").unwrap();
        let mut d = Debouncer::new(QUIET, LONGEST_WAIT);
        let until = Instant::now() + Duration::from_secs(5);
        let mut seen = MeetingsChanged::default();
        while Instant::now() < until && seen.changed.is_empty() {
            if let Ok(Ok(e)) = rx.recv_timeout(Duration::from_millis(100)) {
                for p in event_paths(&root, &e) {
                    d.push(p, Instant::now());
                }
            }
            let c = classify(d.due(Instant::now()));
            seen.changed.extend(c.changed);
        }
        assert_eq!(seen.changed, vec![root.join("outside.md").display().to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
