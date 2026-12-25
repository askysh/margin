//! The parts of a finished meeting that were not recorded (D117). The audio beside the
//! meeting file says it: a working microphone is never exact zeros, so 5 s of exact zeros
//! in the voice stem (in person, in the recording) is a part that is missing. The system
//! stem is exact zeros when nobody speaks, so a part of it counts only inside a time that
//! core's log named as lost (capturewatch.rs).
//!
//! The meeting file does not change. What was found is kept in Margin's state, as core can
//! delete old audio, and reading an hour of audio at each open is slow.

use crate::capturewatch::Lost;
use crate::{fsutil, paths};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A shorter run of zeros is not worth a line.
const MIN_MS: u64 = 5_000;
/// Sound this short between two runs does not split them: a device that reconnects can
/// give a moment of sound.
const JOIN_MS: u64 = 1_000;
/// Core's log gives clock times, and the live check sees a loss a moment late. An end this
/// close to an end of the zeros is that end.
const SLACK_MS: u64 = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    You,
    Them,
    /// A recording with one track: there is no side to name.
    Sound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub side: Side,
    pub from_secs: u64,
    pub to_secs: u64,
    /// There is sound, and it can be of another output than the call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maybe: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    /// The date of the meeting, so a later file with the same name gets no old parts.
    date: String,
    /// The sizes of the audio files that the parts came from.
    audio: Vec<u64>,
    /// When core lost the call output, in ms (capturewatch.rs).
    call_lost: Vec<Lost>,
    parts: Vec<Part>,
}

/// The missing parts of the meeting at `path`, from what was kept or from its audio.
pub fn of(path: &Path, date: &str) -> Vec<Part> {
    read_in(&store(), path, date, None)
}

/// Find the missing parts of a meeting that just became ready. `call_lost` is what the
/// recording saw on the call side.
pub fn record(path: &Path, date: &str, call_lost: &[Lost]) {
    read_in(&store(), path, date, Some(call_lost));
}

/// Where the parts of the meeting at `path` are kept.
pub fn kept_at(path: &Path) -> PathBuf {
    kept_in(&store(), path)
}

/// The meeting is at `to` now. `kept` is its `kept_at` from before the move.
pub fn moved(kept: &Path, to: &Path) {
    let _ = std::fs::rename(kept, kept_at(to));
}

fn kept_in(store: &Path, path: &Path) -> PathBuf {
    // One spelling for each file, because the meetings folder can be a link.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    store.join(format!("{:016x}.json", fnv(path.to_string_lossy().as_bytes())))
}

fn store() -> PathBuf {
    paths::state_dir().join("missing-audio")
}

fn read_in(store: &Path, path: &Path, date: &str, call_lost: Option<&[Lost]>) -> Vec<Part> {
    let file = kept_in(store, path);
    let kept: Option<Kept> = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(|k: &Kept| k.date == date);
    let audio = audio_of(path);
    let sizes: Vec<u64> = audio.iter().map(|p| std::fs::metadata(p).map_or(0, |m| m.len())).collect();
    // The audio is gone (old audio is deleted): what was found before still holds.
    if audio.is_empty() {
        return kept.map_or_else(Vec::new, |k| k.parts);
    }
    if let Some(k) = &kept {
        if k.audio == sizes && call_lost.is_none() {
            return k.parts.clone();
        }
    }
    let call_lost = call_lost.map(<[_]>::to_vec).or_else(|| kept.map(|k| k.call_lost)).unwrap_or_default();
    let parts = parts_of(&audio, &call_lost);
    let kept = Kept { date: date.to_string(), audio: sizes, call_lost, parts: parts.clone() };
    if let Ok(json) = serde_json::to_vec(&kept) {
        let _ = std::fs::create_dir_all(store);
        let _ = fsutil::write_atomic(&file, &json, Some(0o600));
    }
    parts
}

/// A stable short name for a path.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// The two stems of a call, or the one recording, beside the meeting file.
fn audio_of(path: &Path) -> Vec<PathBuf> {
    let wav = path.with_extension("wav");
    if let Some(stems) = minutes_core::capture::stem_paths_for(&wav) {
        if stems.voice.exists() && stems.system.exists() {
            return vec![stems.voice, stems.system];
        }
    }
    if wav.exists() {
        vec![wav]
    } else {
        Vec::new()
    }
}

pub(crate) fn parts_of(audio: &[PathBuf], call_lost: &[Lost]) -> Vec<Part> {
    let part = |side: Side| move |(from, to): (u64, u64)| Part { side, from_secs: from / 1000, to_secs: to / 1000, maybe: false };
    match audio {
        [voice, system] => {
            let mut parts: Vec<Part> = zero_runs(voice).into_iter().map(part(Side::You)).collect();
            // The other side counts only where the capture was lost.
            let lost = joined(call_lost.iter().map(|l| (l.from, l.to)).collect());
            let mut certain = Vec::new();
            for (from, to) in zero_runs(system) {
                let snap = |proof: u64, zeros: u64, inner: u64| if proof.abs_diff(zeros) <= SLACK_MS { zeros } else { inner };
                let inside = lost.iter().map(|&(a, b)| (snap(a, from, from.max(a)), snap(b, to, to.min(b)))).filter(|&(a, b)| b >= a + MIN_MS);
                certain.extend(inside);
            }
            // Another output was recorded there. Its sound proves nothing about the call.
            let end = length_ms(system);
            for (from, to) in joined(call_lost.iter().filter(|l| l.maybe).map(|l| (l.from, l.to.min(end))).collect()) {
                let rest = without((from, to), &certain).into_iter().filter(|(a, b)| *b >= a + MIN_MS);
                parts.extend(rest.map(part(Side::Them)).map(|p| Part { maybe: true, ..p }));
            }
            parts.extend(certain.into_iter().map(part(Side::Them)));
            parts.sort_by_key(|p| (p.from_secs, p.side != Side::You));
            parts
        }
        [one] => zero_runs(one).into_iter().map(part(Side::Sound)).collect(),
        _ => Vec::new(),
    }
}

/// One proof can come twice: from the live check, and from core's own line.
fn joined(mut sorted: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    sorted.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (from, to) in sorted {
        match out.last_mut() {
            Some(last) if from <= last.1.saturating_add(SLACK_MS) => last.1 = last.1.max(to),
            _ => out.push((from, to)),
        }
    }
    out
}

/// What is left of a time when `cuts`, in their order, are taken out.
fn without((start, to): (u64, u64), cuts: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut left = Vec::new();
    let mut from = start;
    for &(a, b) in cuts.iter().filter(|(a, b)| *b > start && *a < to) {
        left.push((from, a.max(from)));
        from = from.max(b);
    }
    left.push((from, to.max(from)));
    left
}

fn length_ms(path: &Path) -> u64 {
    hound::WavReader::open(path).map_or(0, |r| u64::from(r.duration()) * 1000 / u64::from(r.spec().sample_rate.max(1)))
}

/// The runs of exact zeros of at least `MIN_MS`, in ms. Empty for a file that is not
/// 16-bit PCM, which core's recordings are.
fn zero_runs(path: &Path) -> Vec<(u64, u64)> {
    let Ok(mut reader) = hound::WavReader::open(path) else { return Vec::new() };
    let spec = reader.spec();
    if spec.bits_per_sample != 16 || spec.sample_format != hound::SampleFormat::Int {
        return Vec::new();
    }
    let per_sec = u64::from(spec.sample_rate) * u64::from(spec.channels);
    if per_sec == 0 {
        return Vec::new();
    }
    let ms = |at: u64| at * 1000 / per_sec;
    let mut runs: Vec<(u64, u64)> = Vec::new();
    // The end of the last sound, and the position now, both in samples.
    let (mut sound_end, mut at) = (0u64, 0u64);
    let mut add = |from: u64, to: u64| {
        if to <= from {
            return;
        }
        match runs.last_mut() {
            Some(last) if ms(from).saturating_sub(last.1) <= JOIN_MS => last.1 = ms(to),
            _ => runs.push((ms(from), ms(to))),
        }
    };
    // A run shorter than a second is kept until it is joined or dropped.
    let short = per_sec;
    for sample in reader.samples::<i16>() {
        let Ok(sample) = sample else { break };
        if sample != 0 {
            if at - sound_end >= short {
                add(sound_end, at);
            }
            sound_end = at + 1;
        }
        at += 1;
    }
    if at - sound_end >= short {
        add(sound_end, at);
    }
    runs.retain(|&(from, to)| to - from >= MIN_MS);
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16 kHz mono file made of `(seconds, sound)` pieces.
    fn wav(path: &Path, pieces: &[(f32, bool)]) {
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for &(secs, sound) in pieces {
            for _ in 0..(secs * 16_000.0) as u32 {
                w.write_sample(if sound { 40i16 } else { 0 }).unwrap();
            }
        }
        w.finalize().unwrap();
    }

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("margin-missing-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn lost(from: u64, to: u64) -> Lost {
        Lost { from, to, maybe: false }
    }

    fn part(side: Side, from_secs: u64, to_secs: u64) -> Part {
        Part { side, from_secs, to_secs, maybe: false }
    }

    #[test]
    fn exact_zeros_of_five_seconds_or_more_are_a_missing_part() {
        let dir = Dir::new("runs");
        let p = dir.0.join("a.wav");
        // Zeros: 3 s (too short), 6 s, and the last 10 s.
        wav(&p, &[(2.0, true), (3.0, false), (2.0, true), (6.0, false), (5.0, true), (10.0, false)]);
        assert_eq!(zero_runs(&p), vec![(7_000, 13_000), (18_000, 28_000)]);
        // A moment of sound does not split a run.
        wav(&p, &[(2.0, true), (20.0, false), (0.5, true), (20.0, false), (2.0, true)]);
        assert_eq!(zero_runs(&p), vec![(2_000, 42_500)]);
        // A quiet room is not zeros.
        wav(&p, &[(30.0, true)]);
        assert!(zero_runs(&p).is_empty());
    }

    #[test]
    fn a_call_names_your_side_and_the_other_side_only_with_proof() {
        let dir = Dir::new("call");
        let meeting = dir.0.join("m.md");
        std::fs::write(&meeting, "x").unwrap();
        // Your microphone dies at 0:41 and is back at 2:16. The other side is quiet for two
        // stretches, and only the second one was a loss.
        wav(&dir.0.join("m.voice.wav"), &[(41.0, true), (95.0, false), (10.0, true)]);
        wav(&dir.0.join("m.system.wav"), &[(10.0, true), (30.0, false), (20.0, true), (80.0, false), (6.0, true)]);
        let store = dir.0.join("store");
        assert_eq!(read_in(&store, &meeting, "d", None), vec![part(Side::You, 41, 136)]);
        let lost = [lost(70_000, 140_000)];
        assert_eq!(read_in(&store, &meeting, "d", Some(&lost)), vec![part(Side::You, 41, 136), part(Side::Them, 70, 140)]);
        // Kept: the next read has the other side too.
        assert_eq!(read_in(&store, &meeting, "d", None).len(), 2);
        // The audio is deleted later: the parts stay, but not for another meeting.
        std::fs::remove_file(dir.0.join("m.voice.wav")).unwrap();
        std::fs::remove_file(dir.0.join("m.system.wav")).unwrap();
        assert_eq!(read_in(&store, &meeting, "d", None).len(), 2);
        assert!(read_in(&store, &meeting, "another date", None).is_empty());
    }

    #[test]
    fn two_proofs_of_one_loss_give_one_part() {
        let dir = Dir::new("twice");
        let meeting = dir.0.join("m.md");
        wav(&dir.0.join("m.voice.wav"), &[(100.0, true)]);
        wav(&dir.0.join("m.system.wav"), &[(10.0, true), (50.0, false), (40.0, true)]);
        // The live check saw it from 11 s on. Core's line says 9.4 to 60.3.
        let lost = [lost(11_000, u64::MAX), lost(9_400, 60_300)];
        assert_eq!(read_in(&dir.0.join("store"), &meeting, "d", Some(&lost)), vec![part(Side::Them, 10, 60)]);
        // A short part that core reports is a switch of the output.
        assert!(read_in(&dir.0.join("other"), &meeting, "d", Some(&[Lost { from: 30_000, to: 30_800, maybe: false }])).is_empty());
    }

    #[test]
    fn another_output_in_place_of_the_call_gives_a_part_that_may_be_missing() {
        let dir = Dir::new("stand-in");
        let meeting = dir.0.join("m.md");
        wav(&dir.0.join("m.voice.wav"), &[(100.0, true)]);
        // The output is lost at 20 s. From 30 s, another one is recorded, until the end.
        wav(&dir.0.join("m.system.wav"), &[(20.0, true), (10.0, false), (70.0, true)]);
        let lost = [Lost { from: 20_000, to: u64::MAX, maybe: true }];
        let maybe = Part { maybe: true, ..part(Side::Them, 30, 100) };
        assert_eq!(read_in(&dir.0.join("store"), &meeting, "d", Some(&lost)), vec![part(Side::Them, 20, 30), maybe]);
    }

    #[test]
    fn a_recording_in_person_has_sound_parts() {
        let dir = Dir::new("room");
        let meeting = dir.0.join("m.md");
        wav(&dir.0.join("m.wav"), &[(10.0, true), (15.0, false), (5.0, true)]);
        assert_eq!(read_in(&dir.0.join("store"), &meeting, "d", None), vec![part(Side::Sound, 10, 25)]);
        assert!(read_in(&dir.0.join("store"), &dir.0.join("none.md"), "d", None).is_empty());
    }
}
