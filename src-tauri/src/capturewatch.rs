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
//! The struct takes the time and the file facts as arguments, so a test drives it with a
//! fake clock. The recorder's ticker reads the files and acts on the events.

use crate::loudness::LOOPBACK_AUDIBLE;
use minutes_core::remote_silence::{LevelSample, RemoteSilenceAlert, RemoteSilenceAlertKind, RemoteSilenceDetector, RemoteSilenceEvent, RemoteSilenceThresholds};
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
    "Margin is receiving no audio. Check your microphone and the sound of the call. If this does not stop, stop the recording and start again.";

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
pub const MIC_TEXT: &str = "Margin hears almost nothing from your microphone. Check that the right microphone is selected and not muted.";

/// The call side can be exact zeros for this long before the live view says so.
pub const NO_SOUND_AFTER: Duration = Duration::from_secs(2 * 60);

/// It does not say that something is wrong: people can wait, or be muted.
pub const NO_SOUND_TEXT: &str = "Margin has heard no sound from this PC for 2 minutes. If people are speaking, check that the call app plays on the same speaker or headset as Windows.";

/// The sentence for a recording without a call. It does not name the sound of a call.
pub const STALL_TEXT_IN_PERSON: &str = "Margin is receiving no audio. Check your microphone. If this does not stop, stop the recording and start again.";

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
        }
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
        if matches!(self.mic, MicCheck::Warned { .. }) {
            return Some(MIC_TEXT.to_string());
        }
        // Core's detector knows more: you speak, and nobody answers.
        self.remote_text.clone().or_else(|| (self.zeros_for >= NO_SOUND_AFTER).then(|| NO_SOUND_TEXT.to_string()))
    }

    /// True when the next `observe` should get `Observation::mic_peak`. It is false while a
    /// stall holds, as no file grows and the peak would be old data.
    pub fn wants_mic_peak(&self, now: Instant) -> bool {
        if self.stalled || now.saturating_duration_since(self.started) < MIC_CHECK_AFTER {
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

        // A peak read during a stall or after a gap is old data: no file grew. It is not read
        // or counted then.
        if let Some(peak) = obs.mic_peak.filter(|_| !self.stalled && !gap) {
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
                    events.push(Event::RemoteSilent { text, notify: alert.kind == RemoteSilenceAlertKind::NeverHeard });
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
    format!("Margin has not heard the other side of this call for {span}. If they are speaking, their audio is not being recorded.{check}")
}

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

    #[test]
    fn the_levels_follow_the_scale_of_the_helper() {
        assert_eq!(level_of_rms(0.0), 0);
        assert_eq!(level_of_rms(0.001), 2);
        assert_eq!(level_of_rms(0.004), 8);
        assert_eq!(level_of_rms(0.5), 100);
    }
}
