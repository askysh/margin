//! A record of facts for each job: why a transcript took the time it took (issue #30,
//! DECISIONS.md D98).
//!
//! Core's job record has `started_at` and `finished_at` only. This record is Margin's own.
//! It has one JSON file for each job, in `state/job-facts/<job id>.json`, with mode 0600.
//! It holds the machine and the settings at Start and Stop, the audio per source, what
//! rolling transcription did, and what the worker did: each attempt, each stage with its
//! wall seconds and its seconds asleep, and what core did with the pieces it was offered.
//!
//! It never holds a meeting title, a name of a person, transcript text, a file path or a
//! file name. A test checks this with a job that has a title and paths.
//!
//! Two processes write the same file, and they can write at the same time. Stop queues the
//! job first and writes the Stop facts after (`recorder.rs`). A worker that is busy with an
//! earlier job can pick up the new job in between. So the worker may write a first record
//! before the app writes the Stop facts. Each write is a read, a merge and a write under an
//! exclusive lock on `state/job-facts/.lock`, which both processes take. The app keeps the
//! attempts that are in the file. The worker keeps its own attempts and takes everything
//! else from the file once the file has the Stop facts. Inside the worker, two threads
//! share one mutex: the job callback, and the thread that watches for sleep. A retry
//! starts a new worker, and the app does not write the file then. Reset clears the state
//! folder, so it clears these files too. Core never prunes the job archive, and nothing
//! else prunes these files.
//!
//! Seconds asleep come from two clocks. On macOS, Rust's `Instant` reads
//! `CLOCK_UPTIME_RAW`, which does not count the time that the Mac sleeps (the standard
//! library, `library/std/src/sys/time/unix.rs` in Rust 1.99.1, says so in a comment: "does
//! not increment while the system is asleep"). `SystemTime` is the wall clock, which does
//! count it. A gap between the two is time asleep. On Windows, `Instant` counts time asleep.
//! There the watch looks at itself: it wakes every 5 seconds, so a much longer pause is time in
//! which no program ran (D152). Microsoft does not say if `QueryUnbiasedInterruptTime` stops in
//! Modern Standby, so the watch does not use it.

use crate::fsutil;
use chrono::{DateTime, Local};
use minutes_core::jobs::{JobState, ProcessingJob};
use minutes_core::transcript_checkpoint::{CheckpointSource, CheckpointSpan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const VERSION: u32 = 1;

/// The first 7 characters of the minutes-core commit in `Cargo.lock`. `build.rs` reads the lock.
pub const CORE_COMMIT: &str = env!("MARGIN_CORE_COMMIT");

/// The log target of the two core events that the worker counts.
pub const CHECKPOINT_TARGET: &str = "minutes_core::transcript_checkpoint";

/// Core's log text for the pieces it was offered and accepted, and for one it did not take.
const OFFERED_EVENT: &str = "meeting transcription with checkpoint spans";
const REJECTED_EVENT: &str = "ignoring checkpoint span; that range is transcribed again";

/// The names of the fields of those two events.
const FIELD_OFFERED: &str = "offered";
const FIELD_ACCEPTED: &str = "accepted";
const FIELD_COVERED: &str = "covered_secs";
const FIELD_AUDIO: &str = "audio_secs";
const FIELD_REASON: &str = "reason";

/// Core's reason text for a refused piece (`accepted_spans` in `transcript_checkpoint.rs`),
/// and the fixed name that the facts keep for it. The text is free text of core. The facts
/// keep the name only, so a job's facts stay the same when core rewords a reason. The text
/// that no entry has is "other". A test reads the pinned source and fails when core adds,
/// removes or rewords a reason.
const REJECT_REASONS: &[(&str, &str)] = &[
    ("empty range", "range"),
    ("ends after the audio", "range"),
    ("overlaps an earlier span", "overlap"),
    ("different transcription settings or decode hints (title/context/calendar/vocabulary)", "settings_or_hints"),
    ("audio differs", "audio_differs"),
    ("span edges are not decode-group boundaries", "not_group_boundary"),
];

/// The name that the facts keep for core's reason text.
fn reject_reason_name(text: &str) -> &'static str {
    REJECT_REASONS.iter().find(|(known, _)| *known == text).map_or("other", |(_, name)| name)
}

/// The sample rate of the recording and its stems.
const SAMPLE_RATE: f64 = 16_000.0;

/// Time asleep that is shorter than this is jitter of the clocks, not sleep.
const SLEEP_THRESHOLD_SECS: f64 = 2.0;
/// How often the worker compares the two clocks.
const SLEEP_CHECK_EVERY: Duration = Duration::from_secs(5);
/// Windows: a pause of the watch that is longer than this is sleep. A computer that is only
/// busy wakes a thread much sooner.
const SLEEP_PAUSE: Duration = Duration::from_secs(30);

/// The word for the computer in the texts of this file.
const DEVICE: &str = if cfg!(target_os = "macos") { "Mac" } else { "PC" };

/// Seconds of audio for each source. A meeting in person has `recording` only. A call has
/// all three: the recording, and the voice and system stems.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SourceSecs {
    pub recording: Option<f64>,
    pub voice: Option<f64>,
    pub system: Option<f64>,
}

/// The state of the machine at one moment. `None` where the OS does not say.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Machine {
    /// "ac", "battery" or "ups".
    pub power_source: Option<String>,
    /// "nominal", "fair", "serious" or "critical".
    pub thermal_state: Option<String>,
}

impl Machine {
    pub fn now() -> Machine {
        Machine { power_source: crate::power::power_source(), thermal_state: crate::power::thermal_state() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RecordingFacts {
    pub started_at: Option<String>,
    pub stopped_at: Option<String>,
    /// Audio on disk at Stop.
    pub audio_secs: SourceSecs,
    pub at_start: Machine,
    pub at_stop: Machine,
}

/// What rolling transcription did, from `rolling::Progress` at Stop.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RollingFacts {
    pub on: bool,
    pub pieces: usize,
    pub failed: usize,
    pub redone: usize,
    pub compute_secs: f64,
    /// Audio on disk with no piece yet, at the last update before Stop.
    pub behind_secs: f64,
    /// Audio on disk for the longest source at the last update before Stop.
    pub recorded_secs: f64,
    /// Why rolling transcription stopped before Stop, if it did.
    pub stopped: Option<String>,
    /// Seconds of audio that the pieces handed to core cover, for each source.
    pub covered_secs: SourceSecs,
    /// Seconds of audio in the finished pieces, without the silence that needs no piece.
    pub pieces_secs: f64,
}

/// `speed_with` looks at this many jobs.
const LAST_MEETINGS: usize = 30;
/// Less audio than this says nothing about the speed of the computer.
const SPEED_MIN_SECS: f64 = 120.0;

impl RollingFacts {
    /// Seconds of compute for one second of audio, or `None` when the facts cannot say it.
    /// The time of a failed piece and of a piece that was made twice has no audio beside it.
    fn compute_per_sec(&self) -> Option<f64> {
        (self.pieces_secs >= SPEED_MIN_SECS && self.failed == 0 && self.redone == 0 && self.compute_secs > 0.0).then(|| self.compute_secs / self.pieces_secs)
    }
}

/// What core did with the pieces that the worker offered it. The worker counts these from
/// two core log events.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CheckpointFacts {
    pub offered: u32,
    pub accepted: u32,
    pub rejected: u32,
    pub covered_secs: f64,
    pub audio_secs: f64,
    /// Rejected pieces by core's reason, by Margin's fixed name, for example "settings_or_hints" (`REJECT_REASONS`).
    pub rejected_by_reason: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Stage {
    /// Core's state: "transcribing", "diarizing" and so on.
    pub state: String,
    /// Core's stage text, as the processing view shows it.
    pub stage: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub wall_secs: Option<f64>,
    /// `None` where Margin does not measure sleep.
    pub asleep_secs: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Attempt {
    pub number: u32,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub wall_secs: Option<f64>,
    pub asleep_secs: Option<f64>,
    /// "complete", "needs-review", "failed", or "interrupted" for an attempt that a new one
    /// replaced because its worker ended with no result.
    pub outcome: Option<String>,
    /// A fixed name for the kind of core's error, for example "transcribe.model_not_found".
    /// Never text from the error (`error_kind`).
    pub error_kind: Option<String>,
    pub stages: Vec<Stage>,
    pub checkpoint: CheckpointFacts,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct JobFacts {
    pub version: u32,
    pub job_id: String,
    pub margin_version: String,
    pub core_commit: String,
    pub model: Option<String>,
    pub engine: Option<String>,
    /// "call" or "in-person".
    pub kind: Option<String>,
    /// Windows: the switch "Use the graphics card" at Stop. `None` on a Mac.
    pub graphics_card: Option<bool>,
    pub recording: RecordingFacts,
    pub rolling: RollingFacts,
    pub attempts: Vec<Attempt>,
}

/// What `recorder.rs` gives at Stop.
pub struct StopInput<'a> {
    pub job_id: &'a str,
    pub call: bool,
    pub started_at: DateTime<Local>,
    pub stopped_at: DateTime<Local>,
    pub audio_secs: SourceSecs,
    pub at_start: Machine,
    pub at_stop: Machine,
    pub rolling_on: bool,
    pub progress: Option<&'a crate::rolling::Progress>,
    pub spans: &'a [CheckpointSpan],
    pub model: Option<String>,
    pub engine: Option<String>,
}

impl JobFacts {
    pub fn at_stop(input: StopInput) -> JobFacts {
        let progress = input.progress.cloned().unwrap_or_default();
        JobFacts {
            version: VERSION,
            job_id: input.job_id.to_string(),
            margin_version: env!("CARGO_PKG_VERSION").to_string(),
            core_commit: CORE_COMMIT.to_string(),
            model: input.model.and_then(plain),
            engine: input.engine.and_then(plain),
            kind: Some(if input.call { "call" } else { "in-person" }.to_string()),
            graphics_card: cfg!(windows).then(|| !crate::prefs::load().no_gpu),
            recording: RecordingFacts {
                started_at: Some(input.started_at.to_rfc3339()),
                stopped_at: Some(input.stopped_at.to_rfc3339()),
                audio_secs: input.audio_secs,
                at_start: input.at_start,
                at_stop: input.at_stop,
            },
            rolling: RollingFacts {
                on: input.rolling_on,
                pieces: progress.pieces,
                failed: progress.failed,
                redone: progress.redone,
                compute_secs: progress.compute_secs,
                behind_secs: progress.behind_secs,
                recorded_secs: progress.recorded_secs,
                stopped: progress.stopped.and_then(plain),
                covered_secs: covered_by(input.spans, &progress.silent),
                pieces_secs: progress.covered_secs,
            },
            attempts: Vec::new(),
        }
    }

    /// Seconds of audio that rolling transcription had not covered at Stop, for each
    /// source: the audio on disk minus the covered seconds. A source that was not
    /// recorded stays `None`. Rolling off covers nothing, so all the audio is left.
    pub fn audio_left_at_stop(&self) -> SourceSecs {
        let left = |audio: Option<f64>, covered: Option<f64>| audio.map(|a| (a - covered.unwrap_or(0.0)).max(0.0));
        let (audio, covered) = (&self.recording.audio_secs, &self.rolling.covered_secs);
        SourceSecs {
            recording: left(audio.recording, covered.recording),
            voice: left(audio.voice, covered.voice),
            system: left(audio.system, covered.system),
        }
    }

    /// Seconds that the computer slept during all attempts. `None` where Margin does not
    /// measure it, and for a job that no worker has run yet.
    pub fn asleep_secs(&self) -> Option<f64> {
        let mut total = None;
        for secs in self.attempts.iter().filter_map(|a| a.asleep_secs) {
            *total.get_or_insert(0.0) += secs;
        }
        total
    }

    /// How many attempts before the last one stopped because whisper made no progress.
    fn earlier_stalls(&self) -> usize {
        let before = self.attempts.len().saturating_sub(1);
        self.attempts[..before].iter().filter(|a| a.error_kind.as_deref() == Some(STALLED_KIND)).count()
    }

    /// The facts for a problem report (report.rs, D153), which can go to a public issue. The day
    /// and the time of the meeting are left out, and so is the job id, which is a time. Each text
    /// is one that Margin itself knows. Any other text could hold a name, so it becomes "other".
    fn for_report(&self) -> JobFacts {
        let known = |text: &Option<String>, all: &[&str]| text.as_ref().map(|t| if all.contains(&t.as_str()) { t.clone() } else { "other".to_string() });
        let models: Vec<&str> = crate::corecfg::MODELS.iter().map(|m| m.0).collect();
        let kinds: Vec<&str> = ERROR_KINDS.iter().map(|k| k.1).chain([STALLED_KIND]).collect();
        let states = [JobState::Queued, JobState::Transcribing, JobState::TranscriptOnly, JobState::Diarizing, JobState::Summarizing, JobState::Saving, JobState::NeedsReview, JobState::Complete, JobState::Failed].map(state_name);
        let mut f = self.clone();
        f.job_id = String::new();
        f.recording.started_at = None;
        f.recording.stopped_at = None;
        f.model = known(&f.model, &models);
        f.engine = known(&f.engine, &["whisper", "parakeet", "sherpa"]);
        f.kind = known(&f.kind, &["call", "in-person"]);
        f.rolling.stopped = known(&f.rolling.stopped, crate::rolling::STOP_REASONS);
        for a in &mut f.attempts {
            a.error_kind = known(&a.error_kind, &kinds);
            let mut reasons = BTreeMap::new();
            for (reason, n) in std::mem::take(&mut a.checkpoint.rejected_by_reason) {
                let name = REJECT_REASONS.iter().map(|(_, name)| *name).find(|name| *name == reason).unwrap_or("other");
                *reasons.entry(name.to_string()).or_insert(0) += n;
            }
            a.checkpoint.rejected_by_reason = reasons;
            for s in &mut a.stages {
                s.stage = None;
                if !states.contains(&s.state) {
                    s.state = "other".into();
                }
            }
        }
        f
    }

    /// Plain text lines for "Copy diagnostics". They hold no title, no name and no file
    /// name, because the facts hold none.
    pub fn diagnostics_text(&self) -> String {
        let mut out = Vec::new();
        let text = |v: &Option<String>| v.clone().unwrap_or_else(|| "not known".into());
        let secs = |v: Option<f64>| v.map_or("not known".to_string(), |s| format!("{s:.0} s"));
        out.push(format!("Margin {} with minutes-core {}", self.margin_version, self.core_commit));
        if self.job_id.is_empty() {
            out.push(format!("Kind: {}", text(&self.kind)));
        } else {
            out.push(format!("Job {}: {}", self.job_id, text(&self.kind)));
        }
        out.push(format!("Model {}, engine {}", text(&self.model), text(&self.engine)));
        if let Some(on) = self.graphics_card {
            out.push(format!("Use the graphics card: {}", if on { "on" } else { "off" }));
        }
        let r = &self.recording;
        if r.started_at.is_some() {
            out.push(format!("Recorded {} to {}", text(&r.started_at), text(&r.stopped_at)));
        }
        out.push(format!(
            "Audio at Stop: recording {}, voice {}, system {}",
            secs(r.audio_secs.recording),
            secs(r.audio_secs.voice),
            secs(r.audio_secs.system)
        ));
        out.push(format!(
            "At Start: power {}, thermal {}. At Stop: power {}, thermal {}",
            text(&r.at_start.power_source),
            text(&r.at_start.thermal_state),
            text(&r.at_stop.power_source),
            text(&r.at_stop.thermal_state)
        ));
        let g = &self.rolling;
        out.push(format!(
            "Rolling transcription: {}, {} pieces, {} failed, {} redone, {:.0} s of compute, {:.0} s behind of {:.0} s recorded at Stop{}",
            if g.on { "on" } else { "off" },
            g.pieces,
            g.failed,
            g.redone,
            g.compute_secs,
            g.behind_secs,
            g.recorded_secs,
            g.stopped.as_ref().map_or(String::new(), |why| format!(", stopped: {why}"))
        ));
        if let Some(speed) = g.compute_per_sec() {
            out.push(format!("Speed: {speed:.1} s of compute for 1 s of audio"));
        }
        let left = self.audio_left_at_stop();
        out.push(format!(
            "Audio left at Stop: recording {}, voice {}, system {}",
            secs(left.recording),
            secs(left.voice),
            secs(left.system)
        ));
        out.push(format!("{DEVICE} asleep during the job: {}", secs(self.asleep_secs())));
        for a in &self.attempts {
            let c = &a.checkpoint;
            let mut line = format!(
                "Attempt {}: {}, {} wall, {} asleep. Core was offered {} pieces, took {} and refused {} ({:.0} s covered)",
                a.number,
                a.outcome.as_deref().unwrap_or("not finished"),
                secs(a.wall_secs),
                secs(a.asleep_secs),
                c.offered,
                c.accepted,
                c.rejected,
                c.covered_secs
            );
            for (reason, n) in &c.rejected_by_reason {
                line.push_str(&format!(". {n} refused: {reason}"));
            }
            if let Some(kind) = &a.error_kind {
                line.push_str(&format!(". Error kind: {kind}"));
            }
            out.push(line);
            for s in &a.stages {
                out.push(format!("  {}: {} wall, {} asleep", s.stage.as_deref().unwrap_or(&s.state), secs(s.wall_secs), secs(s.asleep_secs)));
            }
        }
        out.join("\n")
    }
}

/// What the UI gets: the facts, and the two numbers it needs from them.
#[derive(Debug, Clone, Serialize)]
pub struct FactsView {
    #[serde(flatten)]
    pub facts: JobFacts,
    pub audio_left_at_stop: SourceSecs,
    pub asleep_secs: Option<f64>,
    /// Seconds of compute for one second of audio (`RollingFacts::compute_per_sec`).
    pub compute_per_sec: Option<f64>,
}

/// The facts for the UI, or `None` when no file exists.
pub fn view(job_id: &str) -> Option<FactsView> {
    let facts = read(job_id)?;
    Some(FactsView { audio_left_at_stop: facts.audio_left_at_stop(), asleep_secs: facts.asleep_secs(), compute_per_sec: facts.rolling.compute_per_sec(), facts })
}

pub fn diagnostics_text(job_id: &str) -> Option<String> {
    read(job_id).map(|f| f.diagnostics_text())
}

/// The jobs that have facts, the newest first. A job id starts with its time.
fn newest_first(dir: &Path) -> Vec<String> {
    let names = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
    let mut ids: Vec<String> = names.filter_map(|n| n.strip_suffix(".json").map(str::to_string)).filter(|id| safe_id(id)).collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids
}

/// The facts of a job for a problem report.
pub fn report_text(job_id: &str) -> Option<String> {
    read(job_id).map(|f| f.for_report().diagnostics_text())
}

/// How fast this computer was with `model` in the newest of the last meetings that says it.
pub fn speed_with(model: &str) -> Option<f64> {
    speed_in(&dir(), model)
}

fn speed_in(dir: &Path, model: &str) -> Option<f64> {
    let last = newest_first(dir).into_iter().take(LAST_MEETINGS).filter_map(|id| read_in(dir, &id));
    last.filter(|f| f.model.as_deref() == Some(model)).find_map(|f| f.rolling.compute_per_sec())
}

/// True when this failed job must start again by itself: whisper made no progress for the time
/// that core allows, and it is the first time for this job (D152).
pub fn retry_after_stall(job_id: &str, error: Option<&str>) -> bool {
    error.is_some_and(is_stall) && read(job_id).is_some_and(|f| !f.attempts.is_empty() && f.earlier_stalls() == 0)
}

/// The facts of the newest job that wrote the meeting file at `path`.
pub fn view_for_meeting(path: &Path) -> Option<FactsView> {
    view(&crate::processing::job_for(path)?.id)
}

fn dir() -> PathBuf {
    crate::paths::state_dir().join("job-facts")
}

/// A job id is digits and a dash. The UI sends the id, so refuse anything that could name
/// another file.
fn safe_id(job_id: &str) -> bool {
    !job_id.is_empty() && job_id.len() <= 64 && job_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn file_in(dir: &Path, job_id: &str) -> Option<PathBuf> {
    safe_id(job_id).then(|| dir.join(format!("{job_id}.json")))
}

pub fn read(job_id: &str) -> Option<JobFacts> {
    read_in(&dir(), job_id)
}

fn read_in(dir: &Path, job_id: &str) -> Option<JobFacts> {
    serde_json::from_slice(&std::fs::read(file_in(dir, job_id)?).ok()?).ok()
}

/// Write the Stop facts of a job. Only `recorder.rs` calls this, at Stop. A worker may
/// have written attempts already, and they stay. A failure is logged and never stops the job.
pub fn write_at_stop(facts: &JobFacts) {
    if let Err(error) = write_stop_in(&dir(), facts) {
        tracing::warn!(%error, "could not write the job facts");
    }
}

/// Run `f` while this process holds the lock of the facts folder. The lock is for the
/// read, the merge and the write, and nothing else. Facts must never stop a job, so a
/// lock that fails is logged and `f` runs without it.
fn with_dir_lock<T>(dir: &Path, f: impl FnOnce() -> T) -> T {
    let _held = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(".lock")))
        .and_then(|file| file.lock().map(|()| file))
        .map_err(|error| tracing::warn!(%error, "could not lock the job facts"))
        .ok();
    // The lock goes when `_held` drops, after `f`.
    f()
}

/// Facts that have the Stop facts in them. The app sets `recording.stopped_at` at Stop and
/// no one else sets it, so it tells a record from Stop from a blank one that a worker made.
fn has_stop_facts(facts: &JobFacts) -> bool {
    facts.recording.stopped_at.is_some()
}

/// The app's write at Stop: the Stop facts, and the attempts that a faster worker wrote.
fn write_stop_in(dir: &Path, facts: &JobFacts) -> Result<(), String> {
    file_in(dir, &facts.job_id).ok_or("the job id is not a plain id")?;
    with_dir_lock(dir, || {
        let mut merged = facts.clone();
        if let Some(on_disk) = read_in(dir, &facts.job_id) {
            merged.attempts = on_disk.attempts;
        }
        write_in(dir, &merged)
    })
}

/// The worker's write: its own attempts, and the Stop facts from the file when it has them.
/// `facts` takes the merged record, so the next write starts from it.
fn write_worker_in(dir: &Path, facts: &mut JobFacts) -> Result<(), String> {
    file_in(dir, &facts.job_id).ok_or("the job id is not a plain id")?;
    with_dir_lock(dir, || {
        if let Some(mut on_disk) = read_in(dir, &facts.job_id).filter(has_stop_facts) {
            on_disk.attempts = std::mem::take(&mut facts.attempts);
            *facts = on_disk;
        }
        write_in(dir, facts)
    })
}

fn write_in(dir: &Path, facts: &JobFacts) -> Result<(), String> {
    let file = file_in(dir, &facts.job_id).ok_or("the job id is not a plain id")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_vec_pretty(facts).map_err(|e| e.to_string())?;
    fsutil::write_atomic(&file, &json, Some(0o600)).map_err(|e| e.to_string())
}

/// Seconds of audio in a WAV, from its size. The facts keep the seconds and never the path.
pub fn wav_secs(path: &Path) -> Option<f64> {
    let len = std::fs::metadata(path).ok()?.len();
    let (rate, bytes_per_frame) = match hound::WavReader::open(path) {
        Ok(reader) => {
            let spec = reader.spec();
            (spec.sample_rate as f64, spec.channels as f64 * (spec.bits_per_sample as f64 / 8.0))
        }
        Err(_) => (SAMPLE_RATE, 2.0),
    };
    // The header is 44 bytes in the files that Margin and core write.
    Some(len.saturating_sub(44) as f64 / bytes_per_frame / rate)
}

/// The audio of a recording at Stop: the recording, and for a call its two stems.
pub fn audio_secs(wav: &Path, call: bool) -> SourceSecs {
    let stems = if call { minutes_core::capture::stem_paths_for(wav) } else { None };
    SourceSecs {
        recording: wav_secs(wav),
        voice: stems.as_ref().and_then(|s| wav_secs(&s.voice)),
        system: stems.as_ref().and_then(|s| wav_secs(&s.system)),
    }
}

/// The seconds that need no work after Stop, for each source: the pieces, and the audio in
/// which nobody speaks.
fn covered_by(spans: &[CheckpointSpan], silent: &[(CheckpointSource, f64)]) -> SourceSecs {
    let sum = |source: CheckpointSource| {
        let samples: u64 = spans.iter().filter(|s| s.source == source).map(|s| s.end_sample.saturating_sub(s.start_sample)).sum();
        let silence: f64 = silent.iter().filter(|(of, _)| *of == source).map(|(_, secs)| secs).sum();
        let secs = samples as f64 / SAMPLE_RATE + silence;
        (secs > 0.0).then_some(secs)
    };
    SourceSecs { recording: sum(CheckpointSource::Recording), voice: sum(CheckpointSource::Voice), system: sum(CheckpointSource::System) }
}

/// A short text with no path in it, or `None`.
fn plain(text: String) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text.len() <= 160 && !text.contains(['/', '\\'])).then(|| text.to_string())
}

/// The kind of core's error, as a fixed name. Text from an error can hold a title, a name or
/// a path, and "Copy diagnostics" goes into public issues. So the facts keep the name of the
/// kind and never a word of the message. Each entry is the fixed text that an error format
/// starts with (the text before its first `{`, in minutes-core `error.rs` and `jobs.rs`) and
/// the name for it. The first entry that matches wins. Text with no entry is "other". A test
/// builds the real core errors, so it fails if core changes a text.
const ERROR_KINDS: &[(&str, &str)] = &[
    ("Transcription model not found.", "transcribe.model_not_found"),
    ("failed to load whisper model: ", "transcribe.model_load_failed"),
    ("whisper model at ", "transcribe.model_truncated"),
    ("audio file is empty or has zero duration", "transcribe.empty_audio"),
    ("unsupported audio format: ", "transcribe.unsupported_format"),
    ("transcription produced no text (below ", "transcribe.empty_transcript"),
    ("transcription failed: ", "transcribe.failed"),
    ("compressed audio decoder unavailable: ", "transcribe.decoder_unavailable"),
    ("engine '", "transcribe.engine_not_available"),
    ("parakeet binary not found.", "transcribe.parakeet_not_found"),
    ("parakeet transcription failed: ", "transcribe.parakeet_failed"),
    ("native call capture cannot be transcribed: ", "transcribe.native_capture_unusable"),
    ("audio device not found", "capture.device_not_found"),
    ("recording produced empty audio", "capture.empty_recording"),
    ("recording storage is still finishing", "capture.storage_retiring"),
    ("audio I/O error: ", "capture.io"),
    ("output directory does not exist and could not be created: ", "markdown.output_dir"),
    ("failed to serialize frontmatter: ", "markdown.serialization"),
    ("rename refused: ", "markdown.rename_refused"),
    ("file changed on disk between staging and swap", "markdown.concurrent_modification"),
    ("ambiguous document: ", "markdown.ambiguous_section"),
    ("failed to parse config file ", "config.parse"),
    ("I/O error: ", "io"),
    ("transcription worker crashed ", "job.worker_crashed"),
    ("transcription worker panicked: ", "job.worker_panicked"),
    ("Transcript requires manual review.", "job.needs_review"),
];

/// Core's text when it stops a pass that makes no progress (`transcribe.rs`), inside the format
/// of `TranscriptionFailed`. It ends with a hint about the minutes program, which is not the cause.
const STALLED: &str = "transcription failed: transcription stalled: ";
const STALLED_KIND: &str = "transcribe.stalled";

/// Core stopped the pass because it made no progress.
fn is_stall(error: &str) -> bool {
    cause(error).starts_with(STALLED)
}

/// What went wrong, without the words that core puts around it since v0.46: at which step,
/// and where the audio is.
fn cause(error: &str) -> &str {
    let error = error.trim();
    let around = error.starts_with("Processing failed while ").then(|| error.split_once(" Underlying error: ")).flatten();
    around.map_or(error, |(_, cause)| cause.trim())
}

/// The name that the facts keep for core's error text.
fn error_kind(error: &str) -> &'static str {
    if is_stall(error) {
        return STALLED_KIND;
    }
    let error = cause(error);
    ERROR_KINDS.iter().find(|(prefix, _)| error.starts_with(prefix)).map_or("other", |(_, name)| name)
}

/// The reason of a failed job for the window. Core's text can name a command of the minutes
/// program, which a person with Margin does not have.
pub fn plain_error(error: String) -> String {
    match error_kind(&error) {
        "transcribe.model_not_found" | "transcribe.model_truncated" => "The speech model is not on this computer, or its download did not end. The recording is safe. Download the model in Settings → Transcription, then click Try again.".into(),
        STALLED_KIND => format!("The speech model made no progress for a long time, so {} stopped it. The recording is safe. Choose a smaller model in Settings → Transcription, then click Try again.", crate::appname::APP_NAME),
        "markdown.output_dir" => concat!(app_name!(), " can't write to your meetings folder. The recording is safe. Connect the disk of the folder or choose another one in Settings → General, then click Try again.").into(),
        _ if error.contains("minutes setup") => concat!("A speech model that ", app_name!(), " needs is not on this computer. The recording is safe. Download the models in Settings → Transcription, then click Try again.").into(),
        _ => cause(&error).to_string(),
    }
}

fn state_name(state: JobState) -> String {
    serde_json::to_value(state).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| format!("{state:?}").to_lowercase())
}

fn secs_between(from: &str, to: DateTime<Local>) -> Option<f64> {
    let from = DateTime::parse_from_rfc3339(from).ok()?;
    Some((to.signed_duration_since(from).num_milliseconds() as f64 / 1000.0).max(0.0))
}

// Counting what core does with the pieces ---------------------------------------------

/// A tracing layer for the worker. It matches the two core events by target and text and
/// adds them to the counts of the current attempt. Nothing else passes through it.
pub struct CheckpointLayer {
    counts: Arc<Mutex<CheckpointFacts>>,
}

impl CheckpointLayer {
    pub fn new(counts: Arc<Mutex<CheckpointFacts>>) -> Self {
        CheckpointLayer { counts }
    }
}

#[derive(Default)]
struct EventFields {
    message: String,
    reason: Option<String>,
    offered: Option<u64>,
    accepted: Option<u64>,
    covered_secs: Option<f64>,
    audio_secs: Option<f64>,
}

impl tracing::field::Visit for EventFields {
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        match field.name() {
            FIELD_OFFERED => self.offered = Some(value),
            FIELD_ACCEPTED => self.accepted = Some(value),
            _ => {}
        }
    }

    fn record_f64(&mut self, field: &tracing::field::Field, value: f64) {
        match field.name() {
            FIELD_COVERED => self.covered_secs = Some(value),
            FIELD_AUDIO => self.audio_secs = Some(value),
            _ => {}
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == FIELD_REASON {
            self.reason = Some(value.to_string());
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CheckpointLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() != CHECKPOINT_TARGET {
            return;
        }
        let mut fields = EventFields::default();
        event.record(&mut fields);
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        match fields.message.as_str() {
            OFFERED_EVENT => {
                counts.offered += fields.offered.unwrap_or(0) as u32;
                counts.accepted += fields.accepted.unwrap_or(0) as u32;
                counts.covered_secs += fields.covered_secs.unwrap_or(0.0);
                counts.audio_secs += fields.audio_secs.unwrap_or(0.0);
            }
            REJECTED_EVENT => {
                counts.rejected += 1;
                let name = fields.reason.as_deref().map_or("other", reject_reason_name);
                *counts.rejected_by_reason.entry(name.to_string()).or_insert(0) += 1;
            }
            _ => {}
        }
    }
}

/// The counts that the layer and the worker share. One worker process has one.
fn shared_counts() -> Arc<Mutex<CheckpointFacts>> {
    static COUNTS: OnceLock<Arc<Mutex<CheckpointFacts>>> = OnceLock::new();
    COUNTS.get_or_init(Arc::default).clone()
}

/// The layer that `main.rs` adds to the worker's subscriber.
pub fn worker_layer() -> CheckpointLayer {
    CheckpointLayer::new(shared_counts())
}

// The worker's side --------------------------------------------------------------------

/// Compares the wall clock with a clock that does not count the time asleep.
#[derive(Debug, Clone, Copy)]
struct SleepClock {
    wall: f64,
    monotonic: f64,
}

impl SleepClock {
    fn new(wall: f64, monotonic: f64) -> Self {
        SleepClock { wall, monotonic }
    }

    /// Seconds asleep since the last reading, or 0 for a gap under the threshold.
    fn tick(&mut self, wall: f64, monotonic: f64) -> f64 {
        let gap = (wall - self.wall) - (monotonic - self.monotonic);
        *self = SleepClock { wall, monotonic };
        if gap > SLEEP_THRESHOLD_SECS {
            gap
        } else {
            0.0
        }
    }
}

/// Windows: seconds in which the watch did not run. `pause` is the time since it last looked,
/// with a clock that counts sleep.
fn asleep_in(pause: Duration) -> f64 {
    if pause > SLEEP_PAUSE {
        (pause - SLEEP_CHECK_EVERY).as_secs_f64()
    } else {
        0.0
    }
}

fn wall_secs_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// The facts of the job that the worker runs now.
struct Inner {
    dir: PathBuf,
    facts: Option<JobFacts>,
    counts: Arc<Mutex<CheckpointFacts>>,
    model: Option<String>,
    engine: Option<String>,
    measures_sleep: bool,
}

impl Inner {
    fn lock_counts(&self) -> MutexGuard<'_, CheckpointFacts> {
        self.counts.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The job callback of core's worker loop calls this for every update of every job.
    fn update(&mut self, job: &ProcessingJob, now: DateTime<Local>) {
        if self.facts.as_ref().map(|f| f.job_id.as_str()) != Some(job.id.as_str()) {
            self.facts = Some(self.load_or_new(&job.id));
        }
        let state = state_name(job.state);
        let measures_sleep = self.measures_sleep;
        let counts = self.lock_counts().clone();
        let new_attempt = job.state == JobState::Transcribing || !self.facts.as_ref().is_some_and(|f| f.attempts.last().is_some_and(|a| a.outcome.is_none()));
        if new_attempt {
            *self.lock_counts() = CheckpointFacts::default();
        }
        let Some(facts) = self.facts.as_mut() else { return };
        if new_attempt {
            // An attempt with no outcome belongs to a worker that ended with no result.
            if let Some(last) = facts.attempts.last_mut().filter(|a| a.outcome.is_none()) {
                last.outcome = Some("interrupted".into());
            }
            facts.attempts.push(Attempt {
                number: facts.attempts.len() as u32 + 1,
                started_at: now.to_rfc3339(),
                asleep_secs: measures_sleep.then_some(0.0),
                ..Default::default()
            });
        }
        let attempt = facts.attempts.last_mut().expect("an attempt was just made");
        if !new_attempt {
            attempt.checkpoint = counts;
        }
        // Close the stage that ends now, unless the same state only changes its text.
        let continues = attempt.stages.last().is_some_and(|s| s.ended_at.is_none() && s.state == state && !job.state.is_terminal());
        if continues {
            if let Some(stage) = attempt.stages.last_mut() {
                stage.stage = job.stage.clone();
            }
        } else {
            if let Some(open) = attempt.stages.last_mut().filter(|s| s.ended_at.is_none()) {
                open.ended_at = Some(now.to_rfc3339());
                open.wall_secs = secs_between(&open.started_at, now);
            }
            if !job.state.is_terminal() {
                attempt.stages.push(Stage {
                    state: state.clone(),
                    stage: job.stage.clone(),
                    started_at: now.to_rfc3339(),
                    asleep_secs: measures_sleep.then_some(0.0),
                    ..Default::default()
                });
            }
        }
        if job.state.is_terminal() {
            attempt.ended_at = Some(now.to_rfc3339());
            attempt.wall_secs = secs_between(&attempt.started_at, now);
            attempt.outcome = Some(state);
            attempt.error_kind = job.error.as_deref().map(|e| error_kind(e).to_string());
        }
        self.write();
    }

    fn load_or_new(&self, job_id: &str) -> JobFacts {
        read_in(&self.dir, job_id).unwrap_or_else(|| JobFacts {
            // No facts from Stop: a job from the developer CLI, or from an older Margin.
            version: VERSION,
            job_id: job_id.to_string(),
            margin_version: env!("CARGO_PKG_VERSION").to_string(),
            core_commit: CORE_COMMIT.to_string(),
            model: self.model.clone(),
            engine: self.engine.clone(),
            ..Default::default()
        })
    }

    /// Time asleep goes to the open attempt and its open stage.
    fn add_asleep(&mut self, secs: f64) {
        let Some(attempt) = self.facts.as_mut().and_then(|f| f.attempts.last_mut()).filter(|a| a.outcome.is_none()) else { return };
        *attempt.asleep_secs.get_or_insert(0.0) += secs;
        if let Some(stage) = attempt.stages.last_mut().filter(|s| s.ended_at.is_none()) {
            *stage.asleep_secs.get_or_insert(0.0) += secs;
        }
        self.write();
    }

    fn write(&mut self) {
        let counts = self.lock_counts().clone();
        let Some(facts) = self.facts.as_mut() else { return };
        if let Some(open) = facts.attempts.last_mut().filter(|a| a.outcome.is_none()) {
            open.checkpoint = counts;
        }
        if let Err(error) = write_worker_in(&self.dir, facts) {
            tracing::warn!(%error, "could not write the job facts");
        }
    }
}

/// The worker's part of the facts. `processing::run_worker_mode` makes one.
pub struct Worker {
    inner: Arc<Mutex<Inner>>,
    stop: Arc<AtomicBool>,
    watch: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(model: Option<String>, engine: Option<String>) -> Worker {
        let measures_sleep = cfg!(any(target_os = "macos", windows));
        let inner = Arc::new(Mutex::new(Inner {
            dir: dir(),
            facts: None,
            counts: shared_counts(),
            model: model.and_then(plain),
            engine: engine.and_then(plain),
            measures_sleep,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let watch = measures_sleep.then(|| spawn_sleep_watch(inner.clone(), stop.clone())).flatten();
        Worker { inner, stop, watch }
    }

    pub fn update(&self, job: &ProcessingJob) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).update(job, Local::now());
    }

    /// Stop the sleep watch before the worker exits, so no write is cut short.
    pub fn finish(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.watch.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

fn spawn_sleep_watch(inner: Arc<Mutex<Inner>>, stop: Arc<AtomicBool>) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("margin-sleep-watch".into())
        .spawn(move || {
            let base = Instant::now();
            let mut clock = SleepClock::new(wall_secs_now(), 0.0);
            let mut looked = base;
            while !stop.load(Ordering::SeqCst) {
                std::thread::park_timeout(SLEEP_CHECK_EVERY);
                let asleep = if cfg!(windows) { asleep_in(looked.elapsed()) } else { clock.tick(wall_secs_now(), base.elapsed().as_secs_f64()) };
                looked = Instant::now();
                if asleep > 0.0 && !stop.load(Ordering::SeqCst) {
                    tracing::info!(asleep_secs = asleep, "the computer was asleep while a job ran");
                    inner.lock().unwrap_or_else(|e| e.into_inner()).add_asleep(asleep);
                }
            }
        })
        .map_err(|error| tracing::warn!(%error, "could not start the sleep watch"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-jobfacts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn job(json: serde_json::Value) -> ProcessingJob {
        let mut base = serde_json::json!({
            "id": "20261129100000000-1", "mode": "meeting", "content_type": "meeting", "title": null,
            "audio_path": "/a/b.wav", "state": "queued", "created_at": "2026-11-29T10:00:00+05:30"
        });
        base.as_object_mut().unwrap().extend(json.as_object().unwrap().clone());
        serde_json::from_value(base).expect("a job record as core writes it")
    }

    fn inner(dir: &Path) -> Inner {
        Inner { dir: dir.to_path_buf(), facts: None, counts: Arc::default(), model: Some("small".into()), engine: Some("whisper".into()), measures_sleep: true }
    }

    fn at(minutes: i64) -> DateTime<Local> {
        DateTime::parse_from_rfc3339("2026-11-29T10:00:00+00:00").unwrap().with_timezone(&Local) + chrono::Duration::minutes(minutes)
    }

    fn input<'a>(spans: &'a [CheckpointSpan], progress: Option<&'a crate::rolling::Progress>) -> StopInput<'a> {
        StopInput {
            job_id: "20261129100000000-1",
            call: true,
            started_at: at(0),
            stopped_at: at(60),
            audio_secs: SourceSecs { recording: Some(3600.0), voice: Some(3600.0), system: Some(3590.0) },
            at_start: Machine { power_source: Some("ac".into()), thermal_state: Some("nominal".into()) },
            at_stop: Machine { power_source: Some("battery".into()), thermal_state: Some("fair".into()) },
            rolling_on: true,
            progress,
            spans,
            model: Some("small".into()),
            engine: Some("whisper".into()),
        }
    }

    fn span(source: CheckpointSource, from_secs: u64, to_secs: u64) -> CheckpointSpan {
        CheckpointSpan {
            source,
            start_sample: from_secs * 16_000,
            end_sample: to_secs * 16_000,
            settings: "s".into(),
            pcm_sha256: "h".into(),
            lines: vec!["[0:00] some text that must not be copied".into()],
            segments: vec![],
            sherpa_fell_back_to_whisper: false,
        }
    }

    #[test]
    fn the_facts_hold_no_title_path_or_name_even_when_the_job_has_them() {
        let dir = temp_dir("private");
        let mut w = inner(&dir);
        write_in(&dir, &JobFacts::at_stop(input(&[], None))).unwrap();
        let title = "Quarterly Plan With Asha";
        let path = "/Users/someone/Meetings/Quarterly Plan With Asha.md";
        let queued = job(serde_json::json!({ "title": title, "output_path": path, "audio_path": "/Users/someone/audio/call.wav" }));
        w.update(&queued, at(61));
        let running = job(serde_json::json!({ "state": "transcribing", "title": title, "output_path": path }));
        w.update(&running, at(62));
        let failed = job(serde_json::json!({
            "state": "failed", "title": title, "output_path": path,
            "error": format!("could not write {path}"), "finished_at": "2026-11-29T11:10:00+05:30"
        }));
        w.update(&failed, at(70));
        let json = std::fs::read_to_string(dir.join("20261129100000000-1.json")).unwrap();
        for secret in ["Quarterly", "Asha", "/Users", "Meetings", ".md", ".wav", "call.wav", "some text that must not be copied"] {
            assert!(!json.contains(secret), "{secret} is in the facts: {json}");
        }
        let facts = read_in(&dir, "20261129100000000-1").unwrap();
        assert_eq!(facts.attempts.last().unwrap().outcome.as_deref(), Some("failed"));
        assert_eq!(facts.attempts.last().unwrap().error_kind.as_deref(), Some("other"), "the error text is not kept");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("20261129100000000-1.json")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// The two texts that core puts around the error of a job (`transcription_failure_message`
    /// and `enrichment_failure_message`). The test `core_still_says_it_this_way` checks them.
    fn as_core_says_it(cause: &str) -> [String; 2] {
        [
            format!("Processing failed while transcribing the captured audio. Capture completed and the audio is preserved at /a/b.wav; no Markdown transcript was saved yet. Underlying error: {cause}"),
            format!("Processing failed while generating the summary. Capture and transcription completed; the initial transcript-only Markdown was written to /a/b.md and the captured audio remains at /a/b.wav. Underlying error: {cause}"),
        ]
    }

    #[test]
    fn core_still_says_it_this_way() {
        let jobs = crate::coresrc::core_source("jobs.rs");
        for text in [
            "Processing failed while transcribing the captured audio. Capture completed and the audio is preserved at {}; {}. Underlying error: {}",
            "Processing failed while {}. Capture and transcription completed; the initial transcript-only Markdown was written to {} and the captured audio remains at {}. Underlying error: {}",
        ] {
            assert!(jobs.contains(text), "core's jobs.rs has no {text:?}. Check `cause`.");
        }
    }

    #[test]
    fn an_error_gets_a_fixed_name_from_its_kind() {
        use minutes_core::error::{CaptureError, ConfigError, MarkdownError, MinutesError, TranscribeError};
        let io = || std::io::Error::other("detail");
        let cases: Vec<(MinutesError, &str)> = vec![
            (TranscribeError::ModelNotFound("Run: setup /a/b".into()).into(), "transcribe.model_not_found"),
            (TranscribeError::ModelLoadError("x".into()).into(), "transcribe.model_load_failed"),
            (
                TranscribeError::ModelTruncated { path: "/a/m.bin".into(), model_name: "small".into(), actual_mb: 1.0, expected_min_mb: 400.0 }.into(),
                "transcribe.model_truncated",
            ),
            (TranscribeError::EmptyAudio.into(), "transcribe.empty_audio"),
            (TranscribeError::UnsupportedFormat("xyz".into()).into(), "transcribe.unsupported_format"),
            (TranscribeError::EmptyTranscript(5).into(), "transcribe.empty_transcript"),
            (TranscribeError::TranscriptionFailed("Quarterly".into()).into(), "transcribe.failed"),
            (TranscribeError::CompressedDecoderUnavailable("x".into()).into(), "transcribe.decoder_unavailable"),
            (TranscribeError::EngineNotAvailable("parakeet".into()).into(), "transcribe.engine_not_available"),
            (TranscribeError::ParakeetNotFound.into(), "transcribe.parakeet_not_found"),
            (TranscribeError::ParakeetFailed("x".into()).into(), "transcribe.parakeet_failed"),
            (TranscribeError::NativeCaptureStemMixUnavailable { reason: "x".into() }.into(), "transcribe.native_capture_unusable"),
            (TranscribeError::Io(io()).into(), "io"),
            (CaptureError::DeviceNotFound.into(), "capture.device_not_found"),
            (CaptureError::EmptyRecording.into(), "capture.empty_recording"),
            (CaptureError::StorageRetiring.into(), "capture.storage_retiring"),
            (CaptureError::Io(io()).into(), "capture.io"),
            (MarkdownError::OutputDirError("/a".into()).into(), "markdown.output_dir"),
            (MarkdownError::SerializationError("x".into()).into(), "markdown.serialization"),
            (MarkdownError::RenameRefused("x".into()).into(), "markdown.rename_refused"),
            (MarkdownError::ConcurrentModification.into(), "markdown.concurrent_modification"),
            (MarkdownError::AmbiguousSection { name: "Notes".into(), count: 2 }.into(), "markdown.ambiguous_section"),
            (MarkdownError::Io(io()).into(), "io"),
            (ConfigError::ParseError("/a/config.toml".into(), "x".into()).into(), "config.parse"),
            (MinutesError::Io(io()), "io"),
        ];
        for (err, name) in cases {
            assert_eq!(error_kind(&err.to_string()), name, "for the error: {err}");
            for wrapped in as_core_says_it(&err.to_string()) {
                assert_eq!(error_kind(&wrapped), name, "{wrapped}");
                assert_eq!(plain_error(wrapped), plain_error(err.to_string()));
            }
        }
        // The fixed texts of `jobs.rs`.
        let crashed = "transcription worker crashed 4 times without producing output; left as Failed for manual retry";
        assert_eq!(error_kind(crashed), "job.worker_crashed");
        assert_eq!(error_kind("transcription worker panicked: index out of bounds"), "job.worker_panicked");
        assert_eq!(error_kind("Transcript requires manual review."), "job.needs_review");
    }

    #[test]
    fn an_error_text_with_a_title_or_a_path_gives_no_text_of_it() {
        // A title with no slash and no extension, in any case, is not in the name.
        for text in ["could not summarize Quarterly Plan Review", "QUARTERLY PLAN REVIEW went wrong", "failed to read /a/b", "failed on C:\\a\\b", "bad audio in a.wav", ""] {
            assert_eq!(error_kind(text), "other", "{text}");
        }
        // A known kind with a title in the variable part gives the name only.
        let kind = error_kind("transcription failed: could not read Quarterly Plan Review");
        assert_eq!(kind, "transcribe.failed");
        assert!(!kind.contains("Quarterly"));
        // Every name is plain text of Margin's own: lowercase words, dots and underscores.
        for (_, name) in ERROR_KINDS.iter().chain([("", "other")].iter()) {
            assert!(name.chars().all(|c| c.is_ascii_lowercase() || c == '.' || c == '_'), "{name}");
        }
    }

    #[test]
    fn a_worker_that_wrote_first_keeps_its_attempts_when_the_app_writes_the_stop_facts() {
        let dir = temp_dir("worker-first");
        let mut w = inner(&dir);
        // The worker picked up the job before Stop wrote its facts: a blank record, one attempt.
        w.update(&job(serde_json::json!({ "state": "transcribing" })), at(1));
        let blank = read_in(&dir, "20261129100000000-1").unwrap();
        assert!(!has_stop_facts(&blank) && blank.attempts.len() == 1);
        write_stop_in(&dir, &JobFacts::at_stop(input(&[], None))).unwrap();
        let after_app = read_in(&dir, "20261129100000000-1").unwrap();
        assert_eq!(after_app.attempts.len(), 1, "the app kept the attempt");
        assert_eq!(after_app.recording.audio_secs.recording, Some(3600.0));
        // The worker writes again from the copy that it loaded before the app wrote.
        w.update(&job(serde_json::json!({ "state": "complete" })), at(5));
        let facts = read_in(&dir, "20261129100000000-1").unwrap();
        assert_eq!(facts.recording.audio_secs.recording, Some(3600.0));
        assert_eq!(facts.rolling.on, true);
        assert_eq!(facts.kind.as_deref(), Some("call"));
        assert_eq!(facts.attempts.len(), 1);
        assert_eq!(facts.attempts[0].outcome.as_deref(), Some("complete"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_worker_that_starts_after_the_app_wrote_keeps_the_stop_facts() {
        let dir = temp_dir("app-first");
        write_stop_in(&dir, &JobFacts::at_stop(input(&[], None))).unwrap();
        let mut w = inner(&dir);
        w.update(&job(serde_json::json!({ "state": "transcribing" })), at(61));
        w.update(&job(serde_json::json!({ "state": "complete" })), at(70));
        let facts = read_in(&dir, "20261129100000000-1").unwrap();
        assert_eq!(facts.recording.audio_secs.system, Some(3590.0));
        assert_eq!(facts.recording.at_stop.power_source.as_deref(), Some("battery"));
        assert_eq!(facts.attempts.len(), 1);
        assert_eq!(facts.attempts[0].outcome.as_deref(), Some("complete"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_stop_facts_survive_a_write_from_a_copy_that_was_loaded_before_them() {
        let dir = temp_dir("stale-copy");
        let mut w = inner(&dir);
        // The worker loads a blank record, and holds it while the app writes.
        w.update(&job(serde_json::json!({ "state": "queued" })), at(1));
        w.update(&job(serde_json::json!({ "state": "transcribing" })), at(2));
        write_stop_in(&dir, &JobFacts::at_stop(input(&[span(CheckpointSource::Voice, 0, 60)], None))).unwrap();
        assert!(w.facts.as_ref().is_some_and(|f| !has_stop_facts(f)), "the worker copy is stale");
        // The sleep watch writes from the stale copy.
        w.add_asleep(30.0);
        let facts = read_in(&dir, "20261129100000000-1").unwrap();
        assert!(has_stop_facts(&facts));
        assert_eq!(facts.rolling.covered_secs.voice, Some(60.0));
        assert_eq!(facts.attempts.last().unwrap().asleep_secs, Some(30.0));
        // The worker copy took the merged record, so the next write keeps it too.
        assert!(w.facts.as_ref().is_some_and(has_stop_facts));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_gap_between_the_clocks_is_time_asleep() {
        let mut clock = SleepClock::new(1000.0, 10.0);
        // 600 s on the wall clock and 1 s on the clock that stops asleep.
        assert_eq!(clock.tick(1600.0, 11.0), 599.0);
        // The next reading starts from the last one.
        assert_eq!(clock.tick(1605.0, 16.0), 0.0);
        // Jitter under the threshold is not sleep.
        assert_eq!(clock.tick(1611.0, 20.0), 0.0);
        // A wall clock that was set back is not sleep.
        assert_eq!(clock.tick(1500.0, 25.0), 0.0);
    }

    #[test]
    fn a_long_pause_of_the_watch_is_time_asleep_on_windows() {
        assert_eq!(asleep_in(Duration::from_secs(5)), 0.0);
        // A busy computer is late, but not by this much.
        assert_eq!(asleep_in(Duration::from_secs(30)), 0.0);
        assert_eq!(asleep_in(Duration::from_secs(3605)), 3600.0);
    }

    #[test]
    fn the_speed_needs_enough_audio_and_no_piece_made_twice() {
        let r = RollingFacts { compute_secs: 3642.0, pieces_secs: 1007.0, ..Default::default() };
        assert!((r.compute_per_sec().unwrap() - 3.617).abs() < 0.001);
        assert_eq!(RollingFacts { pieces_secs: 60.0, ..r.clone() }.compute_per_sec(), None);
        assert_eq!(RollingFacts { redone: 1, ..r.clone() }.compute_per_sec(), None);
        assert_eq!(RollingFacts { failed: 1, ..r }.compute_per_sec(), None);
    }

    #[test]
    fn the_speed_of_a_model_comes_from_the_newest_meeting_with_that_model() {
        let dir = temp_dir("speed");
        for (id, model, compute_secs) in [("20261101-1", "small", 100.0), ("20261102-1", "large-v3-turbo", 600.0), ("20261103-1", "large-v3-turbo", 720.0)] {
            let rolling = RollingFacts { pieces_secs: 200.0, compute_secs, ..Default::default() };
            write_in(&dir, &JobFacts { job_id: id.into(), model: Some(model.into()), rolling, ..Default::default() }).unwrap();
        }
        assert_eq!(newest_first(&dir)[0], "20261103-1");
        assert_eq!(speed_in(&dir, "large-v3-turbo"), Some(3.6));
        assert_eq!(speed_in(&dir, "small"), Some(0.5));
        assert_eq!(speed_in(&dir, "base"), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_stall_has_its_own_name_and_does_not_ask_for_a_download() {
        // As core writes it: the words around the cause, and a hint with "minutes setup".
        let error = "Processing failed while transcribing the captured audio. Capture completed and the audio is preserved at /a/b.wav; no Markdown transcript was saved yet. Underlying error: transcription failed: transcription stalled: whisper made no decoding progress for 1200s (pass aborted after 1300s). Try a smaller model or ensure Silero VAD is installed: minutes setup";
        assert_eq!(error_kind(error), STALLED_KIND);
        let plain = plain_error(error.into());
        assert!(plain.contains("smaller model") && !plain.contains("not on this computer") && !plain.contains("/a/"), "{plain}");
        assert!(crate::coresrc::core_source("transcribe.rs").contains("transcription stalled: whisper made no decoding progress"), "core has another text for a stall. Check STALLED.");
        assert_eq!(error_kind("transcription failed: something else"), "transcribe.failed");
    }

    #[test]
    fn only_the_stalls_before_the_last_attempt_count() {
        let ended = |kind: Option<&str>| Attempt { error_kind: kind.map(str::to_string), ..Default::default() };
        let facts = |attempts| JobFacts { attempts, ..Default::default() };
        // The worker writes the kind a moment after core writes the failed job.
        assert_eq!(facts(vec![ended(None)]).earlier_stalls(), 0);
        assert_eq!(facts(vec![ended(Some(STALLED_KIND))]).earlier_stalls(), 0);
        assert_eq!(facts(vec![ended(Some("other")), ended(Some(STALLED_KIND))]).earlier_stalls(), 0);
        assert_eq!(facts(vec![ended(Some(STALLED_KIND)), ended(None)]).earlier_stalls(), 1);
    }

    #[test]
    fn asleep_seconds_go_to_the_open_attempt_and_stage() {
        let dir = temp_dir("asleep");
        let mut w = inner(&dir);
        w.update(&job(serde_json::json!({ "state": "transcribing", "stage": "Transcribing meeting" })), at(1));
        w.add_asleep(599.0);
        w.update(&job(serde_json::json!({ "state": "diarizing", "stage": "Separating speakers" })), at(15));
        w.add_asleep(30.0);
        w.update(&job(serde_json::json!({ "state": "complete" })), at(20));
        // Sleep after the end of the attempt is not counted.
        w.add_asleep(100.0);
        let facts = read_in(&dir, "20261129100000000-1").unwrap();
        let a = &facts.attempts[0];
        assert_eq!(a.outcome.as_deref(), Some("complete"));
        assert_eq!(a.asleep_secs, Some(629.0));
        assert_eq!(a.stages.len(), 2);
        assert_eq!((a.stages[0].state.as_str(), a.stages[0].asleep_secs, a.stages[0].wall_secs), ("transcribing", Some(599.0), Some(840.0)));
        assert_eq!((a.stages[1].state.as_str(), a.stages[1].asleep_secs, a.stages[1].wall_secs), ("diarizing", Some(30.0), Some(300.0)));
        assert_eq!(a.wall_secs, Some(1140.0));
        assert_eq!(facts.asleep_secs(), Some(629.0));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_retry_is_a_new_attempt_and_an_attempt_with_no_result_is_interrupted() {
        let dir = temp_dir("retry");
        let mut w = inner(&dir);
        w.update(&job(serde_json::json!({ "state": "transcribing" })), at(1));
        // A new worker process: the first worker ended with no result.
        let mut later = inner(&dir);
        later.update(&job(serde_json::json!({ "state": "transcribing" })), at(30));
        later.update(&job(serde_json::json!({ "state": "needs-review" })), at(40));
        let facts = read_in(&dir, "20261129100000000-1").unwrap();
        assert_eq!(facts.attempts.len(), 2);
        assert_eq!(facts.attempts[0].outcome.as_deref(), Some("interrupted"));
        assert_eq!((facts.attempts[1].number, facts.attempts[1].outcome.as_deref()), (2, Some("needs-review")));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_layer_counts_what_core_reports_about_the_pieces() {
        let counts: Arc<Mutex<CheckpointFacts>> = Arc::default();
        let subscriber = tracing_subscriber::registry().with(CheckpointLayer::new(counts.clone()));
        tracing::subscriber::with_default(subscriber, || {
            // The same target and fields as core's `transcript_checkpoint.rs`.
            tracing::info!(target: "minutes_core::transcript_checkpoint", offered = 20usize, accepted = 18usize, covered_secs = 2160.0f64, audio_secs = 2400.0f64, "meeting transcription with checkpoint spans");
            tracing::info!(target: "minutes_core::transcript_checkpoint", offered = 10usize, accepted = 10usize, covered_secs = 1200.0f64, audio_secs = 1300.0f64, "meeting transcription with checkpoint spans");
            tracing::warn!(target: "minutes_core::transcript_checkpoint", source = ?CheckpointSource::Voice, start_sample = 1u64, end_sample = 2u64, reason = "different transcription settings or decode hints (title/context/calendar/vocabulary)", "ignoring checkpoint span; that range is transcribed again");
            tracing::warn!(target: "minutes_core::transcript_checkpoint", source = ?CheckpointSource::Voice, start_sample = 3u64, end_sample = 4u64, reason = "different transcription settings or decode hints (title/context/calendar/vocabulary)", "ignoring checkpoint span; that range is transcribed again");
            tracing::warn!(target: "minutes_core::transcript_checkpoint", source = ?CheckpointSource::System, start_sample = 3u64, end_sample = 4u64, reason = "audio differs", "ignoring checkpoint span; that range is transcribed again");
            // Other events are not counted.
            tracing::info!(target: "minutes_core::transcript_checkpoint", "some other event");
            tracing::info!(target: "somewhere_else", offered = 99usize, "meeting transcription with checkpoint spans");
        });
        let c = counts.lock().unwrap().clone();
        assert_eq!((c.offered, c.accepted, c.rejected), (30, 28, 3));
        assert_eq!((c.covered_secs, c.audio_secs), (3360.0, 3700.0));
        assert_eq!(c.rejected_by_reason.get("settings_or_hints"), Some(&2));
        assert_eq!(c.rejected_by_reason.get("audio_differs"), Some(&1));
    }

    #[test]
    fn the_worker_keeps_the_counts_of_each_attempt() {
        let dir = temp_dir("counts");
        let mut w = inner(&dir);
        w.update(&job(serde_json::json!({ "state": "transcribing" })), at(1));
        *w.counts.lock().unwrap() = CheckpointFacts { offered: 5, accepted: 4, rejected: 1, ..Default::default() };
        w.update(&job(serde_json::json!({ "state": "complete" })), at(2));
        w.update(&job(serde_json::json!({ "state": "transcribing" })), at(3));
        let facts = read_in(&dir, "20261129100000000-1").unwrap();
        assert_eq!(facts.attempts[0].checkpoint.offered, 5);
        assert_eq!(facts.attempts[1].checkpoint.offered, 0);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn audio_left_at_stop_is_the_audio_minus_what_the_pieces_cover() {
        let progress = crate::rolling::Progress { pieces: 3, behind_secs: 400.0, recorded_secs: 3600.0, stopped: Some("a piece crashed the transcriber".into()), silent: vec![(CheckpointSource::System, 600.0)], ..Default::default() };
        let spans = [span(CheckpointSource::Voice, 0, 120), span(CheckpointSource::Voice, 120, 3000), span(CheckpointSource::System, 600, 3600)];
        let facts = JobFacts::at_stop(input(&spans, Some(&progress)));
        assert_eq!(facts.rolling.covered_secs, SourceSecs { recording: None, voice: Some(3000.0), system: Some(3600.0) });
        // The system stem is shorter than the voice stem, and covered fully: nothing left, not a negative.
        assert_eq!(facts.audio_left_at_stop(), SourceSecs { recording: Some(3600.0), voice: Some(600.0), system: Some(0.0) });
        // Rolling off: all the audio is left. A source that was not recorded stays None.
        let mut off = JobFacts::at_stop(StopInput { rolling_on: false, call: false, audio_secs: SourceSecs { recording: Some(900.0), ..Default::default() }, ..input(&[], None) });
        off.rolling.on = false;
        assert_eq!(off.audio_left_at_stop(), SourceSecs { recording: Some(900.0), voice: None, system: None });
        assert_eq!(facts.rolling.stopped.as_deref(), Some("a piece crashed the transcriber"));
    }

    #[test]
    fn the_diagnostics_text_has_no_title_or_file_name() {
        let dir = temp_dir("text");
        let mut w = inner(&dir);
        let title = "Board Review With Meera";
        let path = "/Users/someone/Meetings/Board Review With Meera.md";
        write_in(&dir, &JobFacts::at_stop(input(&[span(CheckpointSource::Voice, 0, 60)], None))).unwrap();
        w.update(&job(serde_json::json!({ "state": "transcribing", "title": title, "output_path": path })), at(61));
        w.add_asleep(120.0);
        w.update(&job(serde_json::json!({ "state": "complete", "title": title, "output_path": path })), at(70));
        let text = read_in(&dir, "20261129100000000-1").unwrap().diagnostics_text();
        for secret in ["Board", "Meera", "/Users", ".md", ".wav"] {
            assert!(!text.contains(secret), "{secret} is in: {text}");
        }
        assert!(text.contains(&format!("Margin {} with minutes-core {CORE_COMMIT}", env!("CARGO_PKG_VERSION"))), "{text}");
        assert!(text.contains("Audio left at Stop: recording 3600 s, voice 3540 s, system 3590 s"), "{text}");
        assert!(text.contains(&format!("{DEVICE} asleep during the job: 120 s")), "{text}");
        assert!(text.contains("Attempt 1: complete"), "{text}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// A report can go to a public issue. Every free text of the facts holds a name here.
    #[test]
    fn a_report_has_no_time_and_no_text_that_margin_does_not_know() {
        let bad = || Some("Meera".to_string());
        let facts = JobFacts {
            job_id: "20261129100000000-1".into(),
            model: bad(),
            engine: bad(),
            kind: bad(),
            recording: RecordingFacts { started_at: Some("2026-11-29T10:00:00+05:30".into()), stopped_at: Some("2026-11-29T11:00:00+05:30".into()), ..Default::default() },
            rolling: RollingFacts { stopped: bad(), ..Default::default() },
            attempts: vec![Attempt {
                started_at: "2026-11-29T11:00:00+05:30".into(),
                error_kind: bad(),
                stages: vec![Stage { state: "transcribing".into(), stage: bad(), started_at: "2026-11-29T11:00:00+05:30".into(), ..Default::default() }, Stage { state: "Meera".into(), ..Default::default() }],
                checkpoint: CheckpointFacts { rejected_by_reason: BTreeMap::from([("Meera".to_string(), 2), ("overlap".to_string(), 1)]), ..Default::default() },
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = facts.for_report().diagnostics_text();
        for secret in ["Meera", "2026", "20261129", "10:00", "05:30"] {
            assert!(!text.contains(secret), "{secret} is in: {text}");
        }
        assert!(text.contains("transcribing") && text.contains("1 refused: overlap") && text.contains("2 refused: other"), "{text}");
        // What Margin knows stays.
        let mut known = JobFacts { model: Some("small".into()), ..Default::default() };
        known.rolling.stopped = Some("the model file is gone".into());
        known.attempts = vec![Attempt { error_kind: Some(STALLED_KIND.into()), ..Default::default() }];
        let text = known.for_report().diagnostics_text();
        assert!(["Model small", "the model file is gone", STALLED_KIND].iter().all(|t| text.contains(t)), "{text}");
    }

    #[test]
    fn facts_from_an_older_version_still_read() {
        let minimal: JobFacts = serde_json::from_str(r#"{ "job_id": "j1" }"#).unwrap();
        assert_eq!(minimal.job_id, "j1");
        assert!(minimal.attempts.is_empty() && !minimal.rolling.on);
        let older: JobFacts = serde_json::from_str(
            r#"{ "version": 1, "job_id": "j2", "recording": { "audio_secs": { "recording": 60.0 } },
                 "attempts": [ { "number": 1, "started_at": "2026-11-29T10:00:00+05:30", "stages": [ { "state": "transcribing" } ] } ],
                 "a_field_from_a_newer_version": true }"#,
        )
        .unwrap();
        assert_eq!(older.recording.audio_secs.recording, Some(60.0));
        assert_eq!(older.attempts[0].stages[0].state, "transcribing");
        assert_eq!(older.audio_left_at_stop().recording, Some(60.0));
        assert_eq!(older.asleep_secs(), None);
    }

    #[test]
    fn a_job_id_cannot_name_another_file() {
        let dir = temp_dir("id");
        assert!(file_in(&dir, "20261129100000000-1").is_some());
        for bad in ["", "../x", "a/b", "a\\b", "..", "a.json"] {
            assert!(file_in(&dir, bad).is_none(), "{bad}");
        }
        assert!(read_in(&dir, "../x").is_none());
        assert!(write_in(&dir, &JobFacts { job_id: "../x".into(), ..Default::default() }).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    /// The ref (tag or rev) of the minutes-core lines in `Cargo.toml` is the ref in the lock,
    /// and `CORE_COMMIT` is the start of the lock's commit.
    #[test]
    fn the_core_pin_in_cargo_toml_matches_the_lock() {
        let refs: Vec<String> = include_str!("../Cargo.toml")
            .lines()
            .filter(|l| l.starts_with("minutes-core = "))
            .map(|l| {
                let at = l.find("tag = \"").map(|i| i + 7).or_else(|| l.find("rev = \"").map(|i| i + 7)).expect("tag or rev on a minutes-core line");
                l[at..].split('"').next().unwrap().to_string()
            })
            .collect();
        assert!(refs.len() >= 2, "expected the minutes-core lines of both dependency tables, got {refs:?}");
        assert!(refs.iter().all(|r| r == &refs[0]), "the minutes-core lines of Cargo.toml disagree: {refs:?}");
        let lock = include_str!("../Cargo.lock");
        let entry = lock.split("[[package]]").find(|b| b.lines().any(|l| l == "name = \"minutes-core\"")).expect("minutes-core in Cargo.lock");
        let source = entry.lines().find_map(|l| l.strip_prefix("source = \"")?.strip_suffix('"')).expect("source of minutes-core in Cargo.lock");
        let (spec, sha) = source.rsplit_once('#').expect("a commit in the lock's source");
        let pinned = spec.rsplit_once(['=']).expect("a tag or rev in the lock's source").1;
        assert_eq!(refs[0], pinned, "Cargo.toml and Cargo.lock pin different minutes-core refs");
        assert_eq!(CORE_COMMIT, &sha[..7]);
        assert_eq!(CORE_COMMIT.len(), 7);
    }

    /// The two events that the layer counts are still in core's source with the same module,
    /// message and fields, and every reason text is known. If core renames a text, the counts
    /// go to zero without a sound, so this test is the alarm.
    #[test]
    fn core_still_logs_the_events_and_reasons_that_the_layer_counts() {
        let source = crate::coresrc::core_source("transcript_checkpoint.rs");
        let squash = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = squash(&source);
        // The log target is the module path of the file. Core sets no `target:` of its own.
        assert_eq!(CHECKPOINT_TARGET, "minutes_core::transcript_checkpoint");
        assert!(squash(&crate::coresrc::core_source("lib.rs")).contains("pub mod transcript_checkpoint;"), "core's module is not transcript_checkpoint any more");
        assert!(!["!(target:", "!( target:"].iter().any(|t| text.contains(t)), "core sets a log target in transcript_checkpoint.rs. Check CHECKPOINT_TARGET.");
        // The call that holds `message`, from its macro to the message text.
        let call = |macro_name: &str, message: &str| {
            let end = text.find(&format!("\"{message}\"")).unwrap_or_else(|| panic!("core no longer logs \"{message}\". Check the layer in jobfacts.rs."));
            let start = text[..end].rfind(macro_name).unwrap_or_else(|| panic!("the message \"{message}\" is not in a {macro_name} call"));
            text[start..end].to_string()
        };
        let has_field = |call: &str, name: &str| call.contains(&format!("{name} =")) || call.contains(&format!("{name},"));
        let offered = call("tracing::info!(", OFFERED_EVENT);
        for field in [FIELD_OFFERED, FIELD_ACCEPTED, FIELD_COVERED, FIELD_AUDIO] {
            assert!(has_field(&offered, field), "core's \"{OFFERED_EVENT}\" has no field `{field}`: {offered}");
        }
        let rejected = call("tracing::warn!(", REJECTED_EVENT);
        assert!(has_field(&rejected, FIELD_REASON), "core's \"{REJECTED_EVENT}\" has no field `{FIELD_REASON}`: {rejected}");
        // The reasons: the texts of `Some("...")` between `let reason = if` and `match reason`.
        let from = text.find("let reason = if").expect("core has no `let reason = if` in accepted_spans any more");
        let block = &text[from..from + text[from..].find("match reason").expect("`match reason` in accepted_spans")];
        let in_core: std::collections::BTreeSet<&str> = block.split("Some(\"").skip(1).map(|rest| &rest[..rest.find("\")").unwrap()]).collect();
        let known: std::collections::BTreeSet<&str> = REJECT_REASONS.iter().map(|(text, _)| *text).collect();
        assert_eq!(in_core, known, "core's checkpoint rejection reasons changed. Update REJECT_REASONS and src/facts.ts.");
        for (reason, name) in REJECT_REASONS {
            assert_eq!(reject_reason_name(reason), *name);
        }
        assert_eq!(reject_reason_name("something new"), "other");
    }

    /// Each fixed text of `ERROR_KINDS` is in core's source: the ones named `job.*` in
    /// `jobs.rs`, the others in `error.rs`.
    #[test]
    fn the_error_kinds_are_texts_that_core_has() {
        let error = crate::coresrc::core_source("error.rs");
        let jobs = crate::coresrc::core_source("jobs.rs");
        for (prefix, name) in ERROR_KINDS {
            let (file, source) = if name.starts_with("job.") { ("jobs.rs", &jobs) } else { ("error.rs", &error) };
            assert!(source.contains(prefix), "core's {file} has no text that starts with {prefix:?} (for {name}). Check ERROR_KINDS.");
        }
    }

    #[test]
    fn seconds_of_audio_come_from_the_wav_size() {
        let dir = temp_dir("wav");
        let file = dir.join("a.wav");
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(&file, spec).unwrap();
        for _ in 0..(16_000 * 3) {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        assert_eq!(wav_secs(&file), Some(3.0));
        assert_eq!(wav_secs(&dir.join("missing.wav")), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn an_error_says_what_to_click_in_margin() {
        for error in ["transcription failed: model not found: run `minutes setup --model base`", "Run: minutes setup --diarization"] {
            let plain = plain_error(error.into());
            assert!(plain.contains("Settings → Transcription") && !plain.contains("minutes setup"), "{plain}");
        }
        assert_eq!(plain_error("some other error".into()), "some other error");
        for wrapped in as_core_says_it("some other error") {
            assert_eq!(plain_error(wrapped), "some other error");
        }
        let gone = minutes_core::error::MarkdownError::OutputDirError("/a".into()).to_string();
        for wrapped in as_core_says_it(&gone) {
            assert!(plain_error(wrapped).contains("Connect the disk of the folder"));
        }
    }
}
