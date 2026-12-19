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

use crate::{capturewatch, corecfg, events, paths, processing};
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
    /// A sentence about a problem with the audio now, for the chip and the live view to
    /// show as it is, or `None` (capturewatch.rs, D99).
    pub capture_alert: Option<String>,
    /// The alert is the dead microphone one, so the live view offers Change microphone.
    pub capture_alert_mic: bool,
    /// On Hold: nothing is recorded until Resume (D105).
    pub held: bool,
    /// The microphone is muted. Only a call can mute it (D106).
    pub muted: bool,
    /// Screen snapshots taken so far (D107).
    pub snaps: usize,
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
    /// Transcribes finished pieces while recording (rolling.rs).
    rolling: Option<crate::rolling::Session>,
    /// The Apple Speech live transcript, in place of core's (applespeech.rs, D56).
    apple: Option<crate::applespeech::Session>,
    /// Power source and thermal state at Start, for the job facts (jobfacts.rs, D98).
    machine_at_start: crate::jobfacts::Machine,
    /// The problem with the audio now, from the ticker's check of the files.
    capture_alert: Option<String>,
    /// On Hold since then (D105). Core writes nothing while held.
    held_since: Option<DateTime<Local>>,
    /// The spans that were on Hold, for the meeting file.
    holds: Vec<crate::capturelog::Hold>,
    /// The time of every finished hold, so the clock shows recorded time.
    held_total: chrono::Duration,
    /// A Resume the ticker has not told its watch about yet.
    resumed: bool,
    /// The microphone stem gets digital silence (D106). Calls only.
    muted: bool,
    /// Screen snapshots of this recording (D107), and the folder their images wait in.
    snaps: Vec<crate::capturelog::Snap>,
    screens_dir: PathBuf,
    snap_policy: crate::screens::AutoPolicy,
}

impl Active {
    /// Recorded time: wall time since Start, less the time on Hold. The audio and the
    /// transcript count this time, so the clock does too.
    fn recorded_secs(&self, now: DateTime<Local>) -> u64 {
        recorded_secs(self.started_at, self.held_total, self.held_since, now)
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

    /// (recording, stopping), without a copy of the live lines.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))] // Only the recording chip asks.
    pub fn status(&self) -> (bool, bool) {
        self.active.lock().unwrap().as_ref().map_or((false, false), |a| (true, a.stopping))
    }

    pub fn view(&self) -> RecorderView {
        let guard = self.active.lock().unwrap();
        match guard.as_ref() {
            None => RecorderView {
                recording: false,
                stopping: false,
                kind: None,
                title: None,
                started_at: None,
                elapsed_secs: 0,
                level: 0,
                lines: vec![],
                notes: String::new(),
                rolling: None,
                capture_alert: None,
                capture_alert_mic: false,
                held: false,
                muted: false,
                snaps: 0,
            },
            Some(a) => {
                let held = a.held_since.is_some();
                // An alert about the audio says nothing while nothing is recorded.
                let alert = a.capture_alert.clone().filter(|_| !a.stopping && !held);
                RecorderView {
                    recording: true,
                    stopping: a.stopping,
                    kind: Some(a.kind),
                    title: a.title.clone(),
                    started_at: Some(a.started_at.to_rfc3339()),
                    elapsed_secs: a.recorded_secs(Local::now()),
                    level: if a.stopping || held { 0 } else { capture::audio_level() },
                    lines: a.lines.clone(),
                    notes: a.notes.clone(),
                    rolling: a.rolling.as_ref().map(|r| r.progress()),
                    capture_alert_mic: alert.as_deref() == Some(capturewatch::MIC_TEXT),
                    capture_alert: alert,
                    held,
                    muted: a.muted,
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
            events::emit("recorder", self.view());
        }
    }

    /// Hold (D105): the devices stay open and nothing is written until Resume, so the break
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

    /// Mute or unmute the microphone of a call (D106). Core writes digital silence to the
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
            if a.muted != muted {
                minutes_core::streaming::set_mic_muted_with_sentinel(muted);
                a.muted = muted;
                tracing::info!(muted, "microphone mute changed");
            }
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

    /// Where a snapshot goes now, and the recorded time it sits at (D107). Not while held:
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
        }
        events::emit("recorder", self.view());
        true
    }

    pub fn start(&self, kind: Kind, title: Option<String>) -> Result<RecorderView, String> {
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
        cfg.ensure_dirs().map_err(|e| format!("Couldn't create the meetings folder: {e}"))?;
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
        if let Some(moved) = recover_leftover_capture(&cfg) {
            tracing::warn!(path = %moved.display(), "moved an unfinished earlier capture aside");
            events::emit("error-toast", format!("Audio from an interrupted recording was saved to {}.", moved.display()));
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
        // mute this call from its first second (D106).
        minutes_core::streaming::clear_mic_mute_for_new_recording();
        capture::set_capture_held(false);

        let stop = Arc::new(AtomicBool::new(false));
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
        let rolling = crate::rolling::start(kind == Kind::Call, &wav, title.clone(), started_at);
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
            rolling,
            apple,
            machine_at_start,
            capture_alert: None,
            held_since: None,
            holds: Vec::new(),
            held_total: chrono::Duration::zero(),
            resumed: false,
            muted: false,
            snaps: Vec::new(),
            screens_dir: paths::drafts_dir().join(format!("screens-{}", started_at.format("%Y%m%d-%H%M%S"))),
            snap_policy: Default::default(),
        });
        *self.capture_error.lock().unwrap() = None;
        drop(guard);
        spawn_ticker(session);
        // A shared screen is a call's (D119); an in-person meeting has none to snap.
        if kind == Kind::Call {
            crate::screens::spawn_auto(session);
        }
        let view = self.view();
        events::emit("recorder", &view);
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
            // A piece that starts in the last moment uses the title that the job gets.
            if let Some(r) = &a.rolling {
                r.set_title(a.title.clone());
            }
            (a.handle.take(), a.rolling.take(), a.apple.take(), rolling_on)
        };
        events::emit("recorder", self.view());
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
        let rolling_progress = rolling_done.map(|done| done.progress);
        let (wav, titles, started_at, draft, lines, kind, machine_at_start, capture_log) = {
            let mut guard = self.active.lock().unwrap();
            let a = guard.as_mut().expect("active while stopping");
            // Lines the sidecar wrote after the last tick, such as the final utterance.
            let tail = read_live_lines(a.kind, &a.wav, a.lines.last().map_or(0, |l| l.line));
            append_lines(&mut a.lines, tail);
            let capture_log = crate::capturelog::CaptureLog { holds: a.holds.clone(), screens_dir: Some(a.screens_dir.clone()), snaps: a.snaps.clone() };
            (a.wav.clone(), job_titles(fixed_title.as_ref().map(|t| t.as_deref()), a.title.as_deref()), a.started_at, a.notes.clone(), a.lines.clone(), a.kind, a.machine_at_start.clone(), capture_log)
        };

        let result = (|| {
            let size = std::fs::metadata(&wav).map(|m| m.len()).unwrap_or(0);
            // Under a second there's nothing to keep, so don't leave files in the meetings
            // folder (which may be an Obsidian vault) for an accidental Start/Stop.
            if size < MIN_USEFUL_WAV_BYTES {
                discard_current_capture();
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
            let job = jobs::queue_live_capture_with_transcript_checkpoint(
                CaptureMode::Meeting,
                queued,
                &wav,
                notes_for_summarizer(&draft),
                None,
                Some(started_at),
                Some(finished_at),
                None,
                None,
                crate::extras::summary_template_slug(),
                None,
                None,
                None,
                checkpoint.as_ref(),
            )
            .map_err(|e| {
                // Core moves the audio back when queueing fails. Say where it is now.
                let saved_in = match recover_leftover_capture(&corecfg::load()) {
                    Some(moved) => moved.parent().unwrap_or(&moved).display().to_string(),
                    None => jobs::jobs_dir().display().to_string(),
                };
                tracing::error!(error = %e, saved_in, "could not queue the recording");
                format!("Couldn't queue the recording for processing: {e}. The audio is in {saved_in}.")
            })?;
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
            let cfg = corecfg::load();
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
            processing::save_draft(&job.id, &draft);
            processing::save_live_draft(&job.id, &lines);
            crate::capturelog::save(&job.id, &capture_log);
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
        events::emit("recorder", self.view());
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
/// it cannot open the microphone. A call needs the audio of the other people, and Margin
/// cannot record that on Windows yet (D61).
#[cfg(not(target_os = "macos"))]
fn ensure_permissions(kind: Kind) -> Result<bool, String> {
    if kind == Kind::Call {
        return Err("Margin Notes can't record a call on Windows yet. Record in person instead.".into());
    }
    // The Store package: Windows asks the user once. Before the answer is yes, Windows
    // shows the package no microphone, so ask before the check for a device.
    let mut microphone = crate::permissions::state().microphone;
    if microphone == "not-determined" {
        microphone = crate::permissions::request_microphone();
    }
    if microphone == "denied" || microphone == "not-determined" {
        return Err("Margin Notes can't use the microphone. Turn it on in Settings → Privacy & security → Microphone, then try again.".into());
    }
    // A PC can have no microphone at all. Core's own error for that names VB-CABLE, a
    // program the user does not have, so say it in plain words first.
    if capture::list_devices_categorized().is_empty() {
        return Err("Margin Notes found no microphone. Connect one, or turn it on in Settings → System → Sound, then try again.".into());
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
        return Err("Margin can't use the microphone. Allow it in System Settings → Privacy & Security → Microphone, then try again.".into());
    }
    if mic != "granted" {
        return Err("macOS didn't answer the microphone request. Check for a permission prompt, or allow Margin in System Settings → Privacy & Security → Microphone.".into());
    }
    if kind == Kind::Call {
        let sys = match state.system_audio {
            "not-determined" => crate::permissions::request_system_audio(),
            other => other,
        };
        if sys == "denied" {
            return Err("Margin can't hear the other people on the call. Allow it in System Settings → Privacy & Security → Screen & System Audio Recording (under System Audio Recording Only), or record in person instead.".into());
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

/// Calls take the mic from `sources.voice` (core ignores `device` there), so the chosen
/// microphone goes in both places.
fn session_sources(cfg: &mut Config, kind: Kind) {
    match kind {
        Kind::Call => {
            cfg.recording.capture_backend = "core-audio-tap".into();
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
            events::emit("error-toast", format!("{name} isn't connected, so Margin is using the default microphone."));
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

/// Move `current.wav` and its stems to `<meetings>/failed-captures/`, if any exist.
pub fn recover_leftover_capture(cfg: &Config) -> Option<PathBuf> {
    let wav = pid::current_wav_path();
    let stems = capture::stem_paths_for(&wav)?;
    let found: Vec<(PathBuf, &str)> = [(wav, ".wav"), (stems.voice, ".voice.wav"), (stems.system, ".system.wav")]
        .into_iter()
        .filter(|(p, _)| p.exists())
        .collect();
    if found.is_empty() {
        return None;
    }
    let dir = cfg.output_dir.join("failed-captures");
    std::fs::create_dir_all(&dir).ok()?;
    let stamp = Local::now().format("%Y-%m-%d-%H%M%S");
    let mut first = None;
    for (src, suffix) in found {
        let dest = dir.join(format!("{stamp}-interrupted{suffix}"));
        if std::fs::rename(&src, &dest).is_err() {
            if std::fs::copy(&src, &dest).is_ok() {
                let _ = std::fs::remove_file(&src);
            } else {
                continue;
            }
        }
        first.get_or_insert(dest);
    }
    first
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

fn spawn_ticker(session: u64) {
    std::thread::Builder::new()
        .name("margin-recorder-tick".into())
        .spawn(move || {
            let r = recorder();
            let mut since = 0usize;
            let mut watch: Option<capturewatch::Watch> = None;
            let mut last_watch = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let (kind, wav, ended, held, muted, resumed) = {
                    let mut guard = r.active.lock().unwrap();
                    match guard.as_mut() {
                        Some(a) if a.session == session && !a.stopping => (
                            a.kind,
                            a.wav.clone(),
                            a.handle.as_ref().is_some_and(|h| h.is_finished()),
                            a.held_since.is_some(),
                            a.muted,
                            std::mem::take(&mut a.resumed),
                        ),
                        _ => return,
                    }
                };
                if ended {
                    // Silence auto-stop, max duration, low disk space, or a capture error.
                    let result = r.stop_session(Some(session), None, None);
                    let reason = r.capture_error.lock().unwrap().clone();
                    match &result {
                        Ok(_) => events::emit("recording-ended", "The recording stopped on its own and is being processed."),
                        // A Stop click got there first; that path reports its own result.
                        Err(e) if matches!(e.as_str(), ALREADY_STOPPING | ENDED | "Not recording.") => return,
                        Err(e) => events::emit("error-toast", e),
                    }
                    // The window may be hidden behind the chip, or the chip may be out of
                    // sight (a full-screen call). A person who keeps talking must hear of it.
                    let (title, body) = ended_by_itself_notice(result.is_ok(), reason.as_deref(), result.as_ref().err());
                    events::notify(events::Notice { title, body, meeting: None, call_app: None, job: None, calendar: None });
                    events::emit(events::SHOW_MAIN, ());
                    return;
                }
                // While held no file grows, which the watch would take for a stall (D105).
                if !held && last_watch.elapsed() >= capturewatch::EVERY {
                    last_watch = Instant::now();
                    let watch = watch.get_or_insert_with(|| capturewatch::Watch::new(kind == Kind::Call, Instant::now()));
                    if resumed {
                        watch.resumed(Instant::now());
                    }
                    watch.set_mic_muted(muted, Instant::now());
                    watch_capture(r, session, watch, kind, &wav);
                } else if resumed {
                    if let Some(watch) = watch.as_mut() {
                        watch.resumed(Instant::now());
                    }
                }
                let new_lines = read_live_lines(kind, &wav, since);
                if let Some(last) = new_lines.last() {
                    since = last.line;
                    if let Some(a) = r.active.lock().unwrap().as_mut().filter(|a| a.session == session) {
                        append_lines(&mut a.lines, new_lines.clone());
                    }
                    events::emit("live-lines", &new_lines);
                }
                let view_level = if held { 0 } else { capture::audio_level() };
                let elapsed = {
                    let guard = r.active.lock().unwrap();
                    guard.as_ref().map_or(0, |a| a.recorded_secs(Local::now()))
                };
                events::emit("recorder-tick", serde_json::json!({ "elapsed_secs": elapsed, "level": view_level }));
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
        Some(reason) => format!("The recording stopped on its own: {}. Margin is processing what it recorded.", reason.trim_end_matches('.')),
        None => "The recording stopped on its own. Margin is processing what it recorded.".into(),
    };
    ("Margin stopped recording".into(), body)
}

/// Read the sizes of the audio files, and for a call the level of the last second of each
/// stem. Then let the watch judge them, and tell the person about a problem.
fn watch_capture(r: &Recorder, session: u64, watch: &mut capturewatch::Watch, kind: Kind, wav: &Path) {
    let size = |p: &Path| std::fs::metadata(p).ok().map(|m| m.len());
    let mut obs = capturewatch::Observation { sizes: capturewatch::Sizes { mixed: size(wav), ..Default::default() }, ..Default::default() };
    if kind == Kind::Call {
        if let Some(stems) = capture::stem_paths_for(wav) {
            obs.sizes.voice = size(&stems.voice);
            obs.sizes.system = size(&stems.system);
            let level = |p: &Path| window_rms_from_end(p, 0, 1000).map(capturewatch::level_of_rms);
            obs.mic_level = level(&stems.voice);
            obs.system_level = level(&stems.system);
        }
    }
    let now = Instant::now();
    // The microphone track: the voice stem on a call, the meeting file in person. Twenty
    // seconds of samples are read only when the watch asks (D68).
    if watch.wants_mic_peak(now) {
        let mic = if kind == Kind::Call { capture::stem_paths_for(wav).map(|s| s.voice) } else { Some(wav.to_path_buf()) };
        obs.mic_peak = mic.and_then(|p| window_peak_from_end(&p, 0, capturewatch::MIC_WINDOW_MS));
    }
    let before = watch.alert();
    let events = watch.observe(now, obs);
    for event in events {
        use capturewatch::Event;
        match event {
            Event::RemoteSilent { text, notify } => {
                tracing::warn!("no call audio from the other side for a long time while the microphone had speech");
                if notify {
                    events::notify(events::Notice { title: "Margin is not hearing the other side".into(), body: text, meeting: None, call_app: None, job: None, calendar: None });
                }
            }
            Event::Stalled { notify } => {
                tracing::warn!("no audio file grew for 15 seconds during a recording");
                if notify {
                    events::notify(events::Notice { title: "Margin is receiving no audio".into(), body: capturewatch::stall_text(kind == Kind::Call).into(), meeting: None, call_app: None, job: None, calendar: None });
                }
            }
            Event::MicSilent { notify } => {
                tracing::warn!("the microphone track is almost silent");
                // A Bluetooth route change can leave a stream that delivers a faint floor and
                // no error (B7, D109). Reopening it once per warning costs a moment of audio.
                if kind == Kind::Call {
                    capture::request_source_restart();
                }
                if notify {
                    events::notify(events::Notice { title: "Margin is not hearing your microphone".into(), body: capturewatch::MIC_TEXT.into(), meeting: None, call_app: None, job: None, calendar: None });
                }
            }
            Event::MicHeard => tracing::info!("the microphone is heard again"),
            Event::RemoteHeard => tracing::info!("call audio from the other side came back"),
            Event::Flowing => tracing::info!("the audio files grow again"),
        }
    }
    let after = watch.alert();
    if before != after {
        if let Some(a) = r.active.lock().unwrap().as_mut().filter(|a| a.session == session) {
            a.capture_alert = after;
        }
        events::emit("recorder", r.view());
    }
}

/// Live transcript lines after line `since`, with a You / Them guess on calls.
fn read_live_lines(kind: Kind, wav: &Path, since: usize) -> Vec<LiveLine> {
    live_transcript::read_since_line(since)
        .unwrap_or_default()
        .into_iter()
        .filter(|l| l.line > since)
        .map(|l| LiveLine {
            line: l.line,
            offset_ms: l.offset_ms.saturating_sub(l.duration_ms),
            // Apple Speech knows the source of each line. Core's lines need a guess.
            speaker: l.speaker.clone().or_else(|| match kind {
                Kind::Call => guess_speaker(wav, l.ts, l.duration_ms).map(String::from),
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
fn guess_speaker(wav: &Path, ts: DateTime<Local>, duration_ms: u64) -> Option<&'static str> {
    let stems = capture::stem_paths_for(wav)?;
    let lag_ms = (Local::now() - ts).num_milliseconds().max(0) as u64;
    let voice = window_rms_from_end(&stems.voice, lag_ms, duration_ms)?;
    let system = window_rms_from_end(&stems.system, lag_ms, duration_ms)?;
    if voice < 0.003 && system < 0.003 {
        return None;
    }
    if voice > system * 1.5 {
        Some("you")
    } else if system > voice * 1.5 {
        Some("them")
    } else {
        None
    }
}

/// The samples of a 16 kHz, 16-bit mono WAV over `[end - duration, end]`, as shares of full
/// scale, where `end` is `lag_ms` before the end of the data written so far. The file may
/// still be growing, so its header sizes are not final: this reads the raw samples after
/// the `data` chunk id. `duration_ms` is held between 200 ms and 30 s. `None` when less than
/// 100 ms is there.
fn window_samples_from_end(path: &Path, lag_ms: u64, duration_ms: u64) -> Option<Vec<f32>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut header = [0u8; 256];
    let n = file.read(&mut header).ok()?;
    let data_at = header[..n].windows(4).position(|w| w == b"data")? as u64 + 8;
    let total_ms = len.saturating_sub(data_at) / 32;
    let end_ms = total_ms.saturating_sub(lag_ms);
    let start_ms = end_ms.saturating_sub(duration_ms.clamp(200, 30_000));
    let bytes = ((end_ms - start_ms) * 32) as usize;
    if bytes < 3200 {
        return None;
    }
    file.seek(SeekFrom::Start(data_at + start_ms * 32)).ok()?;
    let mut buf = vec![0u8; bytes];
    let read = file.read(&mut buf).ok()?;
    Some(buf[..read - read % 2].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect())
}

/// RMS of the window that `window_samples_from_end` reads.
fn window_rms_from_end(path: &Path, lag_ms: u64, duration_ms: u64) -> Option<f32> {
    let samples = window_samples_from_end(path, lag_ms, duration_ms)?;
    let (sum, count) = samples.iter().fold((0f64, 0usize), |(s, c), x| (s + (x * x) as f64, c + 1));
    (count > 0).then(|| (sum / count as f64).sqrt() as f32)
}

/// The largest absolute sample of the same window, 0 to 1. The check for a dead microphone
/// uses it, as a quiet room has a low RMS and a working microphone still peaks (D68).
fn window_peak_from_end(path: &Path, lag_ms: u64, duration_ms: u64) -> Option<f32> {
    let samples = window_samples_from_end(path, lag_ms, duration_ms)?;
    (!samples.is_empty()).then(|| samples.iter().fold(0f32, |m, x| m.max(x.abs())))
}

/// Debug builds only: `MARGIN_SIMULATE_CAPTURE=<wav>` replaces the microphone with a file,
/// so the whole record → live transcript → stop → process flow can be tested without
/// permissions (scripts/e2e). Release builds ignore it.
fn simulated_source() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os("MARGIN_SIMULATE_CAPTURE").map(PathBuf::from).filter(|p| p.exists())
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
        // Held, like core: the source plays on and nothing is written (D105).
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

/// A draft left by a crash mid-recording (shown once in the UI).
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
        assert_eq!(title, "Margin stopped recording");
        assert!(body.starts_with("The recording stopped on its own.") && body.contains("processing"), "{body}");
        let (_, body) = ended_by_itself_notice(true, Some("Device disconnected."), None);
        assert!(body.starts_with("The recording stopped on its own: Device disconnected. Margin"), "{body}");
        let failed = "Recording failed: no device".to_string();
        let (title, body) = ended_by_itself_notice(false, None, Some(&failed));
        assert_eq!((title.as_str(), body.as_str()), ("The recording was not saved", "Recording failed: no device"));
    }

    /// D105: the clock counts recorded time. A finished hold and the hold now both come off,
    /// and a hold records the recorded time where the transcript goes on.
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
}
