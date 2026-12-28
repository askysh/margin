//! Recording. This is the same sequence as upstream's `minutes record`, run in-process on a
//! worker thread (docs/research.md §1.2), plus live-transcript tailing with "You / Them"
//! guesses (docs/research.md §1.3, DECISIONS.md D8).
//!
//! A recording stays "active" from Start until its audio is queued for processing,
//! including the seconds spent finalizing after Stop. Quit and Reset look at that state,
//! so they can never cut a recording off half-saved.
//!
//! The job's title is the title that rolling transcription made its decode hints from,
//! which is the title when its first piece started (D96). Core makes the final hints
//! from the job's title, so the two must be the same. Without pieces, the job gets the
//! title at Stop. The recorder passes each title change to the rolling session.

use crate::appname::APP_NAME;
use crate::growing::Growing;
use crate::loudness::{self, Loudness};
use crate::{capturewatch, corecfg, events, paths, processing, silencewatch};
use chrono::{DateTime, Local};
use minutes_core::capture::{self, RecordingIntent, RecordingStartedContext};
use minutes_core::config::{Config, SourcesConfig};
use minutes_core::pid::{self, CaptureMode};
use minutes_core::{jobs, live_transcript, notes};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A WAV smaller than this (header plus about a second of audio) holds nothing worth
/// processing.
const MIN_USEFUL_WAV_BYTES: u64 = 44 + 16_000 * 2;
pub const ALREADY_STOPPING: &str = "Already stopping.";
const ENDED: &str = "That recording already ended.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Mic + system audio (Zoom, Meet, Teams…).
    Call,
    /// Mic only.
    InPerson,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveLine {
    pub line: usize,
    pub offset_ms: u64,
    pub text: String,
    /// "you" | "them" when the call-mode heuristic is confident.
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecorderView {
    pub recording: bool,
    pub stopping: bool,
    /// True while Stop waits for the piece that rolling transcription is on (D114).
    pub finishing: bool,
    pub kind: Option<Kind>,
    pub title: Option<String>,
    pub started_at: Option<String>,
    pub elapsed_secs: u64,
    pub level: u32,
    pub lines: Vec<LiveLine>,
    pub notes: String,
    /// Rolling transcription, while it runs: how far it is behind, and why it stopped, if
    /// it did. The UI does not show it yet.
    pub rolling: Option<crate::rolling::Progress>,
    /// The alert is the dead microphone one, so the live view offers Change microphone.
    pub capture_alert_mic: bool,
    /// On Hold: nothing is recorded until Resume (D205).
    pub held: bool,
    /// The microphone is muted. Only a call can mute it (D206).
    pub muted: bool,
    /// Screen snapshots taken so far (D207).
    pub snaps: usize,
    /// What the check of the audio says now (capturewatch.rs): a sentence about a problem,
    /// and the levels of the two sides (D99, D117).
    #[serde(flatten)]
    pub capture: capturewatch::Shown,
    /// "Is this Weekly review?", after a start by hand at the time of a meeting (D118).
    pub question: Option<crate::calendar::suggest::Question>,
}

/// The question about the calendar event of this recording, and the answer of the user.
#[derive(Default)]
enum Asked {
    /// Not asked, or the calendars are not read yet.
    #[default]
    No,
    Open(crate::calendar::suggest::Question),
    Dismissed,
    Picked(crate::calendar::Event),
}

struct Active {
    session: u64,
    kind: Kind,
    /// The title now: the one typed in the window.
    title: Option<String>,
    started_at: DateTime<Local>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Result<(), String>>>,
    wav: PathBuf,
    lines: Vec<LiveLine>,
    notes: String,
    stopping: bool,
    /// Rolling transcription was on a piece when Stop came.
    finishing: bool,
    /// Transcribes finished pieces while recording (rolling.rs).
    rolling: Option<crate::rolling::Session>,
    /// The Apple Speech live transcript, in place of core's (applespeech.rs, D56).
    apple: Option<crate::applespeech::Session>,
    /// Power source and thermal state at Start, for the job facts (jobfacts.rs, D98).
    machine_at_start: crate::jobfacts::Machine,
    /// On Hold since then (D205). Core writes nothing while held.
    held_since: Option<DateTime<Local>>,
    /// The spans that were on Hold, for the meeting file.
    holds: Vec<crate::capturelog::Hold>,
    /// The time of every finished hold, so the clock shows recorded time.
    held_total: chrono::Duration,
    /// A Resume the ticker has not told its watch about yet.
    resumed: bool,
    /// The mute that the user was told about (D206). Core follows its own file, so `mic_muted`
    /// has the real state.
    muted: bool,
    /// Screen snapshots of this recording (D207), and the folder their images wait in.
    snaps: Vec<crate::capturelog::Snap>,
    screens_dir: PathBuf,
    snap_policy: crate::screens::AutoPolicy,
    /// What the ticker's check of the files says now.
    capture: capturewatch::Shown,
    /// When the call output was lost, for the finished meeting (D117).
    call_lost: Vec<capturewatch::Lost>,
    /// The end of core's log at Start, so that only lines of this recording are read.
    core_log_from: u64,
    /// Where a clock time is in the audio of the call. Core's log has clock times.
    timeline: capturewatch::Timeline,
    /// How loud each side of a call was in the last minutes (loudness.rs).
    loudness: Loudness,
    /// The calendars as they were at Start (D118).
    calendar: Arc<crate::calendar_lookup::Lookup>,
    asked: Asked,
    /// When the sides of a call last had sound (calldetect.rs).
    heard: crate::calldetect::Sound,
}

impl Active {
    /// Recorded time: wall time since Start, less the time on Hold. The audio and the
    /// transcript count this time, so the clock does too.
    fn recorded_secs(&self, now: DateTime<Local>) -> u64 {
        recorded_secs(self.started_at, self.held_total, self.held_since, now)
    }

    fn capture_log(&self) -> crate::capturelog::CaptureLog {
        crate::capturelog::CaptureLog { holds: self.holds.clone(), screens_dir: Some(self.screens_dir.clone()), snaps: self.snaps.clone(), started_at: Some(self.started_at) }
    }
}

fn recorded_secs(started_at: DateTime<Local>, held_total: chrono::Duration, held_since: Option<DateTime<Local>>, now: DateTime<Local>) -> u64 {
    let held_now = held_since.map_or(chrono::Duration::zero(), |since| now - since);
    (now - started_at - held_total - held_now).num_seconds().max(0) as u64
}

/// Closes the hold that started at `since`. `at_secs` is the recorded time where it sits.
fn close_hold(since: DateTime<Local>, now: DateTime<Local>, at_secs: u64) -> crate::capturelog::Hold {
    crate::capturelog::Hold { from: since, to: now.max(since), at_secs }
}

#[derive(Default)]
pub struct Recorder {
    active: Mutex<Option<Active>>,
    sessions: AtomicU64,
    /// Held while the window gets a view, so an older view never comes after a newer one.
    telling: Mutex<()>,
    /// Why the last capture thread ended with an error. Stop reads the thread's result, so
    /// the ticker, which needs the reason for a notification, reads it here.
    capture_error: Mutex<Option<String>>,
}

pub fn recorder() -> &'static Recorder {
    static R: OnceLock<Recorder> = OnceLock::new();
    R.get_or_init(Recorder::default)
}

/// The titles of a job at Stop (D96).
#[derive(Debug, PartialEq)]
struct JobTitles {
    /// The title to queue the job with. The final pass makes its decode hints from it, as
    /// rolling transcription did with the fixed title.
    queued: Option<String>,
    /// A title that is typed or changed after the first piece started, and that the meeting
    /// must get. `None` when the title did not change since, or when it was cleared (the
    /// fixed title stays).
    typed: Option<String>,
}

/// `fixed` is the title that the hints of the pieces came from, and it is `Some` only when
/// the checkpoint has pieces: without them, no hints are at stake. The outer `None` then
/// gives the job the title at Stop, with no marker. `stop` is the title at Stop.
fn job_titles(fixed: Option<Option<&str>>, stop: Option<&str>) -> JobTitles {
    match fixed {
        None => JobTitles { queued: stop.map(str::to_string), typed: None },
        Some(fixed) => JobTitles {
            queued: fixed.map(str::to_string),
            typed: stop.filter(|t| Some(*t) != fixed).map(str::to_string),
        },
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Stopped {
    pub job_id: String,
    pub title: Option<String>,
}

impl Recorder {
    /// True from Start until the audio is safely queued (so also while stopping).
    pub fn is_recording(&self) -> bool {
        self.active.lock().unwrap().is_some()
    }

    /// For how long neither side of a call recording had sound, and whether the call side
    /// had some in the last `within`. Without a call recording: no time, and no sound.
    pub fn sound(&self, within: Duration) -> (Duration, bool) {
        self.active.lock().unwrap().as_ref().filter(|a| a.kind == Kind::Call).map_or((Duration::ZERO, false), |a| {
            a.heard.now(Instant::now(), within)
        })
    }

    /// The kind of the recording that runs, also while it stops.
    pub fn kind(&self) -> Option<Kind> {
        self.active.lock().unwrap().as_ref().map(|a| a.kind)
    }

    /// (recording, stopping), without a copy of the live lines.
    pub fn status(&self) -> (bool, bool) {
        self.active.lock().unwrap().as_ref().map_or((false, false), |a| (true, a.stopping))
    }

    /// Tell the window what the recorder does now.
    fn tell(&self) -> RecorderView {
        let _one = self.telling.lock().unwrap_or_else(|e| e.into_inner());
        let view = self.view();
        events::emit("recorder", &view);
        view
    }

    pub fn view(&self) -> RecorderView {
        let guard = self.active.lock().unwrap();
        match guard.as_ref() {
            None => RecorderView {
                recording: false,
                stopping: false,
                finishing: false,
                kind: None,
                title: None,
                started_at: None,
                elapsed_secs: 0,
                level: 0,
                lines: vec![],
                notes: String::new(),
                rolling: None,
                capture_alert_mic: false,
                held: false,
                muted: false,
                snaps: 0,
                capture: Default::default(),
                question: None,
            },
            Some(a) => {
                let held = a.held_since.is_some();
                // An alert about the audio says nothing while nothing is recorded.
                let capture = if a.stopping || held { Default::default() } else { a.capture.clone() };
                RecorderView {
                    recording: true,
                    stopping: a.stopping,
                    finishing: a.finishing,
                    kind: Some(a.kind),
                    title: a.title.clone(),
                    started_at: Some(a.started_at.to_rfc3339()),
                    elapsed_secs: a.recorded_secs(Local::now()),
                    level: if a.stopping || held || a.capture.dead { 0 } else { capture::audio_level() },
                    lines: a.lines.clone(),
                    notes: a.notes.clone(),
                    rolling: a.rolling.as_ref().map(|r| r.progress()),
                    capture_alert_mic: capture.alert.as_deref() == Some(capturewatch::MIC_TEXT),
                    capture,
                    question: match &a.asked {
                        Asked::Open(question) if !a.stopping => Some(question.clone()),
                        _ => None,
                    },
                    held,
                    muted: mic_muted(a.kind),
                    snaps: a.snaps.len(),
                }
            }
        }
    }

    pub fn set_notes(&self, text: String) {
        let mut guard = self.active.lock().unwrap();
        // After Stop, the notes sent with Stop are final; a late autosave must not win.
        if let Some(a) = guard.as_mut().filter(|a| !a.stopping) {
            a.notes = text.clone();
            drop(guard);
            // Crash safety: keep the draft on disk while recording.
            let _ = crate::fsutil::write_atomic(&paths::drafts_dir().join("current.md"), text.as_bytes(), Some(0o600));
        }
    }

    /// Ask which meeting this is, once the calendars are read.
    fn ask(&self, session: u64, lookup: &crate::calendar_lookup::Lookup) {
        let choices = lookup.choices();
        let Some(question) = crate::calendar::suggest::question(&choices, lookup.started()) else { return };
        match self.active.lock().unwrap().as_mut().filter(|a| a.session == session && matches!(a.asked, Asked::No)) {
            Some(a) => a.asked = Asked::Open(question),
            None => return,
        }
        self.tell();
    }

    /// The user says that the recording is of this event. The title goes to the recording, as if
    /// the user typed it. The people and the folder wait until the meeting is ready, and nothing
    /// goes to the decoder, so the pieces that are done stay valid (D105).
    pub fn pick_meeting(&self, id: &str) -> Result<Option<String>, String> {
        let gone = || "This question is not open any more.".to_string();
        let title = {
            let mut guard = self.active.lock().unwrap();
            let a = guard.as_mut().filter(|a| !a.stopping && matches!(a.asked, Asked::Open(_))).ok_or_else(gone)?;
            let event = crate::calendar::suggest::pick(&a.calendar.choices(), id).cloned().ok_or_else(gone)?;
            let title = a.title.clone().or(Some(event.title.clone()));
            a.asked = Asked::Picked(event);
            title
        };
        self.set_title(title.clone());
        Ok(title)
    }

    pub fn dismiss_question(&self) {
        if let Some(a) = self.active.lock().unwrap().as_mut().filter(|a| matches!(a.asked, Asked::Open(_))) {
            a.asked = Asked::Dismissed;
        }
        self.tell();
    }

    /// The title now. Rolling transcription uses it until its first piece starts, and
    /// ignores it after that (D96).
    pub fn set_title(&self, title: Option<String>) {
        let changed = match self.active.lock().unwrap().as_mut().filter(|a| !a.stopping) {
            Some(a) => {
                a.title = title.filter(|t| !t.trim().is_empty());
                if let Some(r) = &a.rolling {
                    r.set_title(a.title.clone());
                }
                true
            }
            None => false,
        };
        if changed {
            // The sidebar and menu bar show the title.
            self.tell();
        }
    }

    /// Hold (D205): the devices stay open and nothing is written until Resume, so the break
    /// is not in the audio or the transcript. Holding twice is not an error.
    pub fn hold(&self) -> Result<RecorderView, String> {
        self.set_held(true)
    }

    /// Resume after Hold, in the same meeting file. Resuming when not held is not an error.
    pub fn resume(&self) -> Result<RecorderView, String> {
        self.set_held(false)
    }

    fn set_held(&self, held: bool) -> Result<RecorderView, String> {
        {
            let mut guard = self.active.lock().unwrap();
            let a = guard.as_mut().ok_or("Not recording.")?;
            if a.stopping {
                return Err(ALREADY_STOPPING.into());
            }
            let now = Local::now();
            match (held, a.held_since) {
                (true, None) => {
                    capture::set_capture_held(true);
                    a.held_since = Some(now);
                    tracing::info!("recording on hold");
                }
                (false, Some(since)) => {
                    let at_secs = a.recorded_secs(now);
                    capture::set_capture_held(false);
                    a.holds.push(close_hold(since, now, at_secs));
                    a.held_total += now - since;
                    a.held_since = None;
                    a.resumed = true;
                    tracing::info!(held_secs = (now - since).num_seconds(), "recording resumed");
                }
                _ => {}
            }
        }
        let view = self.view();
        events::emit("recorder", &view);
        events::refresh_tray();
        Ok(view)
    }

    /// Mute or unmute the microphone of a call (D206). Core writes digital silence to the
    /// microphone stem while muted, so the two stems stay aligned and the speaker pipeline
    /// sees a silent "you". A recording in the room has only the microphone: muting it
    /// would record nothing, which Hold already does, so it is refused.
    pub fn set_mic_muted(&self, muted: bool) -> Result<RecorderView, String> {
        {
            let mut guard = self.active.lock().unwrap();
            let a = guard.as_mut().ok_or("Not recording.")?;
            if a.stopping {
                return Err(ALREADY_STOPPING.into());
            }
            if a.kind != Kind::Call {
                return Err("Mute works on a call. To pause a meeting in the room, use Hold.".into());
            }
            if mic_muted(a.kind) != muted {
                minutes_core::streaming::set_mic_muted_with_sentinel(muted);
                a.muted = mic_muted(a.kind);
                if a.muted != muted {
                    let failed = if muted { "Your microphone is still recorded." } else { "Your microphone is still muted." };
                    return Err(format!("{failed} {APP_NAME} can't change the file {}.", minutes_core::streaming::mic_mute_sentinel_path().display()));
                }
                tracing::info!(muted, "microphone mute changed");
            }
            a.muted = muted;
        }
        let view = self.view();
        events::emit("recorder", &view);
        events::refresh_tray();
        Ok(view)
    }

    /// True while recording `session` runs and is not stopping.
    pub fn is_session(&self, session: u64) -> bool {
        self.active.lock().unwrap().as_ref().is_some_and(|a| a.session == session && !a.stopping)
    }

    /// Where a snapshot goes now, and the recorded time it sits at (D207). Not while held:
    /// the break is not part of the meeting.
    pub fn snap_target(&self) -> Result<(PathBuf, u64), String> {
        let guard = self.active.lock().unwrap();
        let a = guard.as_ref().ok_or("Not recording.")?;
        if a.stopping {
            return Err(ALREADY_STOPPING.into());
        }
        if a.held_since.is_some() {
            return Err("The recording is on hold. Resume it to snap the screen.".into());
        }
        Ok((a.screens_dir.clone(), a.recorded_secs(Local::now())))
    }

    /// Auto-capture asks whether a screen with this hash is worth keeping.
    pub fn snap_due(&self, hash: u64, now: Instant) -> bool {
        let guard = self.active.lock().unwrap();
        guard.as_ref().is_some_and(|a| !a.stopping && a.held_since.is_none() && a.snap_policy.due(now, hash))
    }

    /// False when the snapshot came too late to keep: Stop took the log, or Hold began while
    /// the helper ran. The caller then deletes the image, so nothing from a held span or
    /// after Stop stays on disk.
    pub fn add_snap(&self, snap: crate::capturelog::Snap, hash: Option<u64>, now: Instant) -> bool {
        {
            let mut guard = self.active.lock().unwrap();
            let Some(a) = guard.as_mut().filter(|a| !a.stopping && a.held_since.is_none()) else { return false };
            a.snap_policy.kept(now, hash);
            a.snaps.push(snap);
            // A crash must not part the pictures from their recording.
            crate::capturelog::save(crate::capturelog::CURRENT, &a.capture_log());
        }
        events::emit("recorder", self.view());
        true
    }

    /// `offer` is the calendar event whose offer the person clicked.
    pub fn start(&self, kind: Kind, title: Option<String>, offer: Option<crate::calendar::Event>) -> Result<RecorderView, String> {
        if self.is_recording() {
            return Err("Already recording.".into());
        }
        // Slow checks (device listing, process scan) run without holding the lock, so the
        // UI can keep asking for the recorder state meanwhile.
        let simulate = simulated_source();
        let system_audio_granted = match simulate {
            None => ensure_permissions(kind)?,
            Some(_) => false,
        };
        // Apple Speech, when chosen and ready, replaces core's Whisper live transcript (D56).
        let apple_locale = crate::applespeech::chosen_locale();
        let apple_locale = match apple_locale {
            Some(locale) if crate::applespeech::ready(&locale) => Some(locale),
            Some(_) => {
                events::emit("error-toast", "Apple Speech is not ready on this Mac, so this live transcript uses Whisper.");
                None
            }
            None => None,
        };
        let mut cfg = session_config(kind);
        if apple_locale.is_some() {
            cfg.live_transcript.recording_sidecar = false;
        }
        // A recording needs a place at once. The start page then says what happened (D134).
        let gone = crate::homenotes::is_gone(&cfg.output_dir);
        cfg.ensure_dirs().map_err(|e| match gone {
            true => format!("Your meetings folder, {}, is not there, and {APP_NAME} can't make it: {e}. Connect its disk, or choose another folder in Settings → General.", cfg.output_dir.display()),
            false => format!("Couldn't create the meetings folder: {e}"),
        })?;
        if gone {
            crate::homenotes::made_again(&cfg.output_dir);
            events::emit("error-toast", format!("Your meetings folder was gone, so {APP_NAME} made it again for this recording: {}.", cfg.output_dir.display()));
        }
        let intent = match kind {
            Kind::Call => RecordingIntent::Call,
            Kind::InPerson => RecordingIntent::Room,
        };
        if simulate.is_none() {
            let preflight = capture::preflight_recording(CaptureMode::Meeting, Some(intent), false, &cfg)?;
            if let Some(reason) = preflight.blocking_reason {
                return Err(reason);
            }
            for warning in preflight.warnings.iter().filter(|w| !(system_audio_granted && is_screen_recording_warning(w))) {
                tracing::info!(%warning, "recording preflight");
            }
        }
        if pid::inspect_pid_file(&pid::live_transcript_pid_path()).is_active() {
            return Err("A live transcript session is already running.".into());
        }
        if pid::inspect_pid_file(&pid::voice_pid_path()).is_active() {
            return Err("A voice session is open. Close it before recording.".into());
        }
        minutes_core::sensitive::ensure_inactive_for_recording().map_err(|e| e.to_string())?;

        let mut guard = self.active.lock().unwrap();
        if guard.is_some() {
            return Err("Already recording.".into());
        }
        if let Ok(Some(owner)) = pid::check_recording() {
            return Err(format!("Another recording is in progress (process {owner})."));
        }
        // Audio left by a crash would block the new capture, and would be processed under
        // this meeting's title. Keep it, but out of the way.
        match recover_leftover_capture(&cfg) {
            Ok(None) => {}
            Ok(Some(moved)) => {
                tracing::warn!(path = %moved.display(), "moved an unfinished earlier capture aside");
                events::emit("error-toast", format!("Audio from an interrupted recording was saved to {}.", moved.display()));
            }
            // Core writes to the same file, so a start would destroy the audio.
            Err(still) => return Err(format!("The audio of an earlier recording is in {}, and {APP_NAME} can't move it away. Make some space on the disk, then try again.", still.parent().unwrap_or(&still).display())),
        }
        // Stale lines from the previous meeting would otherwise show until core truncates
        // the file, which happens a moment into capture.
        let _ = std::fs::write(pid::live_transcript_jsonl_path(), b"");

        pid::create().map_err(|e| format!("Couldn't start recording: {e}"))?;
        let started_at = Local::now();
        let _ = pid::write_recording_metadata_with_context(CaptureMode::Meeting, None);
        let _ = notes::save_recording_start();
        notes::clear_consent();
        let _ = std::fs::remove_file(paths::drafts_dir().join("current.md"));
        // Core reads the mute sentinel when the capture opens. One left by a crash would
        // mute this call from its first second (D206).
        minutes_core::streaming::clear_mic_mute_for_new_recording();
        capture::set_capture_held(false);

        // A warning that the last recording left is not about this one.
        let _ = silencewatch::take();
        let core_log_from = capturewatch::CoreLog::from_end(minutes_core::logging::log_path()).position();
        let stop = Arc::new(AtomicBool::new(false));
        let silence_level = cfg.recording.silence_threshold;
        let wav = pid::current_wav_path();
        let sim_lines = apple_locale.is_none();
        let handle = {
            let (stop, wav) = (stop.clone(), wav.clone());
            std::thread::Builder::new()
                .name("margin-capture".into())
                .spawn(move || {
                    if let Some(source) = simulate {
                        return simulate_capture(&source, &wav, &stop, sim_lines);
                    }
                    capture::record_to_wav_with_lifecycle(
                        &wav,
                        stop,
                        &cfg,
                        Some(RecordingStartedContext {
                            session_id: None,
                            source: "capture".into(),
                            capabilities: vec![
                                "audio.capture".into(),
                                "live.utterance.final".into(),
                                format!("intent.{}", intent.as_str()),
                            ],
                        }),
                    )
                    .map_err(|e| e.to_string())
                })
                .map_err(|e| {
                    let _ = pid::remove();
                    e.to_string()
                })?
        };

        let session = self.sessions.fetch_add(1, Ordering::SeqCst) + 1;
        let machine_at_start = crate::jobfacts::Machine::now();
        let title = title.filter(|t| !t.trim().is_empty());
        // The calendars are read once, now and beside the recording: a calendar of the Mac can
        // take some seconds.
        let calendar = Arc::new(crate::calendar_lookup::Lookup::new(started_at, offer));
        let reader = calendar.clone();
        let _ = std::thread::Builder::new().name("margin-calendar-lookup".into()).spawn(move || recorder().ask(session, &reader));
        let rolling = crate::rolling::start(kind == Kind::Call, &wav, title.clone(), started_at, calendar.clone());
        let apple = apple_locale.and_then(|locale| {
            let sources = match (kind, capture::stem_paths_for(&wav)) {
                (Kind::Call, Some(stems)) => vec![(stems.voice, Some("you")), (stems.system, Some("them"))],
                _ => vec![(wav.clone(), None)],
            };
            crate::applespeech::start(&locale, sources)
        });
        *guard = Some(Active {
            session,
            kind,
            title,
            started_at,
            stop,
            handle: Some(handle),
            wav,
            lines: vec![],
            notes: String::new(),
            stopping: false,
            finishing: false,
            rolling,
            apple,
            machine_at_start,
            held_since: None,
            holds: Vec::new(),
            held_total: chrono::Duration::zero(),
            resumed: false,
            muted: false,
            snaps: Vec::new(),
            screens_dir: paths::drafts_dir().join(format!("{}{}", crate::capturelog::WAITING, started_at.format("%Y%m%d-%H%M%S"))),
            snap_policy: Default::default(),
            capture: Default::default(),
            call_lost: Vec::new(),
            core_log_from,
            timeline: Default::default(),
            loudness: Loudness::default(),
            calendar,
            asked: Asked::No,
            heard: crate::calldetect::Sound::new(Instant::now(), silence_level),
        });
        *self.capture_error.lock().unwrap() = None;
        drop(guard);
        crate::claude_job::stop_for_recording();
        crate::ollama_proxy::let_go_while_recording(crate::claude_job::any_run);
        spawn_ticker(session);
        // A shared screen is a call's; an in-person meeting has none to snap.
        if kind == Kind::Call {
            crate::screens::spawn_auto(session);
        }
        let view = self.tell();
        events::refresh_tray();
        Ok(view)
    }

    /// Stop, queue the processing job, and start the worker. `notes` and `title` are the
    /// UI's latest values, which may be newer than the last debounced update.
    pub fn stop(&self, notes: Option<String>, title: Option<String>) -> Result<Stopped, String> {
        self.stop_session(None, notes, title)
    }

    fn stop_session(&self, session: Option<u64>, notes: Option<String>, title: Option<String>) -> Result<Stopped, String> {
        let (handle, rolling, apple, rolling_on) = {
            let mut guard = self.active.lock().unwrap();
            let a = guard.as_mut().ok_or("Not recording.")?;
            if session.is_some_and(|s| s != a.session) {
                return Err(ENDED.into());
            }
            if a.stopping {
                return Err(ALREADY_STOPPING.into());
            }
            a.stopping = true;
            // Stop during a hold ends the hold there. Core stays held until the capture
            // thread ends, so its last flush writes no held audio.
            if let Some(since) = a.held_since {
                let now = Local::now();
                let at_secs = a.recorded_secs(now);
                a.holds.push(close_hold(since, now, at_secs));
                a.held_total += now - since;
                a.held_since = None;
            }
            if let Some(n) = notes {
                a.notes = n;
            }
            if let Some(t) = title {
                a.title = Some(t).filter(|t| !t.trim().is_empty());
            }
            a.stop.store(true, Ordering::SeqCst);
            let rolling_on = a.rolling.is_some();
            // A piece that starts in the last moment uses the title that the job gets. No new
            // piece starts after that, so Stop waits for one piece at most (D114).
            if let Some(r) = &a.rolling {
                r.set_title(a.title.clone());
                r.request_stop();
                a.finishing = r.busy();
            }
            (a.handle.take(), a.rolling.take(), a.apple.take(), rolling_on)
        };
        self.tell();
        let capture_result = handle
            .map(|h| h.join().unwrap_or_else(|_| Err("The recorder crashed.".into())))
            .unwrap_or(Ok(()));
        let finished_at = Local::now();
        capture::set_capture_held(false);
        *self.capture_error.lock().unwrap() = capture_result.as_ref().err().cloned();
        // The last Apple Speech lines come once the helpers have the end of the audio.
        if let Some(apple) = apple {
            apple.finish(Duration::from_secs(10));
        }
        // Pieces transcribed during the meeting; core transcribes the rest.
        let rolling_done = rolling.map(|r| r.finish(crate::rolling::STOP_WAIT));
        let checkpoint = rolling_done.as_ref().and_then(|done| done.checkpoint.clone());
        // The fixed title counts only when pieces went to the job. A piece that finished
        // inside STOP_WAIT is in the checkpoint. A piece that is dropped is not.
        let fixed_title = rolling_done.as_ref().filter(|done| done.checkpoint.is_some()).and_then(|done| done.hints_title.clone());
        // The event that the hints of the pieces came from.
        let event = rolling_done.as_ref().filter(|done| done.checkpoint.is_some()).and_then(|done| done.event.clone());
        let rolling_progress = rolling_done.map(|done| done.progress);
        let (wav, titles, started_at, draft, lines, kind, machine_at_start, mut lost, core_log_from, timeline, calendar, asked, capture_log) = {
            let mut guard = self.active.lock().unwrap();
            let a = guard.as_mut().expect("active while stopping");
            // Lines the sidecar wrote after the last tick, such as the final utterance.
            let tail = read_live_lines(a.kind, &a.wav, a.lines.last().map_or(0, |l| l.line), &a.loudness);
            append_lines(&mut a.lines, tail);
            (a.wav.clone(), job_titles(fixed_title.as_ref().map(|t| t.as_deref()), a.title.as_deref()), a.started_at, a.notes.clone(), a.lines.clone(), a.kind, a.machine_at_start.clone(), a.call_lost.clone(), a.core_log_from, a.timeline.clone(), a.calendar.clone(), std::mem::take(&mut a.asked), a.capture_log())
        };
        // Core writes the last lost part when the capture ends, so read its log once more.
        lost.extend(capturewatch::CoreLog::at(minutes_core::logging::log_path(), core_log_from).parts().into_iter().map(|p| timeline.lost(p)));

        let result = (|| {
            crate::capturelog::save(crate::capturelog::CURRENT, &capture_log);
            let bytes = |file: &Path| std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
            let size = bytes(&wav);
            // Under a second there's nothing to keep, so don't leave files in the meetings
            // folder (which may be an Obsidian vault) for an accidental Start/Stop.
            if size < MIN_USEFUL_WAV_BYTES {
                if leftover().iter().any(|(file, _)| bytes(file) >= MIN_USEFUL_WAV_BYTES) {
                    return Err(format!("Recording failed. {}", put_away()));
                }
                discard_current_capture();
                crate::capturelog::discard(&capture_log);
                return Err(match &capture_result {
                    Err(error) => format!("Recording failed: {error}"),
                    Ok(()) => "The recording was too short to save.".into(),
                });
            }
            if let Err(error) = &capture_result {
                tracing::warn!(%error, size, "capture ended with an error; processing what was recorded");
            }
            let JobTitles { queued, typed } = titles;
            // Measured before the queue moves the audio. The facts keep seconds, never paths.
            let audio_secs = crate::jobfacts::audio_secs(&wav, kind == Kind::Call);
            // The job always gets an event, so core reads no calendar itself. After a start by
            // hand it is an empty one, also when the user picked a meeting since (D118).
            let event = event.unwrap_or_else(|| calendar.job_event(&corecfg::load()));
            let picked = if let Asked::Picked(event) = &asked { Some(event.clone()) } else { calendar.untitled_offer(&event) };
            let (choices, at) = calendar.choices_at_stop(finished_at.timestamp());
            let pending = crate::calendar::suggest::Pending {
                seen: calendar.seen(picked.as_ref()),
                choices: if matches!(asked, Asked::No | Asked::Open(_)) { choices } else { vec![] },
                picked,
                named: queued.is_some() || typed.is_some(),
                at,
            };
            let job = jobs::queue_live_capture_with_transcript_checkpoint(
                CaptureMode::Meeting,
                queued,
                &wav,
                notes_for_summarizer(&draft),
                None,
                Some(started_at),
                Some(finished_at),
                None,
                Some(event),
                crate::extras::summary_template_slug(),
                None,
                None,
                None,
                checkpoint.as_ref(),
            )
            .map_err(|e| {
                // Core moves the audio back when queueing fails.
                let kept = put_away();
                tracing::error!(error = %e, kept, "could not queue the recording");
                format!("Couldn't queue the recording for processing: {e}. {kept}")
            })?;
            let cfg = corecfg::load();
            crate::hinttitle::settle(&job.id, &cfg);
            // A title typed after Start wins over the summary's title (D59), so the
            // meeting is untitled only when nobody typed one.
            match &typed {
                Some(title) => processing::save_title(&job.id, title),
                None if job.title.is_none() => processing::mark_untitled(&job.id),
                None => {}
            }
            processing::mark_for_cleaning(&job.id);
            // What rolling transcription did for this job. A later step keeps it with the job.
            if let Some(progress) = &rolling_progress {
                tracing::info!(job = %job.id, behind_secs = progress.behind_secs, recorded_secs = progress.recorded_secs, stopped = ?progress.stopped, "rolling transcription at Stop");
            }
            // The facts of this job, before the worker starts: the worker writes the same file
            // after this, and the app never writes it again (jobfacts.rs).
            crate::jobfacts::write_at_stop(&crate::jobfacts::JobFacts::at_stop(crate::jobfacts::StopInput {
                job_id: &job.id,
                call: kind == Kind::Call,
                started_at,
                stopped_at: finished_at,
                audio_secs,
                at_start: machine_at_start,
                at_stop: crate::jobfacts::Machine::now(),
                rolling_on,
                progress: rolling_progress.as_ref(),
                spans: checkpoint.as_ref().map_or(&[][..], |c| &c.spans[..]),
                model: Some(cfg.transcription.model.clone()),
                engine: Some(cfg.transcription.engine.clone()),
            }));
            crate::calendar::suggest::remember(&job.id, &pending);
            processing::save_draft(&job.id, &draft);
            processing::save_live_draft(&job.id, &lines);
            crate::capturelog::hand_over(&job.id, &capture_log);
            processing::save_lost(&job.id, &lost);
            let _ = pid::set_processing_status(
                job.stage.as_deref(),
                Some(CaptureMode::Meeting),
                job.title.as_deref(),
                Some(&job.id),
                jobs::active_job_count(),
            );
            Ok(Stopped { job_id: job.id, title: typed.or(job.title) })
        })();
        let _ = pid::remove();
        let _ = pid::clear_recording_metadata();
        notes::cleanup();
        if result.is_ok() {
            let _ = std::fs::remove_file(paths::drafts_dir().join("current.md"));
            processing::spawn_worker();
        }
        *self.active.lock().unwrap() = None;
        if let Ok(stopped) = &result {
            // The UI follows this, wherever Stop came from (window, menu bar, auto-stop).
            events::emit(
                "recording-stopped",
                serde_json::json!({ "job_id": stopped.job_id, "title": stopped.title, "notes": draft }),
            );
        }
        self.tell();
        events::refresh_tray();
        result
    }

    /// For Quit: stop a running recording, or wait for a stop already in progress.
    pub fn finish_before_exit(&self, timeout: Duration) {
        if self.is_recording() {
            let _ = self.stop(None, None);
        }
        let deadline = Instant::now() + timeout;
        while self.is_recording() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Core's preflight warns about the Screen Recording permission for every call. Margin
/// records the call with a Core Audio process tap, which needs the System Audio Recording
/// permission, not Screen Recording (D5). When Margin's own check says that the tap may
/// record, the warning is false, so Margin leaves it out. Core's text is the only way to
/// tell the warning apart (UPSTREAM-PATCHES.md).
fn is_screen_recording_warning(warning: &str) -> bool {
    warning.contains("Screen Recording")
}

/// Windows: no prompt exists for a desktop app, so this only reads the switches in
/// Settings. A state that Windows does not give is not an error: the capture then says if
/// it cannot open the microphone. A call needs nothing more: Windows has no permission for
/// the sound that the PC plays (D104).
#[cfg(not(target_os = "macos"))]
fn ensure_permissions(kind: Kind) -> Result<bool, String> {
    // The Store package: Windows asks the user once. Before the answer is yes, Windows
    // shows the package no microphone, so ask before the check for a device.
    let mut microphone = crate::permissions::state().microphone;
    if microphone == "not-determined" {
        microphone = crate::permissions::request_microphone();
    }
    if microphone == "denied" || microphone == "not-determined" {
        return Err(concat!(app_name!(), " can't use the microphone. Turn it on in Settings → Privacy & security → Microphone, then try again.").into());
    }
    // A PC can have no microphone at all. Core's own error for that names VB-CABLE, a
    // program the user does not have, so say it in plain words first.
    if capture::list_devices_categorized().is_empty() {
        return Err(concat!(app_name!(), " found no microphone. Connect one, or turn it on in Settings → System → Sound, then try again.").into());
    }
    // Loopback needs an output device. Core's own text for this names its command line.
    if kind == Kind::Call && capture::detect_loopback_device().is_none() {
        return Err(concat!(app_name!(), " found no speaker or headset, so it can't record the other people on the call. Connect one, or turn it on in Settings → System → Sound, or record in person instead.").into());
    }
    Ok(false)
}

/// Ask macOS before opening any device. Opening an input while the decision is still
/// pending can block forever if the prompt never shows (see core's macos_permissions), and
/// a denied system-audio permission makes the tap record silence. True when a call may
/// use the process tap: macOS granted System Audio Recording.
#[cfg(target_os = "macos")]
fn ensure_permissions(kind: Kind) -> Result<bool, String> {
    let state = crate::permissions::state();
    let mic = match state.microphone {
        "not-determined" => crate::permissions::request_microphone(),
        other => other,
    };
    if mic == "denied" {
        return Err(concat!(app_name!(), " can't use the microphone. Allow it in System Settings → Privacy & Security → Microphone, then try again.").into());
    }
    if mic != "granted" {
        return Err(concat!("macOS didn't answer the microphone request. Check for a permission prompt, or allow ", app_name!(), " in System Settings → Privacy & Security → Microphone.").into());
    }
    if kind == Kind::Call {
        let sys = match state.system_audio {
            "not-determined" => crate::permissions::request_system_audio(),
            other => other,
        };
        if sys == "denied" {
            return Err(concat!(app_name!(), " can't hear the other people on the call. Allow it in System Settings → Privacy & Security → Screen & System Audio Recording (under System Audio Recording Only), or record in person instead.").into());
        }
        return Ok(sys == "granted");
    }
    Ok(false)
}

pub fn session_config(kind: Kind) -> Config {
    let mut cfg = corecfg::load();
    cfg.live_transcript.model = crate::models::live_model_on_disk(&cfg);
    cfg.recording.device = available_device(cfg.recording.device.take());
    session_sources(&mut cfg, kind);
    cfg
}

/// How core records the other people on a call: a Core Audio process tap on macOS, and
/// WASAPI loopback on Windows (D104). Loopback records what the PC plays. It follows the
/// default output and the output for calls, also when they change during the call.
const CALL_BACKEND: &str = if cfg!(windows) { "wasapi-loopback" } else { "core-audio-tap" };

/// Calls take the mic from `sources.voice` (core ignores `device` there), so the chosen
/// microphone goes in both places.
fn session_sources(cfg: &mut Config, kind: Kind) {
    match kind {
        Kind::Call => {
            cfg.recording.capture_backend = CALL_BACKEND.into();
            cfg.recording.sources = Some(SourcesConfig { voice: cfg.recording.device.clone(), call: Some("auto".into()) });
        }
        Kind::InPerson => cfg.recording.sources = None,
    }
}

/// The microphone chosen in Settings, or `None` (the system default) when it isn't
/// plugged in. Recording should still start when a headset is left at home.
fn available_device(device: Option<String>) -> Option<String> {
    let name = device?;
    match capture::check_input_device_availability(&name) {
        capture::DeviceAvailability::Missing => {
            tracing::warn!(device = %name, "chosen microphone not found; using the system default");
            events::emit("error-toast", format!("{name} isn't connected, so {APP_NAME} is using the default microphone."));
            None
        }
        _ => Some(name),
    }
}

fn discard_current_capture() {
    let wav = pid::current_wav_path();
    if let Some(stems) = capture::stem_paths_for(&wav) {
        let _ = std::fs::remove_file(stems.voice);
        let _ = std::fs::remove_file(stems.system);
    }
    let _ = std::fs::remove_file(wav);
}

/// More than the header of a WAV file.
pub fn has_sound(wav: &Path) -> bool {
    std::fs::metadata(wav).is_ok_and(|m| m.is_file() && m.len() > 128)
}

/// `current.wav` and its stems, those that exist, each with the end of its name.
pub fn leftover() -> Vec<(PathBuf, &'static str)> {
    let wav = pid::current_wav_path();
    let Some(stems) = capture::stem_paths_for(&wav) else { return vec![] };
    [(wav, ".wav"), (stems.voice, ".voice.wav"), (stems.system, ".system.wav")].into_iter().filter(|(p, _)| p.exists()).collect()
}

/// Keeps the audio of a recording that got no job, and says where it is. On a full disk that is
/// still the place where core recorded it.
fn put_away() -> String {
    let place = match recover_leftover_capture(&corecfg::load()) {
        Ok(Some(audio)) | Err(audio) => audio.parent().map(Path::to_path_buf).unwrap_or(audio),
        Ok(None) => jobs::jobs_dir(),
    };
    format!("The audio is safe in {}. The start page can make a meeting from it.", place.display())
}

/// Move `current.wav` and its stems to `<meetings>/failed-captures/`, if any exist. The answer
/// is where the audio is now. Err: it is still at that place, because the disk is full or the
/// folder cannot be made.
pub fn recover_leftover_capture(cfg: &Config) -> Result<Option<PathBuf>, PathBuf> {
    let found = leftover();
    let Some((first, _)) = found.first().cloned() else {
        crate::capturelog::settle(None);
        return Ok(None);
    };
    let dir = cfg.output_dir.join("failed-captures");
    let gone = crate::homenotes::is_gone(&cfg.output_dir);
    std::fs::create_dir_all(&dir).map_err(|_| first)?;
    if gone {
        crate::homenotes::made_again(&cfg.output_dir);
    }
    let stamp = Local::now().format("%Y-%m-%d-%H%M%S");
    let (mut moved, mut left) = (Vec::new(), None);
    for (src, suffix) in found {
        let dest = dir.join(format!("{stamp}-interrupted{suffix}"));
        if std::fs::rename(&src, &dest).is_err() {
            if let Err(error) = std::fs::copy(&src, &dest) {
                tracing::warn!(%error, "audio that was left cannot be moved");
                // Only a part of it was written.
                let _ = std::fs::remove_file(&dest);
                left.get_or_insert(src);
                continue;
            }
            let _ = std::fs::remove_file(&src);
        }
        moved.push(dest);
    }
    // The side of a call can have sound when the mix has none.
    let moved = offered(&moved).cloned();
    if let Some(moved) = moved.as_ref().filter(|m| has_sound(m)) {
        crate::homenotes::keep_audio(moved);
    }
    if left.is_none() {
        crate::capturelog::settle(moved.as_deref());
    }
    left.map_or(Ok(moved), Err)
}

/// The file that the start page offers: the mix comes first, because it has both sides. A mix can
/// stop early while a side of the call goes on, so a file with more than twice as much sound wins.
/// A muted microphone is long and silent, so the length counts only when no file has sound.
fn offered(moved: &[PathBuf]) -> Option<&PathBuf> {
    let most = |amount: fn(&Path) -> u64| {
        let measured = moved.iter().map(|file| (file, amount(file)));
        measured.reduce(|best, next| if next.1 > 2 * best.1 { next } else { best })
    };
    let length = |file: &Path| std::fs::metadata(file).map_or(0, |m| m.len());
    most(bytes_with_sound).filter(|(_, bytes)| *bytes > 0).or_else(|| most(length)).map(|(file, _)| file)
}

/// Above the noise of a quiet room, and below quiet speech.
const SOUND_RMS: f32 = 0.005;

/// The part of a recording that is not silence, from a tenth of each second. Core writes 16 kHz
/// mono with 16 bits. The length in the header is wrong after a crash, so the bytes count.
fn bytes_with_sound(wav: &Path) -> u64 {
    use std::io::{Read, Seek, SeekFrom};
    const SECOND: u64 = 32_000;
    let Ok(mut file) = std::fs::File::open(wav) else { return 0 };
    let bytes = file.metadata().map_or(0, |m| m.len()).saturating_sub(44);
    let starts = (0..bytes).step_by(SECOND as usize);
    let looks = starts.clone().count() as u64;
    let loud = starts.filter(|at| {
        let mut part = Vec::new();
        let read = file.seek(SeekFrom::Start(44 + at)).and_then(|_| (&mut file).take(SECOND / 10).read_to_end(&mut part));
        let samples: Vec<f32> = part.chunks_exact(2).map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0).collect();
        read.is_ok() && rms(&samples).is_some_and(|level| level > SOUND_RMS)
    });
    bytes * loud.count() as u64 / looks.max(1)
}

/// The pipeline turns each notes line into a bullet, so strip the user's own list markers
/// to avoid "- - item". The exact text is spliced back after processing.
pub fn notes_for_summarizer(notes: &str) -> Option<String> {
    let cleaned: Vec<String> = notes
        .lines()
        .map(|l| l.trim().trim_start_matches(['-', '*', '•']).trim_start().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    (!cleaned.is_empty()).then(|| cleaned.join("\n"))
}

/// Core writes silence for the microphone of a call while this file is there. Another program,
/// such as the minutes CLI, can make it and take it away.
fn mic_muted(kind: Kind) -> bool {
    kind == Kind::Call && minutes_core::streaming::mic_mute_sentinel_path().exists()
}

/// A forgotten Hold loses the rest of the meeting, so the user hears of it this often.
const HOLD_REMINDER_MINUTES: i64 = 10;

/// The reminder that is due after `held` on Hold, when `told` were given: its number and text.
fn hold_reminder(held: chrono::Duration, told: i64) -> Option<(i64, String)> {
    let due = held.num_minutes() / HOLD_REMINDER_MINUTES;
    (due > told).then(|| (due, format!("Nothing was recorded for {} minutes. Resume or stop the recording in {APP_NAME}.", due * HOLD_REMINDER_MINUTES)))
}

/// Say it in the window too: the notification stays away while the window is in front.
fn tell_now(title: &str, body: String) {
    events::emit("error-toast", format!("{title}. {body}"));
    events::notify(events::Notice { title: title.into(), body, meeting: None, call_app: None, job: None, calendar: None });
}

fn spawn_ticker(session: u64) {
    std::thread::Builder::new()
        .name("margin-recorder-tick".into())
        .spawn(move || {
            let r = recorder();
            let mut since = 0usize;
            let mut watch: Option<capturewatch::Watch> = None;
            // Core says in its log when it loses the call output (capturewatch.rs, D117).
            let log_from = r.active.lock().unwrap().as_ref().map_or(0, |a| a.core_log_from);
            let mut core_log = capturewatch::CoreLog::at(minutes_core::logging::log_path(), log_from);
            let mut last_watch = Instant::now();
            let mut hold_reminders = 0;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let (kind, wav, ended, loudness, held_since, muted, mute_changed, resumed) = {
                    let mut guard = r.active.lock().unwrap();
                    match guard.as_mut() {
                        Some(a) if a.session == session && !a.stopping => {
                            let muted = mic_muted(a.kind);
                            (
                                a.kind,
                                a.wav.clone(),
                                a.handle.as_ref().is_some_and(|h| h.is_finished()),
                                a.loudness.clone(),
                                a.held_since,
                                muted,
                                std::mem::replace(&mut a.muted, muted) != muted,
                                std::mem::take(&mut a.resumed),
                            )
                        }
                        _ => return,
                    }
                };
                if ended {
                    // Silence auto-stop, max duration, low disk space, or a capture error.
                    let result = r.stop_session(Some(session), None, None);
                    let reason = r.capture_error.lock().unwrap().clone();
                    let (title, body) = ended_by_itself_notice(result.is_ok(), reason.as_deref(), result.as_ref().err());
                    match &result {
                        Ok(_) => events::emit("recording-ended", &body),
                        // A Stop click got there first; that path reports its own result.
                        Err(e) if matches!(e.as_str(), ALREADY_STOPPING | ENDED | "Not recording.") => return,
                        Err(e) => events::emit("error-toast", e),
                    }
                    // The window may be hidden behind the chip, or the chip may be out of
                    // sight (a full-screen call). A person who keeps talking must hear of it.
                    events::notify(events::Notice { title, body, meeting: None, call_app: None, job: None, calendar: None });
                    events::emit(events::SHOW_MAIN, ());
                    return;
                }
                if let Some(minutes) = silencewatch::take() {
                    let (title, body) = silencewatch::notice(minutes);
                    tell_now(&title, body);
                }
                if mute_changed {
                    tracing::warn!(muted, "another program changed the mute of the microphone");
                    events::emit("recorder", r.view());
                    events::refresh_tray();
                    if !muted {
                        tell_now("Your microphone is on again", concat!("Something other than ", app_name!(), " ended the mute, so this call records you. Mute it again if you want.").into());
                    }
                }
                let held = held_since.is_some();
                match held_since.and_then(|since| hold_reminder(Local::now() - since, hold_reminders)) {
                    Some((number, body)) => {
                        hold_reminders = number;
                        tell_now("The recording is still on hold", body);
                    }
                    None if !held => hold_reminders = 0,
                    None => {}
                }
                // While held no file grows, which the watch would take for a stall (D205).
                if !held && last_watch.elapsed() >= capturewatch::EVERY {
                    last_watch = Instant::now();
                    let watch = watch.get_or_insert_with(|| capturewatch::Watch::new(kind == Kind::Call, Instant::now()));
                    if resumed {
                        watch.resumed(Instant::now());
                    }
                    watch.set_mic_muted(muted, Instant::now());
                    watch_capture(r, session, watch, &mut core_log, kind, &wav);
                } else if resumed {
                    if let Some(watch) = watch.as_mut() {
                        watch.resumed(Instant::now());
                    }
                }
                let new_lines = read_live_lines(kind, &wav, since, &loudness);
                if let Some(last) = new_lines.last() {
                    since = last.line;
                    if let Some(a) = r.active.lock().unwrap().as_mut().filter(|a| a.session == session) {
                        append_lines(&mut a.lines, new_lines.clone());
                    }
                    events::emit("live-lines", &new_lines);
                }
                let (elapsed, dead, sides) = {
                    let guard = r.active.lock().unwrap();
                    guard.as_ref().map_or((0, false, None), |a| (a.recorded_secs(Local::now()) as i64, a.capture.dead || a.held_since.is_some(), a.capture.sides))
                };
                // Core keeps the last level when no audio comes in. A dead meter must look dead.
                let level = if dead { 0 } else { capture::audio_level() };
                events::emit("recorder-tick", serde_json::json!({ "elapsed_secs": elapsed, "level": level, "sides": sides, "capture_dead": dead }));
            }
        })
        .expect("spawn ticker");
}

/// What the notification says when a recording ends without a Stop click. `saved` is true
/// when the audio was queued for processing. `reason` is the error of the capture thread,
/// and `not_saved` the error of Stop, when it failed.
fn ended_by_itself_notice(saved: bool, reason: Option<&str>, not_saved: Option<&String>) -> (String, String) {
    if !saved {
        return ("The recording was not saved".into(), not_saved.cloned().unwrap_or_default());
    }
    let body = match reason {
        Some(reason) => format!("The recording stopped on its own: {}. {APP_NAME} is processing what it recorded.", reason.trim_end_matches('.')),
        None => concat!("The recording stopped on its own. ", app_name!(), " is processing what it recorded.").into(),
    };
    (concat!(app_name!(), " stopped recording").into(), body)
}

/// Read the sizes of the audio files, the last second of each track, and core's news about
/// the devices. Then let the watch judge them, and tell the person about a problem.
fn watch_capture(r: &Recorder, session: u64, watch: &mut capturewatch::Watch, core_log: &mut capturewatch::CoreLog, kind: Kind, wav: &Path) {
    let size = |p: &Path| std::fs::metadata(p).ok().map(|m| m.len());
    let mut obs = capturewatch::Observation { sizes: capturewatch::Sizes { mixed: size(wav), ..Default::default() }, ..Default::default() };
    let news = core_log.read();
    obs.mic_capture = news.mic;
    let note_time = |end_ms: u64| {
        if let Some(a) = r.active.lock().unwrap().as_mut().filter(|a| a.session == session) {
            a.timeline.note(Local::now().fixed_offset(), end_ms);
        }
    };
    if kind == Kind::Call {
        if let Some(stems) = capture::stem_paths_for(wav) {
            obs.sizes.voice = size(&stems.voice);
            obs.sizes.system = size(&stems.system);
            let (voice, mic_tail) = last_second(&stems.voice);
            let (system, call_tail) = last_second(&stems.system);
            (obs.mic_tail, obs.call_tail) = (mic_tail, call_tail);
            obs.call_capture = news.call;
            if let Some(tail) = call_tail {
                note_time(tail.end_ms);
            }
            if let Some(a) = r.active.lock().unwrap().as_mut().filter(|a| a.session == session) {
                obs.call_part = news.part.map(|p| a.timeline.lost(p));
            }
            obs.mic_level = voice.map(capturewatch::level_of_rms);
            obs.system_level = system.map(capturewatch::system_level_of_rms);
            // Windows plays exact zeros when nothing plays, and loopback records them so.
            obs.system_zeros = cfg!(windows) && system == Some(0.0);
            if let (Some(voice), Some(system)) = (voice, system) {
                if let Some(a) = r.active.lock().unwrap().as_mut().filter(|a| a.session == session) {
                    a.loudness.push(voice, system);
                }
            }
            if let Some(a) = r.active.lock().unwrap().as_mut().filter(|a| a.session == session) {
                a.heard.listen(Instant::now(), [(obs.sizes.voice, obs.mic_level), (obs.sizes.system, obs.system_level)]);
            }
        }
    } else {
        obs.mic_tail = last_second(wav).1;
        if let Some(tail) = obs.mic_tail {
            note_time(tail.end_ms);
        }
    }
    let now = Instant::now();
    // The microphone track: the voice stem on a call, the meeting file in person. Twenty
    // seconds of samples are read only when the watch asks (D68).
    if watch.wants_mic_peak(now) {
        let mic = if kind == Kind::Call { capture::stem_paths_for(wav).map(|s| s.voice) } else { Some(wav.to_path_buf()) };
        obs.mic_peak = mic.and_then(|p| window_peak_from_end(&p, 0, capturewatch::MIC_WINDOW_MS));
    }
    let events = watch.observe(now, obs);
    for event in events {
        use capturewatch::Event;
        match event {
            Event::RemoteSilent { text, notify } => {
                tracing::warn!("no call audio from the other side for a long time while the microphone had speech");
                if notify {
                    events::notify(events::Notice { title: concat!(app_name!(), " is not hearing the other side").into(), body: text, meeting: None, call_app: None, job: None, calendar: None });
                }
            }
            Event::Stalled { notify } => {
                tracing::warn!("no audio file grew for 15 seconds during a recording");
                if notify {
                    events::notify(events::Notice { title: concat!(app_name!(), " is receiving no audio").into(), body: capturewatch::stall_text(kind == Kind::Call).into(), meeting: None, call_app: None, job: None, calendar: None });
                }
            }
            Event::MicSilent { notify } => {
                tracing::warn!("the microphone track is almost silent");
                if notify {
                    events::notify(events::Notice { title: concat!(app_name!(), " is not hearing your microphone").into(), body: capturewatch::MIC_TEXT.into(), meeting: None, call_app: None, job: None, calendar: None });
                }
            }
            // The live view shows it. No notification: people can also just be silent.
            Event::NoSound => tracing::warn!("the call side was digital silence for two minutes"),
            Event::Sound => tracing::info!("the call side has sound again"),
            Event::MicHeard => tracing::info!("the microphone is heard again"),
            Event::RemoteHeard => tracing::info!("call audio from the other side came back"),
            Event::Flowing => tracing::info!("the audio files grow again"),
            Event::NotRecorded { title, body } => {
                tracing::warn!(title, "a side of the recording is not recorded");
                events::notify(events::Notice { title: title.into(), body, meeting: None, call_app: None, job: None, calendar: None });
            }
            Event::RecordedAgain => tracing::info!("a lost side is recorded again"),
        }
    }
    let shown = watch.shown(now);
    let changed = match r.active.lock().unwrap().as_mut().filter(|a| a.session == session) {
        Some(a) => {
            let changed = (&a.capture.alert, &a.capture.note) != (&shown.alert, &shown.note);
            a.capture = shown;
            a.call_lost = watch.lost_call_parts().to_vec();
            changed
        }
        None => false,
    };
    if changed {
        r.tell();
    }
}

/// Live transcript lines after line `since`, with a You / Them guess on calls.
fn read_live_lines(kind: Kind, wav: &Path, since: usize, loudness: &Loudness) -> Vec<LiveLine> {
    live_transcript::read_since_line(since)
        .unwrap_or_default()
        .into_iter()
        .filter(|l| l.line > since)
        .map(|l| LiveLine {
            line: l.line,
            offset_ms: l.offset_ms.saturating_sub(l.duration_ms),
            // Apple Speech knows the source of each line. Core's lines need a guess.
            speaker: l.speaker.clone().or_else(|| match kind {
                Kind::Call => guess_speaker(wav, l.ts, l.duration_ms, loudness).map(String::from),
                Kind::InPerson => None,
            }),
            text: l.text,
        })
        .collect()
}

/// Line numbers only grow, so a line at or below the last one kept is a repeat (the ticker
/// and Stop can read the same lines).
fn append_lines(kept: &mut Vec<LiveLine>, new: Vec<LiveLine>) {
    let last = kept.last().map_or(0, |l| l.line);
    kept.extend(new.into_iter().filter(|l| l.line > last));
}

/// Compare the loudness of the mic stem and the system stem over the line's audio.
///
/// Core stamps a live line when it is written, after the utterance ended and was
/// transcribed. So we measure from the end of each stem file: the utterance ended about
/// `now - ts` ago and lasted `duration_ms`.
fn guess_speaker(wav: &Path, ts: DateTime<Local>, duration_ms: u64, loudness: &Loudness) -> Option<&'static str> {
    let stems = capture::stem_paths_for(wav)?;
    let lag_ms = (Local::now() - ts).num_milliseconds().max(0) as u64;
    let voice = window_rms_from_end(&stems.voice, lag_ms, duration_ms)?;
    let system = window_rms_from_end(&stems.system, lag_ms, duration_ms)?;
    // On Windows the volume control changes the level of the other side (loudness.rs).
    if cfg!(windows) {
        loudness.guess(voice, system)
    } else {
        loudness::by_level(voice, system)
    }
}

/// The samples of a 16 kHz, 16-bit mono WAV over `[end - duration, end]`, as shares of full
/// scale, where `end` is `lag_ms` before the end of the data written so far. The file may
/// still be growing, so its header sizes are not final: this reads the raw samples after
/// the `data` chunk id. `duration_ms` is held between 200 ms and 30 s. `None` when less than
/// 100 ms is there. It gives the position of `end` too.
fn window_samples_from_end(path: &Path, lag_ms: u64, duration_ms: u64) -> Option<(Vec<f32>, u64)> {
    let mut file = Growing::open(path).ok()?;
    let data_at = file.read(0, 256).ok()?.windows(4).position(|w| w == b"data")? as u64 + 8;
    let total_ms = file.len().saturating_sub(data_at) / 32;
    let end_ms = total_ms.saturating_sub(lag_ms);
    let start_ms = end_ms.saturating_sub(duration_ms.clamp(200, 30_000));
    let bytes = ((end_ms - start_ms) * 32) as usize;
    if bytes < 3200 {
        return None;
    }
    let buf = file.read(data_at + start_ms * 32, bytes).ok()?;
    Some((buf.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect(), end_ms))
}

/// RMS of the window that `window_samples_from_end` reads.
fn window_rms_from_end(path: &Path, lag_ms: u64, duration_ms: u64) -> Option<f32> {
    rms(&window_samples_from_end(path, lag_ms, duration_ms)?.0)
}

fn rms(samples: &[f32]) -> Option<f32> {
    let (sum, count) = samples.iter().fold((0f64, 0usize), |(s, c), x| (s + (x * x) as f64, c + 1));
    (count > 0).then(|| (sum / count as f64).sqrt() as f32)
}

/// The level and the sound of the last second of a track (D117). One read serves both.
fn last_second(path: &Path) -> (Option<f32>, Option<capturewatch::Tail>) {
    match window_samples_from_end(path, 0, 1000) {
        Some((samples, end_ms)) => (rms(&samples), Some(capturewatch::Tail::of(&samples, end_ms))),
        None => (None, None),
    }
}

/// The largest absolute sample of the same window, 0 to 1. The check for a dead microphone
/// uses it, as a quiet room has a low RMS and a working microphone still peaks (D68).
fn window_peak_from_end(path: &Path, lag_ms: u64, duration_ms: u64) -> Option<f32> {
    let samples = window_samples_from_end(path, lag_ms, duration_ms)?.0;
    (!samples.is_empty()).then(|| samples.iter().fold(0f32, |m, x| m.max(x.abs())))
}

/// Debug builds only: `MARGIN_SIMULATE_CAPTURE=<wav>` replaces the microphone with a file,
/// so the whole record → live transcript → stop → process flow can be tested without
/// permissions (scripts/e2e). One recording can play another file: the test writes its path
/// to `$MARGIN_HOME/e2e-capture-source`. Release builds ignore both.
fn simulated_source() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let usual = std::env::var_os("MARGIN_SIMULATE_CAPTURE").map(PathBuf::from)?;
    let named = std::fs::read_to_string(paths::app_root().join("e2e-capture-source")).ok().map(|p| PathBuf::from(p.trim()));
    Some(named.unwrap_or(usual)).filter(|p| p.exists())
}

/// Plays `source` (16 kHz mono 16-bit) into `dest` in real time, copying its
/// `.voice.wav` and `.system.wav` stems alongside when present. Lines from
/// `<source>.live.jsonl` (`{"offset_ms","duration_ms","text"}`) are written to the live
/// transcript once their time has passed, as core's sidecar would write them.
fn simulate_capture(source: &Path, dest: &Path, stop: &AtomicBool, write_lines: bool) -> Result<(), String> {
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let read = |p: &Path| -> Option<Vec<i16>> { hound::WavReader::open(p).ok()?.samples::<i16>().collect::<Result<_, _>>().ok() };
    let main = read(source).ok_or("simulated source unreadable")?;
    let src_stems = capture::stem_paths_for(source);
    let dst_stems = capture::stem_paths_for(dest).ok_or("bad dest")?;
    let mut tracks: Vec<(Vec<i16>, hound::WavWriter<std::io::BufWriter<std::fs::File>>)> =
        vec![(main, hound::WavWriter::create(dest, spec).map_err(|e| e.to_string())?)];
    if let Some(stems) = src_stems {
        for (src, dst) in [(stems.voice, dst_stems.voice), (stems.system, dst_stems.system)] {
            if let Some(samples) = read(&src) {
                tracks.push((samples, hound::WavWriter::create(&dst, spec).map_err(|e| e.to_string())?));
            }
        }
    }
    // With Apple Speech on, the helper writes the live lines from the played audio.
    let lines: Vec<serde_json::Value> = if write_lines {
        std::fs::read_to_string(source.with_extension("live.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    } else {
        Vec::new()
    };
    let started = Instant::now();
    let start_wall = Local::now();
    let mut written = 0usize;
    let mut next_line = 0usize;
    let total = tracks[0].0.len();
    while written < total && !stop.load(Ordering::SeqCst) {
        let chunk = 1600.min(total - written); // 100 ms
        // Held, like core: the source plays on and nothing is written (D205).
        let held = capture::capture_held();
        for (samples, writer) in tracks.iter_mut().filter(|_| !held) {
            for &s in samples.iter().skip(written).take(chunk) {
                writer.write_sample(s).map_err(|e| e.to_string())?;
            }
            writer.flush().map_err(|e| e.to_string())?;
        }
        written += chunk;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        while let Some(l) = lines.get(next_line) {
            let end = l["offset_ms"].as_u64().unwrap_or(0) + l["duration_ms"].as_u64().unwrap_or(0);
            if end + 1200 > elapsed_ms {
                break;
            }
            next_line += 1;
            let line = serde_json::json!({
                "line": next_line,
                "ts": (start_wall + chrono::Duration::milliseconds(elapsed_ms as i64)).to_rfc3339(),
                "offset_ms": end,
                "duration_ms": l["duration_ms"],
                "text": l["text"],
                "speaker": null,
            });
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(pid::live_transcript_jsonl_path()).map_err(|e| e.to_string())?;
            writeln!(f, "{line}").map_err(|e| e.to_string())?;
        }
        let target = Duration::from_millis((written as u64) / 16);
        if let Some(wait) = target.checked_sub(started.elapsed()) {
            std::thread::sleep(wait);
        }
    }
    for (_, writer) in tracks {
        writer.finalize().map_err(|e| e.to_string())?;
    }
    // Like core's silence auto-stop: the source ran out before Stop was pressed.
    Ok(())
}

/// A draft left by a crash mid-recording. The start page shows it (homenotes.rs).
pub fn orphaned_draft() -> Option<String> {
    std::fs::read_to_string(paths::drafts_dir().join("current.md")).ok().filter(|s| !s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_job_gets_the_title_that_the_pieces_were_made_with() {
        use super::{job_titles, JobTitles};
        let titles = |queued: Option<&str>, typed: Option<&str>| JobTitles { queued: queued.map(Into::into), typed: typed.map(Into::into) };
        // Pieces, and the title at the first piece is the title at Stop: nothing is stale.
        assert_eq!(job_titles(Some(Some("A")), Some("A")), titles(Some("A"), None));
        // Pieces, and a title typed after the first piece into a meeting with none.
        assert_eq!(job_titles(Some(None), Some("B")), titles(None, Some("B")));
        // Pieces, and a title changed after the first piece.
        assert_eq!(job_titles(Some(Some("A")), Some("B")), titles(Some("A"), Some("B")));
        // Pieces, and a title cleared after the first piece: the fixed title stays.
        assert_eq!(job_titles(Some(Some("A")), None), titles(Some("A"), None));
        // Pieces, no title at all.
        assert_eq!(job_titles(Some(None), None), titles(None, None));
        // No pieces: the title at Stop, with no marker.
        assert_eq!(job_titles(None, Some("B")), titles(Some("B"), None));
        assert_eq!(job_titles(None, None), titles(None, None));
    }

    use super::*;

    fn wav_with(samples: &[i16], path: &Path) {
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for s in samples {
            w.write_sample(*s).unwrap();
        }
        w.finalize().unwrap();
    }

    #[test]
    fn rms_window_is_measured_from_the_end() {
        let dir = std::env::temp_dir().join(format!("margin-rms-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 2 s of silence, then 1 s of loud signal.
        let mut s = vec![0i16; 32_000];
        s.extend(std::iter::repeat_n(8_000i16, 16_000));
        let p = dir.join("x.wav");
        wav_with(&s, &p);
        let loud = window_rms_from_end(&p, 0, 1000).unwrap();
        let quiet = window_rms_from_end(&p, 1000, 1000).unwrap();
        assert!(loud > 0.2, "loud {loud}");
        assert!(quiet < 0.01, "quiet {quiet}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_peak_window_reads_the_last_seconds_of_a_growing_file() {
        let dir = std::env::temp_dir().join(format!("margin-peak-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 3 s of a loud sound, then 4 s of almost nothing: peak 0.002.
        let mut s = vec![16_000i16; 48_000];
        s.extend((0..64_000).map(|i| if i % 100 == 0 { 66i16 } else { 0 }));
        let p = dir.join("x.wav");
        wav_with(&s, &p);
        let tail = window_peak_from_end(&p, 0, 4000).unwrap();
        assert!((0.0019..0.0021).contains(&tail), "tail {tail}");
        // A window that reaches back into the loud part sees it. 20 s is held to the file.
        let all = window_peak_from_end(&p, 0, 20_000).unwrap();
        assert!((0.48..0.49).contains(&all), "all {all}");
        // Negative samples count by size.
        let q = dir.join("neg.wav");
        wav_with(&vec![-8_192i16; 16_000], &q);
        assert_eq!(window_peak_from_end(&q, 0, 1000), Some(0.25));
        // A file that is too short, and one that is not there.
        let short = dir.join("short.wav");
        wav_with(&[1000i16; 800], &short);
        assert_eq!(window_peak_from_end(&short, 0, 1000), None);
        assert_eq!(window_peak_from_end(&dir.join("none.wav"), 0, 1000), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn calls_use_the_chosen_microphone_as_their_voice_source() {
        let mut cfg = Config::default();
        cfg.recording.device = Some("USB Mic".into());
        session_sources(&mut cfg, Kind::Call);
        let sources = cfg.recording.sources.as_ref().unwrap();
        assert_eq!(sources.voice.as_deref(), Some("USB Mic"));
        assert_eq!(sources.call.as_deref(), Some("auto"));
        assert_eq!(cfg.recording.capture_backend, if cfg!(windows) { "wasapi-loopback" } else { "core-audio-tap" });
        // The pinned core must know the name. An unknown one fails only at Start.
        minutes_core::system_audio_backend::configured_capture_backend(&cfg).expect("core knows the backend");
        session_sources(&mut cfg, Kind::InPerson);
        assert!(cfg.recording.sources.is_none());
        assert_eq!(cfg.recording.device.as_deref(), Some("USB Mic"));
    }

    #[test]
    fn live_lines_are_kept_once() {
        let line = |n: usize| LiveLine { line: n, offset_ms: 0, text: format!("l{n}"), speaker: None };
        let mut kept = vec![line(1), line(2)];
        append_lines(&mut kept, vec![line(2), line(3)]);
        append_lines(&mut kept, vec![line(3)]);
        assert_eq!(kept.iter().map(|l| l.line).collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn only_the_screen_recording_warnings_are_found() {
        assert!(is_screen_recording_warning("Heads up: Minutes does not have Screen Recording permission, so native call capture may not include system audio."));
        assert!(is_screen_recording_warning("macOS has not yet confirmed Screen Recording access for Minutes."));
        assert!(!is_screen_recording_warning("Minutes does not have microphone permission, so this call recording will miss your side."));
    }

    #[test]
    fn a_recording_that_ends_by_itself_says_why() {
        let (title, body) = ended_by_itself_notice(true, None, None);
        assert_eq!(title, concat!(app_name!(), " stopped recording"));
        assert!(body.starts_with("The recording stopped on its own.") && body.contains("processing"), "{body}");
        let (_, body) = ended_by_itself_notice(true, Some("Device disconnected."), None);
        assert!(body.starts_with(concat!("The recording stopped on its own: Device disconnected. ", app_name!())), "{body}");
        let failed = "Recording failed: no device".to_string();
        let (title, body) = ended_by_itself_notice(false, None, Some(&failed));
        assert_eq!((title.as_str(), body.as_str()), ("The recording was not saved", "Recording failed: no device"));
    }

    /// D205: the clock counts recorded time. A finished hold and the hold now both come off,
    /// and a hold records the recorded time where the transcript goes on.
    #[test]
    fn a_forgotten_hold_is_told_every_ten_minutes() {
        assert!(hold_reminder(chrono::Duration::minutes(9), 0).is_none());
        let (number, text) = hold_reminder(chrono::Duration::minutes(10), 0).unwrap();
        assert!(number == 1 && text.contains("10 minutes"), "{text}");
        assert!(hold_reminder(chrono::Duration::minutes(19), 1).is_none(), "once in ten minutes");
        assert_eq!(hold_reminder(chrono::Duration::minutes(20), 1).unwrap().0, 2, "and again");
        // A computer that slept says it once.
        assert_eq!(hold_reminder(chrono::Duration::minutes(65), 1).unwrap().0, 6);
    }

    #[test]
    fn the_clock_skips_the_time_on_hold() {
        use chrono::TimeZone;
        let t = |m: u32, s: u32| Local.with_ymd_and_hms(2026, 12, 7, 10, m, s).unwrap();
        let start = t(0, 0);
        assert_eq!(recorded_secs(start, chrono::Duration::zero(), None, t(10, 0)), 600);
        // Held at 10:00 for 5 minutes, and held again since 20:00.
        let held_total = chrono::Duration::minutes(5);
        assert_eq!(recorded_secs(start, held_total, None, t(15, 0)), 600);
        assert_eq!(recorded_secs(start, held_total, Some(t(20, 0)), t(25, 30)), 900);
        let hold = close_hold(t(20, 0), t(25, 30), recorded_secs(start, held_total, Some(t(20, 0)), t(25, 30)));
        assert_eq!((hold.from, hold.to, hold.at_secs), (t(20, 0), t(25, 30), 900));
        // A clock that went back never gives a negative time or a span that ends first.
        assert_eq!(recorded_secs(t(5, 0), chrono::Duration::zero(), None, t(4, 0)), 0);
        assert_eq!(close_hold(t(5, 0), t(4, 0), 0).to, t(5, 0));
    }

    #[test]
    fn summarizer_notes_drop_markers() {
        assert_eq!(notes_for_summarizer("- a\n\n* b\n• c\n").as_deref(), Some("a\nb\nc"));
        assert_eq!(notes_for_summarizer("  \n"), None);
    }

    #[test]
    fn a_side_of_a_call_is_offered_when_the_mix_stopped_early() {
        let dir = std::env::temp_dir().join(format!("margin-offered-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, bytes: usize| {
            let path = dir.join(name);
            std::fs::write(&path, vec![1u8; bytes]).unwrap();
            path
        };
        let files = [file("mix.wav", 500), file("voice.wav", MIN_USEFUL_WAV_BYTES as usize)];
        assert_eq!(offered(&files), Some(&files[1]));
        assert_eq!(offered(&files[..1]), Some(&files[0]));
        let secs = |name: &str, secs: usize| file(name, 44 + 32_000 * secs);
        let short_mix = [secs("m1.wav", 5), secs("v1.wav", 60), secs("s1.wav", 61)];
        assert_eq!(offered(&short_mix), Some(&short_mix[1]));
        let whole_mix = [secs("m2.wav", 50), secs("v2.wav", 60), secs("s2.wav", 60)];
        assert_eq!(offered(&whole_mix), Some(&whole_mix[0]), "the mix has both sides");
        let silent = |name: &str, secs: usize| {
            let path = dir.join(name);
            std::fs::write(&path, vec![0u8; 44 + 32_000 * secs]).unwrap();
            path
        };
        let silent_mic = [secs("m3.wav", 5), silent("v3.wav", 90), secs("s3.wav", 60)];
        assert_eq!(offered(&silent_mic), Some(&silent_mic[2]), "the side with the speech");
        let no_sound = [silent("m4.wav", 1), silent("v4.wav", 60)];
        assert_eq!(offered(&no_sound), Some(&no_sound[1]));
        let _ = std::fs::remove_dir_all(dir);
    }
}
