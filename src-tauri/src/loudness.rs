//! Who speaks on a live line of a call: a guess from the loudness of the two stems (D104).
//!
//! On macOS the process tap records the call before the volume control, so one scale fits
//! both stems (`by_level`).
//!
//! On Windows, loopback on many devices records after the volume control. At 5 % volume the
//! other side is far below the microphone and still speaks. So one scale is wrong there.
//! `Loudness` keeps the levels of the last two minutes of each stem, and compares each side
//! with its own loud seconds. When it does not know a side yet, the line gets no name. A
//! line with no name is better than a wrong one.

use std::collections::VecDeque;

/// The microphone has speech, or a noise as loud, at or above this RMS.
const VOICE_AUDIBLE: f32 = 0.003;
/// Windows: the other side plays at or above this RMS (-80 dBFS). Loopback has no noise of
/// its own: with nothing to play it is exact zeros. So this can be far below `VOICE_AUDIBLE`.
pub const LOOPBACK_AUDIBLE: f32 = 0.0001;
/// One side is louder than the other when the ratio passes this.
const LOUDER: f32 = 1.5;
/// The microphone is this much louder than the other side: that is the person at the PC.
/// Sound from the speakers does not reach the microphone at ten times its own level.
const FAR_LOUDER: f32 = 10.0;
/// Seconds of levels to keep for each stem.
const KEPT: usize = 120;
/// Seconds of levels before the level of the room is known.
const ROOM_AFTER: usize = 10;

/// The guess where both stems have one scale (macOS).
pub fn by_level(voice: f32, system: f32) -> Option<&'static str> {
    if voice < VOICE_AUDIBLE && system < VOICE_AUDIBLE {
        return None;
    }
    louder(voice, system)
}

fn louder(voice: f32, system: f32) -> Option<&'static str> {
    if voice > system * LOUDER {
        Some("you")
    } else if system > voice * LOUDER {
        Some("them")
    } else {
        None
    }
}

/// The levels (RMS, 0 to 1) of the last seconds of both stems.
#[derive(Debug, Clone, Default)]
pub struct Loudness {
    voice: VecDeque<f32>,
    system: VecDeque<f32>,
}

impl Loudness {
    /// Add the levels of the last second. The recorder calls this once a second.
    pub fn push(&mut self, voice: f32, system: f32) {
        for (kept, level) in [(&mut self.voice, voice), (&mut self.system, system)] {
            if kept.len() == KEPT {
                kept.pop_front();
            }
            kept.push_back(level);
        }
    }

    /// The guess for a line whose audio has these levels, where the volume control changes
    /// the level of the other side (Windows).
    pub fn guess(&self, voice: f32, system: f32) -> Option<&'static str> {
        match (voice >= VOICE_AUDIBLE, system >= LOOPBACK_AUDIBLE) {
            (false, false) => None,
            (true, false) => Some("you"),
            (false, true) => Some("them"),
            (true, true) => self.both(voice, system),
        }
    }

    /// Both stems have sound: noise at the microphone, the call in the microphone through the
    /// speakers, or two people at once.
    fn both(&self, voice: f32, system: f32) -> Option<&'static str> {
        let room = quiet_level(&self.voice)?;
        let above_room = voice > room * 2.0;
        if above_room && voice > system * FAR_LOUDER {
            return Some("you");
        }
        let you = loud_level(&self.voice, VOICE_AUDIBLE)?;
        // The microphone had speech earlier, and now it has only the room.
        if !above_room && you > room * 3.0 {
            return Some("them");
        }
        let them = loud_level(&self.system, LOOPBACK_AUDIBLE)?;
        louder(voice / you, system / them)
    }
}

/// The level of the quiet seconds: a tenth of them are below it.
fn quiet_level(levels: &VecDeque<f32>) -> Option<f32> {
    (levels.len() >= ROOM_AFTER).then(|| sorted(levels.iter().copied())[levels.len() / 10])
}

/// The level of the loud seconds: the third loudest, so a click or a chime does not set it.
fn loud_level(levels: &VecDeque<f32>, audible: f32) -> Option<f32> {
    let heard = sorted(levels.iter().copied().filter(|&l| l >= audible));
    heard.len().checked_sub(3).map(|at| heard[at])
}

fn sorted(levels: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut levels: Vec<f32> = levels.collect();
    levels.sort_by(f32::total_cmp);
    levels
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call after `rounds` rounds: you speak 4 s, they speak 4 s, 2 s of pause. `volume`
    /// scales the other side. `echo` is the share of it that reaches the microphone.
    fn call(rounds: usize, volume: f32, echo: f32, room: f32) -> Loudness {
        let mut loudness = Loudness::default();
        let them = 0.06 * volume;
        for _ in 0..rounds {
            for _ in 0..4 {
                loudness.push(0.05, 0.0);
            }
            for _ in 0..4 {
                loudness.push(room + them * echo, them);
            }
            for _ in 0..2 {
                loudness.push(room, 0.0);
            }
        }
        loudness
    }

    #[test]
    fn one_scale_is_the_rule_on_macos() {
        assert_eq!(by_level(0.05, 0.01), Some("you"));
        assert_eq!(by_level(0.01, 0.05), Some("them"));
        assert_eq!(by_level(0.05, 0.045), None);
        assert_eq!(by_level(0.001, 0.002), None);
    }

    #[test]
    fn the_other_side_is_them_at_every_volume_after_one_round() {
        for volume in [1.0, 0.3, 0.05, 0.01] {
            for echo in [0.0, 0.3] {
                let loudness = call(1, volume, echo, 0.004);
                let them = 0.06 * volume;
                assert_eq!(loudness.guess(0.004 + them * echo, them), Some("them"), "volume {volume}, echo {echo}");
                assert_eq!(loudness.guess(0.05, 0.0), Some("you"), "volume {volume}, echo {echo}");
            }
        }
        // The rule with one scale calls the noisy room "you" at a low volume.
        assert_eq!(by_level(0.004, 0.06 * 0.01), Some("you"));
    }

    #[test]
    fn the_first_seconds_give_no_name_when_both_sides_have_sound() {
        let mut loudness = Loudness::default();
        for _ in 0..ROOM_AFTER - 1 {
            assert_eq!(loudness.guess(0.004, 0.0006), None);
            loudness.push(0.004, 0.0006);
        }
        // They speak from the start, at a low volume, and you have not spoken: still no "you".
        loudness.push(0.004, 0.0006);
        assert_eq!(loudness.guess(0.004, 0.0006), None);
        // One side alone needs no history.
        assert_eq!(Loudness::default().guess(0.05, 0.0), Some("you"));
        assert_eq!(Loudness::default().guess(0.001, 0.0006), Some("them"));
        assert_eq!(Loudness::default().guess(0.001, 0.0), None);
    }

    #[test]
    fn you_are_you_over_the_soft_noise_of_the_call() {
        // The call plays soft noise the whole time, and nobody spoke there yet.
        let mut loudness = Loudness::default();
        for second in 0..20 {
            loudness.push(if second % 4 == 3 { 0.002 } else { 0.05 }, 0.0003);
        }
        assert_eq!(loudness.guess(0.05, 0.0003), Some("you"));
    }

    #[test]
    fn a_new_volume_does_not_turn_them_into_you() {
        let loudness = call(6, 1.0, 0.3, 0.004);
        let them = 0.06 * 0.05;
        assert_eq!(loudness.guess(0.004 + them * 0.3, them), Some("them"));
    }

    #[test]
    fn two_people_at_once_get_no_name() {
        assert_eq!(call(3, 0.1, 0.0, 0.004).guess(0.05, 0.006), None);
    }

    #[test]
    fn only_the_last_two_minutes_count() {
        let mut loudness = Loudness::default();
        for _ in 0..KEPT + 50 {
            loudness.push(0.01, 0.02);
        }
        assert_eq!((loudness.voice.len(), loudness.system.len()), (KEPT, KEPT));
    }
}
