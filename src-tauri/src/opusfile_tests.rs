//! Tests of opusfile.rs. The two files in `testdata` hold a made-up signal (a rising tone
//! and a pulsing one), encoded with libopus: 16 kHz mono, and 48 kHz stereo whose two
//! channels mix down to the same signal. `signal` makes it again, so the tests compare
//! what comes out with what went in.

use super::*;
use crate::audiofile::tests::temp_dir;
use std::path::PathBuf;

const MONO: &[u8] = include_bytes!("../testdata/tone16.opus");
const STEREO: &[u8] = include_bytes!("../testdata/tone48-stereo.opus");
/// 2.5 s.
const SAMPLES: usize = 40_000;

fn signal() -> Vec<f64> {
    use std::f64::consts::TAU;
    (0..SAMPLES)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            0.35 * (TAU * (200.0 * t + 150.0 * t * t)).sin() + 0.2 * (TAU * 700.0 * t).sin() * (0.5 + 0.5 * (TAU * 2.0 * t).sin())
        })
        .collect()
}

fn convert(name: &str, bytes: &[u8]) -> Result<Vec<f64>, Fault> {
    let dir = temp_dir(name);
    let (source, wav) = (dir.join("a.opus"), dir.join("a.wav"));
    std::fs::write(&source, bytes).unwrap();
    let out = to_wav(&source, &wav, 3600.0).map(|secs| {
        let mut reader = hound::WavReader::open(&wav).unwrap();
        let spec = reader.spec();
        assert_eq!((spec.channels, spec.sample_rate, spec.bits_per_sample), (1, RATE, 16));
        let out: Vec<f64> = reader.samples::<i16>().map(|s| f64::from(s.unwrap()) / 32768.0).collect();
        assert!((secs - out.len() as f64 / f64::from(RATE)).abs() < 1e-9);
        out
    });
    assert_eq!(std::fs::read(&source).unwrap(), bytes, "the source is only read");
    std::fs::remove_dir_all(dir).unwrap();
    out
}

fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    ab / (aa * bb).sqrt().max(1e-12)
}

/// The sound that went in comes out, at the same place: no shift and no click at the start.
fn assert_is_the_signal(out: &[f64]) {
    let want = signal();
    assert_eq!(out.len(), want.len());
    let same = correlation(out, &want);
    assert!(same > 0.95, "correlation {same}");
    for shift in [8, 40, 104] {
        assert!(correlation(&out[shift..], &want) < same && correlation(out, &want[shift..]) < same, "shifted by {shift}");
    }
    for (i, (got, want)) in out.iter().zip(&want).take(320).enumerate() {
        assert!((got - want).abs() < 0.15, "a click at sample {i}: {got} and not {want}");
    }
}

/// The start of each page.
fn pages(bytes: &[u8]) -> Vec<usize> {
    (0..bytes.len() - 3).filter(|&i| &bytes[i..i + 4] == b"OggS").collect()
}

/// Change the header or the body of each page, and give it a right checksum again.
fn rewrite(bytes: &[u8], change: impl Fn(&mut [u8])) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let starts = pages(bytes);
    for (i, &start) in starts.iter().enumerate() {
        let page = &mut out[start..*starts.get(i + 1).unwrap_or(&bytes.len())];
        change(page);
        page[22..26].fill(0);
        let crc = checksum(&[&page[..]]).to_le_bytes();
        page[22..26].copy_from_slice(&crc);
    }
    out
}

fn refusal(result: Result<Vec<f64>, Fault>) -> String {
    match result {
        Err(Fault::Refused(why)) => why,
        other => panic!("not refused: {:?}", other.map(|o| o.len())),
    }
}

#[test]
fn a_voice_note_has_the_length_and_the_sound_that_went_in() {
    assert_is_the_signal(&convert("opus-mono", MONO).unwrap());
}

#[test]
fn stereo_at_48_khz_becomes_the_same_mono_sound() {
    assert_is_the_signal(&convert("opus-stereo", STEREO).unwrap());
}

#[test]
fn a_chained_file_keeps_every_part() {
    let out = convert("opus-chain", &[MONO, STEREO].concat()).unwrap();
    assert_eq!(out.len(), 2 * SAMPLES);
    assert_is_the_signal(&out[..SAMPLES]);
    assert_is_the_signal(&out[SAMPLES..]);
}

#[test]
fn a_cut_file_keeps_the_part_that_is_there() {
    // Cut in the middle of a page. A first part with no end, then a second file.
    let cut = &MONO[..MONO.len() * 3 / 4];
    let out = convert("opus-cut", cut).unwrap();
    assert!(out.len() > SAMPLES / 4 && out.len() < SAMPLES, "{}", out.len());
    assert!(correlation(&out, &signal()) > 0.95);
    let chain = convert("opus-cut-chain", &[cut, MONO].concat()).unwrap();
    assert_eq!(chain.len(), out.len() + SAMPLES);
    // Nothing but the headers: there is no sound to keep.
    assert!(refusal(convert("opus-headers", &MONO[..pages(MONO)[2]])).contains("damaged"));
    assert!(refusal(convert("opus-stub", &MONO[..20])).contains("damaged"));
}

#[test]
fn a_damaged_page_becomes_silence_of_the_same_length() {
    let starts = pages(MONO);
    assert!(starts.len() > 4, "the test needs a page between the first and the last sound");
    // The first page with sound, and each one up to the last.
    for lost in 2..starts.len() - 1 {
        let mut bytes = MONO.to_vec();
        bytes[(starts[lost] + starts[lost + 1]) / 2] ^= 0x55;
        let out = convert("opus-hole", &bytes).unwrap();
        assert_eq!(out.len(), SAMPLES, "page {lost}: the times of the words after the hole stay");
        assert!(out.windows(1600).any(|w| w.iter().all(|s| *s == 0.0)), "page {lost}: 0.1 s of silence");
        let tail = SAMPLES * 9 / 10;
        // The same sound at the same time, to within one packet (20 ms): the end of the last
        // page is cut, and when the page before it is lost, that cut is not known.
        let want = signal();
        let best = (0..=320).map(|shift| correlation(&out[tail - shift..SAMPLES - shift], &want[tail..])).fold(0.0, f64::max);
        assert!(best > 0.9, "page {lost}: {best}");
    }
}

#[test]
fn a_recording_of_a_live_stream_does_not_start_at_zero() {
    // Ten minutes more on every page that has sound.
    let late = rewrite(MONO, |page| {
        let at = u64::from_le_bytes(page[6..14].try_into().unwrap());
        if at > 0 {
            page[6..14].copy_from_slice(&(at + 48_000 * 600).to_le_bytes());
        }
    });
    assert_is_the_signal(&convert("opus-late", &late).unwrap());
}

#[test]
fn the_output_gain_of_the_header_applies() {
    // -6 dB, in 1/256 dB.
    let quiet = rewrite(MONO, |page| {
        let body = 27 + usize::from(page[26]);
        if page[body..].starts_with(b"OpusHead") {
            page[body + 16..body + 18].copy_from_slice(&(-1541i16).to_le_bytes());
        }
    });
    let loud = convert("opus-gain-0", MONO).unwrap();
    let out = convert("opus-gain-6", &quiet).unwrap();
    let power = |s: &[f64]| s.iter().map(|x| x * x).sum::<f64>().sqrt();
    let ratio = power(&out) / power(&loud);
    assert!((ratio - 0.5).abs() < 0.01, "{ratio}");
}

#[test]
fn a_file_over_the_limit_or_with_many_channels_says_so() {
    let dir = temp_dir("opus-limit");
    std::fs::write(dir.join("a.opus"), MONO).unwrap();
    assert!(matches!(to_wav(&dir.join("a.opus"), &dir.join("a.wav"), 2.0), Err(Fault::Refused(why)) if why.contains("longer than")));
    let surround = rewrite(MONO, |page| {
        let body = 27 + usize::from(page[26]);
        if page[body..].starts_with(b"OpusHead") {
            page[body + 9] = 6;
        }
    });
    assert!(refusal(convert("opus-surround", &surround)).contains("two channels"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn random_damage_never_stops_the_app() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for round in 0..200 {
        // Right checksums over wrong bytes, so the damage reaches the decoder.
        let mut bytes = STEREO.to_vec();
        for _ in 0..1 + next() % 20 {
            let at = next() % bytes.len();
            bytes[at] ^= next() as u8;
        }
        if round % 2 == 0 {
            bytes = rewrite(&bytes, |page| {
                let from = 27 + usize::from(page[26]);
                if page.len() > from + 100 {
                    page[from + 50] ^= 0xA5;
                }
            });
        }
        let _ = convert("opus-noise", &bytes);
    }
}

/// Not part of the normal run: convert each file in `MARGIN_OPUS_CHECK` to a WAV beside it.
#[test]
#[ignore = "needs a folder of files that are not in the repository"]
fn convert_a_folder() {
    let dir = PathBuf::from(std::env::var_os("MARGIN_OPUS_CHECK").expect("set MARGIN_OPUS_CHECK"));
    for path in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
        if path.extension().is_some_and(|e| e == "opus" || e == "ogg") && !path.to_string_lossy().contains("vorbis") {
            let start = std::time::Instant::now();
            let secs = to_wav(&path, &path.with_extension("out.wav"), 4.0 * 3600.0).unwrap();
            println!("{}: {secs:.3} s of sound in {:?}", path.display(), start.elapsed());
        }
    }
}
