//! Add a recording: an audio file that the user gives to Margin becomes a normal job, and
//! then a normal meeting file (DECISIONS.md D108).
//!
//! The rules:
//!
//! - The source is opened for reading only. Margin copies it, and works on the copy.
//! - A compressed file becomes a WAV before it is queued (opusfile.rs, decode.rs), because
//!   core cannot read it without ffmpeg. The identity stays the content of the source.
//! - `state/added/added.json` (the ledger) has one entry for each recording, with the
//!   SHA-256 of its content. It answers "did I add this already", also after a restart, a
//!   rename or another folder. A name or a date cannot answer that.
//! - An add can stop at any point, because the user can quit at any point. The order is:
//!   copy to a `.part` file, write the entry, move the copy to the jobs folder, queue the
//!   job, write the job id to the entry. `recover` runs at launch, finishes an add that has
//!   its copy, and forgets one that has not. The source is still where it was.
//! - After that, everything is the queue that a recording at Stop uses: one job at a time,
//!   with its progress, failure and retry.
//!
//! A recording shorter than 3 minutes becomes a Note: core's memo type, with no speakers.

use crate::{audiofile, decode, opusfile, paths, processing, recordingname};
use chrono::{DateTime, Local};
use minutes_core::jobs::{self, JobState};
use minutes_core::pid::CaptureMode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

/// A recording shorter than this is a Note. Margin cannot count the voices before it
/// separates speakers, and that step finds speakers that are not there in a short memo. So
/// the length decides, as in core's own watcher, and the user can turn a Note into a meeting.
const NOTE_BELOW_SECS: f64 = 180.0;

/// The size and the time of a source file. Enough to know a file again without reading it.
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    sha256: String,
    /// The files with this content that Margin saw.
    stamps: Vec<Stamp>,
    /// The file name of the source, as the app shows it.
    pub name: String,
    audio: PathBuf,
    title: Option<String>,
    recorded_at: DateTime<Local>,
    pub note: bool,
    /// None until core has the job.
    job_id: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ledger {
    entries: Vec<Entry>,
}

impl Ledger {
    pub fn knows(&self, stamp: Stamp) -> bool {
        self.entries.iter().any(|e| e.stamps.contains(&stamp))
    }

    pub fn job_ids(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().filter_map(|e| e.job_id.as_deref())
    }

    pub fn for_job(&self, job_id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.job_id.as_deref() == Some(job_id))
    }
}

/// Where the recording that Margin has already is: a meeting file, or a job that has no
/// file yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct First {
    pub title: Option<String>,
    pub path: Option<String>,
    pub job_id: String,
}

/// What happened to one file.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "result", rename_all = "kebab-case")]
pub enum Outcome {
    Added { name: String, job_id: String, note: bool },
    /// `first` is None for a file of the phone folder whose meeting the user deleted.
    Duplicate { name: String, first: Option<First> },
    /// `reason` completes the sentence that starts with the file name.
    Refused { name: String, reason: String },
    /// It can work later: the file still changes, or it cannot be read now.
    NotNow { name: String, reason: String },
}

/// The parts of the app that an add touches. The tests use folders and closures of their own.
pub struct Desk<'a> {
    /// `state/added`: the ledger and the `.part` files.
    pub dir: PathBuf,
    /// Core's folder for the audio of queued jobs.
    pub jobs_dir: PathBuf,
    pub has_ffmpeg: &'a dyn Fn() -> bool,
    /// Queue the job and return its id.
    pub queue: &'a dyn Fn(&Entry) -> std::io::Result<String>,
    /// The job that owns this audio file, for an add that stopped after the queue step.
    pub job_with_audio: &'a dyn Fn(&Path) -> Option<String>,
    /// The meeting or the job of an earlier add. None when the user deleted the meeting.
    pub first: &'a dyn Fn(&str) -> Option<First>,
    /// The phone folder: a recording whose meeting the user deleted stays deleted. A user
    /// who gives the same file again by hand wants it back.
    pub once_only: bool,
}

/// One add at a time, so that two copies of one file cannot both be new. Reset holds it
/// too, so that no file arrives while the state goes away.
static ADDING: Mutex<()> = Mutex::new(());

pub fn hold() -> MutexGuard<'static, ()> {
    ADDING.lock().unwrap_or_else(|e| e.into_inner())
}

const CHANGED: &str = "is still being written or downloaded. Add it again when it is complete.";

impl Desk<'_> {
    fn ledger_path(&self) -> PathBuf {
        self.dir.join("added.json")
    }

    pub fn ledger(&self) -> Ledger {
        std::fs::read(self.ledger_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, ledger: &Ledger) -> std::io::Result<()> {
        crate::fsutil::write_atomic(&self.ledger_path(), &serde_json::to_vec_pretty(ledger)?, Some(0o600))
    }

    /// Add one file. The caller holds `hold()` and starts the worker.
    pub fn add(&self, source: &Path) -> Outcome {
        let name = source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let refused = |reason: String| Outcome::Refused { name: name.clone(), reason };
        let not_now = |reason: String| Outcome::NotNow { name: name.clone(), reason };
        let before = match std::fs::metadata(source) {
            Ok(meta) if meta.is_dir() => return refused("is a folder. Add the recordings in it.".into()),
            Ok(meta) => meta,
            Err(e) => return not_now(audiofile::unreadable(&e)),
        };
        let probe = match audiofile::check(source, self.has_ffmpeg) {
            Ok(probe) => probe,
            Err(reason) => return refused(reason),
        };
        let part = self.dir.join(format!("{}.part", unique()));
        let copied = std::fs::create_dir_all(&self.dir).and_then(|()| copy(source, &part));
        let (sha256, bytes) = match copied {
            Ok(copied) => copied,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return not_now(copy_failed(&e));
            }
        };
        let stamp = Stamp::of(&before);
        let steady = bytes == stamp.bytes && std::fs::metadata(source).is_ok_and(|after| Stamp::of(&after) == stamp);
        let outcome = if !steady { Err(not_now(CHANGED.into())) } else { self.take(source, &name, stamp, sha256, &probe, &part) };
        // Also the WAV of an Opus file that did not reach the queue.
        let _ = std::fs::remove_file(part.with_extension("wav.part"));
        let _ = std::fs::remove_file(&part);
        outcome.unwrap_or_else(|refusal| refusal)
    }

    /// The copy is complete. Compare it with the ledger, then queue it.
    fn take(&self, source: &Path, name: &str, stamp: Stamp, sha256: String, probe: &audiofile::Probe, part: &Path) -> Result<Outcome, Outcome> {
        let failed = |e: std::io::Error| Outcome::NotNow { name: name.to_string(), reason: copy_failed(&e) };
        let mut ledger = self.ledger();
        if let Some(known) = ledger.entries.iter_mut().find(|e| e.sha256 == sha256) {
            if !known.stamps.contains(&stamp) {
                known.stamps.push(stamp);
            }
            let first = known.job_id.as_deref().and_then(|id| (self.first)(id));
            if first.is_some() || self.once_only {
                self.save(&ledger).map_err(failed)?;
                return Ok(Outcome::Duplicate { name: name.to_string(), first });
            }
            // The user deleted that meeting and gives the file again, so it is wanted.
            ledger.entries.retain(|e| e.sha256 != sha256);
        }
        // The file to queue, and its length. Both are of the copy, except for a format
        // that becomes a WAV first.
        let wav = part.with_extension("wav.part");
        let (ready, secs) = if probe.opus || probe.decode {
            let to_wav = if probe.opus { opusfile::to_wav } else { decode::to_wav };
            match to_wav(part, &wav, audiofile::MAX_SECS) {
                Ok(secs) => (wav.as_path(), Some(secs)),
                Err(fault) => {
                    let _ = std::fs::remove_file(&wav);
                    return Err(match fault {
                        opusfile::Fault::Refused(reason) => Outcome::Refused { name: name.to_string(), reason },
                        opusfile::Fault::Io(e) => failed(e),
                    });
                }
            }
        } else {
            (part, probe.secs)
        };
        let stem = source.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let file_time = DateTime::<Local>::from(UNIX_EPOCH + std::time::Duration::from_millis(stamp.modified_ms));
        let entry = Entry {
            sha256,
            stamps: vec![stamp],
            name: name.to_string(),
            audio: self.jobs_dir.join(format!("added-{}.{}", unique(), probe.stored_as)),
            title: recordingname::title(&stem),
            recorded_at: recordingname::recorded_at(probe.recorded_at, &stem, audiofile::plausible(file_time).unwrap_or_else(Local::now)),
            note: secs.is_some_and(|s| s < NOTE_BELOW_SECS),
            job_id: None,
        };
        ledger.entries.push(entry.clone());
        self.save(&ledger).map_err(failed)?;
        let queued = std::fs::create_dir_all(&self.jobs_dir).and_then(|()| std::fs::rename(ready, &entry.audio)).and_then(|()| (self.queue)(&entry));
        match queued {
            Ok(job_id) => {
                if let Some(e) = ledger.entries.last_mut() {
                    e.job_id = Some(job_id.clone());
                }
                // The job runs already. `recover` finds it by its audio if this write fails.
                if let Err(error) = self.save(&ledger) {
                    tracing::warn!(%error, "could not note the job of an added recording");
                }
                Ok(Outcome::Added { name: name.to_string(), job_id, note: entry.note })
            }
            Err(e) => {
                let _ = std::fs::remove_file(&entry.audio);
                ledger.entries.pop();
                let _ = self.save(&ledger);
                Err(failed(e))
            }
        }
    }

    /// At launch: finish each add that a Quit or a crash cut. Returns true when a job was
    /// queued now.
    pub fn recover(&self) -> bool {
        for file in std::fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if file.extension().is_some_and(|x| x == "part") {
                let _ = std::fs::remove_file(file);
            }
        }
        let mut ledger = self.ledger();
        if ledger.entries.iter().all(|e| e.job_id.is_some()) {
            return false;
        }
        let mut queued = false;
        ledger.entries.retain_mut(|e| {
            if e.job_id.is_none() {
                e.job_id = (self.job_with_audio)(&e.audio);
            }
            if e.job_id.is_none() && e.audio.is_file() {
                e.job_id = (self.queue)(e).ok();
                queued |= e.job_id.is_some();
            }
            // With no copy, the add never happened. The source is where it was.
            e.job_id.is_some() || e.audio.is_file()
        });
        if let Err(error) = self.save(&ledger) {
            tracing::warn!(%error, "could not save the list of added recordings");
        }
        queued
    }
}

fn copy_failed(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::StorageFull => "does not fit on the disk. Make some room, then add it again.".into(),
        _ => audiofile::unreadable(e),
    }
}

/// Copy `from` to `to` and return the SHA-256 and the size of what was read. Reading a file
/// that is only in the cloud makes the sync service download it.
fn copy(from: &Path, to: &Path) -> std::io::Result<(String, u64)> {
    let mut source = std::fs::File::open(from)?;
    let mut target = crate::logs::open_private(to)?;
    let (mut hash, mut total, mut buffer) = (Sha256::new(), 0u64, vec![0u8; 1 << 20]);
    loop {
        let n = source.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        target.write_all(&buffer[..n])?;
        total += n as u64;
    }
    target.sync_all()?;
    Ok((hash.finalize().iter().map(|b| format!("{b:02x}")).collect(), total))
}

fn unique() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    format!("{}-{}-{}", Local::now().format("%Y%m%d%H%M%S%3f"), std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed))
}

// --- The app's own desk ---

fn has_ffmpeg() -> bool {
    minutes_core::ffmpeg::resolve_launchable_ffmpeg().is_ok()
}

fn queue(entry: &Entry) -> std::io::Result<String> {
    let mode = if entry.note { CaptureMode::QuickThought } else { CaptureMode::Meeting };
    // No finish time: the views would show it as the moment of Stop.
    let template = crate::extras::summary_template_slug();
    let job = jobs::enqueue_capture_job(mode, entry.title.clone(), entry.audio.clone(), None, None, Some(entry.recorded_at), None, None, None, template)?;
    if entry.title.is_none() {
        processing::mark_untitled(&job.id);
    }
    Ok(job.id)
}

fn job_with_audio(audio: &Path) -> Option<String> {
    jobs::list_jobs().into_iter().find(|j| Path::new(&j.audio_path) == audio).map(|j| j.id)
}

fn first(job_id: &str) -> Option<First> {
    let job = jobs::load_job(job_id)?;
    let path = job.output_path.filter(|p| Path::new(p).is_file());
    let over = matches!(job.state, JobState::Complete | JobState::NeedsReview);
    if over && path.is_none() {
        return None;
    }
    let title = path.as_deref().and_then(|p| crate::library::read(Path::new(p)).ok()).map(|m| m.summary.title);
    Some(First { title: title.or(job.title), path, job_id: job.id })
}

pub fn desk() -> Desk<'static> {
    Desk { dir: paths::state_dir().join("added"), jobs_dir: jobs::jobs_dir(), has_ffmpeg: &has_ffmpeg, queue: &queue, job_with_audio: &job_with_audio, first: &first, once_only: false }
}

/// Add files that the user chose or dropped.
pub fn add_all(sources: &[PathBuf]) -> Vec<Outcome> {
    let _one_at_a_time = hold();
    let desk = desk();
    let out: Vec<Outcome> = sources.iter().map(|s| desk.add(s)).collect();
    log(&out);
    if out.iter().any(|o| matches!(o, Outcome::Added { .. })) {
        processing::spawn_worker();
    }
    out
}

/// No file name goes to the log: a name can be a title.
pub fn log(outcomes: &[Outcome]) {
    for outcome in outcomes {
        match outcome {
            Outcome::Added { job_id, note, .. } => tracing::info!(id = %job_id, note, "recording added"),
            Outcome::Duplicate { .. } => tracing::info!("recording was there already"),
            Outcome::Refused { reason, .. } | Outcome::NotNow { reason, .. } => tracing::info!(%reason, "recording not added"),
        }
    }
}

/// At launch, before the job watcher starts. The watcher starts the worker.
pub fn recover() {
    let _one_at_a_time = hold();
    if desk().recover() {
        tracing::info!("finished adding a recording that the last Quit cut");
    }
}

#[cfg(test)]
#[path = "added_tests.rs"]
mod tests;
