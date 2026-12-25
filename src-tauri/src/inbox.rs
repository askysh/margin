//! Phone recordings: a folder of the user's own cloud (iCloud Drive, Google Drive, OneDrive,
//! Dropbox) that Margin looks into while it runs (DECISIONS.md D108). Off by default.
//!
//! Why Margin does not use core's watcher (`minutes_core::watch`):
//!
//! - It moves each file to `processed/` or `failed/`. In a cloud folder that moves the
//!   recording on the phone too. Margin only reads here.
//! - It runs core's pipeline itself, next to the job queue. So there is no progress, no
//!   retry, and a second transcription can run beside the worker.
//! - Its `run` never returns, so a switch in Settings could not turn it off.
//! - It adds the files that are there at the start without a question.
//!
//! So this module looks at the folder every 10 seconds: one listing, and no file is opened
//! unless it is new. Sync folders do not report every change, so a file system watcher would
//! need the same look as a safety net.
//!
//! A file is added when two looks in a row find the same size and time. Which files were
//! added is in the list of `addedlist.rs`. `state/added/inbox.json` holds the files that the
//! user did not want, and the ones that Margin could not take.
//!
//! A file is known by its name, size and time together. When one of the three differs, its
//! content decides: a recorder can use a name again, and a sync can give two files one time.
//! For an added file that is the SHA-256 in the list. For a file that the user did not want
//! it is a print of some places in it, because a hash of a folder of recordings takes long.
//! When Margin cannot tell, it says so in Settings.

use crate::appname::APP_NAME;
use crate::added::{self, Ledger, Outcome, Stamp};
use crate::addedlist::{same_name, Seen};
use crate::{audiofile, events, paths, prefs, processing};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

const LOOK_EVERY: Duration = Duration::from_secs(10);
/// A file that could not be read is tried again after this many looks (5 minutes).
const LATER_LOOKS: u32 = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Known {
    name: String,
    stamp: Stamp,
    /// The print of the content, for a file that the user did not want. None when the file was
    /// only in the cloud at that time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    print: Option<String>,
}

impl Known {
    /// The same file, and it did not change.
    fn is(&self, file: &Known) -> bool {
        self.stamp == file.stamp && same_name(&self.name, &file.name)
    }
}

/// The file is only in the cloud. To read it makes the service download it.
pub(crate) fn is_only_in_cloud(meta: &std::fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        const SF_DATALESS: u32 = 0x4000_0000;
        std::os::macos::fs::MetadataExt::st_flags(meta) & SF_DATALESS != 0
    }
    #[cfg(windows)]
    {
        // Offline, recall on open, recall on data access.
        std::os::windows::fs::MetadataExt::file_attributes(meta) & (0x1000 | 0x4_0000 | 0x40_0000) != 0
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = meta;
        false
    }
}

/// The hash of the size and of 16 parts of the file, from its start to its end. Two recordings
/// that agree in all of them are the same one.
fn print(path: &Path) -> std::io::Result<String> {
    const PARTS: u64 = 16;
    const PART: u64 = 16 * 1024;
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut hash = Sha256::new();
    hash.update(len.to_le_bytes());
    let mut part = Vec::new();
    for i in 0..PARTS {
        file.seek(SeekFrom::Start(len.saturating_sub(PART) / (PARTS - 1) * i))?;
        part.clear();
        (&mut file).take(PART).read_to_end(&mut part)?;
        hash.update(&part);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Problem {
    #[serde(flatten)]
    file: Known,
    reason: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// There before the switch, and the user said "only new ones".
    skipped: Vec<Known>,
    refused: Vec<Problem>,
}

fn saved_path() -> PathBuf {
    paths::state_dir().join("added").join("inbox.json")
}

impl Saved {
    /// A file that cannot be read is an error. An empty one would add the files that the user
    /// did not want.
    fn load() -> std::io::Result<Self> {
        match std::fs::read(saved_path()) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    fn save(&self) -> Result<(), String> {
        let path = saved_path();
        let write = || {
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
            crate::fsutil::write_atomic(&path, &serde_json::to_vec_pretty(self)?, Some(0o600))
        };
        write().map_err(|e| format!("Couldn't save the settings of the phone folder: {e}"))
    }

    /// Is `file` one that the user did not want, after a rename or a new time from a sync? Only
    /// a file of the same size can be one, so only that one is read.
    fn has_skipped(&self, path: &Path, file: &Known) -> Skipped {
        let same_size: Vec<&Known> = self.skipped.iter().filter(|k| k.stamp.bytes == file.stamp.bytes).collect();
        if same_size.iter().any(|k| k.print.is_some()) {
            // A file that cannot be read goes on, and the add says why.
            let Ok(now) = print(path) else { return Skipped::No };
            if same_size.iter().any(|k| k.print.as_ref() == Some(&now)) {
                return Skipped::Yes;
            }
        }
        let alike = |k: &&Known| k.print.is_none() && (same_name(&k.name, &file.name) || k.stamp == file.stamp);
        if same_size.iter().any(alike) { Skipped::Unsure } else { Skipped::No }
    }

    /// Forget the refusal of a file that changed or went away.
    fn forget_changed(&mut self, files: &[(PathBuf, Known)]) -> bool {
        let before = self.refused.len();
        self.refused.retain(|p| files.iter().any(|(_, k)| p.file.is(k)));
        self.refused.len() != before
    }
}

/// A meeting goes to the Trash, and the user added its file by hand. `added` is the `state/added`
/// folder. A file that the user did not want before stays unwanted, without its name.
pub fn forget(added: &Path, names: &[Seen]) -> std::io::Result<()> {
    let path = added.join("inbox.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut saved: Saved = serde_json::from_slice(&bytes)?;
    let named = |k: &Known| names.iter().any(|n| n.name == k.name);
    for known in saved.skipped.iter_mut().filter(|k| named(k)) {
        known.name = crate::forget::mark(&known.name);
    }
    // The list of added files knows this one now.
    saved.refused.retain(|p| !named(&p.file));
    let now = serde_json::to_vec_pretty(&saved)?;
    if now == bytes { Ok(()) } else { crate::fsutil::write_atomic(&path, &now, Some(0o600)) }
}

/// What the looks remember while Margin runs.
#[derive(Default)]
struct Memory {
    last: HashMap<PathBuf, Stamp>,
    /// Files that could not be read, with the looks to wait and the reason.
    later: HashMap<PathBuf, (u32, String)>,
    /// Files that the user did not want, under another name or with another time.
    old: HashMap<PathBuf, Stamp>,
    /// Files that can be old or new.
    unsure: HashMap<PathBuf, Stamp>,
}

/// What the files that the user did not want say about a file.
#[derive(Debug, PartialEq)]
enum Skipped {
    Yes,
    No,
    Unsure,
}

const UNSURE: &str = concat!("has the size of a recording that was here before you turned this on, and ", app_name!(), " cannot compare them. If it is new, add it yourself.");

/// The audio files directly in `folder`. Hidden files are partial downloads and iCloud's
/// placeholders (`.name.m4a.icloud`). The real file comes later under its own name.
fn listing(folder: &Path) -> std::io::Result<Vec<(PathBuf, Known)>> {
    let mut files: Vec<_> = std::fs::read_dir(folder)?
        .flatten()
        .filter_map(|entry| {
            let (path, name) = (entry.path(), entry.file_name().to_string_lossy().to_string());
            let meta = std::fs::metadata(&path).ok()?;
            (meta.is_file() && !name.starts_with('.') && audiofile::is_audio(&path)).then(|| (path, Known { name, stamp: Stamp::of(&meta), print: None }))
        })
        .collect();
    files.sort_by_key(|(_, k)| k.stamp.modified_ms);
    Ok(files)
}

impl Memory {
    /// One look: the files to add now, and how many are on their way.
    fn look(&mut self, files: &[(PathBuf, Known)], ledger: &Ledger, saved: &Saved) -> (Vec<(PathBuf, Known)>, usize) {
        let (mut ready, mut waiting) = (Vec::new(), 0);
        for (path, file) in files {
            if ledger.knows(&file.name, file.stamp) || saved.skipped.iter().any(|k| k.is(file)) || saved.refused.iter().any(|p| p.file.is(file)) {
                continue;
            }
            if [&self.old, &self.unsure].iter().any(|known| known.get(path) == Some(&file.stamp)) {
                continue;
            }
            let steady = file.stamp.bytes > 0 && self.last.get(path) == Some(&file.stamp);
            let wait = self.later.get_mut(path).map_or(0, |(looks, _)| {
                *looks = looks.saturating_sub(1);
                *looks
            });
            if !steady || wait > 0 {
                waiting += 1;
                continue;
            }
            match saved.has_skipped(path, file) {
                Skipped::No => ready.push((path.clone(), file.clone())),
                Skipped::Yes => drop(self.old.insert(path.clone(), file.stamp)),
                Skipped::Unsure => drop(self.unsure.insert(path.clone(), file.stamp)),
            }
        }
        self.last = files.iter().map(|(p, k)| (p.clone(), k.stamp)).collect();
        self.later.retain(|p, _| self.last.contains_key(p));
        self.old.retain(|p, _| self.last.contains_key(p));
        self.unsure.retain(|p, stamp| self.last.get(p) == Some(stamp));
        (ready, waiting)
    }

    /// The files that wait for something, with the reason, for Settings.
    fn problems(&self) -> Vec<ProblemView> {
        let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().to_string();
        let later = self.later.iter().map(|(p, (_, reason))| ProblemView { name: name(p), reason: reason.clone() });
        let mut all: Vec<_> = later.chain(self.unsure.keys().map(|p| ProblemView { name: name(p), reason: UNSURE.into() })).collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }
}

/// The cloud service that a folder belongs to, by its place. None is a normal answer: the
/// user can keep a sync folder anywhere.
fn cloud(folder: &Path) -> Option<&'static str> {
    #[cfg(windows)]
    if crate::win::in_onedrive(folder) {
        return Some("OneDrive");
    }
    folder.components().find_map(|c| {
        let name = c.as_os_str().to_string_lossy().to_lowercase();
        let starts = |words: &[&str]| words.iter().any(|w| name.starts_with(w));
        if starts(&["iclouddrive", "icloud drive", "com~apple~clouddocs", "mobile documents"]) {
            Some("iCloud Drive")
        } else if starts(&["google drive", "googledrive", "my drive"]) {
            Some("Google Drive")
        } else if starts(&["onedrive"]) {
            Some("OneDrive")
        } else if starts(&["dropbox"]) {
            Some("Dropbox")
        } else {
            None
        }
    })
}

/// Margin saves the audio of each meeting beside the meeting. A phone folder inside the
/// meetings folder would add Margin's own files again and again.
fn holds_meetings(folder: &Path, meetings: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    real(folder).starts_with(real(meetings))
}

const IN_MEETINGS: &str = concat!("This folder is in your meetings folder, where ", app_name!(), " saves its own recordings. Choose another folder.");
const NOT_THERE: &str = concat!(app_name!(), " cannot find this folder now. It looks again on its own, for example when the drive is back.");

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Status {
    pub on: bool,
    pub folder: Option<String>,
    pub cloud: Option<&'static str>,
    /// New files that still download or change.
    pub waiting: usize,
    pub problems: Vec<ProblemView>,
    /// Why Margin adds nothing now, when something is wrong with the folder.
    pub paused: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProblemView {
    pub name: String,
    pub reason: String,
}

/// The answer to the switch. `question` is the number of recordings that were there before,
/// when the page must ask about them first. Then nothing was turned on.
#[derive(Debug, Serialize)]
pub struct Answer {
    pub question: Option<usize>,
    pub status: Status,
}

#[derive(Default)]
struct Shared {
    /// Changes with each switch, so a look that runs stops adding.
    turn: u64,
    waiting: usize,
    later: Vec<ProblemView>,
}

fn shared() -> &'static (Mutex<Shared>, Condvar) {
    static SHARED: OnceLock<(Mutex<Shared>, Condvar)> = OnceLock::new();
    SHARED.get_or_init(Default::default)
}

fn lock() -> std::sync::MutexGuard<'static, Shared> {
    shared().0.lock().unwrap_or_else(|e| e.into_inner())
}

/// The folder, while the switch is on.
fn active() -> Option<PathBuf> {
    let p = prefs::load();
    p.phone_folder.filter(|_| p.phone_inbox).map(PathBuf::from)
}

fn trouble(folder: &Path) -> Option<&'static str> {
    if !folder.is_dir() {
        Some(NOT_THERE)
    } else if holds_meetings(folder, &crate::library::output_dir()) {
        Some(IN_MEETINGS)
    } else {
        None
    }
}

pub fn status() -> Status {
    let p = prefs::load();
    let folder = p.phone_folder.map(PathBuf::from);
    let shared = lock();
    let mut problems: Vec<ProblemView> = Vec::new();
    if p.phone_inbox {
        problems.extend(Saved::load().unwrap_or_default().refused.into_iter().map(|p| ProblemView { name: p.file.name, reason: p.reason }));
        problems.extend(shared.later.iter().cloned());
    }
    Status {
        on: p.phone_inbox,
        cloud: folder.as_deref().and_then(cloud),
        waiting: if p.phone_inbox { shared.waiting } else { 0 },
        problems,
        paused: folder.as_deref().filter(|_| p.phone_inbox).and_then(trouble).map(String::from),
        folder: folder.map(|f| f.display().to_string()),
    }
}

/// Turn the switch on, or move to another folder. `add_existing` is the user's answer about
/// the recordings that are there already. Without an answer, and with such files, nothing
/// changes and the answer has their number.
pub fn turn_on(folder: &Path, add_existing: Option<bool>) -> Result<Answer, String> {
    if let Some(why) = trouble(folder) {
        return Err(why.into());
    }
    let files = listing(folder).map_err(|e| format!("{APP_NAME} can't read this folder: {e}"))?;
    let known = added::desk().ledger();
    let (question, saved) = before_the_switch(&files, &known, add_existing);
    if question.is_some() {
        return Ok(Answer { question, status: status() });
    }
    saved.save()?;
    switch(true, Some(folder))?;
    Ok(Answer { question: None, status: status() })
}

fn before_the_switch(files: &[(PathBuf, Known)], known: &Ledger, add_existing: Option<bool>) -> (Option<usize>, Saved) {
    let there: Vec<&(PathBuf, Known)> = files.iter().filter(|(_, k)| !known.knows(&k.name, k.stamp)).collect();
    let count = there.iter().filter(|(path, _)| audiofile::is_accepted(path)).count();
    let with_print = |(path, file): &(PathBuf, Known)| {
        let here = std::fs::metadata(path).is_ok_and(|m| !is_only_in_cloud(&m));
        Known { print: here.then(|| print(path).ok()).flatten(), ..file.clone() }
    };
    let question = (count > 0 && add_existing.is_none()).then_some(count);
    // With a question nothing is turned on, so nothing is read.
    let skip = question.is_none() && add_existing != Some(true);
    let skipped = if skip { there.into_iter().map(with_print).collect() } else { Vec::new() };
    (question, Saved { skipped, refused: Vec::new() })
}

pub fn turn_off() -> Result<Status, String> {
    switch(false, None)?;
    Ok(status())
}

/// A list that says which files Margin has or leaves alone is lost. With the switch on,
/// Margin would add each file of the folder. The next switch asks about them.
pub fn turn_off_after_a_loss() -> Result<(), String> {
    if active().is_none() {
        return Ok(());
    }
    switch(false, None)?;
    events::emit("phone-inbox", status());
    Ok(())
}

fn switch(on: bool, folder: Option<&Path>) -> Result<(), String> {
    let mut shared = lock();
    let mut p = prefs::load();
    p.phone_inbox = on;
    if let Some(folder) = folder {
        p.phone_folder = Some(folder.display().to_string());
    }
    prefs::save(&p)?;
    *shared = Shared { turn: shared.turn + 1, ..Default::default() };
    self::shared().1.notify_all();
    Ok(())
}

/// The thread that looks. While the switch is off, it sleeps and reads nothing.
pub fn spawn() {
    let run = || {
        let (mut memory, mut turn) = (Memory::default(), 0);
        loop {
            let folder = active();
            let guard = lock();
            let guard = match folder {
                // A switch that came after `active()` was read. Do not sleep over it.
                _ if guard.turn != turn => guard,
                Some(_) => shared().1.wait_timeout(guard, LOOK_EVERY).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0),
                None => shared().1.wait(guard).unwrap_or_else(|e| e.into_inner()),
            };
            if guard.turn != turn {
                (memory, turn) = (Memory::default(), guard.turn);
            }
            drop(guard);
            if let Some(folder) = active() {
                // While Settings says "on", this thread must run.
                let look = std::panic::AssertUnwindSafe(|| look_once(&folder, &mut memory, turn));
                if std::panic::catch_unwind(look).is_err() {
                    tracing::error!("a look into the phone folder panicked");
                }
            }
        }
    };
    if let Err(error) = std::thread::Builder::new().name("margin-phone".into()).spawn(run) {
        tracing::error!(%error, "could not start the phone folder thread");
    }
}

fn look_once(folder: &Path, memory: &mut Memory, turn: u64) {
    // A recording needs the computer now. The files are there when it ends.
    let ready_for_work = !crate::recorder::recorder().is_recording() && crate::models::ready_to_record(&crate::corecfg::load());
    if !ready_for_work || trouble(folder).is_some() {
        return;
    }
    {
        let _one_at_a_time = added::hold();
        added::mend_list();
    }
    if lock().turn != turn {
        return;
    }
    let Ok(files) = listing(folder) else { return };
    let mut saved = match Saved::load() {
        Ok(saved) => saved,
        Err(e) => {
            // Damaged. Another error can pass, and the next look tries again.
            let lost = matches!(e.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof);
            if lost && turn_off_after_a_loss().is_ok() {
                added::tell("The phone folder is off", "The list of the phone recordings to leave alone was damaged. Turn the phone folder on again in Settings → Phone recordings.");
            }
            return;
        }
    };
    let forgot = saved.forget_changed(&files);
    let desk = added::Desk { once_only: true, ..added::desk() };
    let (ready, waiting) = memory.look(&files, &desk.ledger(), &saved);
    let mut outcomes = Vec::new();
    for (path, file) in ready {
        let _one_at_a_time = added::hold();
        // The user turned the switch off, or a Reset ran, while the last file was read.
        if lock().turn != turn || active().is_none() {
            return;
        }
        let outcome = desk.add(&path);
        match &outcome {
            Outcome::Refused { reason, .. } => saved.refused.push(Problem { file, reason: reason.clone() }),
            Outcome::NotNow { reason, .. } => {
                memory.later.insert(path, (LATER_LOOKS, reason.clone()));
            }
            Outcome::Added { .. } => {
                memory.later.remove(&path);
                processing::spawn_worker();
            }
            Outcome::Duplicate { .. } => {}
        }
        outcomes.push(outcome);
    }
    added::log(&outcomes);
    if forgot || outcomes.iter().any(|o| matches!(o, Outcome::Refused { .. })) {
        if let Err(error) = saved.save() {
            tracing::warn!(%error, "phone folder");
        }
    }
    tell(&outcomes);
    let later = memory.problems();
    let mut shared = lock();
    let changed = shared.waiting != waiting || shared.later != later || forgot || !outcomes.is_empty();
    if shared.turn == turn {
        (shared.waiting, shared.later) = (waiting, later);
    }
    drop(shared);
    if changed {
        events::emit("phone-inbox", status());
    }
}

/// A file that Margin cannot take, or not in full, is never silent: a notification, a message
/// in the window, and a line in Settings or in the meeting that stays.
fn tell(outcomes: &[Outcome]) {
    let say = |title: &str, lines: Vec<String>, many: &str| match lines.as_slice() {
        [] => {}
        [one] => added::tell(title, one),
        lines => added::tell(title, &format!("{} phone recordings {many}", lines.len())),
    };
    let refused = |o: &Outcome| match o {
        Outcome::Refused { name, reason } => Some(format!("“{name}” {reason}")),
        _ => None,
    };
    let in_part = |o: &Outcome| match o {
        Outcome::Added { name, missing: Some(missing), .. } => Some(format!("“{name}” {missing}")),
        _ => None,
    };
    say("A phone recording was not added", outcomes.iter().filter_map(refused).collect(), "were not added. Settings → Phone recordings says why.");
    say("A part of a phone recording is missing", outcomes.iter().filter_map(in_part).collect(), "are damaged or not complete. Each meeting says how much is missing.");
}

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
