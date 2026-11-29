//! A live check of the audio files while a recording runs (D99). It finds two problems that
//! the level meter hides, and that Margin used to report only after Stop.
//!
//! 1. The other side of a call is silent. Core has a detector for this, and its own
//!    dual-source path does not run it. This module feeds that detector with the level of
//!    the last second of each stem file.
//! 2. No file grows. Core's mixer writes nothing to the mixed file or to the stems while
//!    one source delivers no audio, and the meter then keeps its last value.
//!
//! The struct takes the time and the file facts as arguments, so a test drives it with a
//! fake clock. The recorder's ticker reads the files and acts on the events.

use minutes_core::remote_silence::{LevelSample, RemoteSilenceAlert, RemoteSilenceDetector, RemoteSilenceEvent};
use std::time::{Duration, Instant};

/// How often the recorder calls `observe`. Core's detector counts at most one second for
/// each call, so a faster rate would not make it quicker.
pub const EVERY: Duration = Duration::from_secs(1);

/// No file grew for this long.
pub const STALL_AFTER: Duration = Duration::from_secs(15);

/// A second notification for a stall waits this long after the first. The window text
/// still shows at once.
const STALL_RENOTIFY: Duration = Duration::from_secs(5 * 60);

pub const STALL_TEXT: &str =
    "Margin is receiving no audio. Check your microphone and the sound of the call. If this does not stop, stop the recording and start again.";

/// The sizes of the audio files in bytes, `None` for a file that does not exist.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sizes {
    pub mixed: Option<u64>,
    pub voice: Option<u64>,
    pub system: Option<u64>,
}

/// What the recorder read from the files at one tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Observation {
    pub sizes: Sizes,
    /// Level of the last second of each stem on core's scale, 0 to 100.
    pub mic_level: Option<u32>,
    pub system_level: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The other side was silent for a long time while the microphone had speech.
    RemoteSilent { text: String },
    /// Call audio comes in again after an alert.
    RemoteHeard,
    /// No file grew for `STALL_AFTER`. `notify` is false for a repeat that follows a recent one.
    Stalled { notify: bool },
    /// A file grows again after a stall.
    Flowing,
}

pub struct Watch {
    call: bool,
    detector: RemoteSilenceDetector,
    last_sizes: Sizes,
    last_growth: Instant,
    stalled: bool,
    last_stall_notice: Option<Instant>,
    remote_text: Option<String>,
}

/// Core's level scale: the native call helper reports `min(100, rms * 2000)`.
pub fn level_of_rms(rms: f32) -> u32 {
    (rms * 2000.0).clamp(0.0, 100.0) as u32
}

impl Watch {
    /// `call` is true for a recording with a system stem. Only a call feeds the detector.
    pub fn new(call: bool, now: Instant) -> Self {
        Watch {
            call,
            detector: RemoteSilenceDetector::default(),
            last_sizes: Sizes::default(),
            last_growth: now,
            stalled: false,
            last_stall_notice: None,
            remote_text: None,
        }
    }

    /// The sentence for the chip and the live view now, or `None` when all is well. A stall
    /// comes first: it explains the silence of the other side as well.
    pub fn alert(&self) -> Option<String> {
        if self.stalled {
            return Some(STALL_TEXT.to_string());
        }
        self.remote_text.clone()
    }

    pub fn observe(&mut self, now: Instant, obs: Observation) -> Vec<Event> {
        let mut events = Vec::new();
        let grew = |new: Option<u64>, old: Option<u64>| new.unwrap_or(0) > old.unwrap_or(0);
        let (before, after) = (self.last_sizes, obs.sizes);
        let voice_grew = grew(after.voice, before.voice);
        let system_grew = grew(after.system, before.system);
        let any_grew = grew(after.mixed, before.mixed) || voice_grew || system_grew;
        self.last_sizes = after;

        if any_grew {
            self.last_growth = now;
            if self.stalled {
                self.stalled = false;
                events.push(Event::Flowing);
            }
        } else if !self.stalled && now.saturating_duration_since(self.last_growth) >= STALL_AFTER {
            self.stalled = true;
            let notify = self.last_stall_notice.map_or(true, |at| now.saturating_duration_since(at) >= STALL_RENOTIFY);
            if notify {
                self.last_stall_notice = Some(now);
            }
            events.push(Event::Stalled { notify });
        }

        if self.call {
            // A stem that did not grow had no new audio, so its level says nothing about
            // the other side. The detector does not count that time.
            let sample = match (obs.mic_level, obs.system_level) {
                (Some(mic_level), Some(system_level)) if voice_grew && system_grew => Some(LevelSample { mic_level, system_level }),
                _ => None,
            };
            match self.detector.observe(now, sample) {
                Some(RemoteSilenceEvent::Alert(alert)) => {
                    let text = remote_text(&alert);
                    self.remote_text = Some(text.clone());
                    events.push(Event::RemoteSilent { text });
                }
                Some(RemoteSilenceEvent::Recovered) => {
                    self.remote_text = None;
                    events.push(Event::RemoteHeard);
                }
                None => {}
            }
        }
        events
    }
}

/// The text names the time that the detector measured. It says "if they are speaking", as
/// the detector cannot know that anyone speaks on the other side (D99).
fn remote_text(alert: &RemoteSilenceAlert) -> String {
    let minutes = ((alert.silent_for.as_secs() + 30) / 60).max(1);
    let span = if minutes == 1 { "1 minute".to_string() } else { format!("{minutes} minutes") };
    format!("Margin has not heard the other side of this call for {span}. If they are speaking, their audio is not being recorded.")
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
        let [(at, Event::RemoteSilent { text })] = &events[..] else { panic!("{events:?}") };
        assert_eq!(*at, 60);
        assert!(text.contains("1 minute") && text.contains("If they are speaking"), "{text}");
        assert_eq!(watch.alert().as_deref(), Some(text.as_str()));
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
        let [(at, Event::RemoteSilent { text })] = &events[..] else { panic!("{events:?}") };
        assert!((129..=131).contains(at), "{at}");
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
        assert!(watch.observe(clock.at(14), none).is_empty());
        assert_eq!(watch.observe(clock.at(15), none), vec![Event::Stalled { notify: true }]);
    }

    #[test]
    fn a_second_stall_soon_after_the_first_does_not_notify_again() {
        let mut clock = Clock::new();
        let mut watch = Watch::new(false, clock.at(0));
        let none = Observation::default();
        assert_eq!(watch.observe(clock.at(15), none), vec![Event::Stalled { notify: true }]);
        let grown = clock.growing(0, 0);
        assert_eq!(watch.observe(clock.at(16), grown), vec![Event::Flowing]);
        let frozen = grown;
        assert_eq!(watch.observe(clock.at(31), frozen), vec![Event::Stalled { notify: false }]);
        assert_eq!(watch.alert().as_deref(), Some(STALL_TEXT));
        // After five minutes it notifies again.
        let grown = clock.growing(0, 0);
        assert_eq!(watch.observe(clock.at(32), grown), vec![Event::Flowing]);
        assert_eq!(watch.observe(clock.at(400), grown), vec![Event::Stalled { notify: true }]);
    }

    #[test]
    fn the_levels_follow_the_scale_of_the_helper() {
        assert_eq!(level_of_rms(0.0), 0);
        assert_eq!(level_of_rms(0.001), 2);
        assert_eq!(level_of_rms(0.004), 8);
        assert_eq!(level_of_rms(0.5), 100);
    }
}
