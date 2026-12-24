//! The list of added recordings: `state/added/added.json` (DECISIONS.md D108). It has one
//! entry for each recording, with the SHA-256 of its content, and it answers "did I add this
//! already".
//!
//! When it is lost, the phone folder adds each of its files again. So:
//!
//! - Each save also writes a copy, `state/added-copy.json`. A damaged list is set aside, never
//!   deleted, and the copy takes its place. The meeting files cannot give the list back,
//!   because they do not have the hash of the source.
//! - A list that cannot be read is an error, and not an empty list.
//! - A file lock keeps two Margin processes apart, also the developer CLI and the QA bridge. It
//!   belongs to one list, so that a test has its own.

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The size and the time of a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Stamp {
    pub bytes: u64,
    pub modified_ms: u64,
}

impl Stamp {
    pub fn of(meta: &std::fs::Metadata) -> Self {
        let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        Stamp { bytes: meta.len(), modified_ms: modified.map_or(0, |d| d.as_millis() as u64) }
    }
}

/// A file that was read once. Its name, size and time are enough to know it again without
/// reading it. The size and the time alone are not: a recorder that cuts its files at one
/// length, and a sync that gives them one time, make different recordings that agree in both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    #[serde(default)]
    pub name: String,
    #[serde(flatten)]
    pub stamp: Stamp,
}

impl Seen {
    pub fn hide_name(&mut self) {
        if !crate::forget::is_mark(&self.name) {
            self.name = crate::forget::mark(&self.name);
        }
    }

    /// Is it this file? The name can be a mark, when its meeting is in the Trash.
    pub fn is(&self, name: &str, stamp: Stamp) -> bool {
        self.stamp == stamp && same_name(&self.name, name)
    }
}

/// `kept` is a name in one of Margin's lists, or the mark of one (forget.rs).
pub fn same_name(kept: &str, name: &str) -> bool {
    kept == name || kept == crate::forget::mark(name)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub sha256: String,
    /// The files with this content that Margin read.
    pub stamps: Vec<Seen>,
    /// The file name of the source, as the app shows it.
    pub name: String,
    /// Where the copy waits for its job. The name of the file is also the id of the job, so
    /// the id is in the list before the job is in the queue.
    pub audio: PathBuf,
    pub title: Option<String>,
    pub recorded_at: DateTime<Local>,
    pub note: bool,
    /// None until core has the job.
    pub job_id: Option<String>,
    /// What to tell the user when a part of the recording could not be read. It completes
    /// the sentence that starts with the file name.
    #[serde(default)]
    pub missing: Option<String>,
}

impl Entry {
    /// The id of the job, also when the last save did not work.
    pub fn id(&self) -> &str {
        self.job_id.as_deref().or_else(|| self.audio.file_stem()?.to_str()).unwrap_or_default()
    }

    /// The meeting is in the Trash (D122). The entry still knows the recording by its content,
    /// so the phone folder does not add it again. It does not say what the file was called.
    pub fn forget_name(&mut self) {
        self.name.clear();
        self.title = None;
        for seen in &mut self.stamps {
            seen.hide_name();
        }
    }

    pub fn is_forgotten(&self) -> bool {
        self.name.is_empty()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ledger {
    pub entries: Vec<Entry>,
}

impl Ledger {
    pub fn knows(&self, name: &str, stamp: Stamp) -> bool {
        self.entries.iter().flat_map(|e| &e.stamps).any(|s| s.is(name, stamp))
    }

    pub fn for_job(&self, job_id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id() == job_id)
    }
}

/// How `mend` found the list.
#[derive(Debug, PartialEq)]
pub enum Health {
    Good,
    /// It was damaged, and the copy took its place.
    Restored,
    /// It is damaged, and so is the copy.
    Lost,
    /// It cannot be read now. That can pass.
    Unreadable(String),
}

/// The list in the folder `dir`, normally `state/added`.
pub struct List<'a> {
    pub dir: &'a Path,
}

impl List<'_> {
    pub fn path(&self) -> PathBuf {
        self.dir.join("added.json")
    }

    fn copy(&self) -> PathBuf {
        self.dir.with_file_name("added-copy.json")
    }

    /// Hold the list alone, between processes too. The system frees the lock when the process
    /// ends. None when the disk has no locks: then only `added::hold` is left.
    pub fn lock(&self) -> Option<File> {
        let locked = self.open_lock().and_then(|f| f.lock().map(|()| f));
        locked.map_err(|error| tracing::warn!(%error, "no file lock for the list of added recordings")).ok()
    }

    /// False when another process holds the list now.
    pub fn is_free(&self) -> bool {
        !self.open_lock().is_ok_and(|f| matches!(f.try_lock(), Err(TryLockError::WouldBlock)))
    }

    /// Reset leaves this file alone: a lock file that is deleted and made again is another
    /// lock.
    fn open_lock(&self) -> std::io::Result<File> {
        let path = self.dir.with_file_name(LOCK);
        std::fs::create_dir_all(path.parent().unwrap_or(self.dir))?;
        File::options().read(true).write(true).create(true).truncate(false).open(path)
    }

    /// The list. No file is an empty list, unless there is a copy of one.
    pub fn read(&self) -> std::io::Result<Ledger> {
        match std::fs::read(self.path()) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !self.copy().exists() => Ok(Ledger::default()),
            Err(e) => Err(e),
        }
    }

    fn read_copy(&self) -> std::io::Result<Ledger> {
        Ok(serde_json::from_slice(&std::fs::read(self.copy())?)?)
    }

    /// For the views: the best that there is.
    pub fn show(&self) -> Ledger {
        self.read().or_else(|_| self.read_copy()).unwrap_or_default()
    }

    pub fn save(&self, ledger: &Ledger) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(ledger)?;
        std::fs::create_dir_all(self.dir)?;
        crate::fsutil::write_atomic(&self.path(), &bytes, Some(0o600))?;
        // The list itself is safe now.
        if let Err(error) = crate::fsutil::write_atomic(&self.copy(), &bytes, Some(0o600)) {
            tracing::warn!(%error, "could not write the copy of the list of added recordings");
        }
        Ok(())
    }

    /// Put a damaged list right. The caller holds `lock`. A lost list stays as it is, unless
    /// `start_new`: an empty list makes every recording new.
    pub fn mend(&self, start_new: bool) -> Health {
        use std::io::ErrorKind::{InvalidData, NotFound, UnexpectedEof};
        match self.read() {
            Ok(_) => return Health::Good,
            Err(e) if !matches!(e.kind(), InvalidData | UnexpectedEof | NotFound) => return Health::Unreadable(e.to_string()),
            Err(_) => {}
        }
        let copy = self.read_copy();
        if copy.is_err() && !start_new {
            return Health::Lost;
        }
        let aside = self.dir.with_file_name(format!("added-damaged-{}.json", Local::now().format("%Y%m%d%H%M%S%3f")));
        if self.path().exists() {
            if let Err(e) = std::fs::rename(self.path(), &aside) {
                return Health::Unreadable(e.to_string());
            }
        }
        let health = if copy.is_ok() { Health::Restored } else { Health::Lost };
        if let Err(e) = self.save(&copy.unwrap_or_default()) {
            return Health::Unreadable(e.to_string());
        }
        health
    }
}

/// The name of the lock file in `state/`.
pub const LOCK: &str = "added.lock";
