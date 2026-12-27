//! A live check of the audio files while a recording runs (D99). It finds two problems that
//! the level meter hides, and that Margin used to report only after Stop.
//!
//! 1. The other side of a call is silent. Core has a detector for this, and its own
//!    dual-source path does not run it. This module feeds that detector with the level of
//!    the last second of each stem file.
//! 2. No file grows. Core's mixer writes nothing to the mixed file or to the stems while
//!    one source delivers no audio, and the meter then keeps its last value.
//!
//! 3. The microphone is dead. A call that kept only the other side, because the headset
//!    microphone peaked at 0.002 of full scale for 75 minutes, showed no sign of it. Thirty
//!    seconds after Start, the recorder reads the peak of the last 20 seconds of the
//!    microphone track. A peak under `MIC_DEAD_PEAK` raises an alert. It clears when the
//!    peak reaches the limit. The recorder reads that audio only when `wants_mic_peak`
//!    says so, as 20 seconds of samples are too much to read each second.
//!
//! 4. The call side is digital silence (Windows, D104). Core's detector needs you to speak.
//!    A person who only listens gets no warning from it when the call plays on an output that
//!    Margin does not record. Exact zeros for two minutes mean that nothing at all plays
//!    there, so the live view says so. A call that is only quiet is never exact zeros.
//!
//! 5. A side is not recorded (D117). The last second of each stem (in person, of the meeting
//!    file) is read for the whole recording. A side is lost when core's log says that its
//!    device stopped, and the file is exact zeros after that. Zeros alone prove nothing. The
//!    other side is exact zeros when nobody speaks, and so is a microphone with a noise gate
//!    or voice isolation (D138). The live view says since when, and from when it works again.
//!    Core also writes `recording_part_lost` with the start and the end of each part.
//!
//! The struct takes the time and the file facts as arguments, so a test drives it with a
//! fake clock. The recorder's ticker reads the files and acts on the events.

use crate::appname::APP_NAME;
use crate::loudness::LOOPBACK_AUDIBLE;
use chrono::{DateTime, FixedOffset};
use minutes_core::remote_silence::{LevelSample, RemoteSilenceAlert, RemoteSilenceAlertKind, RemoteSilenceDetector, RemoteSilenceEvent, RemoteSilenceThresholds};
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How often the recorder calls `observe`. Core's detector counts at most one second for
/// each call, so a faster rate would not make it quicker.
pub const EVERY: Duration = Duration::from_secs(1);

/// No file grew for this long.
pub const STALL_AFTER: Duration = Duration::from_secs(15);

/// Before any file grew, a stall waits this long after Start. A permission prompt, or a
/// Bluetooth microphone that connects, can keep the first audio away for longer than
/// `STALL_AFTER`, and that is no fault of the capture.
pub const FIRST_AUDIO_WITHIN: Duration = Duration::from_secs(30);

/// Two observations further apart than this mean that the process was suspended, or the Mac
/// slept. No file grows in that time, and that is not a stall.
pub const GAP: Duration = Duration::from_secs(5);

/// A second notification for a stall waits this long after the first. The window text
/// still shows at once.
const STALL_RENOTIFY: Duration = Duration::from_secs(5 * 60);

pub const STALL_TEXT: &str =
    concat!(app_name!(), " is receiving no audio. Check your microphone and the sound of the call. If this does not stop, stop the recording and start again.");

/// The microphone track is dead when its loudest sample in the window is below this share
/// of full scale. A working microphone in a quiet room passes it within seconds (breath,
/// a key, the room). A muted or wrong device does not.
pub const MIC_DEAD_PEAK: f32 = 0.004;

/// The microphone is checked once this long after Start.
pub const MIC_CHECK_AFTER: Duration = Duration::from_secs(30);

/// The length of audio that the peak covers. It is the same for a call and in person.
pub const MIC_WINDOW_MS: u64 = 20_000;

/// After a warning, the recorder reads the peak again this often.
pub const MIC_RECHECK: Duration = Duration::from_secs(5);

/// The sentence for a dead microphone. It says "almost nothing", as a peak under the limit
/// can still hold a faint sound, and it is the same for a call and in person.
pub const MIC_TEXT: &str = concat!(app_name!(), " hears almost nothing from your microphone. If you have spoken, check that the right microphone is selected and not muted.");

/// The call side can be exact zeros for this long before the live view says so.
pub const NO_SOUND_AFTER: Duration = Duration::from_secs(2 * 60);

/// It does not say that something is wrong: people can wait, or be muted.
pub const NO_SOUND_TEXT: &str = concat!(app_name!(), " has heard no sound from this PC for 2 minutes. If people are speaking, check that the call app plays on the same speaker or headset as Windows.");

/// A side that is exact zeros for this long is not recorded (D117).
const LOST_AFTER_MS: u64 = 5_000;
/// Core says that a microphone stopped a moment after it did. Zeros this long before the
/// line belong to the loss.
const SAID_LATE_MS: u64 = 2_000;
/// The audio file can be up to 1.8 s behind core's line on macOS. Sound this soon after the
/// line is still from before the loss, and does not say that the device works.
const FILE_LATE_MS: u64 = 3_000;
/// Two parts that core reports this close to each other are one loss.
const TWO_PARTS_ARE_ONE_MS: u64 = 2_000;
/// The zeros must also be seen for this long on the clock. A file that jumps ahead, as
/// after sleep, is then not a loss at once.
const ZEROS_SEEN_FOR: Duration = Duration::from_secs(4);
/// Not more than one notification for a lost side in this time.
const LOSS_NOTICE_EVERY: Duration = Duration::from_secs(60);
/// The line "recorded again" stays this long.
const AGAIN_FOR: Duration = Duration::from_secs(60);
/// No file grew for this long: the levels of the last second are old.
const STALE_AFTER: Duration = Duration::from_secs(3);

/// The steps of core's log that say the call output is not recorded, and that it is again
/// (`wasapi_loopback/notices.rs`). On macOS core writes the first one and the last one
/// (`microphone_recovery.rs`).
pub const CALL_LOST_STEPS: [&str; 3] = ["system_audio_interrupted", "system_audio_lost", "system_audio_no_output_device"];
pub const CALL_BACK_STEP: &str = "system_audio_route_changed";
/// Core records another output, because the default one does not work. The call can play on
/// the default one, so its sound can still be missing. Windows only.
const STAND_IN_STEP: &str = "system_audio_stand_in";
/// The same for the microphone, on both systems (`microphone_recovery.rs`).
pub const MIC_LOST_STEP: &str = "microphone_lost";
pub const MIC_BACK_STEP: &str = "microphone_opened";
/// The step of a finished lost part, with its side, start and end.
const PART_STEP: &str = "recording_part_lost";

/// What core's log said last about the device of a side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallCapture {
    Lost,
    Back,
    /// Another output is recorded in its place. Only for the call side.
    StandIn,
}

/// What one line of core's log says about the microphone, if it says something.
pub fn mic_capture(line: &str) -> Option<CallCapture> {
    let entry: serde_json::Value = serde_json::from_str(line).ok()?;
    match entry.get("step")?.as_str()? {
        MIC_LOST_STEP => Some(CallCapture::Lost),
        MIC_BACK_STEP => Some(CallCapture::Back),
        _ => None,
    }
}

/// What one line of core's log says about the call output, if it says something.
pub fn call_capture(line: &str) -> Option<CallCapture> {
    let entry: serde_json::Value = serde_json::from_str(line).ok()?;
    let step = entry.get("step")?.as_str()?;
    if step == CALL_BACK_STEP {
        return Some(CallCapture::Back);
    }
    if step == STAND_IN_STEP {
        return Some(CallCapture::StandIn);
    }
    CALL_LOST_STEPS.contains(&step).then_some(CallCapture::Lost)
}

/// A part of a side that core says it lost, in clock time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LostTime {
    pub from: DateTime<FixedOffset>,
    pub to: DateTime<FixedOffset>,
    /// Core recorded another output in this time, so there is sound, and the call can still
    /// be missing.
    pub stand_in: bool,
    /// The microphone, and not the call side.
    pub mine: bool,
}

pub fn lost_part(line: &str) -> Option<LostTime> {
    let entry: serde_json::Value = serde_json::from_str(line).ok()?;
    let text = |key: &str| entry.get(key)?.as_str();
    if text("step")? != PART_STEP {
        return None;
    }
    let mine = match text("side")? {
        "microphone" => true,
        "call" => false,
        _ => return None,
    };
    let time = |key| DateTime::parse_from_rfc3339(text(key)?).ok();
    Some(LostTime { from: time("from")?, to: time("to")?, stand_in: text("stand_in").is_some(), mine })
}

/// A part of a side that is not in the recording, in ms of its audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lost {
    pub from: u64,
    /// `u64::MAX` means until the end of the recording.
    pub to: u64,
    /// Another output was recorded, so the call can be missing and nobody knows.
    pub maybe: bool,
    /// The microphone, and not the call side.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mine: bool,
}

/// What the new lines of core's log say about the two sides.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CoreNews {
    pub mic: Option<CallCapture>,
    pub call: Option<CallCapture>,
    /// The last finished part of the call side that was lost.
    pub part: Option<LostTime>,
}

/// Where a clock time is in the audio. The clock goes on while the computer sleeps, and the
/// audio does not. So each jump between the two begins a new stretch.
#[derive(Debug, Clone, Default)]
pub struct Timeline(Vec<Stretch>);

#[derive(Debug, Clone, Copy)]
struct Stretch {
    clock: DateTime<FixedOffset>,
    from_ms: u64,
    to_ms: u64,
}

impl Timeline {
    /// How far the clock and the audio can drift apart in one stretch. The files grow in
    /// blocks, and the check of them is not exact.
    const DRIFT_MS: i64 = 1_500;

    /// The audio is `end_ms` long at `now`.
    pub fn note(&mut self, now: DateTime<FixedOffset>, end_ms: u64) {
        let ms = |d: chrono::Duration| d.num_milliseconds();
        match self.0.last_mut() {
            Some(last) if end_ms <= last.to_ms => {}
            Some(last) if (ms(now - last.clock) - (end_ms - last.from_ms) as i64).abs() <= Self::DRIFT_MS => last.to_ms = end_ms,
            None => self.0.push(Stretch { clock: now - chrono::Duration::milliseconds(end_ms as i64), from_ms: 0, to_ms: end_ms }),
            Some(_) => self.0.push(Stretch { clock: now, from_ms: end_ms, to_ms: end_ms }),
        }
    }

    /// The position in the audio at `at`. A time in which nothing was written gives the place
    /// where the audio goes on.
    pub fn position(&self, at: DateTime<FixedOffset>) -> u64 {
        let Some(i) = self.0.iter().rposition(|s| s.clock <= at) else { return 0 };
        let end = self.0.get(i + 1).map_or(u64::MAX, |next| next.from_ms);
        (self.0[i].from_ms + (at - self.0[i].clock).num_milliseconds().max(0) as u64).min(end)
    }

    pub fn lost(&self, part: LostTime) -> Lost {
        Lost { from: self.position(part.from), to: self.position(part.to), maybe: part.stand_in, mine: part.mine }
    }
}

/// Reads the lines that core adds to its log while a recording runs.
pub struct CoreLog {
    path: PathBuf,
    at: u64,
}

impl CoreLog {
    /// Lines that are in the file now are from before, and are not read.
    pub fn from_end(path: PathBuf) -> Self {
        let at = std::fs::metadata(&path).map_or(0, |m| m.len());
        CoreLog { path, at }
    }

    /// Reads from the position that `position` gave.
    pub fn at(path: PathBuf, at: u64) -> Self {
        CoreLog { path, at }
    }

    pub fn position(&self) -> u64 {
        self.at
    }

    /// The last news about each side in the lines that are new.
    pub fn read(&mut self) -> CoreNews {
        let lines = self.new_lines().unwrap_or_default();
        CoreNews {
            mic: lines.lines().filter_map(mic_capture).next_back(),
            call: lines.lines().filter_map(call_capture).next_back(),
            part: lines.lines().filter_map(lost_part).filter(|p| !p.mine).next_back(),
        }
    }

    /// Each part of a side that core reported as lost. The recorder reads them once after
    /// Stop, as core writes the last one when the capture ends.
    pub fn parts(&mut self) -> Vec<LostTime> {
        self.new_lines().unwrap_or_default().lines().filter_map(lost_part).collect()
    }

    /// The complete lines that are new.
    fn new_lines(&mut self) -> Option<String> {
        let mut file = std::fs::File::open(&self.path).ok()?;
        let len = file.metadata().ok()?.len();
        if len < self.at {
            self.at = 0; // core started a new file
        }
        file.seek(SeekFrom::Start(self.at)).ok()?;
        let mut new = Vec::new();
        file.take(len - self.at).read_to_end(&mut new).ok()?;
        // A line that is not complete waits for the next read.
        let complete = new.iter().rposition(|&b| b == b'\n')? + 1;
        self.at += complete as u64;
        Some(String::from_utf8_lossy(&new[..complete]).into_owned())
    }
}

/// What the last second of an audio file holds. Positions are in the audio, from its start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tail {
    /// The length of the audio now.
    pub end_ms: u64,
    /// The position after the last sample that is not exact zero, if there is one.
    pub sound_ms: Option<u64>,
    /// The position of the first such sample.
    pub from_ms: Option<u64>,
}

impl Tail {
    /// `samples` are 16 kHz mono, and end at `end_ms`.
    pub fn of(samples: &[f32], end_ms: u64) -> Tail {
        let start = end_ms.saturating_sub(samples.len() as u64 / 16);
        Tail {
            end_ms,
            sound_ms: samples.iter().rposition(|&s| s != 0.0).map(|i| start + (i as u64 + 1).div_ceil(16)),
            from_ms: samples.iter().position(|&s| s != 0.0).map(|i| start + i as u64 / 16),
        }
    }
}

/// What the live view and the chip show of the check.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Shown {
    /// A sentence about a problem with the audio now, to show as it is (D99).
    #[serde(rename = "capture_alert")]
    pub alert: Option<String>,
    /// From when a lost side works again (D117).
    #[serde(rename = "capture_note")]
    pub note: Option<String>,
    /// The two sides of a call (D117).
    pub sides: Option<Sides>,
    /// No audio comes in, or every side is lost, so the level meter shows nothing.
    #[serde(rename = "capture_dead")]
    pub dead: bool,
}

/// The levels of the two sides of a call, for the two small meters of the live view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Sides {
    /// Core's scale, 0 to 100. Zero when the files stopped growing.
    pub you: u32,
    pub them: u32,
    pub you_lost: bool,
    pub them_lost: bool,
}

enum Change {
    Lost,
    Back(Gap),
}

/// A part that a side did not record, in ms of the recording.
#[derive(Debug, Clone, Copy)]
struct Gap {
    from: u64,
    to: u64,
    /// Another output was recorded in this time (`Lost::maybe`).
    maybe: bool,
}

/// How long one side is exact zeros, and whether that is a loss.
#[derive(Debug, Clone, Copy, Default)]
struct Silence {
    end_ms: u64,
    /// Where the last sound ended.
    sound_ms: Option<u64>,
    /// Zeros before this position do not count toward a loss. A gap (sleep) sets it.
    count_from: u64,
    /// The first tick of the present run of zeros.
    zero_since: Option<Instant>,
    /// The position from which the side is not recorded.
    lost: Option<u64>,
    notified: bool,
}

impl Silence {
    /// Take the last second of the file. `lost_at` is the position at which core lost the
    /// device of this side, and `None` when core said nothing.
    fn observe(&mut self, now: Instant, tail: Tail, gap: bool, lost_at: Option<u64>) -> Option<Change> {
        if gap {
            self.zero_since = None;
            self.count_from = tail.end_ms;
        }
        if tail.end_ms <= self.end_ms {
            return None;
        }
        self.end_ms = tail.end_ms;
        if let Some(sound) = tail.sound_ms {
            self.sound_ms = Some(sound);
            self.zero_since = None;
            let from = self.end_loss()?;
            return Some(Change::Back(Gap { from, to: tail.from_ms.unwrap_or(sound), maybe: false }));
        }
        self.zero_since.get_or_insert(now);
        let after = lost_at?;
        if self.lost.is_some() || !self.zeros(now, after, LOST_AFTER_MS) {
            return None;
        }
        self.lost = Some(self.sound_ms.unwrap_or(0).max(after));
        Some(Change::Lost)
    }

    /// Exact zeros for `need` ms of audio after `after`, and seen for some seconds.
    fn zeros(&self, now: Instant, after: u64, need: u64) -> bool {
        let from = self.sound_ms.unwrap_or(0).max(self.count_from).max(after);
        self.zero_since.is_some_and(|since| now.saturating_duration_since(since) >= ZEROS_SEEN_FOR) && self.end_ms.saturating_sub(from) >= need
    }

    /// Take the last second of the file, and leave the loss as it is.
    fn follow(&mut self, tail: Tail) {
        self.end_ms = self.end_ms.max(tail.end_ms);
        self.sound_ms = tail.sound_ms.or(self.sound_ms);
        self.zero_since = None;
    }

    /// The side is not lost now. Gives where the loss began, if it was lost.
    fn end_loss(&mut self) -> Option<u64> {
        self.notified = false;
        self.lost.take()
    }
}

/// `m:ss`, and `h:mm:ss` from one hour, as the app shows times.
pub fn clock(ms: u64) -> String {
    let secs = ms / 1000;
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The sentence for a recording without a call. It does not name the sound of a call.
pub const STALL_TEXT_IN_PERSON: &str = concat!(app_name!(), " is receiving no audio. Check your microphone. If this does not stop, stop the recording and start again.");

/// The stall sentence for a call (`call` is true) or an in-person recording.
pub fn stall_text(call: bool) -> &'static str {
    if call {
        STALL_TEXT
    } else {
        STALL_TEXT_IN_PERSON
    }
}

/// The sizes of the audio files in bytes, `None` for a file that does not exist.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sizes {
    pub mixed: Option<u64>,
    pub voice: Option<u64>,
    pub system: Option<u64>,
}

/// What the recorder read from the files at one tick.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Observation {
    pub sizes: Sizes,
    /// Level of the last second of each stem on core's scale, 0 to 100.
    pub mic_level: Option<u32>,
    pub system_level: Option<u32>,
    /// The last second of the system stem is exact zeros. Only Windows fills it.
    pub system_zeros: bool,
    /// Peak of the last `MIC_WINDOW_MS` of the microphone track, 0 to 1. The recorder fills
    /// it only on a tick after `Watch::wants_mic_peak` answered true.
    pub mic_peak: Option<f32>,
    /// The last second of the microphone track: the voice stem on a call, the meeting file
    /// in person.
    pub mic_tail: Option<Tail>,
    /// The last second of the system stem of a call.
    pub call_tail: Option<Tail>,
    /// News from core's log about the microphone, since the last tick.
    pub mic_capture: Option<CallCapture>,
    /// The same about the call output.
    pub call_capture: Option<CallCapture>,
    /// A lost part of the call side that core reported since the last tick.
    pub call_part: Option<Lost>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The other side was silent for a long time while the microphone had speech. `notify` is
    /// true only when the other side was never heard since Start: the capture did not work.
    /// After they were heard, a long silence is often a muted audience, and the window text
    /// is enough.
    RemoteSilent { text: String, notify: bool },
    /// Call audio comes in again after an alert.
    RemoteHeard,
    /// No file grew for `STALL_AFTER`. `notify` is false for a repeat that follows a recent one.
    Stalled { notify: bool },
    /// A file grows again after a stall.
    Flowing,
    /// The microphone track is almost silent. `notify` is true once for each recording.
    MicSilent { notify: bool },
    /// The microphone is heard again after a warning.
    MicHeard,
    /// The call side was exact zeros for `NO_SOUND_AFTER`.
    NoSound,
    /// The call side has sound after `NoSound`.
    Sound,
    /// A side is not recorded. Show this notification (D117).
    NotRecorded { title: &'static str, body: String },
    /// A side that was lost is recorded again.
    RecordedAgain,
}

/// Where the microphone check stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MicCheck {
    /// Not read yet.
    Pending,
    /// Warned. The peak is read again every `MIC_RECHECK`.
    Warned { last_read: Instant },
    /// The first read found a working microphone, or a warning was taken back. No more reads.
    Done,
}

pub struct Watch {
    call: bool,
    detector: RemoteSilenceDetector,
    last_sizes: Sizes,
    started: Instant,
    last_growth: Instant,
    last_observed: Option<Instant>,
    ever_grew: bool,
    stalled: bool,
    last_stall_notice: Option<Instant>,
    remote_text: Option<String>,
    mic: MicCheck,
    mic_notified: bool,
    /// How long the call side is exact zeros without a break.
    zeros_for: Duration,
    /// Exact zeros on each side (D117).
    mine: Silence,
    theirs: Silence,
    /// The position at which core said that it lost the microphone.
    mic_lost_at: Option<u64>,
    /// The same for the call output.
    call_lost_at: Option<u64>,
    /// Core records another output since the loss, so sound does not mean that the call is
    /// recorded.
    stand_in: bool,
    /// The parts of the call side that were lost, for the finished meeting.
    call_parts: Vec<Lost>,
    /// "Recorded again", and until when it shows.
    again: Option<(String, Instant)>,
    last_loss_notice: Option<Instant>,
    mic_back: Option<Instant>,
    levels: (u32, u32),
    /// The microphone is muted on purpose (D206). Its track is digital silence then, so the
    /// check waits.
    mic_muted: bool,
    /// The first time the peak may be read. After an unmute, the 20 s window must hold
    /// only audio from after it.
    mic_ready_at: Instant,
}

/// Core's level scale: the native call helper reports `min(100, rms * 2000)`.
pub fn level_of_rms(rms: f32) -> u32 {
    (rms * 2000.0).clamp(0.0, 100.0) as u32
}

/// The level of the system stem for core's detector. Core counts level 2 (-60 dBFS) as
/// sound. On Windows, loopback on many devices records after the volume control, so a call
/// at a low volume is below that and is still recorded. Loopback has no noise of its own,
/// so on Windows every real signal counts as sound, and only silence raises the alert.
pub fn system_level_of_rms(rms: f32) -> u32 {
    if cfg!(windows) {
        loopback_level(rms)
    } else {
        level_of_rms(rms)
    }
}

fn loopback_level(rms: f32) -> u32 {
    let audible = RemoteSilenceThresholds::default().system_audible_level;
    if rms >= LOOPBACK_AUDIBLE {
        level_of_rms(rms).max(audible)
    } else {
        0
    }
}

impl Watch {
    /// `call` is true for a recording with a system stem. Only a call feeds the detector.
    pub fn new(call: bool, now: Instant) -> Self {
        Watch {
            call,
            detector: RemoteSilenceDetector::default(),
            last_sizes: Sizes::default(),
            started: now,
            last_growth: now,
            last_observed: None,
            ever_grew: false,
            stalled: false,
            last_stall_notice: None,
            remote_text: None,
            mic: MicCheck::Pending,
            mic_notified: false,
            zeros_for: Duration::ZERO,
            mine: Silence::default(),
            theirs: Silence::default(),
            mic_lost_at: None,
            call_lost_at: None,
            stand_in: false,
            call_parts: Vec::new(),
            again: None,
            last_loss_notice: None,
            mic_back: None,
            levels: (0, 0),
            mic_muted: false,
            mic_ready_at: now + MIC_CHECK_AFTER,
        }
    }

    /// The person muted or unmuted the microphone (D206). A mute takes back a dead
    /// microphone warning, as the silence is now deliberate. An unmute starts the check
    /// again, once the window holds `MIC_WINDOW_MS` of unmuted audio. A microphone found
    /// working before the mute is not checked again. An unchanged state does nothing.
    pub fn set_mic_muted(&mut self, muted: bool, now: Instant) {
        if muted == self.mic_muted {
            return;
        }
        self.mic_muted = muted;
        if muted {
            if matches!(self.mic, MicCheck::Warned { .. }) {
                self.mic = MicCheck::Pending;
            }
        } else {
            self.mic_ready_at = self.mic_ready_at.max(now + Duration::from_millis(MIC_WINDOW_MS));
        }
    }

    /// The recording comes back from Hold (D205). No file grew while it was held, which
    /// is no stall, so the stall time counts from now.
    pub fn resumed(&mut self, now: Instant) {
        self.last_growth = now;
        self.last_observed = None;
    }

    /// The sentence for the chip and the live view now, or `None` when all is well. A stall
    /// comes first: it explains the silence of the other side as well. A dead microphone
    /// comes next. Core's detector counts the other side only while the microphone has
    /// speech, so a dead microphone and a silent other side are rarely true together. When
    /// they are, the microphone is the cause that the person can fix.
    pub fn alert(&self) -> Option<String> {
        if self.stalled {
            return Some(stall_text(self.call).to_string());
        }
        // It names the side and the time, so it says more than the checks below.
        if let Some(text) = self.lost_text() {
            return Some(text);
        }
        if matches!(self.mic, MicCheck::Warned { .. }) {
            return Some(MIC_TEXT.to_string());
        }
        // Core's detector knows more: you speak, and nobody answers.
        self.remote_text.clone().or_else(|| (self.zeros_for >= NO_SOUND_AFTER).then(|| NO_SOUND_TEXT.to_string()))
    }

    /// True when the next `observe` should get `Observation::mic_peak`. It is false while a
    /// stall holds, as no file grows and the peak would be old data.
    pub fn wants_mic_peak(&self, now: Instant) -> bool {
        // A side that is lost says so already. After it comes back, the window of 20 s still
        // holds zeros, and would say that the microphone is too low. A muted microphone (D206)
        // is silent on purpose.
        let just_back = self.mic_back.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(MIC_WINDOW_MS));
        if self.stalled || self.mine.lost.is_some() || just_back || self.mic_muted || now < self.mic_ready_at {
            return false;
        }
        match self.mic {
            MicCheck::Pending => true,
            MicCheck::Warned { last_read } => now.saturating_duration_since(last_read) >= MIC_RECHECK,
            MicCheck::Done => false,
        }
    }

    pub fn observe(&mut self, now: Instant, obs: Observation) -> Vec<Event> {
        let mut events = Vec::new();
        let grew = |new: Option<u64>, old: Option<u64>| new.unwrap_or(0) > old.unwrap_or(0);
        let (before, after) = (self.last_sizes, obs.sizes);
        let voice_grew = grew(after.voice, before.voice);
        let system_grew = grew(after.system, before.system);
        let any_grew = grew(after.mixed, before.mixed) || voice_grew || system_grew;
        self.last_sizes = after;

        let step = self.last_observed.map_or(Duration::ZERO, |prev| now.saturating_duration_since(prev)).min(EVERY);
        let gap = self.last_observed.is_some_and(|prev| now.saturating_duration_since(prev) > GAP);
        self.last_observed = Some(now);

        if any_grew {
            self.ever_grew = true;
            self.last_growth = now;
            if self.stalled {
                self.stalled = false;
                events.push(Event::Flowing);
            }
        } else if gap {
            // The files could not grow while the process slept. Count the stall time from now.
            self.last_growth = now;
        } else if !self.stalled && self.stall_due(now) {
            self.stalled = true;
            let notify = self.last_stall_notice.map_or(true, |at| now.saturating_duration_since(at) >= STALL_RENOTIFY);
            if notify {
                self.last_stall_notice = Some(now);
            }
            events.push(Event::Stalled { notify });
        }

        self.levels = (obs.mic_level.unwrap_or(0), obs.system_level.unwrap_or(0));
        self.follow_sides(now, &obs, gap, &mut events);

        // A peak read during a stall or after a gap is old data: no file grew. It is not read
        // or counted then.
        if let Some(peak) = obs.mic_peak.filter(|_| !self.stalled && !gap && !self.mic_muted) {
            let dead = peak < MIC_DEAD_PEAK;
            match (self.mic, dead) {
                (MicCheck::Pending, true) | (MicCheck::Warned { .. }, true) => {
                    let was_warned = matches!(self.mic, MicCheck::Warned { .. });
                    self.mic = MicCheck::Warned { last_read: now };
                    if !was_warned {
                        events.push(Event::MicSilent { notify: !std::mem::replace(&mut self.mic_notified, true) });
                    }
                }
                (MicCheck::Warned { .. }, false) => {
                    self.mic = MicCheck::Done;
                    events.push(Event::MicHeard);
                }
                (MicCheck::Pending, false) => self.mic = MicCheck::Done,
                (MicCheck::Done, _) => {}
            }
        }

        if self.call {
            // A stem that did not grow had no new audio, so its level says nothing about
            // the other side. The detector does not count that time. The same holds after a
            // gap. Core counts at most one second for each call (`max_step`), so a long gap
            // would not inflate its count. Margin gives no sample on that tick anyway, as the
            // levels of the last second say nothing about the time that passed.
            let sample = match (obs.mic_level, obs.system_level) {
                (Some(mic_level), Some(system_level)) if voice_grew && system_grew && !gap => Some(LevelSample { mic_level, system_level }),
                _ => None,
            };
            match self.detector.observe(now, sample) {
                Some(RemoteSilenceEvent::Alert(alert)) => {
                    let text = remote_text(&alert);
                    self.remote_text = Some(text.clone());
                    let notify = alert.kind == RemoteSilenceAlertKind::NeverHeard && self.theirs.lost.is_none();
                    events.push(Event::RemoteSilent { text, notify });
                }
                Some(RemoteSilenceEvent::Recovered) => {
                    self.remote_text = None;
                    events.push(Event::RemoteHeard);
                }
                None => {}
            }
            // A stem that did not grow says nothing, as above.
            if system_grew && !gap {
                let said = self.zeros_for >= NO_SOUND_AFTER;
                self.zeros_for = if obs.system_zeros { self.zeros_for + step } else { Duration::ZERO };
                match (said, self.zeros_for >= NO_SOUND_AFTER) {
                    (false, true) => events.push(Event::NoSound),
                    (true, false) => events.push(Event::Sound),
                    _ => {}
                }
            }
        }
        events
    }

    /// The check of D117: which side is exact zeros, since when, and what to say about it.
    fn follow_sides(&mut self, now: Instant, obs: &Observation, gap: bool, events: &mut Vec<Event>) {
        let (mut mine_back, mut theirs_back) = (None, None);
        if let Some(tail) = obs.mic_tail {
            match obs.mic_capture {
                Some(CallCapture::Lost) => {
                    self.mic_lost_at.get_or_insert(tail.end_ms);
                }
                Some(_) => {
                    self.mic_lost_at = None;
                    // A microphone with a noise gate works again before you speak. With sound
                    // in the tail, `observe` ends the loss, and it knows the exact place.
                    if tail.sound_ms.is_none() {
                        mine_back = self.mine.end_loss().map(|from| Gap { from, to: tail.end_ms, maybe: false });
                    }
                }
                None => {}
            }
            // Sound that came after the loss: the microphone works, whatever the log said.
            if self.mic_lost_at.zip(tail.sound_ms).is_some_and(|(lost, sound)| sound > lost + FILE_LATE_MS) {
                self.mic_lost_at = None;
            }
            match self.mine.observe(now, tail, gap, self.mic_lost_at.map(|at| at.saturating_sub(SAID_LATE_MS))) {
                Some(Change::Lost) => self.again = None,
                Some(Change::Back(gap)) => mine_back = Some(gap),
                None => {}
            }
            if mine_back.is_some() {
                self.mic_back = Some(now);
            }
        }
        // A part that core measured itself. A short one is a switch of the output.
        let mut reported = None;
        if let Some(tail) = obs.call_tail.filter(|_| self.call) {
            reported = obs.call_part.filter(|p| p.to >= p.from + LOST_AFTER_MS).map(|p| Gap { from: p.from, to: p.to, maybe: p.maybe });
            match obs.call_capture {
                Some(CallCapture::Lost) => {
                    self.call_lost_at.get_or_insert(tail.end_ms);
                }
                Some(CallCapture::Back) => {
                    self.call_lost_at = None;
                    let maybe = std::mem::take(&mut self.stand_in);
                    theirs_back = self.theirs.end_loss().map(|from| Gap { from, to: tail.end_ms, maybe });
                }
                Some(CallCapture::StandIn) if !self.stand_in => {
                    self.stand_in = true;
                    let from = *self.theirs.lost.get_or_insert(self.call_lost_at.unwrap_or(tail.end_ms));
                    self.again = None;
                    self.call_parts.push(Lost { from, to: u64::MAX, maybe: true, mine: false });
                }
                Some(CallCapture::StandIn) => {}
                None => {}
            }
            // Sound that came after the loss: the call is recorded, whatever the log said.
            if self.call_lost_at.zip(tail.sound_ms).is_some_and(|(lost, sound)| sound > lost + FILE_LATE_MS) {
                self.call_lost_at = None;
            }
            // The sound of the other output does not end the loss. Core says when it ends.
            let change = if self.stand_in {
                self.theirs.follow(tail);
                None
            } else {
                self.theirs.observe(now, tail, gap, self.call_lost_at)
            };
            match change {
                Some(Change::Lost) => {
                    self.again = None;
                    self.call_parts.push(Lost { from: self.theirs.lost.unwrap_or(0), to: u64::MAX, maybe: false, mine: false });
                }
                Some(Change::Back(gap)) => theirs_back = Some(gap),
                None => {}
            }
        }
        if let Some(gap) = theirs_back {
            for part in self.call_parts.iter_mut().filter(|p| p.to == u64::MAX) {
                part.to = gap.to;
            }
        }
        // Core's own times are better than the ones that Margin saw.
        if let Some(gap) = &mut reported {
            // Core writes a loss that goes on over the sleep of the computer as two parts.
            // The recording does not have the sleep, so they are one there.
            let before = self.call_parts.iter().find(|p| p.from < gap.from && p.to.abs_diff(gap.from) <= TWO_PARTS_ARE_ONE_MS);
            if let Some(before) = before {
                (gap.from, gap.maybe) = (before.from, gap.maybe || before.maybe);
            }
            self.call_parts.retain(|p| p.from > gap.to || p.to < gap.from);
            self.call_parts.push(Lost { from: gap.from, to: gap.to, maybe: gap.maybe, mine: false });
            theirs_back = theirs_back.map(|_| *gap);
        }
        // A part that core reports, and that was never warned about, still gets its line.
        let missed = reported.filter(|_| theirs_back.is_none() && self.theirs.lost.is_none());
        if let Some(gap) = missed {
            let is = if gap.maybe { "may be" } else { "is" };
            self.again = Some((format!("The other side {is} missing from {} to {}.", clock(gap.from), clock(gap.to)), now + AGAIN_FOR));
        }
        if let Some(text) = self.again_text(mine_back, theirs_back) {
            self.again = Some((text, now + AGAIN_FOR));
            events.push(Event::RecordedAgain);
        }
        if let Some(event) = self.loss_notice(now) {
            events.push(event);
        }
    }

    /// The notification for a loss that has none yet: at most one for each loss, and not
    /// more than one a minute. It waits while the other side is about to be lost too, so
    /// that both get one message.
    fn loss_notice(&mut self, now: Instant) -> Option<Event> {
        let (mine, theirs) = (self.mine.lost.is_some(), self.theirs.lost.is_some());
        let pending = (mine && !self.mine.notified) || (theirs && !self.theirs.notified);
        let mine_next = !mine && self.mic_lost_at.is_some() && self.mine.zero_since.is_some();
        let theirs_next = !theirs && self.call_lost_at.is_some() && self.theirs.zero_since.is_some();
        let soon = self.last_loss_notice.is_some_and(|at| now.saturating_duration_since(at) < LOSS_NOTICE_EVERY);
        if !pending || mine_next || theirs_next || soon || self.stalled {
            return None;
        }
        self.last_loss_notice = Some(now);
        (self.mine.notified, self.theirs.notified) = (mine, theirs);
        let title = match (mine, theirs) {
            (true, true) => "Both sides are not recorded",
            (true, false) if self.call => "Your side is not recorded",
            (true, false) => "No sound is recorded",
            _ if self.stand_in => "The other side may be missing",
            _ => "The other side is not recorded",
        };
        Some(Event::NotRecorded { title, body: self.lost_text()? })
    }

    /// The sentence for the lost sides, or `None` when none is lost. A headset with a mute
    /// button also sends zeros, so it asks about that.
    fn lost_text(&self) -> Option<String> {
        const MIC: &str = concat!("Check your microphone or headset, and that it is not muted. ", app_name!(), " keeps trying.");
        const BOTH: &str = concat!("Check your microphone or headset, and the sound of the call. ", app_name!(), " keeps trying.");
        let silent_call = self.call && self.last_observed.is_some_and(|now| self.theirs.zeros(now, 0, LOST_AFTER_MS));
        Some(match (self.mine.lost.map(clock), self.theirs.lost.map(clock)) {
            (None, None) => return None,
            (Some(at), None) if !self.call => format!("{APP_NAME} records no sound since {at}. {MIC}"),
            (Some(at), None) if silent_call => format!("Your side is not recorded since {at}, and no sound comes from the call. {BOTH}"),
            (Some(at), None) => format!("Your side is not recorded since {at}. {MIC}"),
            (None, Some(at)) if self.stand_in => format!("The other side may be missing since {at}. {APP_NAME} records another speaker, because the usual one does not work. Check the speaker or headset of the call."),
            (None, Some(at)) => format!("The other side is not recorded since {at}. Check the speaker or headset of the call. {APP_NAME} keeps trying."),
            (Some(mine), Some(theirs)) if mine == theirs => format!("Your side and the other side are not recorded since {mine}. {BOTH}"),
            (Some(mine), Some(theirs)) => format!("Your side is not recorded since {mine}, and the other side since {theirs}. {BOTH}"),
        })
    }

    /// From when a side works again, and which part of it is missing.
    fn again_text(&self, mine: Option<Gap>, theirs: Option<Gap>) -> Option<String> {
        let (who, gap) = match (mine, theirs) {
            (None, None) => return None,
            (Some(a), Some(b)) => {
                let (from, to) = (a.from.min(b.from), a.to.max(b.to));
                return Some(format!("Both sides are recorded again from {}. Parts from {} to {} are missing.", clock(to), clock(from), clock(to)));
            }
            (Some(gap), None) if !self.call => ("Sound is", gap),
            (Some(gap), None) => ("Your side is", gap),
            (None, Some(gap)) => ("The other side is", gap),
        };
        let (from, to) = (clock(gap.from), clock(gap.to));
        let is = if gap.maybe { "may be" } else { "is" };
        Some(format!("{who} recorded again from {to}. It {is} missing from {from} to {to}."))
    }

    pub fn shown(&self, now: Instant) -> Shown {
        let all_lost = self.mine.lost.is_some() && (!self.call || self.theirs.lost.is_some());
        Shown { alert: self.alert(), note: self.note(now), sides: self.sides(), dead: all_lost || self.stale(now) }
    }

    /// The line that says from when a lost side works again, for a minute.
    pub fn note(&self, now: Instant) -> Option<String> {
        self.again.as_ref().filter(|(_, until)| now < *until).map(|(text, _)| text.clone())
    }

    /// No file grew for some seconds, so the last level is old.
    pub fn stale(&self, now: Instant) -> bool {
        self.stalled || now.saturating_duration_since(self.last_growth) >= STALE_AFTER
    }

    /// The two sides of a call. `None` in person, where one meter shows all.
    pub fn sides(&self) -> Option<Sides> {
        if !self.call {
            return None;
        }
        let live = self.last_observed.is_some_and(|now| !self.stale(now));
        let (you, them) = if live { self.levels } else { (0, 0) };
        Some(Sides { you, them, you_lost: self.mine.lost.is_some(), them_lost: self.theirs.lost.is_some() })
    }

    /// The parts of the call side that core lost, in ms. See `call_parts`.
    pub fn lost_call_parts(&self) -> &[Lost] {
        &self.call_parts
    }

    /// No file grew for `STALL_AFTER`. Before the first growth, the recording must also be
    /// `FIRST_AUDIO_WITHIN` old.
    fn stall_due(&self, now: Instant) -> bool {
        let quiet = now.saturating_duration_since(self.last_growth) >= STALL_AFTER;
        quiet && (self.ever_grew || now.saturating_duration_since(self.started) >= FIRST_AUDIO_WITHIN)
    }
}

/// The text names the time that the detector measured. It says "if they are speaking", as
/// the detector cannot know that anyone speaks on the other side (D99).
fn remote_text(alert: &RemoteSilenceAlert) -> String {
    let minutes = ((alert.silent_for.as_secs() + 30) / 60).max(1);
    let span = if minutes == 1 { "1 minute".to_string() } else { format!("{minutes} minutes") };
    // Windows gives plain silence, and no error, when the PC is muted or the call plays on
    // an output that Windows does not use for other sound.
    let check = if cfg!(windows) { " Check that the PC is not muted, and that the call app plays on the same speaker or headset as Windows." } else { "" };
    format!("{APP_NAME} has not heard the other side of this call for {span}. If they are speaking, their audio is not being recorded.{check}")
}

#[cfg(test)]
#[path = "corelines_tests.rs"]
mod core_lines;

#[cfg(test)]
mod tests {
    use super::*;

    /// Files that grow by one second of 16 kHz audio each tick.
    struct Clock {
        base: Instant,
        bytes: u64,
    }

    impl Clock {
        fn new() -> Self {
            Clock { base: Instant::now(), bytes: 0 }
        }

        fn at(&self, secs: u64) -> Instant {
            self.base + Duration::from_secs(secs)
        }

        /// One tick where every file grew.
        fn growing(&mut self, mic: u32, system: u32) -> Observation {
            self.bytes += 32_000;
            Observation {
                sizes: Sizes { mixed: Some(self.bytes), voice: Some(self.bytes), system: Some(self.bytes) },
                mic_level: Some(mic),
                system_level: Some(system),
                system_zeros: false,
                mic_peak: None,
                ..Default::default()
            }
        }
    }

    /// Runs `secs` ticks from `from` and returns the first tick that gave an alert text.
    fn run(watch: &mut Watch, clock: &mut Clock, from: u64, secs: u64, mic: u32, system: u32) -> Vec<(u64, Event)> {
        let mut out = Vec::new();
        for t in from..from + secs {
            let obs = clock.growing(mic, system);
            for event in watch.observe(clock.at(t), obs) {
                out.push((t, event));
            }
        }
        out
    }

    #[test]
    fn a_silent_other_side_while_you_speak_alerts_after_one_minute() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        let events = run(&mut watch, &mut clock, 0, 59, 30, 0);
        assert!(events.is_empty(), "{events:?}");
        assert_eq!(watch.alert(), None);
        let events = run(&mut watch, &mut clock, 59, 5, 30, 0);
        let [(at, Event::RemoteSilent { text, notify })] = &events[..] else { panic!("{events:?}") };
        assert_eq!(*at, 60);
        assert!(*notify, "never heard: the capture did not work");
        assert!(text.contains("1 minute") && text.contains("If they are speaking"), "{text}");
        assert_eq!(watch.alert().as_deref(), Some(text.as_str()));
    }

    /// Windows, D104. Speech at -20 dBFS, with the volume control at 1 % or so, is at about
    /// -70 dBFS in the loopback stem.
    #[test]
    fn a_call_at_a_low_volume_is_heard_and_digital_silence_is_not() {
        for rms in [0.0003, 0.001, 0.05] {
            let mut clock = Clock::new();
            let mut watch = Watch::new(true, clock.at(0));
            assert!(run(&mut watch, &mut clock, 0, 300, 30, loopback_level(rms)).is_empty(), "rms {rms}");
        }
        assert!(level_of_rms(0.0003) < 2, "core's own scale would miss it");
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        let events = run(&mut watch, &mut clock, 0, 70, 30, loopback_level(0.0));
        assert!(matches!(&events[..], [(60, Event::RemoteSilent { notify: true, .. })]), "{events:?}");
    }

    /// Windows, D104: you only listen, and the call plays where Margin does not record.
    #[test]
    fn two_minutes_of_digital_silence_show_a_calm_line_with_no_notification() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        let mut ticks = |watch: &mut Watch, from: u64, to: u64, zeros: bool| -> Vec<(u64, Event)> {
            (from..to)
                .flat_map(|t| {
                    let obs = Observation { system_zeros: zeros, ..clock.growing(0, 0) };
                    watch.observe(clock.at(t), obs).into_iter().map(move |e| (t, e)).collect::<Vec<_>>()
                })
                .collect()
        };
        assert!(ticks(&mut watch, 0, 120, true).is_empty());
        assert_eq!(watch.alert(), None);
        assert_eq!(ticks(&mut watch, 120, 200, true), vec![(120, Event::NoSound)], "once");
        assert_eq!(watch.alert().as_deref(), Some(NO_SOUND_TEXT));
        // Any sound ends it, and the two minutes start again.
        assert_eq!(ticks(&mut watch, 200, 201, false), vec![(200, Event::Sound)]);
        assert_eq!(watch.alert(), None);
        assert!(ticks(&mut watch, 201, 320, true).is_empty());
        // A quiet call is not digital silence, for however long.
        assert!(ticks(&mut watch, 320, 900, false).is_empty());
    }

    #[test]
    fn a_quiet_room_and_a_waiting_call_do_not_alert() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        // The microphone hears nothing either: you are waiting for the call to connect.
        assert!(run(&mut watch, &mut clock, 0, 300, 0, 0).is_empty());
        assert_eq!(watch.alert(), None);
    }

    #[test]
    fn a_stem_that_did_not_grow_is_not_counted_as_silence() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        for t in 0..200 {
            let mut obs = clock.growing(30, 0);
            // The system stem is stuck, the other files grow. No detector time is counted.
            obs.sizes.system = Some(32_000);
            assert!(watch.observe(clock.at(t), obs).is_empty(), "tick {t}");
        }
        assert_eq!(watch.alert(), None);
    }

    #[test]
    fn a_lost_other_side_alerts_after_two_minutes_and_recovers() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        // They speak for 10 s, then fall silent while you go on.
        assert!(run(&mut watch, &mut clock, 0, 10, 30, 10).is_empty());
        let events = run(&mut watch, &mut clock, 10, 125, 30, 0);
        let [(at, Event::RemoteSilent { text, notify })] = &events[..] else { panic!("{events:?}") };
        assert!((129..=131).contains(at), "{at}");
        assert!(!*notify, "heard before: the window shows it, no notification");
        assert_eq!(watch.alert().as_deref(), Some(text.as_str()));
        assert!(text.contains("2 minutes"), "{text}");
        // Six seconds of call audio clear it.
        let events = run(&mut watch, &mut clock, 135, 6, 30, 10);
        assert!(events.iter().any(|(_, e)| *e == Event::RemoteHeard), "{events:?}");
        assert_eq!(watch.alert(), None);
    }

    #[test]
    fn an_in_person_recording_never_feeds_the_detector() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        assert!(run(&mut watch, &mut clock, 0, 300, 30, 0).is_empty());
    }

    #[test]
    fn no_growth_for_fifteen_seconds_is_a_stall_and_growth_ends_it() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        // The last growth is at 4 s.
        let mut frozen = Observation::default();
        for t in 0..5 {
            frozen = clock.growing(30, 10);
            assert!(watch.observe(clock.at(t), frozen).is_empty());
        }
        // 14 s of the same sizes is not yet a stall.
        for t in 5..19 {
            assert!(watch.observe(clock.at(t), frozen).is_empty(), "tick {t}");
        }
        assert_eq!(watch.alert(), None);
        assert_eq!(watch.observe(clock.at(19), frozen), vec![Event::Stalled { notify: true }]);
        assert_eq!(watch.alert().as_deref(), Some(STALL_TEXT));
        // The same stall does not announce itself again.
        assert!(watch.observe(clock.at(20), frozen).is_empty());
        let events = run(&mut watch, &mut clock, 21, 1, 30, 10);
        assert_eq!(events, vec![(21, Event::Flowing)]);
        assert_eq!(watch.alert(), None);
    }

    #[test]
    fn a_stall_that_starts_at_once_is_found_too() {
        let clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        let none = Observation::default();
        // No file grew since Start: the stall waits for 30 s.
        assert!(frozen_ticks(&mut watch, &clock, none, 0, 29).is_empty());
        assert_eq!(watch.observe(clock.at(30), none), vec![Event::Stalled { notify: true }]);
    }

    #[test]
    fn a_second_stall_soon_after_the_first_does_not_notify_again() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        let none = Observation::default();
        assert!(frozen_ticks(&mut watch, &clock, none, 0, 29).is_empty());
        assert_eq!(watch.observe(clock.at(30), none), vec![Event::Stalled { notify: true }]);
        let grown = clock.growing(0, 0);
        assert_eq!(watch.observe(clock.at(31), grown), vec![Event::Flowing]);
        let frozen = grown;
        assert_eq!(frozen_ticks(&mut watch, &clock, frozen, 32, 46), vec![(46, Event::Stalled { notify: false })]);
        assert_eq!(watch.alert().as_deref(), Some(STALL_TEXT_IN_PERSON));
        // After five minutes it notifies again.
        let grown = clock.growing(0, 0);
        assert_eq!(watch.observe(clock.at(47), grown), vec![Event::Flowing]);
        assert!(run(&mut watch, &mut clock, 48, 352, 0, 0).is_empty());
        let frozen = clock.growing(0, 0);
        assert_eq!(watch.observe(clock.at(400), frozen), vec![]);
        assert_eq!(frozen_ticks(&mut watch, &clock, frozen, 401, 415), vec![(415, Event::Stalled { notify: true })]);
    }

    /// Ticks one second apart with the same sizes, from `from` up to and including `to`.
    fn frozen_ticks(watch: &mut Watch, clock: &Clock, obs: Observation, from: u64, to: u64) -> Vec<(u64, Event)> {
        let mut out = Vec::new();
        for t in from..=to {
            for event in watch.observe(clock.at(t), obs) {
                out.push((t, event));
            }
        }
        out
    }

    #[test]
    fn before_the_first_audio_a_stall_waits_for_thirty_seconds() {
        let clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        let none = Observation::default();
        // One tick each second, as the recorder does: 15 s, 20 s and 29 s give no stall.
        assert!(frozen_ticks(&mut watch, &clock, none, 0, 29).is_empty());
        assert_eq!(watch.alert(), None);
        assert_eq!(watch.observe(clock.at(30), none), vec![Event::Stalled { notify: true }]);
    }

    #[test]
    fn after_the_first_audio_a_stall_comes_after_fifteen_seconds() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        let grown = clock.growing(0, 0);
        assert!(watch.observe(clock.at(3), grown).is_empty());
        let events = frozen_ticks(&mut watch, &clock, grown, 4, 18);
        assert_eq!(events, vec![(18, Event::Stalled { notify: true })]);
    }

    #[test]
    fn a_gap_restarts_the_stall_clock() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        let grown = clock.growing(30, 10);
        assert!(watch.observe(clock.at(1), grown).is_empty());
        // The Mac sleeps for a minute. The tick after it is not a stall.
        assert!(watch.observe(clock.at(61), grown).is_empty());
        assert_eq!(watch.alert(), None);
        let events = frozen_ticks(&mut watch, &clock, grown, 62, 80);
        assert_eq!(events, vec![(76, Event::Stalled { notify: true })]);
    }

    #[test]
    fn a_stall_names_the_call_only_for_a_call() {
        assert_ne!(stall_text(true), stall_text(false));
        assert!(stall_text(true).contains("call"));
        assert!(!stall_text(false).contains("call"));
        let clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        watch.observe(clock.at(30), Observation::default());
        assert_eq!(watch.alert().as_deref(), Some(STALL_TEXT_IN_PERSON));
    }

    #[test]
    fn only_a_never_heard_other_side_asks_for_a_notification() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        let events = run(&mut watch, &mut clock, 0, 65, 30, 0);
        assert!(matches!(&events[..], [(_, Event::RemoteSilent { notify: true, .. })]), "{events:?}");

        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        run(&mut watch, &mut clock, 0, 10, 30, 10);
        let events = run(&mut watch, &mut clock, 10, 125, 30, 0);
        assert!(matches!(&events[..], [(_, Event::RemoteSilent { notify: false, .. })]), "{events:?}");
        assert!(watch.alert().is_some());
    }

    /// One tick for the microphone rule: the files grow, and the peak is given when the
    /// watch asks for it.
    fn mic_tick(watch: &mut Watch, clock: &mut Clock, t: u64, peak: f32) -> Vec<Event> {
        let mut obs = clock.growing(0, 0);
        if watch.wants_mic_peak(clock.at(t)) {
            obs.mic_peak = Some(peak);
        }
        watch.observe(clock.at(t), obs)
    }

    #[test]
    fn a_dead_microphone_warns_at_thirty_seconds_and_not_before() {
        for call in [false, true] {
            let mut clock = Clock::new();
            let mut watch = Watch::new(call, clock.at(0));
            for t in 0..30 {
                assert!(!watch.wants_mic_peak(clock.at(t)), "tick {t}");
                assert!(mic_tick(&mut watch, &mut clock, t, 0.002).is_empty());
            }
            assert_eq!(watch.alert(), None);
            assert_eq!(mic_tick(&mut watch, &mut clock, 30, 0.002), vec![Event::MicSilent { notify: true }]);
            assert_eq!(watch.alert().as_deref(), Some(MIC_TEXT));
        }
    }

    #[test]
    fn a_quiet_but_working_microphone_does_not_warn() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        assert!(watch.wants_mic_peak(clock.at(30)));
        assert!(mic_tick(&mut watch, &mut clock, 30, 0.01).is_empty());
        assert_eq!(watch.alert(), None);
        // One look is enough: the audio is not read again.
        assert!(!watch.wants_mic_peak(clock.at(31)));
        assert!(!watch.wants_mic_peak(clock.at(600)));
        // The limit itself counts as heard.
        let mut watch = Watch::new(false, clock.at(0));
        assert!(mic_tick(&mut watch, &mut clock, 30, MIC_DEAD_PEAK).is_empty());
    }

    #[test]
    fn the_warning_is_checked_every_five_seconds_and_clears_when_the_peak_returns() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        assert_eq!(mic_tick(&mut watch, &mut clock, 30, 0.0), vec![Event::MicSilent { notify: true }]);
        for t in 31..35 {
            assert!(!watch.wants_mic_peak(clock.at(t)), "tick {t}");
            assert!(mic_tick(&mut watch, &mut clock, t, 0.5).is_empty());
        }
        assert_eq!(watch.alert().as_deref(), Some(MIC_TEXT));
        assert!(watch.wants_mic_peak(clock.at(35)));
        // Still dead: no new event, no new notification.
        assert!(mic_tick(&mut watch, &mut clock, 35, 0.001).is_empty());
        assert!(watch.wants_mic_peak(clock.at(40)));
        assert_eq!(mic_tick(&mut watch, &mut clock, 40, 0.02), vec![Event::MicHeard]);
        assert_eq!(watch.alert(), None);
        assert!(!watch.wants_mic_peak(clock.at(45)));
    }

    #[test]
    fn a_recording_gets_one_notification_for_the_microphone() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        let mut notes = 0;
        for t in 0..120 {
            for event in mic_tick(&mut watch, &mut clock, t, 0.0) {
                if event == (Event::MicSilent { notify: true }) {
                    notes += 1;
                }
            }
        }
        assert_eq!(notes, 1);
        assert_eq!(watch.alert().as_deref(), Some(MIC_TEXT));
    }

    #[test]
    fn a_stall_outranks_a_dead_microphone_and_the_stalled_ticks_are_not_read() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        assert_eq!(mic_tick(&mut watch, &mut clock, 30, 0.0), vec![Event::MicSilent { notify: true }]);
        // No file grows from 31 s on. The stall comes at 46 s, and then it shows first.
        let frozen = clock.growing(0, 0);
        let events = frozen_ticks(&mut watch, &clock, frozen, 31, 46);
        assert_eq!(events, vec![(46, Event::Stalled { notify: true })]);
        assert_eq!(watch.alert().as_deref(), Some(STALL_TEXT_IN_PERSON));
        // While it holds, the recorder is not asked for audio, and a peak it gives is ignored.
        assert!(!watch.wants_mic_peak(clock.at(60)));
        let mut loud = frozen;
        loud.mic_peak = Some(0.5);
        assert!(watch.observe(clock.at(60), loud).is_empty());
        assert_eq!(watch.alert().as_deref(), Some(STALL_TEXT_IN_PERSON));
        // The files grow again: the warning shows again, then the next read clears it.
        assert_eq!(mic_tick(&mut watch, &mut clock, 61, 0.0), vec![Event::Flowing]);
        assert_eq!(watch.alert().as_deref(), Some(MIC_TEXT));
        assert_eq!(mic_tick(&mut watch, &mut clock, 62, 0.3), vec![Event::MicHeard]);
        assert_eq!(watch.alert(), None);
    }

    #[test]
    fn a_stall_before_the_first_read_delays_the_read() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        let grown = clock.growing(0, 0);
        assert!(watch.observe(clock.at(1), grown).is_empty());
        assert!(!frozen_ticks(&mut watch, &clock, grown, 2, 30).is_empty());
        assert!(!watch.wants_mic_peak(clock.at(31)));
        let mut with_peak = grown;
        with_peak.mic_peak = Some(0.0);
        assert!(watch.observe(clock.at(31), with_peak).is_empty());
        assert_eq!(watch.alert().as_deref(), Some(STALL_TEXT_IN_PERSON));
    }

    #[test]
    fn a_dead_microphone_outranks_a_silent_other_side() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        // The other side is silent and the microphone has speech: core's detector alerts at 60 s.
        // The microphone track reads dead at the same time (a stem that is not the one we heard).
        let mut remote = None;
        for t in 0..70 {
            let mut obs = clock.growing(30, 0);
            if watch.wants_mic_peak(clock.at(t)) {
                obs.mic_peak = Some(0.001);
            }
            for e in watch.observe(clock.at(t), obs) {
                if let Event::RemoteSilent { text, .. } = e {
                    remote = Some(text);
                }
            }
        }
        let remote = remote.expect("remote alert");
        assert_ne!(remote, MIC_TEXT);
        assert_eq!(watch.alert().as_deref(), Some(MIC_TEXT));
        // The microphone comes back: the other side alert shows.
        for t in 70..80 {
            let mut obs = clock.growing(30, 0);
            if watch.wants_mic_peak(clock.at(t)) {
                obs.mic_peak = Some(0.2);
            }
            watch.observe(clock.at(t), obs);
        }
        assert_eq!(watch.alert().as_deref(), Some(remote.as_str()));
    }

    // --- A side that is not recorded (D117) ---

    /// The audio of one second ending at `t`, with sound in it or exact zeros.
    fn tail(t: u64, sound: bool) -> Tail {
        let end_ms = t * 1000;
        Tail { end_ms, sound_ms: sound.then_some(end_ms), from_ms: sound.then(|| end_ms.saturating_sub(1000)) }
    }

    /// One tick at `t` seconds. `mic` and `them` say whether the last second held any sound.
    /// `them` is `None` for a recording in person.
    fn side_tick(watch: &mut Watch, clock: &mut Clock, t: u64, mic: bool, them: Option<bool>, core: Option<CallCapture>) -> Vec<Event> {
        let level = |sound: bool| if sound { 30 } else { 0 };
        let mut obs = clock.growing(level(mic), level(them.unwrap_or(false)));
        obs.mic_tail = Some(tail(t, mic));
        obs.call_tail = them.map(|sound| tail(t, sound));
        obs.call_capture = core;
        // `mic` is false: the device stopped, and core says so.
        obs.mic_capture = (!mic && watch.mic_lost_at.is_none()).then_some(CallCapture::Lost);
        if watch.wants_mic_peak(clock.at(t)) {
            obs.mic_peak = Some(if mic { 0.2 } else { 0.0 });
        }
        watch.observe(clock.at(t), obs)
    }

    /// Ticks for `from..to`, and the notifications that they asked for.
    fn sides(watch: &mut Watch, clock: &mut Clock, range: std::ops::Range<u64>, mic: bool, them: Option<bool>) -> Vec<(u64, &'static str, String)> {
        let mut notes = Vec::new();
        for t in range {
            for event in side_tick(watch, clock, t, mic, them, None) {
                if let Event::NotRecorded { title, body } = event {
                    notes.push((t, title, body));
                }
                assert!(!matches!(event_name(watch), Some("low mic")), "the old check spoke too at {t}");
            }
        }
        notes
    }

    fn event_name(watch: &Watch) -> Option<&'static str> {
        (watch.alert().as_deref() == Some(MIC_TEXT)).then_some("low mic")
    }

    const MINE: &str = concat!("Your side is not recorded since 0:40. Check your microphone or headset, and that it is not muted. ", app_name!(), " keeps trying.");

    #[test]
    fn a_microphone_that_dies_at_forty_seconds_is_said_after_five_seconds() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        assert!(sides(&mut watch, &mut clock, 1..41, true, Some(true)).is_empty());
        assert_eq!(watch.alert(), None);
        // Zeros from 0:40. Four seconds of them are not yet a loss.
        assert!(sides(&mut watch, &mut clock, 41..45, false, Some(true)).is_empty());
        assert_eq!(watch.alert(), None);
        let notes = sides(&mut watch, &mut clock, 45..137, false, Some(true));
        assert_eq!(notes, vec![(45, "Your side is not recorded", MINE.to_string())], "one notification");
        assert_eq!(watch.alert().as_deref(), Some(MINE));
        assert_eq!(watch.sides().map(|s| (s.you_lost, s.them_lost)), Some((true, false)));
        // The sound is back from 2:16.
        assert!(sides(&mut watch, &mut clock, 137..138, true, Some(true)).is_empty());
        assert_eq!(watch.alert(), None);
        assert_eq!(watch.note(clock.at(137)).as_deref(), Some("Your side is recorded again from 2:16. It is missing from 0:40 to 2:16."));
        assert_eq!(watch.sides().map(|s| s.you_lost), Some(false));
        // The note goes away after a minute.
        sides(&mut watch, &mut clock, 138..197, true, Some(true));
        assert!(watch.note(clock.at(196)).is_some());
        assert_eq!(watch.note(clock.at(198)), None);
    }

    #[test]
    fn a_microphone_that_dies_three_times_gets_one_notification_each_and_one_a_minute() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        let mut notes = Vec::new();
        // Dead 40–50 s, 60–70 s and 200–300 s.
        for (from, to, mic) in [(1, 41, true), (41, 51, false), (51, 61, true), (61, 71, false), (71, 201, true), (201, 300, false)] {
            notes.extend(sides(&mut watch, &mut clock, from..to, mic, Some(true)));
        }
        let at: Vec<u64> = notes.iter().map(|n| n.0).collect();
        // The second loss ends before a minute passed: it has no notification.
        assert_eq!(at, vec![45, 205], "{notes:?}");
    }

    #[test]
    fn a_loss_soon_after_a_notification_is_said_when_the_minute_is_over() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        let mut notes = Vec::new();
        for (from, to, mic) in [(1, 41, true), (41, 51, false), (51, 61, true), (61, 200, false)] {
            notes.extend(sides(&mut watch, &mut clock, from..to, mic, Some(true)));
        }
        let at: Vec<u64> = notes.iter().map(|n| n.0).collect();
        assert_eq!(at, vec![45, 105], "{notes:?}");
        assert!(notes[1].2.contains("since 1:00"), "{}", notes[1].2);
    }

    #[test]
    fn both_sides_of_zeros_give_one_message() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..41, true, Some(true));
        let notes = sides(&mut watch, &mut clock, 41..100, false, Some(false));
        let text = concat!("Your side is not recorded since 0:40, and no sound comes from the call. Check your microphone or headset, and the sound of the call. ", app_name!(), " keeps trying.");
        assert_eq!(notes, vec![(45, "Your side is not recorded", text.to_string())]);
        assert_eq!(watch.alert().as_deref(), Some(text));
        // The other side speaks again: only your side is left in the message.
        sides(&mut watch, &mut clock, 100..101, false, Some(true));
        assert_eq!(watch.alert().as_deref(), Some(MINE));
    }

    #[test]
    fn both_sides_lost_with_proof_from_core_give_one_notification() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..41, true, Some(true));
        let mut notes = Vec::new();
        for t in 41..100 {
            // Core sees the call output go a moment after the microphone.
            let core = (t == 42).then_some(CallCapture::Lost);
            for event in side_tick(&mut watch, &mut clock, t, false, Some(false), core) {
                if let Event::NotRecorded { title, body } = event {
                    notes.push((t, title, body));
                }
            }
        }
        assert_eq!(notes.len(), 1, "{notes:?}");
        let (at, title, body) = &notes[0];
        assert!((45..=47).contains(at), "{at}");
        assert_eq!(*title, "Both sides are not recorded");
        assert_eq!(body, concat!("Your side is not recorded since 0:40, and the other side since 0:42. Check your microphone or headset, and the sound of the call. ", app_name!(), " keeps trying."));
    }

    #[test]
    fn a_silent_call_side_is_not_lost_without_proof() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        assert!(sides(&mut watch, &mut clock, 1..41, true, Some(true)).is_empty());
        assert!(sides(&mut watch, &mut clock, 41..110, true, Some(false)).is_empty());
        assert_eq!(watch.sides().map(|s| s.them_lost), Some(false));
        assert!(watch.lost_call_parts().is_empty());
    }

    #[test]
    fn a_lost_call_output_is_said_and_a_switch_of_output_is_not() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..41, true, Some(true));
        // A switch of the output: lost and back in two seconds.
        side_tick(&mut watch, &mut clock, 41, true, Some(false), Some(CallCapture::Lost));
        side_tick(&mut watch, &mut clock, 43, true, Some(false), Some(CallCapture::Back));
        assert!(sides(&mut watch, &mut clock, 44..60, true, Some(false)).is_empty());
        assert_eq!(watch.alert(), None);
        // Lost for good at 1:00.
        side_tick(&mut watch, &mut clock, 60, true, Some(false), Some(CallCapture::Lost));
        let notes = sides(&mut watch, &mut clock, 61..90, true, Some(false));
        let text = concat!("The other side is not recorded since 1:00. Check the speaker or headset of the call. ", app_name!(), " keeps trying.");
        assert_eq!(notes, vec![(65, "The other side is not recorded", text.to_string())]);
        assert_eq!(watch.alert().as_deref(), Some(text));
        assert_eq!(watch.lost_call_parts(), vec![lost(60_000, u64::MAX)]);
        side_tick(&mut watch, &mut clock, 90, true, Some(false), Some(CallCapture::Back));
        assert_eq!(watch.alert(), None);
        assert_eq!(watch.note(clock.at(90)).as_deref(), Some("The other side is recorded again from 1:30. It is missing from 1:00 to 1:30."));
        assert_eq!(watch.lost_call_parts(), vec![lost(60_000, 90_000)]);
    }

    /// One tick of a microphone that works and gives exact zeros while you are silent.
    fn gated_tick(watch: &mut Watch, clock: &mut Clock, t: u64, speaks: bool, them: Option<bool>) -> Vec<Event> {
        let level = |sound: bool| if sound { 30 } else { 0 };
        let mut obs = clock.growing(level(speaks), level(them.unwrap_or(false)));
        obs.mic_tail = Some(tail(t, speaks));
        obs.call_tail = them.map(|sound| tail(t, sound));
        if watch.wants_mic_peak(clock.at(t)) {
            obs.mic_peak = Some(if speaks { 0.2 } else { 0.0 });
        }
        watch.observe(clock.at(t), obs)
    }

    /// D138. In a real call of two hours, a microphone like this gave 216 false parts.
    #[test]
    fn a_microphone_that_is_silent_while_you_listen_is_not_lost() {
        for them in [Some(true), None] {
            let mut clock = Clock::new();
            let mut watch = Watch::new(them.is_some(), clock.at(0));
            for t in 1..1_200 {
                // You speak for 5 s of each minute, and in the minute of the first check.
                let events = gated_tick(&mut watch, &mut clock, t, t % 60 < 5 || (20..32).contains(&t), them);
                assert!(!events.iter().any(|e| matches!(e, Event::NotRecorded { .. } | Event::RecordedAgain)), "{t}: {events:?}");
                assert_eq!((watch.alert(), watch.note(clock.at(t))), (None, None), "{t}");
            }
        }
    }

    #[test]
    fn a_muted_microphone_from_the_start_is_said_by_the_check_of_its_level() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        for t in 1..40 {
            let events = gated_tick(&mut watch, &mut clock, t, false, Some(true));
            assert!(!events.iter().any(|e| matches!(e, Event::NotRecorded { .. })), "{t}: {events:?}");
        }
        assert_eq!(watch.alert().as_deref(), Some(MIC_TEXT));
    }

    /// Core opened a microphone again. You say nothing yet, and a noise gate gives zeros.
    #[test]
    fn a_microphone_that_core_opened_again_is_back_before_you_speak() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..41, true, Some(true));
        assert_eq!(sides(&mut watch, &mut clock, 41..60, false, Some(true)).len(), 1);
        let mut obs = clock.growing(0, 30);
        (obs.mic_tail, obs.call_tail) = (Some(tail(60, false)), Some(tail(60, true)));
        obs.mic_capture = Some(CallCapture::Back);
        watch.observe(clock.at(60), obs);
        assert_eq!(watch.alert(), None);
        assert_eq!(watch.note(clock.at(60)).as_deref(), Some("Your side is recorded again from 1:00. It is missing from 0:40 to 1:00."));
        for t in 61..100 {
            assert!(gated_tick(&mut watch, &mut clock, t, false, Some(true)).is_empty(), "{t}");
        }
    }

    /// On macOS core writes the file late. Sound from before the loss comes after core's line.
    #[test]
    fn a_loss_is_said_when_the_file_is_behind_the_line_of_core() {
        for mine in [true, false] {
            let mut clock = Clock::new();
            let mut watch = Watch::new(true, clock.at(0));
            let mut said = Vec::new();
            for t in 1..60u64 {
                // The device stops at 41 s. The file is 1.8 s behind.
                let end_ms = (t * 1000).saturating_sub(1_800);
                let sound_ms = Some(end_ms.min(41_000)).filter(|ms| *ms + 1000 > end_ms);
                let dead = Tail { end_ms, sound_ms, from_ms: sound_ms.map(|_| end_ms.saturating_sub(1000)) };
                let good = Tail { end_ms, sound_ms: Some(end_ms), from_ms: Some(end_ms.saturating_sub(1000)) };
                let mut obs = clock.growing(30, 30);
                (obs.mic_tail, obs.call_tail) = if mine { (Some(dead), Some(good)) } else { (Some(good), Some(dead)) };
                let core = (t == 41).then_some(CallCapture::Lost);
                if mine { obs.mic_capture = core } else { obs.call_capture = core }
                if watch.wants_mic_peak(clock.at(t)) {
                    obs.mic_peak = Some(0.2);
                }
                said.extend(watch.observe(clock.at(t), obs).into_iter().filter_map(|e| match e {
                    Event::NotRecorded { body, .. } => Some(body),
                    _ => None,
                }));
            }
            assert_eq!(said.len(), 1, "mine: {mine}, {said:?}");
            assert!(said[0].contains("since 0:41"), "{}", said[0]);
        }
    }

    /// A silent microphone that works must not hold back the warning for the other side.
    #[test]
    fn a_lost_call_side_is_said_while_a_gated_microphone_is_silent() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..41, true, Some(true));
        let mut said = Vec::new();
        for t in 41..60 {
            let mut obs = clock.growing(0, 0);
            (obs.mic_tail, obs.call_tail) = (Some(tail(t, false)), Some(tail(t, false)));
            obs.call_capture = (t == 41).then_some(CallCapture::Lost);
            said.extend(watch.observe(clock.at(t), obs).into_iter().filter_map(|e| match e {
                Event::NotRecorded { title, .. } => Some((t, title)),
                _ => None,
            }));
        }
        assert_eq!(said, vec![(46, "The other side is not recorded")]);
    }

    #[test]
    fn a_quiet_room_that_is_not_zeros_never_warns() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        // Room noise: every window has samples that are not zero, at a level of 0.
        for t in 1..600 {
            let mut obs = clock.growing(0, 0);
            obs.mic_tail = Some(tail(t, true));
            obs.call_tail = Some(tail(t, false));
            if watch.wants_mic_peak(clock.at(t)) {
                obs.mic_peak = Some(0.01);
            }
            let events = watch.observe(clock.at(t), obs);
            assert!(!events.iter().any(|e| matches!(e, Event::NotRecorded { .. })), "{t}: {events:?}");
        }
        assert_eq!(watch.sides().map(|s| s.you_lost), Some(false));
    }

    #[test]
    fn sleep_is_not_a_loss() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..41, true, Some(true));
        // The PC sleeps for ten minutes. On Windows core fills that time with zeros. The
        // microphone went away with it.
        let mut obs = clock.growing(0, 0);
        obs.mic_capture = Some(CallCapture::Lost);
        obs.mic_tail = Some(tail(640, false));
        obs.call_tail = Some(tail(640, false));
        assert!(watch.observe(clock.at(641), obs).iter().all(|e| !matches!(e, Event::NotRecorded { .. })));
        assert_eq!(watch.alert(), None);
        // The sound comes back within five seconds of the wake: nothing to say.
        for (wall, audio) in (642..646).zip(641..645) {
            let mut obs = clock.growing(0, 0);
            obs.mic_tail = Some(tail(audio, false));
            obs.call_tail = Some(tail(audio, false));
            assert!(watch.observe(clock.at(wall), obs).iter().all(|e| !matches!(e, Event::NotRecorded { .. })));
        }
        let mut obs = clock.growing(30, 30);
        obs.mic_tail = Some(tail(645, true));
        obs.call_tail = Some(tail(645, true));
        watch.observe(clock.at(646), obs);
        assert_eq!(watch.alert(), None);
    }

    #[test]
    fn a_microphone_that_stays_dead_after_sleep_is_said() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..41, true, Some(true));
        let mut notes = Vec::new();
        for t in 700..712 {
            notes.extend(sides(&mut watch, &mut clock, t..t + 1, false, Some(true)));
        }
        assert_eq!(notes.len(), 1, "{notes:?}");
    }

    #[test]
    fn an_in_person_recording_says_that_no_sound_is_recorded() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        sides(&mut watch, &mut clock, 1..41, true, None);
        let notes = sides(&mut watch, &mut clock, 41..60, false, None);
        let text = concat!(app_name!(), " records no sound since 0:40. Check your microphone or headset, and that it is not muted. ", app_name!(), " keeps trying.");
        assert_eq!(notes, vec![(45, "No sound is recorded", text.to_string())]);
        assert_eq!(watch.alert().as_deref(), Some(text));
        sides(&mut watch, &mut clock, 60..61, true, None);
        assert_eq!(watch.note(clock.at(60)).as_deref(), Some("Sound is recorded again from 0:59. It is missing from 0:40 to 0:59."));
        assert_eq!(watch.sides(), None, "one meter is enough in person");
    }

    #[test]
    fn files_that_stopped_growing_show_dead_levels() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..20, true, Some(true));
        assert!(!watch.stale(clock.at(20)));
        assert_eq!(watch.sides().map(|s| (s.you, s.them)), Some((30, 30)));
        let frozen = clock.growing(30, 30);
        watch.observe(clock.at(20), frozen);
        for t in 21..25 {
            watch.observe(clock.at(t), frozen);
        }
        assert!(watch.stale(clock.at(24)));
        assert_eq!(watch.sides().map(|s| (s.you, s.them)), Some((0, 0)));
    }

    #[test]
    fn a_tail_knows_where_its_sound_is() {
        let mut samples = vec![0.0f32; 16_000];
        assert_eq!(Tail::of(&samples, 5_000), Tail { end_ms: 5_000, sound_ms: None, from_ms: None });
        samples[1_600] = 0.00003; // one step of a 16-bit file, at 100 ms of the window
        samples[8_000] = -0.5;
        assert_eq!(Tail::of(&samples, 5_000), Tail { end_ms: 5_000, sound_ms: Some(4_501), from_ms: Some(4_100) });
    }

    #[test]
    fn core_log_lines_say_when_the_call_output_is_lost_and_back() {
        let line = |step: &str| format!(r#"{{"level":"warn","message":"m","step":"{step}","ts":"2026-12-24T10:00:00+05:30"}}"#);
        for step in CALL_LOST_STEPS {
            assert_eq!(call_capture(&line(step)), Some(CallCapture::Lost), "{step}");
        }
        assert_eq!(call_capture(&line(CALL_BACK_STEP)), Some(CallCapture::Back));
        assert_eq!(call_capture(&line(MIC_LOST_STEP)), None);
        assert_eq!(mic_capture(&line(MIC_LOST_STEP)), Some(CallCapture::Lost));
        assert_eq!(mic_capture(&line(MIC_BACK_STEP)), Some(CallCapture::Back));
        assert_eq!(mic_capture(&line(CALL_BACK_STEP)), None);
        assert_eq!(call_capture("not json"), None);
    }

    /// The step names are core's. A new core that changes one fails here.
    #[test]
    fn core_still_writes_those_steps() {
        let notices = crate::coresrc::core_source("wasapi_loopback/notices.rs");
        for step in CALL_LOST_STEPS.iter().chain([&CALL_BACK_STEP]) {
            assert!(notices.contains(&format!("\"{step}\"")), "{step}");
        }
        let recovery = crate::coresrc::core_source("microphone_recovery.rs");
        for step in [MIC_LOST_STEP, MIC_BACK_STEP, PART_STEP, "microphone"] {
            assert!(recovery.contains(&format!("\"{step}\"")), "{step}");
        }
    }

    #[test]
    fn only_new_lines_of_the_log_are_read() {
        let path = std::env::temp_dir().join(format!("margin-corelog-{}", std::process::id()));
        std::fs::write(&path, "{\"step\":\"system_audio_lost\"}\n").unwrap();
        let mut log = CoreLog::from_end(path.clone());
        assert_eq!(log.read().call, None, "a line from before the recording");
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        write!(file, "{{\"step\":\"system_audio_interrupted\"}}\n{{\"step\":\"system_audio_route").unwrap();
        assert_eq!(log.read().call, Some(CallCapture::Lost), "a half line waits");
        writeln!(file, "_changed\"}}").unwrap();
        assert_eq!(log.read().call, Some(CallCapture::Back));
        assert_eq!(log.read(), CoreNews::default());
        // A log that core rotated starts again.
        std::fs::write(&path, "{\"step\":\"system_audio_lost\"}\n").unwrap();
        assert_eq!(log.read().call, Some(CallCapture::Lost));
        std::fs::remove_file(&path).unwrap();
    }

    /// A made-up line in the shape of core's. `corelines_tests.rs` has real ones.
    fn part_line(side: &str, from: &str, to: &str) -> String {
        format!(r#"{{"ts":"{to}","level":"warn","step":"recording_part_lost","side":"{side}","from":"{from}","to":"{to}","seconds":30.0,"message":"m"}}"#)
    }

    fn time(text: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(text).unwrap()
    }

    #[test]
    fn a_lost_part_that_core_reports_is_read_from_its_log() {
        let (from, to) = ("2026-12-24T10:01:00+05:30", "2026-12-24T10:01:30+05:30");
        let line = part_line("call", from, to);
        let part = LostTime { from: time(from), to: time(to), stand_in: false, mine: false };
        assert_eq!(lost_part(&line), Some(part));
        assert_eq!(lost_part(&part_line("microphone", from, to)), Some(LostTime { mine: true, ..part }));
        assert_eq!(lost_part(&part_line("other", from, to)), None);
        assert_eq!(lost_part(r#"{"step":"system_audio_lost"}"#), None);
        let of = |stand_in: &str| lost_part(&line.replacen('{', &format!("{{\"stand_in\":{stand_in},"), 1)).unwrap().stand_in;
        assert!(of(r#""Desk Speaker""#) && !of("null"));
        // After Stop: each part, in ms of a recording that started at 10:00.
        let path = std::env::temp_dir().join(format!("margin-parts-{}", std::process::id()));
        let second = part_line("call", "2026-12-24T10:02:00+05:30", "2026-12-24T10:02:10+05:30");
        std::fs::write(&path, format!("{line}\n{second}\n")).unwrap();
        let mut timeline = Timeline::default();
        timeline.note(time("2026-12-24T10:00:01+05:30"), 1_000);
        let parts: Vec<_> = CoreLog::at(path.clone(), 0).parts().into_iter().map(|p| timeline.lost(p)).collect();
        assert_eq!(parts, vec![lost(60_000, 90_000), lost(120_000, 130_000)]);
        std::fs::remove_file(&path).unwrap();
    }

    fn lost(from: u64, to: u64) -> Lost {
        Lost { from, to, maybe: false, mine: false }
    }

    /// Core's times go on while the computer sleeps. The audio does not.
    #[test]
    fn the_time_of_a_sleep_is_not_time_of_the_recording() {
        let start = time("2026-12-24T10:00:00+05:30");
        let at = |secs: i64| start + chrono::Duration::seconds(secs);
        let mut timeline = Timeline::default();
        assert_eq!(timeline.position(at(5)), 0);
        for s in 1..=60 {
            timeline.note(at(s), s as u64 * 1000);
        }
        // An hour of sleep. The files grow again 2 s after it.
        for s in 1..=60 {
            timeline.note(at(3_662 + s), 60_000 + s as u64 * 1000);
        }
        let part = |from, to| timeline.lost(LostTime { from: at(from), to: at(to), stand_in: false, mine: false });
        assert_eq!(part(30, 50), lost(30_000, 50_000), "before the sleep");
        assert_eq!(part(50, 3_672), lost(50_000, 70_000), "over the sleep");
        assert_eq!(part(3_682, 3_692), lost(80_000, 90_000), "after it");
        assert!(part(70, 3_600).to - part(70, 3_600).from <= 1_000, "in the sleep");
    }

    /// Core records another output. It has sound, and the call can still be missing.
    #[test]
    fn sound_of_another_output_does_not_say_that_the_call_is_recorded() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..40, true, Some(true));
        side_tick(&mut watch, &mut clock, 40, true, Some(false), Some(CallCapture::Lost));
        let events = side_tick(&mut watch, &mut clock, 41, true, Some(true), Some(CallCapture::StandIn));
        assert!(events.iter().any(|e| matches!(e, Event::NotRecorded { title: "The other side may be missing", .. })), "{events:?}");
        sides(&mut watch, &mut clock, 42..70, true, Some(true));
        assert_eq!(watch.alert().as_deref(), Some(concat!("The other side may be missing since 0:40. ", app_name!(), " records another speaker, because the usual one does not work. Check the speaker or headset of the call.")));
        assert!(watch.sides().unwrap().them_lost);
        side_tick(&mut watch, &mut clock, 70, true, Some(true), Some(CallCapture::Back));
        assert_eq!(watch.alert(), None);
        assert_eq!(watch.note(clock.at(70)).as_deref(), Some("The other side is recorded again from 1:10. It may be missing from 0:40 to 1:10."));
        assert_eq!(watch.lost_call_parts(), vec![Lost { from: 40_000, to: 70_000, maybe: true, mine: false }]);
    }

    /// One tick of a call where core reports a lost part of the call side.
    fn part_tick(watch: &mut Watch, clock: &mut Clock, t: u64, core: Option<CallCapture>, part: Lost) -> Vec<Event> {
        let mut obs = clock.growing(30, 0);
        obs.mic_tail = Some(tail(t, true));
        obs.call_tail = Some(tail(t, false));
        (obs.call_capture, obs.call_part) = (core, Some(part));
        watch.observe(clock.at(t), obs)
    }

    #[test]
    fn the_times_that_core_measured_replace_the_ones_that_margin_saw() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..60, true, Some(true));
        side_tick(&mut watch, &mut clock, 60, true, Some(false), Some(CallCapture::Lost));
        sides(&mut watch, &mut clock, 61..90, true, Some(false));
        part_tick(&mut watch, &mut clock, 90, Some(CallCapture::Back), lost(59_000, 89_500));
        assert_eq!(watch.note(clock.at(90)).as_deref(), Some("The other side is recorded again from 1:29. It is missing from 0:59 to 1:29."));
        assert_eq!(watch.lost_call_parts(), vec![lost(59_000, 89_500)]);
        assert_eq!(watch.alert(), None);
    }

    #[test]
    fn a_loss_over_the_sleep_of_the_computer_is_one_loss() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..30, true, Some(true));
        side_tick(&mut watch, &mut clock, 30, true, Some(false), Some(CallCapture::Lost));
        sides(&mut watch, &mut clock, 31..50, true, Some(false));
        // The computer slept here. Core ends the part, and begins a new one after the sleep.
        part_tick(&mut watch, &mut clock, 50, None, lost(29_500, 49_800));
        assert!(watch.alert().is_some_and(|text| text.starts_with("The other side is not recorded since 0:30.")), "{:?}", watch.alert());
        assert_eq!(watch.note(clock.at(50)), None);
        sides(&mut watch, &mut clock, 51..70, true, Some(false));
        part_tick(&mut watch, &mut clock, 70, Some(CallCapture::Back), lost(50_000, 69_500));
        assert_eq!(watch.note(clock.at(70)).as_deref(), Some("The other side is recorded again from 1:09. It is missing from 0:29 to 1:09."));
        assert_eq!(watch.lost_call_parts(), vec![lost(29_500, 69_500)]);
    }

    #[test]
    fn a_reported_part_that_was_never_warned_about_still_gets_a_line() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        sides(&mut watch, &mut clock, 1..60, true, Some(true));
        // A switch of the output is a short part, and says nothing.
        part_tick(&mut watch, &mut clock, 60, None, lost(59_200, 60_000));
        assert_eq!(watch.note(clock.at(60)), None);
        let events = part_tick(&mut watch, &mut clock, 61, None, lost(40_000, 60_000));
        assert!(!events.iter().any(|e| matches!(e, Event::NotRecorded { .. })), "it is over: no notification");
        assert_eq!(watch.note(clock.at(61)).as_deref(), Some("The other side is missing from 0:40 to 1:00."));
        assert_eq!(watch.lost_call_parts(), vec![lost(40_000, 60_000)]);
    }

    #[test]
    fn the_levels_follow_the_scale_of_the_helper() {
        assert_eq!(level_of_rms(0.0), 0);
        assert_eq!(level_of_rms(0.001), 2);
        assert_eq!(level_of_rms(0.004), 8);
        assert_eq!(level_of_rms(0.5), 100);
    }

    /// D206: a deliberate mute is never a dead microphone. The check waits while muted, a
    /// mute takes back a warning that was showing, and after an unmute the check waits for a
    /// full window of unmuted audio.
    #[test]
    fn a_muted_microphone_never_warns() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        watch.set_mic_muted(true, clock.at(5));
        for t in 0..120 {
            assert!(!watch.wants_mic_peak(clock.at(t)), "tick {t}");
            // A peak given anyway is not counted while muted.
            let mut obs = clock.growing(0, 0);
            obs.mic_peak = Some(0.0);
            assert!(watch.observe(clock.at(t), obs).is_empty(), "tick {t}");
        }
        assert_eq!(watch.alert(), None);
        // Unmuted at 120 s: the 20 s window holds muted audio until 140 s.
        watch.set_mic_muted(false, clock.at(120));
        for t in 120..140 {
            assert!(!watch.wants_mic_peak(clock.at(t)), "tick {t}");
            assert!(mic_tick(&mut watch, &mut clock, t, 0.0).is_empty());
        }
        assert_eq!(mic_tick(&mut watch, &mut clock, 140, 0.0), vec![Event::MicSilent { notify: true }]);
        // Muting now takes the warning back at once.
        watch.set_mic_muted(true, clock.at(141));
        assert_eq!(watch.alert(), None);
        assert!(!watch.wants_mic_peak(clock.at(150)));
        // The same state again changes nothing.
        watch.set_mic_muted(true, clock.at(160));
        assert!(!watch.wants_mic_peak(clock.at(200)));
    }

    /// D205: a held recording grows no file. The recorder does not observe while held, and
    /// after Resume the stall time counts from the Resume, not from the last growth.
    #[test]
    fn a_resume_after_a_long_hold_is_not_a_stall() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(true, clock.at(0));
        assert!(run(&mut watch, &mut clock, 0, 40, 30, 30).is_empty());
        // Held from 40 s to 940 s: no observation. Resume, and the files do not grow for 10 s
        // while the streams catch up.
        watch.resumed(clock.at(940));
        let still = clock.growing(30, 30);
        let still = Observation { sizes: Sizes { mixed: Some(clock.bytes - 32_000), voice: Some(clock.bytes - 32_000), system: Some(clock.bytes - 32_000) }, ..still };
        for t in 940..950 {
            assert!(watch.observe(clock.at(t), still).is_empty(), "tick {t}");
        }
        assert_eq!(watch.alert(), None);
        // A real stall after the Resume still counts: 15 s with no growth.
        let events: Vec<Event> = (950..956).flat_map(|t| watch.observe(clock.at(t), still)).collect();
        assert_eq!(events, vec![Event::Stalled { notify: true }]);
    }
}
