//! Rolling transcription (DECISIONS.md "Rolling transcription", docs/research/live-transcription.md).
//!
//! While a meeting records, a background thread transcribes each source: the mic and call
//! stems for a call, the recording itself in person. Core's `SpanPlanner` listens to each
//! source and says where a decode group ends that no later audio can change. That is a piece:
//! at most about 30 s of speech (DECISIONS.md D114). The first piece waits for about two
//! minutes of audio, so that the person has time to type a title.
//! Each piece goes through core's `transcript_checkpoint::SpanTranscriber`, which uses the
//! same chunking, model and settings as the final pass. One transcriber serves the whole
//! meeting, both sources, so the model loads once. The thread owns it, and drops it when it
//! ends, or earlier when the processing worker wants the model. Two file locks make sure
//! that the app and the worker never hold it at the same time (modellock.rs).
//! The final pass plans the same groups, so its words are the words of the pieces. Core
//! accepts a piece only then.
//! At Stop, the finished pieces go to the job as a transcript checkpoint, and core
//! transcribes only what they don't cover, usually the last minute or two. Core checks
//! every piece against the final audio and settings, and transcribes again any range whose
//! piece does not match. The checkpoint also has the plan of each source, so the final pass
//! does not listen to the whole recording again to find its groups (D145).
//!
//! The span's settings fingerprint includes the decode hints. The title at the moment
//! the first piece starts makes the hints, and they hold for the whole meeting: a title
//! typed or changed after that never changes them (DECISIONS.md D96). Until the first
//! piece starts, the title can change, and the recorder tells the session each time
//! (`Session::set_title`). `Session::finish` reports the title that the hints came from,
//! because the job must be queued with it. A Settings change during the meeting still makes the earlier
//! pieces useless at Stop. The thread then transcribes them again from the stem file,
//! with the settings that the final pass will use (D60).
//!
//! With the calendar on, core's final pass also looks up the calendar event at the time
//! that the recording started, and the event adds its title and attendees to the hints. The
//! worker makes its hints the same way, with the same start time (`start`'s `started_at`
//! is the one that the recorder gives the job). `calendar_lookup.rs` reads the calendar once and
//! chooses the event. `Session::finish` reports it, and the job must be queued with it, so the
//! final pass has the same event and does no lookup (D105). The lookup runs a helper for up
//! to 3 s, so it runs only on the worker thread, in `fix_title` and `refresh`. Start, capture
//! and Stop never make hints.
//!
//! The thread only reads the growing capture files and never blocks the capture. It runs
//! at utility priority. A failed piece is dropped (the final pass covers that range).
//!
//! The thread can fall behind, because Whisper can need more than one second of compute
//! for each second of stem audio. It does not stop for that (D95). The backlog stays in
//! the stem file. The thread keeps only the audio that the planner still needs, and reads a
//! piece from the file when it is its turn. The
//! thread makes the oldest piece first until Stop. It stops early only for a real
//! failure: the model file is gone, a piece panics, or 3 pieces fail in a row. The
//! reason goes into `Progress::stopped`.
//!
//! `Progress::behind_secs` and `recorded_secs` say how far behind it is. Nobody measured
//! yet how much this shortens the wait after Stop in a real call (D95).
//!
//! `margin --dev rolling <wav> [segment-secs] [out.md]` is the research prototype that
//! measured this design. It is kept below `Session`.

use crate::growing::Growing;
use crate::{corecfg, events, prefs};
use minutes_core::calendar::CalendarEvent;
use minutes_core::config::Config;
use minutes_core::transcribe::DecodeHints;
use minutes_core::transcript_checkpoint::{CheckpointSource, CheckpointSpan, KeptPlan, PlannedSpan, SpanPlanner, SpanTranscriber, TranscriptCheckpoint};
use chrono::{DateTime, Local};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// The first piece fixes the title for the decode hints (D96), so it waits for this much audio.
const FIRST_PIECE_SECS: usize = 120;
/// The planner gets at most this much audio in one go, so that Stop does not wait for it.
const PLAN_STEP: u64 = 60 * SR as u64;
/// One piece has no more speech than this, and neither has the audio that the planner holds back. The
/// planner gathers 30 s of speech, and it looks at the chunk after that, which has 45 s at most.
const MOST_SPEECH: u64 = 90 * SR as u64;
/// How often an idle thread reads the growing files.
const READ_EVERY: Duration = Duration::from_secs(2);
/// An idle thread tells the UI about a changed value at most this often.
const IDLE_EMIT_EVERY: Duration = Duration::from_secs(30);
/// This many failed pieces in a row mean that something is wrong, and the thread stops.
const MAX_FAILURES_IN_A_ROW: u32 = 3;
/// Why the thread can stop. A problem report shows only these (jobfacts.rs).
pub const STOP_REASONS: &[&str] = &[MODEL_GONE, PIECE_CRASHED, PIECES_FAILED];
const MODEL_GONE: &str = "the model file is gone";
const PIECE_CRASHED: &str = "a piece crashed the transcriber";
const PIECES_FAILED: &str = "3 pieces failed in a row";
/// Stop waits this long for the piece that is being transcribed, which is one decode group.
/// The worker cannot load the model before that piece ends (modellock.rs), so waiting for it
/// costs no time. After the limit, Stop saves the job without the piece, and the thread adds
/// the piece to the job when it ends (`Late`, DECISIONS.md D146).
pub const STOP_WAIT: Duration = Duration::from_secs(20);
/// A piece that ends later than this after Stop does not go to the job. The worker waits for the
/// model a little longer than this (modellock.rs), and after that it writes the same file.
const LATE_LIMIT: Duration = Duration::from_secs(20 * 60);

/// The Settings switch "Transcribe during the meeting". On by default, for every model.
pub fn pref() -> bool {
    !prefs::load().no_rolling_transcription
}

pub fn set_pref(on: bool) -> Result<(), String> {
    let mut p = prefs::load();
    p.no_rolling_transcription = !on;
    prefs::save(&p)
}

/// What happened during one meeting, for the log and the UI.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Progress {
    pub pieces: usize,
    pub failed: usize,
    pub covered_secs: f64,
    pub compute_secs: f64,
    /// Pieces transcribed again because the settings changed after them.
    pub redone: usize,
    /// Why the thread stopped early, if it did.
    pub stopped: Option<String>,
    /// The largest backlog of any source, in seconds of audio, at the last update. It is
    /// audio on disk that has no piece yet, without the audio in which surely nobody speaks.
    pub behind_secs: f64,
    /// Audio on disk for the longest source, in seconds, at the last update.
    pub recorded_secs: f64,
    /// True while a piece is ready and the processing worker has the model, so rolling
    /// transcription waits for it (D114).
    pub waiting: bool,
    /// The seconds of each source in which nobody speaks. They need no piece.
    #[serde(skip)]
    pub silent: Vec<(CheckpointSource, f64)>,
}

/// What `Session::finish` hands over.
pub struct Finished {
    /// The pieces done and the plans of the sources, or `None` when there are none of both.
    pub checkpoint: Option<TranscriptCheckpoint>,
    pub progress: Progress,
    /// The title that the decode hints of the pieces came from. The outer `None` means that
    /// no piece is done, so no title is fixed. The inner value is the title at the moment
    /// the first piece started, and it can be `None`: no title then. The job must use it,
    /// because core takes the pieces only with the same hints (D96).
    pub hints_title: Option<Option<String>>,
    /// The calendar event that the decode hints of the pieces came from. Like `hints_title`, it
    /// is `None` when no piece is done, and else the job must use it (D105).
    pub event: Option<CalendarEvent>,
    /// The piece that still runs, if Stop goes on without it.
    pub late: Option<Late>,
}

/// A piece that runs longer than Stop waits. The thread keeps the model until the piece is in
/// the checkpoint of the job. The worker reads that file after it has the model, so it never
/// transcribes the piece again. When this value drops without a job, the piece is dropped too.
pub struct Late(Sender<JobFiles>);

impl Late {
    /// Call it as soon as the job is queued: the worker waits until the thread knows the job.
    pub fn goes_to(self, job_id: &str) {
        let files = JobFiles { job: minutes_core::jobs::job_path(job_id), checkpoint: minutes_core::jobs::job_checkpoint_path(job_id) };
        // The send fails only when the thread is gone, and then no piece runs.
        let _ = self.0.send(files);
    }
}

/// The two files of a queued job that `Late` needs.
struct JobFiles {
    job: PathBuf,
    checkpoint: PathBuf,
}

#[derive(Default)]
struct Shared {
    done: Vec<Done>,
    /// The plan of each source until now.
    plans: Vec<KeptPlan>,
    progress: Progress,
    /// The title now, as the recorder last told the session. The worker reads it once,
    /// when it starts the first piece.
    title: Option<String>,
    /// The title that the hints were made from. Set once, when the first piece starts.
    fixed_title: Option<Option<String>>,
    /// The calendar event that the current hints were made from.
    event: Option<CalendarEvent>,
    /// Set when Stop goes on while a piece runs: when that was, and where the job comes from.
    late: Option<(Instant, Receiver<JobFiles>)>,
}

impl Shared {
    fn checkpoint(&self) -> TranscriptCheckpoint {
        TranscriptCheckpoint { spans: self.done.iter().map(|d| d.span.clone()).collect(), plans: self.plans.clone(), ..Default::default() }
    }
}

/// A finished piece, with the inputs that made it. A piece whose inputs are not the
/// latest ones is transcribed again.
struct Done {
    span: CheckpointSpan,
    inputs: Inputs,
}

/// What a piece's settings fingerprint depends on: the transcription settings and the
/// decode hints. The hints come from the fixed title and from the config.
#[derive(Clone, PartialEq)]
struct Inputs {
    settings: String,
    hints: DecodeHints,
}

/// One meeting's rolling transcription.
pub struct Session {
    stop: Arc<AtomicBool>,
    /// True while the thread transcribes a piece.
    busy: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    handle: Option<JoinHandle<()>>,
}

/// Start transcribing `wav` (and its stems, for a call) while it records. `None` when
/// rolling transcription is off or the model isn't installed. `title` is the title at
/// Start. It is the first value for `Session::set_title`. The decode hints come from the
/// title when the first piece starts, and they never change after that.
///
/// `started_at` is the time that the recorder later gives the job as `recording_started_at`.
/// `calendar` gives the event that the hints come from (calendar_lookup.rs). This function
/// makes no hints and reads no calendar. The worker thread does, because that can take some
/// seconds.
pub fn start(call: bool, wav: &Path, title: Option<String>, started_at: DateTime<Local>, calendar: Arc<crate::calendar_lookup::Lookup>) -> Option<Session> {
    // The worker transcribes with this same config (processing.rs changes only the
    // summary engine), so the pieces match the final pass.
    let cfg = corecfg::load();
    if !pref() {
        tracing::info!("rolling transcription off: \"Transcribe during the meeting\" is off in Settings");
        return None;
    }
    if !model_path(&cfg).exists() {
        tracing::info!(model = %cfg.transcription.model, "rolling transcription off: the model is not installed yet");
        return None;
    }
    let sources = if call {
        let Some(stems) = minutes_core::capture::stem_paths_for(wav) else {
            tracing::info!("rolling transcription off: core gives no stem paths for this recording");
            return None;
        };
        vec![(CheckpointSource::Voice, stems.voice), (CheckpointSource::System, stems.system)]
    } else {
        vec![(CheckpointSource::Recording, wav.to_path_buf())]
    };
    let stop = Arc::new(AtomicBool::new(false));
    let shared: Arc<Mutex<Shared>> = Arc::new(Mutex::new(Shared { title, ..Default::default() }));
    let worker = Worker::new(cfg, first_piece_samples(), sources, real_env(calendar), started_at, stop.clone(), shared.clone());
    tracing::info!(model = %worker.cfg.transcription.model, call, "rolling transcription on");
    Session::spawn(worker, stop, shared)
}

impl Session {
    fn spawn(worker: Worker, stop: Arc<AtomicBool>, shared: Arc<Mutex<Shared>>) -> Option<Session> {
        let busy = worker.busy.clone();
        let handle = std::thread::Builder::new()
            .name("margin-rolling".into())
            .spawn(move || {
                lower_priority();
                worker.run();
            })
            .map_err(|error| tracing::warn!(%error, "could not start rolling transcription"))
            .ok()?;
        Some(Session { stop, busy, shared, handle: Some(handle) })
    }

    /// The thread makes no new piece after this. Stop calls it at the click, before it ends
    /// the capture, so that `finish` waits for one piece at most.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// True while a piece is being transcribed.
    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// A copy of the progress, for the recorder view.
    pub fn progress(&self) -> Progress {
        lock(&self.shared).progress.clone()
    }

    /// Tells the session the title now. The hints use it only until the first piece starts.
    /// After that, the call changes nothing in the pieces.
    pub fn set_title(&self, title: Option<String>) {
        lock(&self.shared).title = title;
    }

    /// Stop after the piece in progress, waiting at most `wait`, and return the pieces
    /// done. A piece still running after `wait` finishes in the background, and `Finished::late`
    /// brings it to the job. The thread keeps the model until that piece ends, and the job's
    /// worker waits for it (modellock.rs).
    pub fn finish(mut self, wait: Duration) -> Finished {
        self.stop.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + wait;
        let mut running = false;
        if let Some(handle) = self.handle.take() {
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            running = !handle.is_finished();
            if !running {
                let _ = handle.join();
            }
        }
        let mut shared = lock(&self.shared);
        // Under the same lock as the pieces: a piece is in this checkpoint, or the thread sees
        // `late` after it.
        let late = (running && self.busy()).then(|| {
            let (send, receive) = channel();
            shared.late = Some((Instant::now(), receive));
            Late(send)
        });
        tracing::info!(progress = ?shared.progress, late = late.is_some(), "rolling transcription finished");
        let checkpoint = shared.checkpoint();
        // The late piece has the same hints, so the job must have them too.
        let has_pieces = !checkpoint.spans.is_empty() || late.is_some();
        Finished {
            checkpoint: (!checkpoint.is_empty()).then_some(checkpoint),
            progress: shared.progress.clone(),
            hints_title: shared.fixed_title.clone().filter(|_| has_pieces),
            event: shared.event.clone().filter(|_| has_pieces),
            late,
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// A piece that panicked can poison the lock. The data is still good.
fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// Debug builds can start earlier (scripts/e2e plays a 40 s call).
fn first_piece_samples() -> usize {
    let secs = cfg!(debug_assertions)
        .then(|| std::env::var("MARGIN_ROLLING_PIECE_SECS").ok()?.parse::<usize>().ok())
        .flatten()
        .filter(|s| *s >= 4)
        .unwrap_or(FIRST_PIECE_SECS);
    secs * SR
}

fn model_path(cfg: &Config) -> PathBuf {
    model_file(&cfg.transcription.model)
}

fn model_file(name: &str) -> PathBuf {
    crate::paths::models_dir().join(format!("ggml-{name}.bin"))
}

/// When the files that the decode hints and the settings come from last changed: the
/// config file, the vocabulary file and the speech detection model, which can arrive during a
/// meeting. Reading them every 2 s would cost more.
type Stamp = [Option<SystemTime>; 3];

/// Makes pieces for one meeting with fixed settings and hints. It may hold the model, so
/// the worker drops it as soon as the inputs change and when its thread ends.
trait PieceTranscriber: Send {
    fn transcribe(&mut self, samples: &[f32], start: u64, source: CheckpointSource) -> Result<CheckpointSpan, String>;
}

/// Core's `SpanTranscriber`. It loads one Whisper context when the first piece comes, and
/// releases it when this value drops.
struct CoreTranscriber {
    inner: Option<SpanTranscriber>,
}

impl PieceTranscriber for CoreTranscriber {
    fn transcribe(&mut self, samples: &[f32], start: u64, source: CheckpointSource) -> Result<CheckpointSpan, String> {
        let inner = self.inner.as_mut().ok_or("the transcriber is released")?;
        inner.transcribe_span(samples, start, source).map_err(|e| e.to_string())
    }
}

impl Drop for CoreTranscriber {
    fn drop(&mut self) {
        // Drop the model first, then say so: the log shows the order against the job's own load.
        self.inner.take();
        tracing::info!("rolling transcription released the model");
    }
}

/// What the worker needs from the machine. A test gives it fakes, so that no test reads
/// the owner's config, vocabulary or models folder, or runs Whisper.
struct Env {
    /// The right to hold the model, or `None` while the processing worker has it or wants it
    /// (modellock.rs).
    claim_model: Box<dyn Fn() -> Option<crate::modellock::Hold> + Send>,
    /// True while the processing worker waits for the model or has it.
    model_wanted: Box<dyn Fn() -> bool + Send>,
    stamp: Box<dyn Fn() -> Stamp + Send>,
    load_config: Box<dyn Fn() -> Config + Send>,
    model_ready: Box<dyn Fn(&Config) -> bool + Send>,
    /// The decode hints of a queued meeting with this title (the fixed title, never a later
    /// one) and this recording start time, and the calendar event that they come from. A
    /// calendar lookup may run inside, so the worker thread calls it and no other thread does.
    hints: Box<dyn Fn(Option<&str>, DateTime<Local>, &Config) -> (DecodeHints, CalendarEvent) + Send>,
    /// Makes a transcriber for these settings and hints.
    new_transcriber: Box<dyn Fn(&Config, &DecodeHints) -> Box<dyn PieceTranscriber> + Send>,
}

fn real_env(calendar: Arc<crate::calendar_lookup::Lookup>) -> Env {
    let vad_model = corecfg::load().transcription.vad_model;
    let modified = |path: PathBuf| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    Env {
        claim_model: Box::new(|| crate::modellock::try_rolling(&crate::paths::state_dir())),
        model_wanted: Box::new(|| crate::modellock::worker_wants(&crate::paths::state_dir())),
        stamp: Box::new(move || [crate::paths::config_path(), minutes_core::vocabulary::default_path(), model_file(&vad_model)].map(modified)),
        load_config: Box::new(corecfg::load),
        model_ready: Box::new(|cfg| model_path(cfg).exists()),
        hints: Box::new(move |title, _, cfg| calendar.hints(title, cfg)),
        new_transcriber: Box::new(|cfg, hints| Box::new(CoreTranscriber { inner: Some(SpanTranscriber::new(cfg, hints)) })),
    }
}

/// The result of one `Worker::step`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// A piece was made, or failed.
    Worked,
    /// Nothing to do until more audio comes.
    Idle,
    /// The thread gave up. `Progress::stopped` has the reason.
    Stopped,
}

/// The next piece to make.
enum Unit {
    /// The next planned piece of source `i`.
    New { i: usize },
    /// Finished piece `at`, again, with the current inputs.
    Again { at: usize },
}

struct Worker {
    cfg: Config,
    /// The recording start time. The hints look up the calendar at this time.
    started_at: DateTime<Local>,
    /// The inputs a piece gets now. `refresh` keeps them in step with the config file.
    inputs: Inputs,
    stamp: Stamp,
    /// The first piece waits until a source has this many samples.
    first_piece: usize,
    sources: Vec<Tail>,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    env: Env,
    /// The transcriber for `inputs`. Made before a piece, and dropped when `inputs` change.
    /// It lives here only, so it ends with the thread.
    transcriber: Option<Box<dyn PieceTranscriber>>,
    /// Held from before the transcriber loads its model until after it is dropped. It is
    /// declared after `transcriber`, so a drop of the worker releases the model first.
    claim: Option<crate::modellock::Hold>,
    busy: Arc<AtomicBool>,
    failures_in_a_row: u32,
    gave_up: bool,
    /// When and with which values the thread last told the UI.
    emitted: Option<(Instant, (f64, f64))>,
}

impl Worker {
    fn new(cfg: Config, first_piece: usize, sources: Vec<(CheckpointSource, PathBuf)>, env: Env, started_at: DateTime<Local>, stop: Arc<AtomicBool>, shared: Arc<Mutex<Shared>>) -> Self {
        // This runs on the thread of Start. The hints may look up the calendar, so they are
        // not made here. No piece is made before `fix_title` makes them on the worker thread.
        let inputs = Inputs { settings: settings_key(&cfg), hints: DecodeHints::default() };
        Self {
            started_at,
            stamp: (env.stamp)(),
            sources: sources.into_iter().map(|(source, path)| Tail::new(source, path, SpanPlanner::new(&cfg))).collect(),
            cfg,
            inputs,
            first_piece,
            stop,
            shared,
            env,
            transcriber: None,
            claim: None,
            busy: Arc::default(),
            failures_in_a_row: 0,
            gave_up: false,
            emitted: None,
        }
    }

    fn run(mut self) {
        while !self.stop.load(Ordering::SeqCst) {
            match self.step() {
                Step::Worked => {}
                Step::Idle => {
                    self.emit_if_changed();
                    self.sleep(READ_EVERY);
                }
                Step::Stopped => break,
            }
        }
        self.keep_plans();
        // The model goes out of memory here, before the thread ends and Stop goes on.
        self.transcriber = None;
        self.give_late_piece();
        self.claim = None;
    }

    /// Adds the piece that Stop did not wait for to the job. The claim is still held, so the
    /// worker has not read the file yet, and nobody else writes it.
    fn give_late_piece(&self) {
        let Some((since, job)) = lock(&self.shared).late.take() else { return };
        let Ok(files) = job.recv() else { return };
        // The person can delete the job in this time. Its text must not come back.
        if self.claim.is_none() || since.elapsed() > LATE_LIMIT || !files.job.exists() {
            tracing::info!("the piece that ran at Stop does not go to the job");
            return;
        }
        let checkpoint = lock(&self.shared).checkpoint();
        match minutes_core::transcript_checkpoint::save_checkpoint_file(&files.checkpoint, &checkpoint) {
            Ok(()) => tracing::info!(pieces = checkpoint.spans.len(), after_secs = since.elapsed().as_secs_f64(), "the piece that ran at Stop is in the job"),
            Err(error) => tracing::warn!(%error, "could not add the piece that ran at Stop to the job; the final pass transcribes it"),
        }
    }

    /// Drops the transcriber, and with it the model, and then the right to hold one.
    fn release_model(&mut self) {
        self.transcriber = None;
        self.claim = None;
    }

    /// The transcriber for the current inputs. It is made the first time a piece needs it.
    fn transcriber(&mut self) -> &mut dyn PieceTranscriber {
        let (env, cfg, inputs) = (&self.env, &self.cfg, &self.inputs);
        self.transcriber.get_or_insert_with(|| (env.new_transcriber)(cfg, &inputs.hints)).as_mut()
    }

    /// One unit of work, or `Idle`. It reads no clock and starts no thread, so a test can
    /// drive it.
    ///
    /// The unit is the oldest one by its start sample, across all sources, and including
    /// the pieces to do again. Oldest first keeps what Stop gets in order: the pieces done
    /// are the earliest audio of each source with no gap, and what is left for the final
    /// pass is the newest audio. It also makes a piece made with old settings and a new
    /// piece compete by their place in the meeting, so a backlog never starves either one.
    fn step(&mut self) -> Step {
        if self.gave_up {
            return Step::Stopped;
        }
        // The processing worker goes first. Give up the model between two pieces.
        if self.claim.is_some() && (self.env.model_wanted)() {
            tracing::info!("rolling transcription gives the model to the processing worker");
            self.release_model();
        }
        self.refresh();
        for tail in &mut self.sources {
            tail.sync();
            tail.plan(&self.stop);
        }
        self.update_extent();
        let Some(unit) = self.next_unit() else { return Step::Idle };
        if !(self.env.model_ready)(&self.cfg) {
            self.give_up(MODEL_GONE);
            return Step::Stopped;
        }
        if self.claim.is_none() {
            self.claim = (self.env.claim_model)();
            // The app says that the last meeting is being transcribed, so it must be true. The
            // lock can also fail, or the thread of an earlier recording can still have it.
            self.set_waiting(self.claim.is_none() && (self.env.model_wanted)());
            if self.claim.is_none() {
                return Step::Idle;
            }
        }
        if matches!(unit, Unit::New { .. }) {
            self.fix_title();
        }
        // Stop can come while the hints look up the calendar.
        if self.stop.load(Ordering::SeqCst) {
            return Step::Idle;
        }
        // Stop can go on without this piece, and then without this thread.
        self.keep_plans();
        self.busy.store(true, Ordering::SeqCst);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match unit {
            Unit::New { i } => self.transcribe_next(i),
            Unit::Again { at } => self.transcribe_again(at),
        }));
        self.busy.store(false, Ordering::SeqCst);
        let Ok(made) = outcome else {
            self.give_up(PIECE_CRASHED);
            return Step::Stopped;
        };
        self.update_extent();
        self.emit();
        if made {
            self.failures_in_a_row = 0;
        } else {
            self.failures_in_a_row += 1;
            if self.failures_in_a_row >= MAX_FAILURES_IN_A_ROW {
                self.give_up(PIECES_FAILED);
                return Step::Stopped;
            }
        }
        Step::Worked
    }

    /// Gives the plans until now to Stop.
    fn keep_plans(&self) {
        lock(&self.shared).plans = self.sources.iter().flat_map(|tail| tail.planner.kept_plans(tail.source)).collect();
    }

    /// The final pass will cut the sources in another way: core has another planner for the
    /// new settings, or the speech detection model is there now. So all pieces are new.
    fn plan_again(&mut self) {
        let same = |tail: &Tail| SpanPlanner::new(&self.cfg).planner_id() == tail.planner.planner_id();
        if self.sources.iter().all(same) {
            return;
        }
        tracing::info!("rolling transcription: the pieces are cut in another way now, so all of them are done again");
        for tail in &mut self.sources {
            tail.start_again(SpanPlanner::new(&self.cfg));
        }
        let mut shared = lock(&self.shared);
        shared.progress.redone += shared.done.len();
        shared.progress.pieces = 0;
        shared.progress.covered_secs = 0.0;
        shared.done.clear();
        shared.plans.clear();
    }

    /// Fixes the title for the hints when the first piece starts, and makes the hints from
    /// it. It does nothing after that. A piece must never get hints from another title.
    fn fix_title(&mut self) {
        let mut shared = lock(&self.shared);
        if shared.fixed_title.is_some() {
            return;
        }
        let title = shared.title.clone();
        shared.fixed_title = Some(title.clone());
        drop(shared);
        let hints = self.make_hints(title.as_deref(), &self.cfg);
        if hints != self.inputs.hints {
            // The old transcriber has the old hints. Release its model first.
            self.transcriber = None;
        }
        self.inputs.hints = hints;
    }

    /// Makes the hints, and keeps the event that they come from for the job.
    fn make_hints(&self, title: Option<&str>, cfg: &Config) -> DecodeHints {
        let (hints, event) = (self.env.hints)(title, self.started_at, cfg);
        lock(&self.shared).event = Some(event);
        hints
    }

    /// The title that the hints come from: the fixed one, or the one now before the first
    /// piece starts.
    fn hints_title(&self) -> Option<String> {
        let shared = lock(&self.shared);
        shared.fixed_title.clone().unwrap_or_else(|| shared.title.clone())
    }

    /// Keeps `inputs` in step with the config file and the vocabulary. The worker loads
    /// them again at Stop, so a piece made with the older config no longer matches
    /// after a Settings change. The hints use the fixed title, never a later one.
    fn refresh(&mut self) {
        let stamp = (self.env.stamp)();
        if stamp == self.stamp {
            return;
        }
        self.stamp = stamp;
        let cfg = (self.env.load_config)();
        // A model that is not on disk yet can't make pieces. Keep the old settings.
        if !(self.env.model_ready)(&cfg) {
            return;
        }
        let inputs = Inputs { settings: settings_key(&cfg), hints: self.make_hints(self.hints_title().as_deref(), &cfg) };
        if inputs != self.inputs {
            tracing::info!(model = %cfg.transcription.model, "rolling transcription: the settings changed; earlier pieces are done again");
            // The old transcriber has the old model. Drop it before a new one loads its own.
            self.transcriber = None;
        }
        self.inputs = inputs;
        self.cfg = cfg;
        self.plan_again();
    }

    /// The oldest piece to make, or `None`.
    fn next_unit(&self) -> Option<Unit> {
        // (start sample, 0 for a new piece and 1 for a piece again, index)
        let shared = lock(&self.shared);
        let started = shared.fixed_title.is_some() || self.sources.iter().any(|t| t.on_disk >= self.first_piece as u64);
        let fresh = self.sources.iter().enumerate().filter(|(_, t)| started && !t.planned.is_empty()).map(|(i, t)| ((t.next_start, 0u8, i), Unit::New { i }));
        let again = shared
            .done
            .iter()
            .enumerate()
            .filter(|(_, d)| d.inputs != self.inputs)
            .map(|(at, d)| ((d.span.start_sample, 1u8, at), Unit::Again { at }));
        fresh.chain(again).min_by_key(|(key, _)| *key).map(|(_, unit)| unit)
    }

    /// Transcribes the next piece of source `i`. False when the piece failed.
    fn transcribe_next(&mut self, i: usize) -> bool {
        let source = self.sources[i].source;
        let (range, samples) = self.sources[i].take();
        let start = range.start;
        let inputs = self.inputs.clone();
        let t = Instant::now();
        let result = samples.and_then(|samples| self.transcriber().transcribe(&samples, start, source));
        let compute = t.elapsed().as_secs_f64();
        let secs = (range.end - start) as f64 / SR as f64;
        let mut shared = lock(&self.shared);
        shared.progress.compute_secs += compute;
        match result {
            Ok(span) => {
                tracing::info!(?source, start_secs = start as f64 / SR as f64, secs, compute, lines = span.lines.len(), "rolling piece done");
                shared.done.push(Done { span, inputs });
                shared.progress.pieces += 1;
                shared.progress.covered_secs += secs;
                true
            }
            Err(error) => {
                tracing::warn!(?source, start_secs = start as f64 / SR as f64, %error, "rolling piece failed; the final pass covers it");
                shared.progress.failed += 1;
                false
            }
        }
    }

    /// Transcribes finished piece `at` again, from its stem file, with the current inputs.
    /// If that fails, the piece is dropped: core would not take it, and the final pass
    /// covers its range. False when it failed.
    fn transcribe_again(&mut self, at: usize) -> bool {
        let (source, start, end) = {
            let shared = lock(&self.shared);
            let span = &shared.done[at].span;
            (span.source, span.start_sample, span.end_sample)
        };
        let inputs = self.inputs.clone();
        let t = Instant::now();
        let samples = self
            .sources
            .iter()
            .find(|tail| tail.source == source)
            .ok_or_else(|| "no such source".to_string())
            .and_then(|tail| tail.read_range(start, end));
        let result = samples.and_then(|samples| self.transcriber().transcribe(&samples, start, source));
        let compute = t.elapsed().as_secs_f64();
        let mut shared = lock(&self.shared);
        shared.progress.compute_secs += compute;
        // Stop can't run in between: it waits for this thread. So `at` is still the piece.
        match result {
            Ok(span) => {
                tracing::info!(?source, start_secs = start as f64 / SR as f64, compute, "rolling piece done again with the new settings");
                shared.done[at] = Done { span, inputs };
                shared.progress.redone += 1;
                true
            }
            Err(error) => {
                tracing::warn!(?source, start_secs = start as f64 / SR as f64, %error, "rolling piece could not be done again; the final pass covers it");
                let gone = shared.done.remove(at);
                shared.progress.pieces -= 1;
                shared.progress.covered_secs -= (gone.span.end_sample - gone.span.start_sample) as f64 / SR as f64;
                shared.progress.failed += 1;
                false
            }
        }
    }

    /// Says in the progress whether a piece waits for the model.
    fn set_waiting(&mut self, waiting: bool) {
        let changed = std::mem::replace(&mut lock(&self.shared).progress.waiting, waiting) != waiting;
        if changed {
            if waiting {
                tracing::info!("rolling transcription waits: the processing worker has the model");
            }
            self.emit();
        }
    }

    /// Writes the backlog and the recorded audio into the progress.
    fn update_extent(&self) {
        let rate = SR as f64;
        let behind = self.sources.iter().map(|t| t.on_disk.saturating_sub(t.next_start + t.quiet_ahead())).max().unwrap_or(0);
        let recorded = self.sources.iter().map(|t| t.on_disk).max().unwrap_or(0);
        let mut shared = lock(&self.shared);
        shared.progress.behind_secs = behind as f64 / rate;
        shared.progress.recorded_secs = recorded as f64 / rate;
        shared.progress.silent = self.sources.iter().map(|t| (t.source, (t.silent + t.quiet_ahead()) as f64 / rate)).collect();
    }

    /// Tells the UI the progress now.
    fn emit(&mut self) {
        let progress = lock(&self.shared).progress.clone();
        self.emitted = Some((Instant::now(), (progress.behind_secs, progress.recorded_secs)));
        events::emit("rolling", &progress);
    }

    /// An idle thread tells the UI when a value changed, at most every 30 s. This is how
    /// the UI sees that the thread has caught up.
    fn emit_if_changed(&mut self) {
        let (behind, recorded) = {
            let shared = lock(&self.shared);
            (shared.progress.behind_secs, shared.progress.recorded_secs)
        };
        let due = match self.emitted {
            None => true,
            Some((at, values)) => values != (behind, recorded) && at.elapsed() >= IDLE_EMIT_EVERY,
        };
        if due {
            self.emit();
        }
    }

    fn give_up(&mut self, reason: &str) {
        tracing::warn!(%reason, "rolling transcription stopped for this meeting");
        self.gave_up = true;
        lock(&self.shared).progress.stopped = Some(reason.to_string());
        self.emit();
    }

    fn sleep(&self, total: Duration) {
        let until = Instant::now() + total;
        while Instant::now() < until && !self.stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// The settings that core's fingerprint sees (`fingerprint_with_strategy` in
/// transcript_checkpoint.rs): the effective engine and `format!("{:?}")` of
/// `config.transcription`. The effective engine can change with no change to the config, for
/// example when a model file appears or goes, so it is part of the key. Core also hashes its
/// own version and the strategy. Both are fixed for one run. A test reads the pinned source
/// and fails when core hashes another input.
fn settings_key(cfg: &Config) -> String {
    format!("{}\0{:?}", minutes_core::transcribe::effective_transcription_engine(cfg), cfg.transcription)
}

/// Windows: below-normal priority for this thread. Whisper's own worker threads keep the
/// normal priority, because Windows does not pass a thread's priority to its children.
#[cfg(windows)]
fn lower_priority() {
    if !crate::win::lower_thread_priority() {
        tracing::debug!("could not lower the rolling thread's priority");
    }
}

/// Utility priority: the capture and the UI always come first.
#[cfg(target_os = "macos")]
fn lower_priority() {
    // SAFETY: sets the calling thread's own QoS class; no pointers are involved.
    let rc = unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
    if rc != 0 {
        tracing::debug!(rc, "could not lower the rolling thread's priority");
    }
}

/// Reads a growing 16 kHz mono 16-bit WAV. The header's sizes aren't final while
/// recording, so it reads the raw data after the `data` chunk id, as recorder.rs does for
/// the live labels. Sample counts are on the stem's clock and grid, and the samples are
/// `s / 32768`, the canonical samples that core reads from the final file.
///
/// The tail gives new audio to the planner of its source. It keeps none itself: a piece is
/// read from the file again when it is its turn, however far behind the thread is.
struct Tail {
    source: CheckpointSource,
    path: PathBuf,
    data_at: Option<u64>,
    /// Samples of sample data in the file now.
    on_disk: u64,
    planner: SpanPlanner,
    /// The samples that the planner has.
    heard: u64,
    /// The planned pieces that are not made yet. The first one has speech.
    planned: VecDeque<PlannedSpan>,
    /// The audio before this sample has a piece, or nobody speaks in it.
    next_start: u64,
    /// The samples before `next_start` in which nobody speaks.
    silent: u64,
    /// The file is not what rolling transcription can read.
    unusable: bool,
    /// The planner stopped. The final pass transcribes the rest of this source.
    planner_failed: bool,
}

impl Tail {
    fn new(source: CheckpointSource, path: PathBuf, planner: SpanPlanner) -> Self {
        Self { source, path, data_at: None, on_disk: 0, planner, heard: 0, planned: VecDeque::new(), next_start: 0, silent: 0, unusable: false, planner_failed: false }
    }

    /// Plans the source from its start again.
    fn start_again(&mut self, planner: SpanPlanner) {
        *self = Self { data_at: self.data_at, on_disk: self.on_disk, unusable: self.unusable, ..Self::new(self.source, std::mem::take(&mut self.path), planner) };
    }

    /// Counts the samples in the file.
    fn sync(&mut self) {
        if self.unusable {
            return;
        }
        let Ok(mut file) = Growing::open(&self.path) else { return };
        if self.data_at.is_none() {
            match wav_data_offset(&mut file) {
                Ok(Some(at)) => self.data_at = Some(at),
                Ok(None) => return, // header not written yet
                Err(reason) => {
                    tracing::info!(source = ?self.source, %reason, "rolling transcription skips this source");
                    self.unusable = true;
                    return;
                }
            }
        }
        self.on_disk = file.len().saturating_sub(self.data_at.unwrap_or(0)) / 2;
    }

    /// Gives the planner the new audio, in steps, until Stop.
    fn plan(&mut self, stop: &AtomicBool) {
        while self.heard < self.on_disk && !self.planner_failed && !stop.load(Ordering::SeqCst) {
            let to = self.on_disk.min(self.heard + PLAN_STEP);
            // A read that fails now can work at the next step.
            let Ok(samples) = self.read_range(self.heard, to) else { return };
            match self.planner.push(self.heard, &samples) {
                Ok(spans) => self.planned.extend(spans),
                Err(error) => {
                    tracing::warn!(source = ?self.source, %error, "rolling transcription can not plan this source any more; the final pass covers the rest");
                    self.planner_failed = true;
                }
            }
            self.heard = to;
            self.skip_silence();
        }
    }

    fn skip_silence(&mut self) {
        while let Some(rest) = self.planned.pop_front_if(|span| !span.has_speech) {
            self.silent += rest.range.end - rest.range.start;
            self.next_start = rest.range.end;
        }
    }

    /// The samples after `next_start` in which surely nobody speaks. The planner waits with a
    /// few words until more speech follows. So on the side that only listens, a long silence
    /// lies behind those words, and it is no work that is left.
    fn quiet_ahead(&self) -> u64 {
        let planned_to = self.planned.back().map_or(self.next_start, |span| span.range.end);
        let held = self.heard.saturating_sub(planned_to);
        let planned = self.planned.iter().map(|span| {
            let length = span.range.end - span.range.start;
            if span.has_speech { length.saturating_sub(MOST_SPEECH) } else { length }
        });
        planned.sum::<u64>() + held.saturating_sub(MOST_SPEECH)
    }

    /// Takes the next planned piece: its samples `[start, end)`, and the audio.
    fn take(&mut self) -> (std::ops::Range<u64>, Result<Vec<f32>, String>) {
        let range = self.planned.pop_front().map_or(self.next_start..self.next_start, |span| span.range);
        self.next_start = range.end;
        self.skip_silence();
        let samples = self.read_range(range.start, range.end);
        (range, samples)
    }

    /// Samples `[start, end)` of the source, in the canonical form.
    fn read_range(&self, start: u64, end: u64) -> Result<Vec<f32>, String> {
        let data_at = self.data_at.ok_or("the file has no sample data yet")?;
        let bytes = ((end - start) * 2) as usize;
        let buf = Growing::open(&self.path).and_then(|mut file| file.read(data_at + start * 2, bytes)).map_err(|e| e.to_string())?;
        if buf.len() < bytes {
            return Err("the file ends before the piece".into());
        }
        Ok(buf.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect())
    }
}

/// The offset of the sample data, `Ok(None)` while the header is incomplete, or an error
/// when the file is not 16 kHz mono 16-bit PCM.
fn wav_data_offset(file: &mut Growing) -> Result<Option<u64>, String> {
    let header = file.read(0, 512).map_err(|e| e.to_string())?;
    let Some(fmt) = header.windows(4).position(|w| w == b"fmt ") else { return Ok(None) };
    let Some(data) = header.windows(4).position(|w| w == b"data") else { return Ok(None) };
    let field = |at: usize, len: usize| header.get(fmt + 8 + at..fmt + 8 + at + len);
    let (Some(format), Some(channels), Some(rate), Some(bits)) = (field(0, 2), field(2, 2), field(4, 4), field(14, 2)) else {
        return Ok(None);
    };
    let format = u16::from_le_bytes([format[0], format[1]]);
    let channels = u16::from_le_bytes([channels[0], channels[1]]);
    let rate = u32::from_le_bytes([rate[0], rate[1], rate[2], rate[3]]);
    let bits = u16::from_le_bytes([bits[0], bits[1]]);
    if (format, channels, rate, bits) != (1, 1, SR as u32, 16) {
        return Err(format!("not 16 kHz mono 16-bit PCM ({format}, {channels} ch, {rate} Hz, {bits} bit)"));
    }
    Ok(Some(data as u64 + 8))
}

// ---------------------------------------------------------------- research prototype

const SR: usize = 16_000;

struct Segment {
    stem: &'static str,
    end: usize,
    secs: f64,
    lines: Vec<(f64, String)>,
}

pub fn bench(cfg: &Config, args: &[String]) -> Result<(), String> {
    let wav = PathBuf::from(args.first().ok_or("usage: rolling <wav> [segment-secs] [out.md]")?);
    let segment_secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(120.0);
    let out = args.get(2).map(PathBuf::from);
    let stems = minutes_core::capture::stem_paths_for(&wav).ok_or("no stem paths")?;
    let mut cfg = cfg.clone();
    // The pipeline sets min_words to 0 for stems (pipeline.rs:2472); do the same.
    cfg.transcription.min_words = 0;
    let tmp = Config::minutes_dir().join("rolling");
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;

    let mut segments = Vec::new();
    for (stem, path) in [("MICROPHONE", &stems.voice), ("SYSTEM", &stems.system)] {
        let samples = read_i16(path)?;
        for (start, end) in cut_points(&cfg, &samples, (segment_secs * SR as f64) as usize)? {
            let piece = tmp.join(format!("{}-{start}.wav", stem.to_lowercase()));
            write_i16(&piece, &samples[start..end])?;
            let t = Instant::now();
            let lines = match minutes_core::transcribe::transcribe_meeting(&piece, &cfg) {
                Ok(r) => r.text.lines().filter_map(|l| parse_line(l, start as f64 / SR as f64)).collect(),
                Err(e) => {
                    eprintln!("  {stem} {start}: {e}");
                    vec![]
                }
            };
            let secs = t.elapsed().as_secs_f64();
            eprintln!(
                "  {stem:<10} {:>7.1}s–{:>7.1}s  {:>5.1}s  {} lines",
                start as f64 / SR as f64,
                end as f64 / SR as f64,
                secs,
                lines.len()
            );
            let _ = std::fs::remove_file(&piece);
            segments.push(Segment { stem, end, secs, lines });
        }
    }

    // Replay: one worker (the GPU), segments in the order they become available.
    let audio_end = segments.iter().map(|s| s.end).max().unwrap_or(0) as f64 / SR as f64;
    let mut order: Vec<&Segment> = segments.iter().collect();
    order.sort_by_key(|s| (s.end, s.stem));
    let mut free_at = 0.0f64;
    for s in &order {
        free_at = free_at.max(s.end as f64 / SR as f64) + s.secs;
    }
    let compute: f64 = segments.iter().map(|s| s.secs).sum();
    eprintln!(
        "audio {audio_end:.0}s, {} segments, compute {compute:.1}s (RTF {:.3}); \
         work left after Stop: {:.1}s",
        segments.len(),
        compute / audio_end,
        (free_at - audio_end).max(0.0),
    );

    if let Some(out) = out {
        let mut lines: Vec<(f64, &str, &str)> =
            segments.iter().flat_map(|s| s.lines.iter().map(move |(t, l)| (*t, s.stem, l.as_str()))).collect();
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut md = String::from("## Transcript\n\n");
        for (t, stem, text) in lines {
            md.push_str(&format!("[{stem} {}:{:02}] {text}\n", (t / 60.0) as u64, (t % 60.0) as u64));
        }
        std::fs::write(&out, md).map_err(|e| e.to_string())?;
        eprintln!("transcript: {}", out.display());
    }
    Ok(())
}

/// Segment boundaries: cuts of core's planner, at least `target` samples apart. The last
/// segment is the audio after the last cut.
fn cut_points(cfg: &Config, samples: &[i16], target: usize) -> Result<Vec<(usize, usize)>, String> {
    let samples: Vec<f32> = samples.iter().map(|&s| s as f32 / 32768.0).collect();
    let spans = SpanPlanner::new(cfg).push(0, &samples).map_err(|e| e.to_string())?;
    let (mut out, mut start) = (Vec::new(), 0);
    for end in spans.iter().map(|span| span.range.end as usize) {
        if end - start >= target {
            out.push((start, end));
            start = end;
        }
    }
    if start < samples.len() {
        out.push((start, samples.len()));
    }
    Ok(out)
}

/// `[m:ss] text` → (seconds + offset, text).
fn parse_line(line: &str, offset: f64) -> Option<(f64, String)> {
    let rest = line.trim().strip_prefix('[')?;
    let close = rest.find(']')?;
    let (m, s) = rest[..close].split_once(':')?;
    let t = m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()? + offset;
    Some((t, rest[close + 1..].trim().to_string()))
}

fn read_i16(path: &Path) -> Result<Vec<i16>, String> {
    hound::WavReader::open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .samples::<i16>()
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())
}

fn write_i16(path: &Path, samples: &[i16]) -> Result<(), String> {
    let spec = hound::WavSpec { channels: 1, sample_rate: SR as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    for &s in samples {
        w.write_sample(s).map_err(|e| e.to_string())?;
    }
    w.finalize().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- measurement

/// `margin --dev rolling-job <wav> [speed] [--off] [--untitled] [--offer]`: what a recording of `<wav>`
/// (and its call stems) does from Start to Complete, without a microphone.
///
/// The files grow at `speed` × real time at the path the recorder uses, while the real
/// rolling `Session` transcribes them. At the end it stops the session as Stop does, queues
/// the job with the checkpoint and processes it in this process. It prints the time after
/// Stop to transcript-ready and to Complete. With `--off` there is no rolling session and
/// the files are written at once. With `--untitled` the recording has no title, as one that
/// the person never named. With `--offer` it is of the calendar event that is on now, as after a
/// click on Margin's message (scripts/e2e/calendar-rolling.mjs).
pub fn measure_job(cfg: &Config, args: &[String]) -> Result<(), String> {
    use minutes_core::{jobs, pid};
    let wav = PathBuf::from(args.first().ok_or("usage: rolling-job <wav> [speed] [--off] [--untitled] [--offer]")?);
    let speed: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let off = args.iter().any(|a| a == "--off");
    let untitled = args.iter().any(|a| a == "--untitled");
    cfg.ensure_dirs().map_err(|e| e.to_string())?;
    let dest = pid::current_wav_path();
    let mut tracks = vec![(read_i16(&wav)?, dest.clone())];
    let src_stems = minutes_core::capture::stem_paths_for(&wav).filter(|s| s.voice.exists() && s.system.exists());
    let call = src_stems.is_some();
    if let (Some(src), Some(dst)) = (src_stems, minutes_core::capture::stem_paths_for(&dest)) {
        tracks.push((read_i16(&src.voice)?, dst.voice));
        tracks.push((read_i16(&src.system)?, dst.system));
    }
    let spec = hound::WavSpec { channels: 1, sample_rate: SR as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut writers = Vec::new();
    for (_, path) in &tracks {
        writers.push(hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?);
    }
    let title = (!untitled).then(|| "Rolling measurement".to_string());
    // The same time goes to the session and to the job, as in the app.
    let started_at = chrono::Local::now();
    // `--offer` is a click on Margin's message for the first meeting of now.
    let offer = args.iter().any(|a| a == "--offer").then(|| crate::calendar::events_near(started_at.timestamp()).into_iter().next()).flatten();
    let calendar = Arc::new(crate::calendar_lookup::Lookup::new(started_at, offer));
    let session = if off { None } else { start(call, &dest, title.clone(), started_at, calendar.clone()) };
    eprintln!("rolling {}", if session.is_some() { "on" } else { "off" });
    let total = tracks[0].0.len();
    let started = Instant::now();
    let mut written = 0;
    while written < total {
        let n = (SR / 10).min(total - written);
        for ((samples, _), w) in tracks.iter().zip(writers.iter_mut()) {
            for &s in samples.iter().skip(written).take(n) {
                w.write_sample(s).map_err(|e| e.to_string())?;
            }
            w.flush().map_err(|e| e.to_string())?;
        }
        written += n;
        if session.is_some() {
            let due = Duration::from_secs_f64(written as f64 / SR as f64 / speed);
            if let Some(wait) = due.checked_sub(started.elapsed()) {
                std::thread::sleep(wait);
            }
        }
    }
    for w in writers {
        w.finalize().map_err(|e| e.to_string())?;
    }
    let stop = Instant::now();
    eprintln!("recording of {:.0}s played in {:.0}s", total as f64 / SR as f64, started.elapsed().as_secs_f64());
    let progress = session.as_ref().map(|s| s.progress());
    let mut finished = session.map(|s| s.finish(STOP_WAIT));
    let late = finished.as_mut().and_then(|done| done.late.take());
    let checkpoint = finished.as_ref().and_then(|done| done.checkpoint.clone());
    let event = finished.and_then(|done| done.event).or_else(|| Some(calendar.job_event(cfg)));
    let waited = stop.elapsed().as_secs_f64();
    eprintln!("stop waited {waited:.1}s for the piece in progress; before Stop: {progress:?}");
    let job = jobs::queue_live_capture_with_transcript_checkpoint(
        pid::CaptureMode::Meeting,
        title,
        &dest,
        None,
        None,
        Some(started_at),
        Some(chrono::Local::now()),
        None,
        event,
        None,
        None,
        None,
        None,
        checkpoint.as_ref(),
    )
    .map_err(|e| e.to_string())?;
    if let Some(late) = late {
        late.goes_to(&job.id);
    }
    crate::hinttitle::settle(&job.id, cfg);
    // The app is its own worker here, and it waits for the model as the real one does.
    let (mut model, state) = (None, crate::paths::state_dir());
    let worker_cfg = crate::processing::worker_config(cfg.clone());
    let mut transcript_ready = None;
    jobs::process_pending_jobs(&worker_cfg, |j| {
        crate::processing::follow_model(&mut model, j.state, &state);
        eprintln!("  {:>7.1}s {:?}", stop.elapsed().as_secs_f32(), j.state);
        if j.state == jobs::JobState::TranscriptOnly && transcript_ready.is_none() {
            transcript_ready = Some(stop.elapsed().as_secs_f64());
        }
    })
    .map_err(|e| e.to_string())?;
    let done = jobs::load_job(&job.id).ok_or("job vanished")?;
    println!(
        "{}",
        serde_json::json!({
            "rolling": !off,
            "speed": speed,
            "audio_secs": total as f64 / SR as f64,
            "spans": checkpoint.as_ref().map_or(0, |c| c.spans.len()),
            "stop_wait_secs": waited,
            "after_stop_transcript_ready_secs": transcript_ready,
            "after_stop_complete_secs": stop.elapsed().as_secs_f64(),
            "state": done.state,
            "output": done.output_path,
            "error": done.error,
        })
    );
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicUsize;

    /// The inputs of core's checkpoint fingerprint are the ones that `settings_key` and
    /// `Inputs` cover. The pinned source is the check.
    #[test]
    fn core_hashes_the_inputs_that_the_settings_key_covers() {
        let source = crate::coresrc::core_source("transcript_checkpoint.rs");
        let squash = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let at = source.find("fn fingerprint_with_strategy(").expect("core has no fingerprint_with_strategy any more. Recheck settings_key and Inputs.");
        let body = squash(&source[at..at + source[at..].find("\n}\n").expect("end of fingerprint_with_strategy")]);
        let args: Vec<&str> = body.split("hasher.update(").skip(1).map(|rest| &rest[..rest.find(");").expect("end of a hasher.update")]).collect();
        assert_eq!(
            args,
            [
                r#"env!("CARGO_PKG_VERSION").as_bytes()"#,
                "[0]",
                "transcribe::effective_batch_engine(config).as_bytes()",
                "[0]",
                "strategy.as_bytes()",
                "[0]",
                r#"format!("{:?}", config.transcription).as_bytes()"#,
                "[0]",
                r#"format!("{:?}", hints.without_audio_format_extension()).as_bytes()"#,
            ],
            "core changed what the checkpoint fingerprint hashes. Recheck settings_key and Inputs in rolling.rs."
        );
        // `effective_transcription_engine`, which settings_key calls, is the engine that core hashes.
        let transcribe = squash(&crate::coresrc::core_source("transcribe.rs"));
        assert!(
            transcribe.contains("pub fn effective_transcription_engine(config: &Config) -> &str { effective_batch_engine(config) }"),
            "core's effective_transcription_engine is not effective_batch_engine any more. Recheck settings_key."
        );
    }

    /// The first piece of these tests waits for 30 s. A period of the test audio below is 24 s,
    /// and core's decode plan has one group for each period, so each piece is a period.
    const FIRST_PIECE: usize = 30 * SR;

    /// A config for which core plans with energy: it has no models folder.
    fn test_config() -> Config {
        let mut cfg = Config::default();
        cfg.transcription.model_path = std::env::temp_dir().join("margin-no-models-here");
        cfg
    }

    fn tail(source: CheckpointSource, path: PathBuf) -> Tail {
        Tail::new(source, path, SpanPlanner::new(&test_config()))
    }

    fn spec() -> hound::WavSpec {
        hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }
    }

    /// 24 s of synthetic speech: two 10 s tone bursts with a 1.5 s gap, then 2.5 s of
    /// silence. Each burst is one chunk. Two chunks are 22 s of audio with the kept pause, and
    /// a third would pass the 30 s group target, so a period is one decode group. The cut of
    /// that group is 800 ms after its last chunk. The plan finishes the group once the first
    /// chunk of the period after it is in view.
    fn period() -> Vec<i16> {
        let tone = |secs: f64| (0..(secs * SR as f64) as usize).map(|i| ((i as f64 * 440.0 * std::f64::consts::TAU / SR as f64).sin() * 0.3 * 32767.0) as i16);
        let silence = |secs: f64| std::iter::repeat(0i16).take((secs * SR as f64) as usize);
        let mut out = Vec::new();
        for burst in 0..2 {
            out.extend(tone(10.0));
            out.extend(silence(if burst < 1 { 1.5 } else { 2.5 }));
        }
        out
    }

    /// A WAV that is written in steps, as the capture does.
    struct Growing {
        writer: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
    }

    impl Growing {
        fn new(path: &Path) -> Self {
            Self { writer: hound::WavWriter::create(path, spec()).unwrap() }
        }

        fn add_periods(&mut self, n: usize) {
            let one = period();
            for _ in 0..n {
                for &s in &one {
                    self.writer.write_sample(s).unwrap();
                }
            }
            self.writer.flush().unwrap();
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-rolling-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[derive(Clone, Debug)]
    struct Call {
        source: CheckpointSource,
        start: u64,
    }

    /// What the fake transcriber did: `new:<model>` and `drop`, in order.
    type Events = Arc<Mutex<Vec<String>>>;

    /// The fake transcriber. It writes the settings that it was made with into each span.
    struct FakeTranscriber {
        cfg: Config,
        hints: DecodeHints,
        calls: Arc<Mutex<Vec<Call>>>,
        script: Arc<Mutex<VecDeque<bool>>>,
        stop_after: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        events: Events,
        models: Arc<Models>,
        gate: Arc<Gate>,
        loaded: bool,
    }

    /// The models in memory, in the fake app and in the fake worker together.
    #[derive(Default)]
    struct Models {
        live: AtomicUsize,
        most: AtomicUsize,
    }

    impl Models {
        fn load(&self) {
            let now = self.live.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
        }

        fn unload(&self) {
            self.live.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Holds a call of the fake transcriber until the test opens it, as a long piece does.
    #[derive(Default)]
    struct Gate {
        closed: AtomicBool,
        /// Hold the call while the model loads, not while the piece is transcribed.
        at_load: AtomicBool,
        /// A call waits at the gate now.
        inside: AtomicBool,
    }

    impl Gate {
        fn close(&self) {
            self.closed.store(true, Ordering::SeqCst);
        }

        fn open(&self) {
            self.closed.store(false, Ordering::SeqCst);
        }

        fn pass(&self) {
            while self.closed.load(Ordering::SeqCst) {
                self.inside.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(5));
            }
            self.inside.store(false, Ordering::SeqCst);
        }
    }

    impl PieceTranscriber for FakeTranscriber {
        fn transcribe(&mut self, samples: &[f32], start: u64, source: CheckpointSource) -> Result<CheckpointSpan, String> {
            if self.gate.at_load.load(Ordering::SeqCst) {
                self.gate.pass();
            }
            if !std::mem::replace(&mut self.loaded, true) {
                self.models.load();
            }
            if !self.gate.at_load.load(Ordering::SeqCst) {
                self.gate.pass();
            }
            let mut calls = self.calls.lock().unwrap();
            calls.push(Call { source, start });
            if calls.len() >= self.stop_after.load(Ordering::SeqCst) {
                self.stop.store(true, Ordering::SeqCst);
            }
            if self.script.lock().unwrap().pop_front().unwrap_or(false) {
                return Err("a fake failure".into());
            }
            Ok(CheckpointSpan {
                source,
                start_sample: start,
                end_sample: start + samples.len() as u64,
                settings: fake_settings(&self.cfg, &self.hints),
                pcm_sha256: String::new(),
                lines: vec![],
                segments: vec![],
                sherpa_fell_back_to_whisper: false,
            })
        }
    }

    impl Drop for FakeTranscriber {
        fn drop(&mut self) {
            if self.loaded {
                self.models.unload();
            }
            self.events.lock().unwrap().push("drop".into());
        }
    }

    /// The fakes behind a worker, and what they saw.
    struct Rig {
        events: Events,
        calls: Arc<Mutex<Vec<Call>>>,
        cfg: Arc<Mutex<Config>>,
        stamp: Arc<AtomicUsize>,
        /// One answer for each call, from the front: true fails the piece. Empty means ok.
        script: Arc<Mutex<VecDeque<bool>>>,
        /// The titles that the hints were made for.
        hint_titles: Arc<Mutex<Vec<Option<String>>>>,
        /// The recording start time and the thread of each hints call.
        hint_calls: Arc<Mutex<Vec<(DateTime<Local>, std::thread::ThreadId)>>>,
        /// What the fake hints answer. A test changes it, as a calendar edit would.
        hints_for: Arc<Mutex<HintsFor>>,
        started_at: DateTime<Local>,
        model_ok: Arc<AtomicBool>,
        /// The worker's stop flag is set when this many calls are done.
        stop_after: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        shared: Arc<Mutex<Shared>>,
        models: Arc<Models>,
        gate: Arc<Gate>,
        /// The folder of this rig's model lock, in place of the state folder.
        lock_dir: PathBuf,
    }

    type HintsFor = Box<dyn Fn(Option<&str>, DateTime<Local>) -> DecodeHints + Send>;

    /// Hints that depend on the start time, as a calendar lookup does: one event at that time.
    fn calendar_hints(title: Option<&str>, at: DateTime<Local>) -> DecodeHints {
        let mut names: Vec<String> = title.map(|t| vec![t.to_string()]).unwrap_or_default();
        names.push(format!("event-{}", at.timestamp()));
        DecodeHints::from_candidates(&[], &names)
    }

    fn fake_hints(title: Option<&str>) -> DecodeHints {
        DecodeHints::from_candidates(&[], &title.map(|t| vec![t.to_string()]).unwrap_or_default())
    }

    /// What the fake transcriber writes into a span's settings.
    fn fake_settings(cfg: &Config, hints: &DecodeHints) -> String {
        format!("{:?}|{:?}", cfg.transcription, hints)
    }

    impl Rig {
        fn worker(sources: Vec<(CheckpointSource, PathBuf)>, title: Option<&str>) -> (Worker, Rig) {
            let shared = Arc::new(Mutex::new(Shared { title: title.map(str::to_string), ..Default::default() }));
            let rig = Rig {
                events: Arc::default(),
                calls: Arc::default(),
                cfg: Arc::new(Mutex::new(test_config())),
                stamp: Arc::default(),
                script: Arc::default(),
                hint_titles: Arc::default(),
                hint_calls: Arc::default(),
                hints_for: Arc::new(Mutex::new(Box::new(|title, _| fake_hints(title)))),
                started_at: Local.with_ymd_and_hms(2026, 1, 2, 9, 30, 15).unwrap(),
                model_ok: Arc::new(AtomicBool::new(true)),
                stop_after: Arc::new(AtomicUsize::new(usize::MAX)),
                stop: Arc::default(),
                shared,
                models: Arc::default(),
                gate: Arc::default(),
                lock_dir: {
                    static RIGS: AtomicUsize = AtomicUsize::new(0);
                    temp_dir(&format!("lock-{}", RIGS.fetch_add(1, Ordering::SeqCst)))
                },
            };
            let (calls, script, stop_after, stop, events) = (rig.calls.clone(), rig.script.clone(), rig.stop_after.clone(), rig.stop.clone(), rig.events.clone());
            let (cfg, stamp, model_ok, titles) = (rig.cfg.clone(), rig.stamp.clone(), rig.model_ok.clone(), rig.hint_titles.clone());
            let (hint_calls, hints_for) = (rig.hint_calls.clone(), rig.hints_for.clone());
            let (models, gate) = (rig.models.clone(), rig.gate.clone());
            let (claim_dir, wanted_dir) = (rig.lock_dir.clone(), rig.lock_dir.clone());
            let env = Env {
                claim_model: Box::new(move || crate::modellock::try_rolling(&claim_dir)),
                model_wanted: Box::new(move || crate::modellock::worker_wants(&wanted_dir)),
                stamp: Box::new(move || [Some(SystemTime::UNIX_EPOCH + Duration::from_secs(stamp.load(Ordering::SeqCst) as u64)), None, None]),
                load_config: Box::new(move || cfg.lock().unwrap().clone()),
                model_ready: Box::new(move |_| model_ok.load(Ordering::SeqCst)),
                hints: Box::new(move |title, at, _| {
                    titles.lock().unwrap().push(title.map(str::to_string));
                    hint_calls.lock().unwrap().push((at, std::thread::current().id()));
                    let hints = (hints_for.lock().unwrap())(title, at);
                    // The event names the hints that it belongs to.
                    let event = serde_json::from_value(serde_json::json!({ "title": format!("{hints:?}"), "start": "", "minutes_until": 0 })).unwrap();
                    (hints, event)
                }),
                new_transcriber: Box::new(move |cfg, hints| {
                    events.lock().unwrap().push(format!("new:{}", cfg.transcription.model));
                    Box::new(FakeTranscriber {
                        cfg: cfg.clone(),
                        hints: hints.clone(),
                        calls: calls.clone(),
                        script: script.clone(),
                        stop_after: stop_after.clone(),
                        stop: stop.clone(),
                        events: events.clone(),
                        models: models.clone(),
                        gate: gate.clone(),
                        loaded: false,
                    })
                }),
            };
            let worker = Worker::new(test_config(), FIRST_PIECE, sources, env, rig.started_at, rig.stop.clone(), rig.shared.clone());
            (worker, rig)
        }

        fn spans(&self) -> Vec<CheckpointSpan> {
            lock(&self.shared).done.iter().map(|d| d.span.clone()).collect()
        }

        fn progress(&self) -> Progress {
            lock(&self.shared).progress.clone()
        }

        fn starts(&self) -> Vec<(CheckpointSource, u64)> {
            self.calls.lock().unwrap().iter().map(|c| (c.source, c.start)).collect()
        }
    }

    /// Steps until the worker is idle or stopped. Gives up after 1000 steps, so a loop
    /// that never ends fails the test.
    fn run_to_idle(worker: &mut Worker) -> Step {
        for _ in 0..1000 {
            match worker.step() {
                Step::Worked => {}
                other => return other,
            }
        }
        panic!("the worker is still working after 1000 steps");
    }

    /// Spans of one source must follow each other from sample 0 with no gap.
    fn assert_contiguous(spans: &[CheckpointSpan], source: CheckpointSource) -> usize {
        let mut mine: Vec<_> = spans.iter().filter(|s| s.source == source).collect();
        mine.sort_by_key(|s| s.start_sample);
        let mut at = 0;
        for span in &mine {
            assert_eq!(span.start_sample, at, "a gap or an overlap in {source:?}");
            at = span.end_sample;
        }
        mine.len()
    }

    #[test]
    fn tail_reads_a_growing_wav_as_core_does() {
        let dir = temp_dir("grow");
        let path = dir.join("grow.wav");
        let mut w = hound::WavWriter::create(&path, spec()).unwrap();
        let mut tail = tail(CheckpointSource::Recording, path.clone());
        for s in [100i16, -200, 300] {
            w.write_sample(s).unwrap();
        }
        w.flush().unwrap();
        tail.sync();
        tail.plan(&AtomicBool::new(false));
        assert_eq!((tail.on_disk, tail.heard), (3, 3));
        w.write_sample(16_384i16).unwrap();
        w.flush().unwrap();
        tail.sync();
        tail.plan(&AtomicBool::new(true));
        assert_eq!((tail.on_disk, tail.heard), (4, 3), "it plans nothing after Stop");
        tail.plan(&AtomicBool::new(false));
        assert_eq!(tail.heard, 4);
        assert_eq!(tail.read_range(1, 4).unwrap(), vec![-200.0 / 32768.0, 300.0 / 32768.0, 0.5]);
        assert!(tail.read_range(1, 5).is_err());
        w.finalize().unwrap();
        std::fs::remove_dir_all(dir).ok();
    }

    /// The checkpoint covers what is said. The rest of a source needs no piece, and it does
    /// not count as audio that is left.
    #[test]
    fn a_silent_source_needs_no_piece_and_is_not_behind() {
        let dir = temp_dir("silent");
        let (voice, system) = (dir.join("a.voice.wav"), dir.join("a.system.wav"));
        Growing::new(&voice).add_periods(10);
        let mut w = hound::WavWriter::create(&system, spec()).unwrap();
        (0..240 * SR).for_each(|_| w.write_sample(0i16).unwrap());
        w.finalize().unwrap();
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Voice, voice), (CheckpointSource::System, system)], None);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let progress = rig.progress();
        assert!(rig.starts().iter().all(|(source, _)| *source == CheckpointSource::Voice), "a piece of silence");
        assert_eq!(progress.silent, vec![(CheckpointSource::Voice, 0.0), (CheckpointSource::System, 180.0)]);
        assert!(progress.behind_secs <= 61.0, "{progress:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// A person who says a few words and then listens is not behind (the planner still holds
    /// those words). When they speak again after the silence, that is no backlog either.
    #[test]
    fn a_few_words_and_a_long_silence_are_not_behind() {
        let dir = temp_dir("listens");
        let (voice, system) = (dir.join("a.voice.wav"), dir.join("a.system.wav"));
        Growing::new(&system).add_periods(28);
        let mut w = Growing::new(&voice);
        let write = |w: &mut Growing, samples: &[i16]| {
            samples.iter().for_each(|s| w.writer.write_sample(*s).unwrap());
            w.writer.flush().unwrap();
        };
        write(&mut w, &period()[..5 * SR]);
        write(&mut w, &vec![0; 667 * SR]);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Voice, voice), (CheckpointSource::System, system)], None);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let progress = rig.progress();
        assert!(rig.starts().iter().all(|(source, _)| *source == CheckpointSource::System), "the words are not held any more, so this test shows nothing");
        assert!(progress.behind_secs <= 91.0, "{progress:?}");
        assert_eq!(progress.recorded_secs, 672.0);
        // At Stop only the words are left, and not eleven minutes.
        let silent = progress.silent.iter().find(|(of, _)| *of == CheckpointSource::Voice).unwrap().1;
        assert!((582.0..=667.0).contains(&silent), "{silent}");
        // The next words end the group. Its piece is long, and nearly all of it is silence.
        for _ in 0..3 {
            write(&mut w, &period());
        }
        worker.sources.iter_mut().for_each(|t| { t.sync(); t.plan(&AtomicBool::new(false)); });
        worker.update_extent();
        assert!(!worker.sources[0].planned.is_empty());
        assert!(rig.progress().behind_secs <= 200.0, "{:?}", rig.progress());
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let spans = rig.spans();
        assert_contiguous(&spans, CheckpointSource::Voice);
        let made: u64 = spans.iter().filter(|s| s.source == CheckpointSource::Voice).map(|s| s.end_sample - s.start_sample).sum();
        let silent = rig.progress().silent.iter().find(|(of, _)| *of == CheckpointSource::Voice).unwrap().1;
        assert!(made as f64 / SR as f64 + silent <= 744.0, "audio counts two times");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn tail_skips_audio_that_is_not_16k_mono() {
        let dir = temp_dir("fmt");
        let path = dir.join("stereo.wav");
        let stereo = hound::WavSpec { channels: 2, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&path, stereo).unwrap();
        for _ in 0..100 {
            w.write_sample(1i16).unwrap();
        }
        w.finalize().unwrap();
        let mut stereo = tail(CheckpointSource::Recording, path);
        stereo.sync();
        assert!(stereo.unusable && stereo.on_disk == 0);
        let ok = dir.join("ok.wav");
        let mut w = hound::WavWriter::create(&ok, spec()).unwrap();
        w.write_sample(1i16).unwrap();
        w.write_sample(2i16).unwrap();
        w.finalize().unwrap();
        let mut mono = tail(CheckpointSource::Voice, ok);
        mono.sync();
        assert_eq!(mono.on_disk, 2);
        std::fs::remove_dir_all(dir).ok();
    }

    /// (a) Ten pieces of audio on disk at once. The old rule (`falling_behind`: more than 4
    /// pieces of backlog on one source) stopped the thread at the first loop, with no piece.
    #[test]
    fn a_backlog_of_ten_pieces_is_made_oldest_first_across_sources() {
        let dir = temp_dir("backlog");
        let (voice, system) = (dir.join("a.voice.wav"), dir.join("a.system.wav"));
        for path in [&voice, &system] {
            Growing::new(path).add_periods(12);
        }
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Voice, voice), (CheckpointSource::System, system)], Some("T"));
        worker.step();
        assert!(rig.progress().behind_secs > 150.0, "{:?}", rig.progress());
        assert!(rig.progress().recorded_secs > 200.0);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let spans = rig.spans();
        let (v, s) = (assert_contiguous(&spans, CheckpointSource::Voice), assert_contiguous(&spans, CheckpointSource::System));
        assert!(v >= 8 && s >= 8, "voice {v}, system {s}");
        let starts = rig.starts();
        assert!(starts.windows(2).all(|w| w[0].1 <= w[1].1), "not oldest first: {starts:?}");
        assert_eq!((starts[0].1, starts[1].1), (0, 0));
        assert_ne!(starts[0].0, starts[1].0);
        let progress = rig.progress();
        assert_eq!(progress.stopped, None);
        assert_eq!(progress.pieces, spans.len());
        // What is left is less than one group of audio on each source.
        assert!(progress.behind_secs < 30.0, "{progress:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// (b) Stop with a backlog: `run` returns after the piece in progress, and `finish`
    /// gives the pieces made so far.
    #[test]
    fn stop_while_behind_returns_at_once_with_the_pieces_done() {
        let dir = temp_dir("stop");
        let path = dir.join("a.wav");
        Growing::new(&path).add_periods(10);
        let (worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], None);
        rig.stop_after.store(2, Ordering::SeqCst);
        worker.run();
        assert_eq!(rig.calls.lock().unwrap().len(), 2, "run did not stop after the second piece");
        let session = Session { stop: rig.stop.clone(), busy: Arc::default(), shared: rig.shared.clone(), handle: None };
        let finished = session.finish(Duration::ZERO);
        assert_eq!(finished.hints_title, Some(None));
        let checkpoint = finished.checkpoint.expect("two pieces");
        assert_eq!(checkpoint.spans.len(), 2);
        assert_eq!(finished.progress.pieces, 2);
        assert_eq!(finished.progress.stopped, None);
        assert!(finished.progress.behind_secs > 100.0);
        std::fs::remove_dir_all(dir).ok();
    }

    /// (d) A real failure stops the thread, with the reason. A failure that is followed by
    /// a success does not.
    #[test]
    fn three_failures_in_a_row_stop_it_and_a_success_in_between_does_not() {
        let dir = temp_dir("fail");
        let path = dir.join("a.wav");
        Growing::new(&path).add_periods(10);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path.clone())], None);
        *rig.script.lock().unwrap() = VecDeque::from([true, false, true, true, false, true, true, false]);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let progress = rig.progress();
        assert_eq!(progress.stopped, None);
        assert_eq!(progress.failed, 5);
        assert!(progress.pieces >= 3, "{progress:?}");

        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path.clone())], None);
        *rig.script.lock().unwrap() = VecDeque::from([false, true, true, true]);
        assert_eq!(run_to_idle(&mut worker), Step::Stopped);
        let progress = rig.progress();
        assert_eq!(progress.stopped.as_deref(), Some("3 pieces failed in a row"));
        assert_eq!((progress.pieces, progress.failed), (1, 3));
        assert_eq!(worker.step(), Step::Stopped, "it must stay stopped");

        // The model file is gone.
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], None);
        rig.model_ok.store(false, Ordering::SeqCst);
        assert_eq!(run_to_idle(&mut worker), Step::Stopped);
        assert_eq!(rig.progress().stopped.as_deref(), Some("the model file is gone"));
        assert!(rig.calls.lock().unwrap().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    /// (e) A Settings change makes the earlier pieces stale. They are done again, oldest
    /// first, before the pieces of audio that came after them.
    #[test]
    fn a_settings_change_makes_earlier_pieces_stale_and_they_are_done_first() {
        let dir = temp_dir("stale");
        let path = dir.join("a.wav");
        let mut file = Growing::new(&path);
        file.add_periods(5);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("T"));
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let first: Vec<u64> = rig.spans().iter().map(|s| s.start_sample).collect();
        assert!(first.len() >= 3, "{first:?}");
        let old_settings = rig.spans()[0].settings.clone();

        rig.cfg.lock().unwrap().transcription.model = "another".into();
        rig.stamp.store(1, Ordering::SeqCst);
        file.add_periods(5);
        let before = rig.calls.lock().unwrap().len();
        assert_eq!(run_to_idle(&mut worker), Step::Idle);

        let calls: Vec<Call> = rig.calls.lock().unwrap()[before..].to_vec();
        let again: Vec<u64> = calls.iter().take(first.len()).map(|c| c.start).collect();
        assert_eq!(again, first, "the stale pieces come first, oldest first");
        assert!(calls[first.len()].start >= *first.last().unwrap(), "then the new audio");
        let progress = rig.progress();
        assert_eq!(progress.redone, first.len());
        let spans = rig.spans();
        assert!(spans.len() > first.len());
        assert!(spans.iter().all(|s| s.settings != old_settings && s.settings.contains("another")));
        assert_contiguous(&spans, CheckpointSource::Recording);
        std::fs::remove_dir_all(dir).ok();
    }

    fn session_of(rig: &Rig) -> Session {
        Session { stop: rig.stop.clone(), busy: Arc::default(), shared: rig.shared.clone(), handle: None }
    }

    /// One transcriber serves many pieces of both sources: the model loads once.
    #[test]
    fn one_transcriber_serves_every_piece_of_both_sources() {
        let dir = temp_dir("one-transcriber");
        let (voice, system) = (dir.join("a.voice.wav"), dir.join("a.system.wav"));
        for path in [&voice, &system] {
            Growing::new(path).add_periods(8);
        }
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Voice, voice), (CheckpointSource::System, system)], Some("T"));
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let spans = rig.spans();
        assert!(spans.len() >= 6, "{} pieces", spans.len());
        assert!(spans.iter().any(|s| s.source == CheckpointSource::Voice) && spans.iter().any(|s| s.source == CheckpointSource::System));
        assert_eq!(*rig.events.lock().unwrap(), vec![format!("new:{}", test_config().transcription.model)]);
        std::fs::remove_dir_all(dir).ok();
    }

    /// A Settings change that changes the model makes a new transcriber. The old one is
    /// dropped before the new one is made, so two models are never in memory.
    #[test]
    fn a_new_model_gets_a_new_transcriber_after_the_old_one_is_dropped() {
        let dir = temp_dir("new-transcriber");
        let path = dir.join("a.wav");
        let mut file = Growing::new(&path);
        file.add_periods(5);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("T"));
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        rig.cfg.lock().unwrap().transcription.model = "another".into();
        rig.stamp.store(1, Ordering::SeqCst);
        file.add_periods(5);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let first = format!("new:{}", test_config().transcription.model);
        assert_eq!(*rig.events.lock().unwrap(), vec![first, "drop".to_string(), "new:another".to_string()]);
        std::fs::remove_dir_all(dir).ok();
    }

    /// `Session::finish` waits for the thread, and the thread drops the transcriber when it ends.
    #[test]
    fn the_transcriber_is_dropped_when_the_thread_ends_at_stop() {
        let dir = temp_dir("drop-at-stop");
        let path = dir.join("a.wav");
        Growing::new(&path).add_periods(4);
        let (worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("T"));
        let handle = std::thread::spawn(move || worker.run());
        let session = Session { stop: rig.stop.clone(), busy: Arc::default(), shared: rig.shared.clone(), handle: Some(handle) };
        let until = Instant::now() + Duration::from_secs(20);
        while rig.progress().pieces < 2 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(rig.progress().pieces >= 2, "no pieces made");
        assert_eq!(rig.events.lock().unwrap().len(), 1, "the transcriber is alive");
        let finished = session.finish(Duration::from_secs(10));
        assert!(finished.checkpoint.is_some());
        assert_eq!(rig.events.lock().unwrap().last().map(String::as_str), Some("drop"), "finish returned with the model still loaded");
        std::fs::remove_dir_all(dir).ok();
    }

    /// The thread also drops it when it gives up.
    #[test]
    fn the_transcriber_is_dropped_when_the_worker_gives_up() {
        let dir = temp_dir("drop-gave-up");
        let path = dir.join("a.wav");
        Growing::new(&path).add_periods(10);
        let (worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], None);
        *rig.script.lock().unwrap() = VecDeque::from([true, true, true]);
        worker.run();
        assert_eq!(rig.progress().stopped.as_deref(), Some("3 pieces failed in a row"));
        assert_eq!(rig.events.lock().unwrap().last().map(String::as_str), Some("drop"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// (a) A title set on the session before the first piece is the title of the hints, and
    /// `finish` reports it. A title at Start and a later one before the first piece both
    /// work, and the hints are made for the title that is current when the piece starts.
    #[test]
    fn a_title_before_the_first_piece_makes_the_hints() {
        let dir = temp_dir("title-before");
        let path = dir.join("a.wav");
        let mut file = Growing::new(&path);
        file.add_periods(0);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], None);
        let session = session_of(&rig);
        assert_eq!(worker.step(), Step::Idle, "no piece is due yet");
        session.set_title(Some("Typed".into()));
        file.add_periods(4);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let spans = rig.spans();
        assert!(spans.len() >= 3);
        let want = fake_settings(&rig.cfg.lock().unwrap(), &fake_hints(Some("Typed")));
        assert!(spans.iter().all(|s| s.settings == want), "a piece has other hints than the typed title");
        assert_eq!(rig.hint_titles.lock().unwrap().last().unwrap().as_deref(), Some("Typed"));
        assert_eq!(rig.progress().redone, 0);
        assert_eq!(session.finish(Duration::ZERO).hints_title, Some(Some("Typed".to_string())));
        std::fs::remove_dir_all(dir).ok();
    }

    /// (b) No piece made: no title is fixed.
    #[test]
    fn no_piece_means_no_fixed_title() {
        let dir = temp_dir("title-none");
        let path = dir.join("a.wav");
        Growing::new(&path).add_periods(0);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("Early"));
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let finished = session_of(&rig).finish(Duration::ZERO);
        assert!(finished.checkpoint.is_none());
        assert_eq!(finished.hints_title, None);
        std::fs::remove_dir_all(dir).ok();
    }

    /// (c) A title that changes after the first piece never reaches the pieces: later pieces
    /// and the redo after a Settings change keep the fixed title (issue 29: 27 of 47 pieces
    /// rejected when the thread followed the title).
    #[test]
    fn a_title_changed_after_the_first_piece_does_not_change_the_hints() {
        let dir = temp_dir("title-after");
        for (k, first) in [None, Some("First")].into_iter().enumerate() {
            let path = dir.join(format!("a{k}.wav"));
            let mut file = Growing::new(&path);
            file.add_periods(4);
            let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], first);
            let session = session_of(&rig);
            assert_eq!(run_to_idle(&mut worker), Step::Idle);
            let n = rig.spans().len();
            assert!(n >= 3);
            session.set_title(Some("Later".into()));
            file.add_periods(4);
            assert_eq!(run_to_idle(&mut worker), Step::Idle);
            let spans = rig.spans();
            assert!(spans.len() > n);
            let want = fake_settings(&rig.cfg.lock().unwrap(), &fake_hints(first));
            assert!(spans.iter().all(|s| s.settings == want), "a piece has other hints than the fixed title");
            assert_eq!(rig.progress().redone, 0);
            assert_eq!(rig.hint_titles.lock().unwrap().len(), 1, "made once, when the first piece starts");
            // A Settings change makes new hints, still from the fixed title.
            rig.cfg.lock().unwrap().transcription.model = "another".into();
            rig.stamp.fetch_add(1, Ordering::SeqCst);
            assert_eq!(run_to_idle(&mut worker), Step::Idle);
            let titles = rig.hint_titles.lock().unwrap().clone();
            assert!(titles[1..].iter().all(|t| t.as_deref() == first), "{titles:?}");
            assert_eq!(titles.len(), 2);
            assert_eq!(rig.progress().redone, spans.len());
            // The title cleared later does not clear the fixed one.
            session.set_title(None);
            assert_eq!(session.finish(Duration::ZERO).hints_title, Some(first.map(str::to_string)));
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// The start time that the session gets is the time of every hints call: at the first
    /// piece, and again after a Settings change (D60). It is the time that the recorder
    /// gives the job, so the lookup is the one of the final pass.
    #[test]
    fn every_hints_call_gets_the_start_time_of_the_session() {
        let dir = temp_dir("hints-time");
        let path = dir.join("a.wav");
        let mut file = Growing::new(&path);
        file.add_periods(4);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("T"));
        assert!(rig.hint_calls.lock().unwrap().is_empty(), "Worker::new made hints");
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        assert_eq!(rig.hint_calls.lock().unwrap().len(), 1);
        rig.cfg.lock().unwrap().transcription.model = "another".into();
        rig.stamp.fetch_add(1, Ordering::SeqCst);
        file.add_periods(2);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let calls = rig.hint_calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2, "the first piece and the Settings change");
        assert!(calls.iter().all(|(at, _)| *at == rig.started_at), "a call got another time");
        std::fs::remove_dir_all(dir).ok();
    }

    /// The lookup may run a helper for 3 s. It must run on the worker thread only, never on
    /// the thread of `start` (Start) or `finish` (Stop).
    #[test]
    fn hints_are_made_on_the_worker_thread_only() {
        let dir = temp_dir("hints-thread");
        let path = dir.join("a.wav");
        Growing::new(&path).add_periods(4);
        let me = std::thread::current().id();
        let (worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("T"));
        assert!(rig.hint_calls.lock().unwrap().is_empty(), "Worker::new (Start) made hints");
        let handle = std::thread::spawn(move || worker.run());
        let worker_thread = handle.thread().id();
        let session = Session { stop: rig.stop.clone(), busy: Arc::default(), shared: rig.shared.clone(), handle: Some(handle) };
        let until = Instant::now() + Duration::from_secs(20);
        while rig.progress().pieces < 2 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(rig.progress().pieces >= 2, "no pieces made");
        session.set_title(Some("Typed".into()));
        let before_stop = rig.hint_calls.lock().unwrap().len();
        let finished = session.finish(Duration::from_secs(10));
        assert!(finished.checkpoint.is_some());
        let calls = rig.hint_calls.lock().unwrap().clone();
        assert_eq!(calls.len(), before_stop, "finish (Stop) made hints");
        assert!(!calls.is_empty());
        assert!(calls.iter().all(|(_, thread)| *thread == worker_thread && *thread != me), "hints ran off the worker thread");
        std::fs::remove_dir_all(dir).ok();
    }

    /// Pieces carry the hints that the final pass computes for the recorder's start time.
    /// The fake lookup depends on the time, as the calendar does.
    #[test]
    fn pieces_carry_the_hints_of_the_final_pass() {
        let dir = temp_dir("hints-final");
        let path = dir.join("a.wav");
        Growing::new(&path).add_periods(4);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("T"));
        *rig.hints_for.lock().unwrap() = Box::new(|title, at| calendar_hints(title, at));
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let finished = session_of(&rig).finish(Duration::ZERO);
        // The final pass: the queued title, which is the hints title, and the recorder's time.
        let queued_title = finished.hints_title.clone().flatten();
        let want = fake_settings(&rig.cfg.lock().unwrap(), &calendar_hints(queued_title.as_deref(), rig.started_at));
        let spans = rig.spans();
        assert!(spans.len() >= 3);
        assert!(spans.iter().all(|s| s.settings == want), "a piece has other hints than the final pass");
        // The job gets the event that these hints came from (D105).
        assert_eq!(finished.event.unwrap().title, format!("{:?}", calendar_hints(queued_title.as_deref(), rig.started_at)));
        // A lookup at another time gives other hints, so the time matters.
        let other = calendar_hints(queued_title.as_deref(), rig.started_at + chrono::Duration::seconds(5));
        assert_ne!(fake_settings(&rig.cfg.lock().unwrap(), &other), want);
        std::fs::remove_dir_all(dir).ok();
    }

    /// The hints change during the meeting, for example because the person switched the
    /// calendar on. A calendar that only changes does not do that (`calendar_lookup.rs`). The
    /// worker makes new hints when the config or the vocabulary changes. Then the earlier pieces
    /// are made again, as in D60.
    #[test]
    fn a_calendar_change_marks_earlier_pieces_stale_at_the_next_refresh() {
        let dir = temp_dir("hints-calendar-edit");
        let path = dir.join("a.wav");
        let mut file = Growing::new(&path);
        file.add_periods(4);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("T"));
        *rig.hints_for.lock().unwrap() = Box::new(|title, at| calendar_hints(title, at));
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let first = rig.spans();
        assert!(first.len() >= 3);
        // The calendar edit alone changes nothing in the worker.
        *rig.hints_for.lock().unwrap() = Box::new(|title, at| {
            let mut names = vec!["edited-attendee".to_string()];
            names.extend(title.map(str::to_string));
            names.push(format!("event-{}", at.timestamp()));
            DecodeHints::from_candidates(&[], &names)
        });
        file.add_periods(2);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        assert_eq!(rig.progress().redone, 0);
        // A vocabulary change makes the worker ask again. The earlier pieces are stale.
        rig.stamp.fetch_add(1, Ordering::SeqCst);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        assert_eq!(rig.progress().redone, rig.spans().len(), "every earlier piece is made again");
        let want = fake_settings(&rig.cfg.lock().unwrap(), &(rig.hints_for.lock().unwrap())(Some("T"), rig.started_at));
        assert!(rig.spans().iter().all(|s| s.settings == want), "a piece kept the old hints");
        std::fs::remove_dir_all(dir).ok();
    }

    /// The first piece fixes the title, so the person gets the time to type one.
    #[test]
    fn the_first_piece_waits_and_the_next_ones_do_not() {
        let (dir, mut worker, rig) = recording("first-wait", 0, 120 * SR);
        let mut file = Growing::new(&dir.join("a.wav"));
        file.add_periods(4);
        assert_eq!(worker.step(), Step::Idle);
        assert_eq!(rig.progress().pieces, 0, "96 s of audio");
        assert_eq!(lock(&rig.shared).fixed_title, None);
        file.add_periods(1);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let first = rig.progress().pieces;
        assert!(first >= 3);
        file.add_periods(1);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        assert_eq!(rig.progress().pieces, first + 1, "a group is made as soon as it is complete");
        std::fs::remove_dir_all(dir).ok();
    }

    /// Another way to cut makes every earlier piece useless at Stop, also one with the same
    /// start.
    #[test]
    fn another_planner_starts_from_the_beginning_again() {
        let dir = temp_dir("other-planner");
        let path = dir.join("a.wav");
        Growing::new(&path).add_periods(5);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("T"));
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let made = rig.spans().len();
        assert!(made >= 3);
        // For an engine that is not Whisper, core makes a group of each chunk.
        rig.cfg.lock().unwrap().transcription.engine = "another".into();
        rig.stamp.store(1, Ordering::SeqCst);
        worker.step();
        assert_ne!(SpanPlanner::new(&test_config()).planner_id(), worker.sources[0].planner.planner_id());
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        assert_eq!(rig.progress().redone, made);
        assert_eq!(rig.progress().pieces, rig.spans().len());
        assert_contiguous(&rig.spans(), CheckpointSource::Recording);
        std::fs::remove_dir_all(dir).ok();
    }

    // The order of the two processes that load the model (D114).

    /// The processing worker: it waits for the model, loads it, and keeps it until the test
    /// lets it go.
    struct FakeWorker {
        got: Arc<AtomicBool>,
        done: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl FakeWorker {
        fn start(rig: &Rig) -> Self {
            let (got, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
            let (dir, models) = (rig.lock_dir.clone(), rig.models.clone());
            let thread = {
                let (got, done) = (got.clone(), done.clone());
                std::thread::spawn(move || {
                    let hold = crate::modellock::acquire_worker(&dir);
                    models.load();
                    got.store(true, Ordering::SeqCst);
                    while !done.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    models.unload();
                    drop(hold);
                })
            };
            Self { got, done, thread: Some(thread) }
        }

        fn has_model(&self) -> bool {
            self.got.load(Ordering::SeqCst)
        }

        fn finish(&mut self) {
            self.done.store(true, Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                thread.join().unwrap();
            }
        }
    }

    impl Drop for FakeWorker {
        fn drop(&mut self) {
            self.done.store(true, Ordering::SeqCst);
        }
    }

    fn wait_until(what: &str, ok: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !ok() {
            assert!(Instant::now() < until, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A rig with a recording of `periods` periods, whose first piece waits for `first_piece`
    /// samples. A period is one decode group.
    fn recording(name: &str, periods: usize, first_piece: usize) -> (PathBuf, Worker, Rig) {
        let dir = temp_dir(name);
        let path = dir.join("a.wav");
        Growing::new(&path).add_periods(periods);
        let (mut worker, rig) = Rig::worker(vec![(CheckpointSource::Recording, path)], Some("T"));
        worker.first_piece = first_piece;
        (dir, worker, rig)
    }

    #[test]
    fn a_backlog_is_made_one_decode_group_at_a_time() {
        let (dir, mut worker, rig) = recording("groups", 7, 60 * SR);
        assert_eq!(run_to_idle(&mut worker), Step::Idle);
        let spans = rig.spans();
        assert!(spans.len() >= 4, "{} pieces", spans.len());
        assert!(spans.iter().all(|s| s.end_sample - s.start_sample <= 30 * SR as u64), "a piece holds more than one group");
        assert_eq!(rig.progress().pieces, spans.len());
        assert_contiguous(&spans, CheckpointSource::Recording);
        // Core's own check, on the whole recording.
        let whole: Vec<f32> = read_i16(&dir.join("a.wav")).unwrap().iter().map(|&s| s as f32 / 32768.0).collect();
        let target = minutes_core::decode_groups::WHISPER_GROUP_TARGET_SAMPLES;
        let plan = minutes_core::decode_groups::DecodePlan::for_source(&whole, target);
        for span in &spans {
            let (start, end) = (span.start_sample as usize, span.end_sample as usize);
            assert!(plan.matches_span(&whole[start..end], start, target), "core rejects {start}..{end}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_piece_that_ends_in_time_is_kept_and_no_new_one_starts_after_stop() {
        let (dir, worker, rig) = recording("stop-in-time", 7, 60 * SR);
        rig.gate.close();
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        wait_until("a piece runs", || rig.gate.inside.load(Ordering::SeqCst));
        session.request_stop();
        assert!(session.busy(), "a piece runs");
        let gate = rig.gate.clone();
        let opener = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            gate.open();
        });
        let finished = session.finish(Duration::from_secs(20));
        opener.join().unwrap();
        assert_eq!(finished.checkpoint.expect("the piece is in the checkpoint").spans.len(), 1);
        assert_eq!(rig.calls.lock().unwrap().len(), 1, "a second piece started after Stop");
        assert_eq!(rig.models.live.load(Ordering::SeqCst), 0, "Stop went on with the model loaded");
        let mut next = FakeWorker::start(&rig);
        wait_until("the worker has the model", || next.has_model());
        next.finish();
        assert_eq!(rig.models.most.load(Ordering::SeqCst), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_piece_that_does_not_end_in_time_keeps_the_worker_waiting() {
        let (dir, worker, rig) = recording("stop-too-long", 4, FIRST_PIECE);
        rig.gate.close();
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        wait_until("a piece runs", || rig.gate.inside.load(Ordering::SeqCst));
        assert!(session.finish(Duration::from_millis(100)).checkpoint.is_none());
        let mut next = FakeWorker::start(&rig);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!next.has_model(), "the app still holds its model");
        rig.gate.open();
        wait_until("the worker has the model", || next.has_model());
        next.finish();
        assert_eq!(rig.models.most.load(Ordering::SeqCst), 1, "two models at once");
        std::fs::remove_dir_all(dir).ok();
    }

    /// Stop goes on, and the piece still reaches the job before the worker has the model.
    #[test]
    fn a_piece_that_ends_after_stop_goes_to_the_job() {
        let (dir, worker, rig) = recording("stop-late", 4, FIRST_PIECE);
        rig.gate.close();
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        wait_until("a piece runs", || rig.gate.inside.load(Ordering::SeqCst));
        let finished = session.finish(Duration::from_millis(100));
        assert_eq!(finished.checkpoint.as_ref().map_or(0, |c| c.spans.len()), 0);
        assert_eq!(finished.hints_title, Some(Some("T".into())), "the job needs the hints of the late piece");
        assert!(finished.event.is_some());
        let files = JobFiles { job: dir.join("job.json"), checkpoint: dir.join("job.checkpoint.json") };
        std::fs::write(&files.job, b"{}").unwrap();
        let saved = files.checkpoint.clone();
        let mut next = FakeWorker::start(&rig);
        rig.gate.open();
        wait_until("the piece ends", || rig.shared.lock().unwrap().progress.pieces == 1);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!next.has_model(), "the worker went on before the job had the piece");
        finished.late.expect("a piece runs").0.send(files).unwrap();
        wait_until("the worker has the model", || next.has_model());
        let checkpoint = minutes_core::transcript_checkpoint::load_checkpoint_file(&saved).expect("the job has the piece");
        assert_eq!(checkpoint.spans, rig.spans());
        assert_eq!(checkpoint.spans.len(), 1);
        next.finish();
        assert_eq!(rig.models.most.load(Ordering::SeqCst), 1, "two models at once");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_late_piece_of_a_deleted_job_is_not_written() {
        let (dir, worker, rig) = recording("stop-late-deleted", 4, FIRST_PIECE);
        rig.gate.close();
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        wait_until("a piece runs", || rig.gate.inside.load(Ordering::SeqCst));
        let late = session.finish(Duration::from_millis(100)).late.expect("a piece runs");
        let saved = dir.join("job.checkpoint.json");
        late.0.send(JobFiles { job: dir.join("job.json"), checkpoint: saved.clone() }).unwrap();
        let mut next = FakeWorker::start(&rig);
        rig.gate.open();
        wait_until("the worker has the model", || next.has_model());
        next.finish();
        assert!(!saved.exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stop_during_the_first_load_never_gives_two_models() {
        let (dir, worker, rig) = recording("stop-load", 4, FIRST_PIECE);
        rig.gate.at_load.store(true, Ordering::SeqCst);
        rig.gate.close();
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        wait_until("the model loads", || rig.gate.inside.load(Ordering::SeqCst));
        session.finish(Duration::from_millis(100));
        let mut next = FakeWorker::start(&rig);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!next.has_model(), "the app still loads its model");
        rig.gate.open();
        wait_until("the worker has the model", || next.has_model());
        next.finish();
        assert_eq!(rig.models.most.load(Ordering::SeqCst), 1, "two models at once");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stop_with_no_piece_loads_no_model_and_leaves_it_free() {
        let (dir, worker, rig) = recording("stop-nothing", 1, FIRST_PIECE);
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!session.busy());
        assert!(session.finish(Duration::from_secs(20)).checkpoint.is_none());
        assert!(rig.events.lock().unwrap().is_empty());
        assert!(crate::modellock::try_rolling(&rig.lock_dir).is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    /// A second recording starts while the worker transcribes the last meeting.
    #[test]
    fn a_recording_waits_for_the_worker_before_it_loads_the_model() {
        let (dir, worker, rig) = recording("second", 5, FIRST_PIECE);
        let mut last_meeting = FakeWorker::start(&rig);
        wait_until("the worker has the model", || last_meeting.has_model());
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        wait_until("rolling says that it waits", || session.progress().waiting);
        assert!(rig.events.lock().unwrap().is_empty(), "rolling made a transcriber");
        assert!(rig.hint_titles.lock().unwrap().is_empty(), "no piece started, so no title is fixed yet");
        assert!(session.progress().behind_secs > 0.0);
        last_meeting.finish();
        wait_until("rolling catches up", || session.progress().pieces >= 3);
        assert!(!session.progress().waiting);
        session.finish(Duration::from_secs(20));
        assert_eq!(rig.models.most.load(Ordering::SeqCst), 1, "two models at once");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_lock_that_fails_does_not_say_that_the_last_meeting_is_transcribed() {
        let (dir, mut worker, rig) = recording("no-lock", 5, FIRST_PIECE);
        std::fs::create_dir(rig.lock_dir.join("model.lock")).unwrap();
        assert_eq!(worker.step(), Step::Idle);
        assert!(rig.events.lock().unwrap().is_empty(), "a model without the lock");
        assert!(!rig.progress().waiting && rig.progress().behind_secs > 0.0);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_worker_gets_the_model_at_the_next_piece_and_rolling_goes_on_after_it() {
        let (dir, worker, rig) = recording("yield", 7, 60 * SR);
        rig.gate.close();
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        wait_until("a piece runs", || rig.gate.inside.load(Ordering::SeqCst));
        let mut retry = FakeWorker::start(&rig);
        wait_until("the worker asks", || crate::modellock::worker_wants(&rig.lock_dir));
        rig.gate.open();
        wait_until("the worker has the model", || retry.has_model());
        assert_eq!(rig.calls.lock().unwrap().len(), 1, "the worker waited for more than the piece that ran");
        retry.finish();
        wait_until("rolling goes on", || session.progress().pieces >= 4);
        let finished = session.finish(Duration::from_secs(20));
        let spans = finished.checkpoint.unwrap().spans;
        assert_contiguous(&spans, CheckpointSource::Recording);
        assert_eq!(rig.models.most.load(Ordering::SeqCst), 1, "two models at once");
        std::fs::remove_dir_all(dir).ok();
    }

    /// A thread that has nothing to do still holds the model, and gives it up for the worker.
    #[test]
    fn an_idle_thread_gives_the_model_to_the_worker() {
        let (dir, worker, rig) = recording("idle-yield", 3, FIRST_PIECE);
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        wait_until("two pieces", || session.progress().pieces >= 2);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(rig.models.live.load(Ordering::SeqCst), 1, "the idle thread keeps the model");
        let mut retry = FakeWorker::start(&rig);
        wait_until("the worker has the model", || retry.has_model());
        retry.finish();
        session.finish(Duration::from_secs(20));
        assert_eq!(rig.models.most.load(Ordering::SeqCst), 1, "two models at once");
        std::fs::remove_dir_all(dir).ok();
    }

    /// Quit ends the process, and `modellock` tests that. A dropped session ends the same way
    /// inside the process: after its piece, with the model released.
    #[test]
    fn a_dropped_session_releases_the_model_after_its_piece() {
        let (dir, worker, rig) = recording("dropped", 4, FIRST_PIECE);
        rig.gate.close();
        let session = Session::spawn(worker, rig.stop.clone(), rig.shared.clone()).unwrap();
        wait_until("a piece runs", || rig.gate.inside.load(Ordering::SeqCst));
        drop(session);
        let mut next = FakeWorker::start(&rig);
        rig.gate.open();
        wait_until("the worker has the model", || next.has_model());
        next.finish();
        assert_eq!(rig.models.most.load(Ordering::SeqCst), 1, "two models at once");
        std::fs::remove_dir_all(dir).ok();
    }
}
