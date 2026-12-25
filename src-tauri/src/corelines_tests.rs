//! D117 with real lines of core's log. `testdata/core-lines/` holds recordings that
//! minutes-core made itself with fake devices: the lines of its log as they are, and where
//! each audio file is exact zeros. The tests play them to the watch second by second, as the
//! recorder does, and then read the finished meeting.
//!
//! The `person-*` and `call-*` ones ran all of core's `record_to_wav`. The call side there is
//! an input device, the way of macOS. The `win-*` ones ran core's engine and reporter for
//! the sound that Windows plays, with fake streams.

use super::*;
use crate::missingaudio::{parts_of, Part, Side};
use std::io::Write;
use std::path::Path;

#[derive(serde::Deserialize)]
struct Recording {
    /// The clock at the start of the audio.
    began: String,
    call: bool,
    ms: u64,
    /// Runs of exact zeros in the microphone track and in the call side, in ms.
    mine: Vec<(u64, u64)>,
    theirs: Vec<(u64, u64)>,
    log: Vec<String>,
}

/// What the person saw: each new text with its second, and the parts of the meeting.
struct Seen {
    alerts: Vec<(u64, String)>,
    notes: Vec<(u64, String)>,
    notifications: Vec<(u64, &'static str)>,
    parts: Vec<Part>,
}

fn tail(zeros: &[(u64, u64)], end_ms: u64) -> Tail {
    let from = end_ms.saturating_sub(1_000);
    let sound = |ms: &u64| !zeros.iter().any(|(a, b)| (a..b).contains(&ms));
    let mut heard = (from..end_ms).filter(|ms| sound(ms));
    let first = heard.next();
    Tail { end_ms, from_ms: first, sound_ms: heard.next_back().or(first).map(|ms| ms + 1) }
}

fn wav(path: &Path, zeros: &[(u64, u64)], ms: u64) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut file = hound::WavWriter::create(path, spec).unwrap();
    for at in 0..ms {
        let sample = if zeros.iter().any(|(a, b)| (*a..*b).contains(&at)) { 0i16 } else { 1_000 };
        (0..16).for_each(|_| file.write_sample(sample).unwrap());
    }
    file.finalize().unwrap();
}

fn play(name: &str, json: &str) -> Seen {
    let recording: Recording = serde_json::from_str(json).unwrap();
    let began = DateTime::parse_from_rfc3339(&recording.began).unwrap();
    let folder = std::env::temp_dir().join(format!("margin-corelines-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("minutes.log");
    std::fs::write(&path, "").unwrap();
    let mut written = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    let mut lines = recording.log.iter().peekable();
    let time = |line: &str| {
        let entry: serde_json::Value = serde_json::from_str(line).unwrap();
        DateTime::parse_from_rfc3339(entry["ts"].as_str().unwrap()).unwrap()
    };

    let (start, mut log, mut timeline) = (Instant::now(), CoreLog::from_end(path.clone()), Timeline::default());
    let mut watch = Watch::new(recording.call, start);
    let mut seen = Seen { alerts: vec![], notes: vec![], notifications: vec![], parts: vec![] };
    for t in 1..=recording.ms / 1_000 {
        let (at, end_ms) = (start + Duration::from_secs(t), t * 1_000);
        let clock = began + chrono::Duration::seconds(t as i64);
        while let Some(line) = lines.next_if(|line| time(line) <= clock) {
            writeln!(written, "{line}").unwrap();
        }
        let size = Some(end_ms * 32);
        let mut obs = Observation { sizes: Sizes { mixed: size, ..Default::default() }, ..Default::default() };
        let mine = tail(&recording.mine, end_ms);
        let level = |tail: Tail| Some(if tail.sound_ms.is_some() { 30 } else { 0 });
        obs.mic_tail = Some(mine);
        let news = log.read();
        timeline.note(clock, end_ms);
        obs.mic_capture = news.mic;
        if recording.call {
            (obs.sizes.voice, obs.sizes.system) = (size, size);
            let theirs = tail(&recording.theirs, end_ms);
            (obs.call_tail, obs.mic_level, obs.system_level) = (Some(theirs), level(mine), level(theirs));
            (obs.call_capture, obs.call_part) = (news.call, news.part.map(|part| timeline.lost(part)));
        }
        if watch.wants_mic_peak(at) {
            obs.mic_peak = Some(0.2);
        }
        for event in watch.observe(at, obs) {
            if let Event::NotRecorded { title, .. } = event {
                seen.notifications.push((t, title));
            }
        }
        let shown = watch.shown(at);
        for (texts, text) in [(&mut seen.alerts, shown.alert), (&mut seen.notes, shown.note)] {
            if let Some(text) = text.filter(|text| texts.last().is_none_or(|(_, last)| last != text)) {
                texts.push((t, text));
            }
        }
    }
    // After Stop, as in the recorder: core writes the last lost part when the capture ends.
    lines.for_each(|line| writeln!(written, "{line}").unwrap());
    let mut lost = watch.lost_call_parts().to_vec();
    lost.extend(CoreLog::at(path, 0).parts().into_iter().map(|part| timeline.lost(part)));
    let audio = [folder.join("m.voice.wav"), folder.join("m.system.wav")];
    wav(&audio[0], &recording.mine, recording.ms);
    wav(&audio[1], &recording.theirs, recording.ms);
    seen.parts = parts_of(if recording.call { &audio } else { &audio[..1] }, &lost);
    std::fs::remove_dir_all(&folder).unwrap();
    seen
}

macro_rules! play {
    ($name:literal) => {
        play($name, include_str!(concat!("../testdata/core-lines/", $name, ".json")))
    };
}

/// `from` and `to` are in seconds.
fn part(side: Side, from_secs: u64, to_secs: u64) -> Part {
    Part { side, from_secs, to_secs, maybe: false }
}

/// One loss: its warning with the time, the line when the side is back, the title of the
/// notification, and the parts of the finished meeting.
fn assert_seen(seen: Seen, warning: &str, again: Option<&str>, title: &str, parts: &[Part]) {
    let (alerts, notes) = (texts(&seen.alerts), texts(&seen.notes));
    assert!(alerts.len() == 1 && alerts[0].starts_with(warning), "{alerts:?}");
    assert_eq!(notes, again.into_iter().collect::<Vec<_>>());
    let titles: Vec<_> = seen.notifications.iter().map(|(_, title)| *title).collect();
    assert_eq!(titles, [title]);
    // The devices went away after 8 s, and a loss needs 5 s of zeros.
    assert!(seen.notifications[0].0 <= 15, "{:?}", seen.notifications);
    assert_eq!(seen.parts, parts);
}

fn texts(seen: &[(u64, String)]) -> Vec<&str> {
    seen.iter().map(|(_, text)| text.as_str()).collect()
}

#[test]
fn a_lost_microphone_in_person_is_said_live_and_on_the_meeting() {
    let warning = concat!(app_name!(), " records no sound since 0:0");
    let again = "Sound is recorded again from 0:20. It is missing from 0:07 to 0:20.";
    assert_seen(play!("person-mic"), warning, Some(again), "No sound is recorded", &[part(Side::Sound, 7, 20)]);
    assert_seen(play!("person-mic-end"), warning, None, "No sound is recorded", &[part(Side::Sound, 8, 20)]);
}

#[test]
fn a_lost_microphone_of_a_call_is_said_live_and_on_the_meeting() {
    let again = "Your side is recorded again from 0:20. It is missing from 0:08 to 0:20.";
    assert_seen(play!("call-mic"), "Your side is not recorded since 0:08.", Some(again), "Your side is not recorded", &[part(Side::You, 8, 20)]);
}

#[test]
fn a_lost_call_side_is_said_live_and_on_the_meeting() {
    let (warning, title) = ("The other side is not recorded since 0:09.", "The other side is not recorded");
    let again = |from: &str| format!("The other side is recorded again from 0:20. It is missing from {from} to 0:20.");
    assert_seen(play!("call-them"), warning, Some(&again("0:07")), title, &[part(Side::Them, 8, 20)]);
    assert_seen(play!("win-them"), warning, Some(&again("0:08")), title, &[part(Side::Them, 8, 20)]);
    assert_seen(play!("win-end"), warning, None, title, &[part(Side::Them, 8, 19)]);
}

#[test]
fn a_device_that_stands_in_for_the_call_side_says_that_it_may_be_missing() {
    let again = "The other side is recorded again from 0:20. It may be missing from 0:08 to 0:20.";
    let maybe = Part { maybe: true, ..part(Side::Them, 8, 20) };
    assert_seen(play!("win-stand-in"), "The other side may be missing since 0:09.", Some(again), "The other side may be missing", &[maybe]);
}

/// Both sides go away, come back, and go away until Stop. The second loss is in the minute
/// after the first notification, so it has only its warning.
#[test]
fn both_sides_of_a_call_are_said_live_and_on_the_meeting() {
    let seen = play!("call-both");
    let alerts = texts(&seen.alerts);
    assert!(alerts[1].starts_with("Your side is not recorded since 0:08, and the other side since 0:09."), "{alerts:?}");
    assert!(alerts[3].starts_with("Your side is not recorded since 0:28, and the other side since 0:29."), "{alerts:?}");
    assert_eq!(texts(&seen.notes), ["Both sides are recorded again from 0:20. Parts from 0:08 to 0:20 are missing."]);
    assert_eq!(seen.notifications, [(14, "Both sides are not recorded")]);
    let both = |from, to| [part(Side::You, from, to), part(Side::Them, from, to)];
    assert_eq!(seen.parts, [both(8, 20), both(28, 37)].concat());
}
