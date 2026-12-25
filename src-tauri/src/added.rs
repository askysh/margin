//! Add a recording: an audio file that the user gives to Margin becomes a normal job, and
//! then a normal meeting file (DECISIONS.md D108).
//!
//! The rules:
//!
//! - The source is opened for reading only. Margin copies it, and works on the copy.
//! - A compressed file becomes a WAV before it is queued (opusfile.rs, decode.rs), because
//!   core cannot read it without ffmpeg. The identity stays the content of the source.
//! - The list of added recordings (addedlist.rs) has one entry for each recording, with the
//!   SHA-256 of its content. It answers "did I add this already", also after a restart, a
//!   rename or another folder. A name or a date cannot answer that.
//! - An add can stop at any point, because the user can quit at any point. The order is:
//!   copy to a `.part` file, write the entry, move the copy to the jobs folder, queue the
//!   job, note in the entry that it is queued. The entry has the id of the job from the
//!   start. `recover` runs at launch, finishes an add that has its copy, and forgets one
//!   that still has its `.part` file. The source is still where it was.
//! - Damage is never silent. A recording that Margin can read only in part is added, and the
//!   user is told how much of it is there.
//! - After that, everything is the queue that a recording at Stop uses: one job at a time,
//!   with its progress, failure and retry.
//!
//! A recording shorter than 3 minutes becomes a Note: core's memo type, with no speakers.

pub use crate::addedlist::{Entry, Ledger, Stamp};
use crate::appname::APP_NAME;
use crate::addedlist::{Health, List, Seen};
use crate::{audiofile, decode, events, opusfile, paths, processing, recordingname, wavfile};
use chrono::{DateTime, Local};
use minutes_core::jobs::{self, JobState};
use minutes_core::pid::CaptureMode;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

/// A recording shorter than this is a Note. Margin cannot count the voices before it
/// separates speakers, and that step finds speakers that are not there in a short memo. So
/// the length decides, as in core's own watcher, and the user can turn a Note into a meeting.
const NOTE_BELOW_SECS: f64 = 180.0;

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
    /// `missing` says what is not there, when Margin could read only a part of the file.
    Added {
        name: String,
        job_id: String,
        note: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        missing: Option<String>,
    },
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
    /// Queue the job under `Entry::id` and return its id.
    pub queue: &'a dyn Fn(&Entry) -> std::io::Result<String>,
    /// The job that owns this audio file, also one that ended, for an add that stopped after
    /// the queue step.
    pub job_with_audio: &'a dyn Fn(&Path) -> Option<String>,
    /// The meeting or the job of an earlier add. None when the user deleted the meeting.
    pub first: &'a dyn Fn(&str) -> Option<First>,
    /// The phone folder: a recording whose meeting the user deleted stays deleted. A user
    /// who gives the same file again by hand wants it back.
    pub once_only: bool,
}

/// One add at a time, so that two copies of one file cannot both be new.
static ADDING: Mutex<()> = Mutex::new(());

pub fn hold() -> MutexGuard<'static, ()> {
    ADDING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The same, and no add in another Margin process. For Reset, so that no file arrives while
/// the state goes away. `Desk::add` takes the second lock itself.
pub fn hold_all() -> (MutexGuard<'static, ()>, Option<std::fs::File>) {
    (hold(), desk().list().lock())
}

/// More than any recording of 4 hours needs, and less than a file with a false size can fill.
const MAX_BYTES: u64 = 8 << 30;

const LIST_LOST: &str = "was not added, because the list of added recordings is damaged.";
const CHANGED: &str = "is still being written or downloaded. Add it again when it is complete.";

/// The files of one add, before the audio is in the jobs folder. They go when the add ends.
struct Parts {
    copy: PathBuf,
    /// The WAV of a compressed file.
    wav: PathBuf,
}

impl Parts {
    fn new(dir: &Path) -> Self {
        let copy = dir.join(format!("{}.part", unique()));
        Parts { wav: copy.with_extension("wav.part"), copy }
    }
}

impl Drop for Parts {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.copy);
        let _ = std::fs::remove_file(&self.wav);
    }
}

impl Desk<'_> {
    pub fn list(&self) -> List<'_> {
        List { dir: &self.dir }
    }

    #[cfg(test)]
    fn ledger_path(&self) -> PathBuf {
        self.list().path()
    }

    /// The list as the views show it.
    pub fn ledger(&self) -> Ledger {
        self.list().show()
    }

    fn save(&self, ledger: &Ledger) -> std::io::Result<()> {
        self.list().save(ledger)
    }

    /// Add one file. The caller holds `hold()` and starts the worker.
    pub fn add(&self, source: &Path) -> Outcome {
        // The bytes are anyone's. A panic in a reader costs this file, and not the thread of
        // the phone folder.
        let added = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.add_checked(source)));
        added.unwrap_or_else(|_| Outcome::Refused { name: name_of(source), reason: audiofile::DAMAGED.into() })
    }

    fn add_checked(&self, source: &Path) -> Outcome {
        let name = name_of(source);
        let refused = |reason: String| Outcome::Refused { name: name.clone(), reason };
        let not_now = |reason: String| Outcome::NotNow { name: name.clone(), reason };
        let before = match std::fs::metadata(source) {
            Ok(meta) if meta.is_dir() => return refused("is a folder. Add the recordings in it.".into()),
            Ok(meta) if meta.len() > MAX_BYTES => return refused("is larger than 8 GB. Save it as m4a or mp3 and add that.".into()),
            Ok(meta) => meta,
            Err(e) => return not_now(audiofile::unreadable(&e)),
        };
        let probe = match audiofile::look(source, self.has_ffmpeg) {
            Ok(Ok(probe)) => probe,
            Ok(Err(reason)) => return refused(reason),
            Err(e) => return not_now(audiofile::unreadable(&e)),
        };
        let _alone = self.list().lock();
        match self.list().mend(!self.once_only) {
            Health::Lost if self.once_only => return not_now(LIST_LOST.into()),
            Health::Unreadable(e) => return not_now(format!("was not added, because {APP_NAME} cannot read its list of added recordings now. ({e})")),
            _ => {}
        }
        let stamp = Stamp::of(&before);
        let parts = Parts::new(&self.dir);
        let copied = std::fs::create_dir_all(&self.dir).and_then(|()| copy(source, &parts.copy, stamp.bytes));
        let (sha256, bytes) = match copied {
            Ok(copied) => copied,
            Err(e) => return not_now(copy_failed(&e)),
        };
        let steady = bytes == stamp.bytes && std::fs::metadata(source).is_ok_and(|after| Stamp::of(&after) == stamp);
        if !steady {
            return not_now(CHANGED.into());
        }
        self.take(source, Seen { name: name.clone(), stamp }, sha256, &probe, &parts).unwrap_or_else(|refusal| refusal)
    }

    /// The copy is complete. Compare it with the list, then queue it.
    fn take(&self, source: &Path, seen: Seen, sha256: String, probe: &audiofile::Probe, parts: &Parts) -> Result<Outcome, Outcome> {
        let name = &seen.name;
        let failed = |e: std::io::Error| Outcome::NotNow { name: name.clone(), reason: copy_failed(&e) };
        let mut ledger = self.list().read().map_err(failed)?;
        if let Some(at) = ledger.entries.iter().position(|e| e.sha256 == sha256) {
            let known = &mut ledger.entries[at];
            if known.job_id.is_none() {
                known.job_id = (self.job_with_audio)(&known.audio);
            }
            let first = (self.first)(known.id());
            // An add that did not reach the queue, in this run of Margin. Begin again.
            let cut = known.job_id.is_none() && first.is_none() && known.audio.is_file();
            if !cut && (first.is_some() || self.once_only) {
                if !known.stamps.iter().any(|s| s.is(&seen.name, seen.stamp)) {
                    known.stamps.push(seen.clone());
                    if known.is_forgotten() {
                        known.forget_name();
                    }
                }
                self.save(&ledger).map_err(failed)?;
                return Ok(Outcome::Duplicate { name: name.clone(), first });
            }
            if cut {
                let _ = std::fs::remove_file(&known.audio);
            }
            // Else the user deleted that meeting and gives the file again, so it is wanted.
            ledger.entries.remove(at);
        }
        let (ready, secs) = self.ready(probe, parts).map_err(|fault| match fault {
            opusfile::Fault::Refused(reason) => Outcome::Refused { name: name.clone(), reason },
            opusfile::Fault::Io(e) => failed(e),
        })?;
        let stem = source.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let file_time = DateTime::<Local>::from(UNIX_EPOCH + std::time::Duration::from_millis(seen.stamp.modified_ms));
        let entry = Entry {
            sha256,
            name: name.clone(),
            stamps: vec![seen.clone()],
            audio: self.jobs_dir.join(format!("added-{}.{}", unique(), probe.stored_as)),
            title: recordingname::title(&stem),
            recorded_at: recordingname::recorded_at(probe.recorded_at, &stem, audiofile::plausible(file_time).unwrap_or_else(Local::now)),
            note: secs.is_some_and(|s| s < NOTE_BELOW_SECS),
            job_id: None,
            missing: secs.and_then(|s| missing(s, probe.stated)),
        };
        ledger.entries.push(entry.clone());
        self.save(&ledger).map_err(failed)?;
        let queued = std::fs::create_dir_all(&self.jobs_dir).and_then(|()| std::fs::rename(ready, &entry.audio)).and_then(|()| (self.queue)(&entry));
        match queued {
            Ok(job_id) => {
                if let Some(e) = ledger.entries.last_mut() {
                    e.job_id = Some(job_id.clone());
                }
                // The job runs already, and the entry has its id in the name of the audio.
                if let Err(error) = self.save(&ledger) {
                    tracing::warn!(%error, "could not note the job of an added recording");
                }
                Ok(Outcome::Added { name: name.clone(), job_id, note: entry.note, missing: entry.missing })
            }
            Err(e) => {
                ledger.entries.pop();
                if self.save(&ledger).is_ok() {
                    let _ = std::fs::remove_file(&entry.audio);
                } else if !entry.audio.is_file() {
                    // The entry is still in the list. This file tells `recover` that the
                    // recording did not reach the queue.
                    let _ = std::fs::rename(&parts.copy, parts.copy.with_extension("cut.part"));
                }
                Err(failed(e))
            }
        }
    }

    /// The file to queue, and its length. Both are of the copy, except for a format that
    /// becomes a WAV first.
    fn ready<'p>(&self, probe: &audiofile::Probe, parts: &'p Parts) -> Result<(&'p Path, Option<f64>), opusfile::Fault> {
        if probe.opus || probe.decode {
            let to_wav = if probe.opus { opusfile::to_wav } else { decode::to_wav };
            let secs = to_wav(&parts.copy, &parts.wav, audiofile::MAX_SECS)?;
            return Ok((&parts.wav, Some(secs)));
        }
        if probe.stored_as == "wav" {
            wavfile::set_true_lengths(&parts.copy)?;
            // The reader of core. What it cannot open now, it cannot open in the job.
            if !hound::WavReader::open(&parts.copy).is_ok_and(|r| r.duration() > 0) {
                return Err(opusfile::Fault::Refused(audiofile::DAMAGED.into()));
            }
        }
        Ok((&parts.copy, probe.secs))
    }

    /// The audio still waits for its job, and the record of that job cannot be read. A power cut
    /// can do that, because core writes the record and does not wait for the disk.
    fn lost_its_job(&self, e: &Entry) -> bool {
        e.job_id.is_some() && e.audio.is_file() && (self.job_with_audio)(&e.audio).is_none()
    }

    /// At launch: finish each add that a Quit or a crash cut. Returns true when a job was
    /// queued now.
    pub fn recover(&self) -> bool {
        // Another process adds a file now. What is open in the list is that file.
        if !self.list().is_free() {
            return false;
        }
        let _alone = self.list().lock();
        let mut cut = false;
        for file in std::fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|e| e.path()) {
            // A `.copy` is of a Note (voicenote.rs), and says nothing about the list.
            let kind = file.extension().and_then(|x| x.to_str()).unwrap_or_default();
            if ["part", "copy"].contains(&kind) {
                cut |= kind == "part";
                let _ = std::fs::remove_file(file);
            }
        }
        let Ok(mut ledger) = self.list().read() else { return false };
        if ledger.entries.iter().all(|e| e.job_id.is_some() && !self.lost_its_job(e)) {
            return false;
        }
        let mut queued = false;
        ledger.entries.retain_mut(|e| {
            if e.job_id.is_some() {
                if self.lost_its_job(e) {
                    queued |= (self.queue)(e).is_ok();
                }
                return true;
            }
            e.job_id = (self.job_with_audio)(&e.audio);
            if e.job_id.is_some() {
                return true;
            }
            if e.audio.is_file() {
                e.job_id = (self.queue)(e).ok();
                queued |= e.job_id.is_some();
                return true;
            }
            // The copy did not leave this folder, so the add never happened. The source is
            // where it was. With no copy here either, core moved it: the job ended.
            if !cut {
                e.job_id = Some(e.id().to_string());
            }
            !cut
        });
        if let Err(error) = self.save(&ledger) {
            tracing::warn!(%error, "could not save the list of added recordings");
        }
        queued
    }
}

fn name_of(source: &Path) -> String {
    source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// The sentence for a recording that is much shorter than its file says.
fn missing(secs: f64, stated: Option<f64>) -> Option<String> {
    let stated = stated.filter(|stated| audiofile::is_short(secs, *stated))?;
    Some(format!("is damaged or not complete. {APP_NAME} added the {} that it could read. The file says that it has {}. The original did not change.", length(secs), length(stated)))
}

/// "3 min 14 s", "1 h 2 min"
fn length(secs: f64) -> String {
    let s = secs.round() as u64;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

fn copy_failed(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::StorageFull => "does not fit on the disk. Make some room, then add it again.".into(),
        _ => audiofile::unreadable(e),
    }
}

/// Copy `from` to `to` and return the SHA-256 and the size of what was read. A file that has
/// more than `bytes` grew, so the rest of it is not read. Reading a file that is only in the
/// cloud makes the sync service download it.
fn copy(from: &Path, to: &Path, bytes: u64) -> std::io::Result<(String, u64)> {
    let mut source = std::fs::File::open(from)?.take(bytes + 1);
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

/// The meeting of this job goes to the Trash. The answer has the names that its file had.
pub fn forget(dir: &Path, job_id: &str) -> std::io::Result<Vec<Seen>> {
    let list = List { dir };
    // Most meetings are not from a file. Do not wait for an add that runs.
    if list.show().for_job(job_id).is_none() {
        return Ok(vec![]);
    }
    let _alone = (hold(), list.lock());
    let mut ledger = list.read()?;
    let Some(entry) = ledger.entries.iter_mut().find(|e| e.id() == job_id && !e.is_forgotten()) else { return Ok(vec![]) };
    let mut names = entry.stamps.clone();
    names.push(Seen { name: entry.name.clone(), stamp: entry.stamps.first().map_or(Stamp { bytes: 0, modified_ms: 0 }, |s| s.stamp) });
    entry.forget_name();
    list.save(&ledger)?;
    Ok(names)
}

fn has_ffmpeg() -> bool {
    minutes_core::ffmpeg::resolve_launchable_ffmpeg().is_ok()
}

fn queue(entry: &Entry) -> std::io::Result<String> {
    let mode = if entry.note { CaptureMode::QuickThought } else { CaptureMode::Meeting };
    let job = job(entry.id(), mode, entry.title.as_deref(), &entry.audio, entry.recorded_at)?;
    jobs::write_job(&job)?;
    if entry.title.is_none() {
        processing::mark_untitled(&job.id);
    }
    Ok(job.id)
}

/// The job record. Core's `enqueue_capture_job` makes the same one, but with an id that
/// nobody knows before the job is in the queue. A crash after it would leave a job that the
/// list does not know.
pub fn job(id: &str, mode: CaptureMode, title: Option<&str>, audio: &Path, recorded_at: DateTime<Local>) -> serde_json::Result<jobs::ProcessingJob> {
    // No finish time: the views would show it as the moment of Stop.
    //
    // An empty event, and never none: with none, core asks the calendar for the time in the
    // file. That time can be a guess, and with folders the event decides which Claude account
    // reads the meeting (placement.rs, D107).
    let mut job = serde_json::from_value(serde_json::json!({
        "id": id,
        "mode": mode,
        "content_type": mode.content_type(),
        "title": title,
        "audio_path": audio,
        "state": JobState::Queued,
        "stage": JobState::Queued.default_stage(),
        "created_at": Local::now(),
        "recording_started_at": recorded_at,
        "calendar_event": crate::calendar_lookup::no_event(),
        "template_slug": crate::extras::summary_template_slug(),
    }))?;
    crate::hinttitle::settle_new(&mut job, &crate::corecfg::load());
    Ok(job)
}

/// The job has the name of its audio file as its id. Core changes the path of the audio when
/// the job is complete, and never the id.
fn job_with_audio(audio: &Path) -> Option<String> {
    jobs::load_job(audio.file_stem()?.to_str()?).map(|j| j.id)
}

/// The job `job_id` with the meeting that it made. None when the user deleted the meeting.
pub fn first(job_id: &str) -> Option<First> {
    let job = jobs::load_job(job_id)?;
    let path = job.output_path.and_then(|p| crate::forget::found(&p).or_else(|| Some(crate::moves::follow(Path::new(&p))))).filter(|p| p.is_file()).map(|p| p.display().to_string());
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

/// Put a damaged list right, and say so. The caller holds `hold()`. Without a list Margin does
/// not know which files of the phone folder it has, so the phone folder goes off first. When
/// the user turns it on again, it asks about the files that are there.
pub fn mend_list() {
    let desk = desk();
    // Nearly always. It needs no lock.
    if desk.list().read().is_ok() {
        return;
    }
    let _alone = desk.list().lock();
    let body = match desk.list().mend(false) {
        Health::Good => return,
        Health::Unreadable(error) => return tracing::warn!(%error, "cannot read the list of added recordings"),
        Health::Restored => "The list of added recordings was damaged. Margin uses its copy of the list now. Nothing is lost.",
        Health::Lost => {
            let off = crate::inbox::turn_off_after_a_loss();
            // An empty list and a phone folder that is on would add every file again.
            if off.is_err() || matches!(desk.list().mend(true), Health::Unreadable(_)) {
                return;
            }
            concat!("The list of added recordings was damaged, so ", app_name!(), " started a new one. Your meetings are not changed. Adding a recording again can make a second meeting. If the phone folder was on, it is off now: turn it on again in Settings → Phone recordings.")
        }
    };
    tracing::warn!(body, "the list of added recordings was damaged");
    tell("The list of added recordings was damaged", body);
}

/// A message in the window, and a notification for when the window is closed.
pub fn tell(title: &str, body: &str) {
    events::emit("error-toast", body);
    events::notify(events::Notice { title: title.into(), body: body.into(), meeting: None, call_app: None, job: None, calendar: None });
}

/// Add files that the user chose or dropped.
pub fn add_all(sources: &[PathBuf]) -> Vec<Outcome> {
    let _one_at_a_time = hold();
    mend_list();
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
            Outcome::Added { job_id, note, missing, .. } => tracing::info!(id = %job_id, note, in_part = missing.is_some(), "recording added"),
            Outcome::Duplicate { .. } => tracing::info!("recording was there already"),
            Outcome::Refused { reason, .. } | Outcome::NotNow { reason, .. } => tracing::info!(%reason, "recording not added"),
        }
    }
}

/// At launch, before the job watcher starts. The watcher starts the worker.
pub fn recover() {
    let _one_at_a_time = hold();
    mend_list();
    let desk = desk();
    let lost: Vec<Entry> = desk.ledger().entries.into_iter().filter(|e| desk.lost_its_job(e)).collect();
    if desk.recover() {
        tracing::info!("finished adding a recording that the last Quit cut");
    }
    let names: Vec<_> = lost.iter().filter(|e| !desk.lost_its_job(e)).map(|e| format!("“{}”", e.name)).collect();
    if !names.is_empty() {
        tell("A recording is transcribed again", &format!("{APP_NAME} could not read its record of {}, so it transcribes the recording again. The sound is not changed.", names.join(", ")));
    }
}

#[cfg(test)]
#[path = "added_tests.rs"]
mod tests;
