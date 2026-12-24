//! Tests of audiofile.rs, and the small made-up files that the other tests share.

use super::*;
use std::path::PathBuf;

pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("margin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A mono 8 kHz WAV with a quiet tone. `seed` makes files with other content.
pub fn write_wav(path: &Path, secs: f64, seed: u32) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 8000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..(secs * 8000.0) as u32 {
        w.write_sample(((i * (seed + 7)) % 200) as i16).unwrap();
    }
    w.finalize().unwrap();
}

fn boxed(kind: &[u8; 4], inner: &[u8]) -> Vec<u8> {
    [&(inner.len() as u32 + 8).to_be_bytes(), kind.as_slice(), inner].concat()
}

/// The header of an m4a: the creation time (seconds since 1904), the length and the codec.
pub fn m4a(created: u32, secs: u32, entry: &[u8; 4], object_type: u8) -> Vec<u8> {
    let mvhd = [&[0u8; 4][..], &created.to_be_bytes(), &[0; 4], &1000u32.to_be_bytes(), &(secs * 1000).to_be_bytes(), &[0; 80]].concat();
    let config = [&[3u8, 25, 0, 0, 0, 4, 17, 0x40][..], &[0; 12], &[5, 2, object_type << 3, 0]].concat();
    let esds = boxed(b"esds", &[&[0u8; 4][..], &config].concat());
    let sample = boxed(entry, &[&[0u8; 28][..], &esds].concat());
    let stsd = boxed(b"stsd", &[&[0u8, 0, 0, 0, 0, 0, 0, 1][..], &sample].concat());
    let hdlr = boxed(b"hdlr", &[&[0u8; 8][..], b"soun", &[0; 12]].concat());
    let mdia = boxed(b"mdia", &[hdlr, boxed(b"minf", &boxed(b"stbl", &stsd))].concat());
    let moov = boxed(b"moov", &[boxed(b"mvhd", &mvhd), boxed(b"trak", &mdia)].concat());
    [boxed(b"ftyp", b"M4A \0\0\0\0"), boxed(b"mdat", &[7; 64]), moov].concat()
}

/// One Ogg page with `packet`, and a last page that ends at `samples`.
pub fn ogg_file(packet: &[u8], samples: u64) -> Vec<u8> {
    let page = |granule: u64, body: &[u8]| [b"OggS\0\0".as_slice(), &granule.to_le_bytes(), &[0; 12], &[1, body.len() as u8], body].concat();
    [page(0, packet), page(samples, b"end")].concat()
}

const NONE: &dyn Fn() -> bool = &|| false;

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// 2026-12-24 10:00:00 UTC, in seconds since 1904.
const CREATED: u32 = 2_082_844_800 + 1_798_106_400;

#[test]
fn an_m4a_gives_its_length_and_its_own_date() {
    let dir = temp_dir("probe-m4a");
    let probe = check(&write(&dir, "a.m4a", &m4a(CREATED, 95, b"mp4a", 2)), NONE).unwrap();
    assert_eq!((probe.stored_as, probe.decode, probe.secs), ("wav", true, Some(95.0)));
    assert_eq!(probe.recorded_at.unwrap().timestamp(), 1_798_106_400);
    // A recorder with no clock writes 0. That is no date.
    assert_eq!(check(&write(&dir, "b.m4a", &m4a(0, 95, b"mp4a", 2)), NONE).unwrap().recorded_at, None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_format_that_needs_ffmpeg_is_refused_with_its_name_and_a_way_out() {
    let dir = temp_dir("probe-ffmpeg");
    // macOS reads Apple Lossless by itself (applelossless.rs), so only Windows needs ffmpeg.
    let lossless = write(&dir, "lossless.m4a", &m4a(CREATED, 5, b"alac", 0));
    let lossless = (!cfg!(target_os = "macos")).then_some((lossless, "Apple Lossless"));
    for (path, codec) in lossless.into_iter().chain([
        (write(&dir, "amr.m4a", &m4a(CREATED, 5, b"samr", 0)), "AMR"),
        (write(&dir, "usac.m4a", &m4a(CREATED, 5, b"mp4a", 31)), "newer kind of AAC"),
    ]) {
        let why = check(&path, NONE).unwrap_err();
        assert!(why.contains(codec) && why.contains("Install ffmpeg") && why.contains("m4a, mp3 or wav"), "{why}");
        assert!(check(&path, &|| true).is_ok(), "ffmpeg reads {codec}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_opus_file_needs_no_ffmpeg_and_is_stored_as_wav() {
    let dir = temp_dir("probe-opus");
    let opus = ogg_file(b"OpusHead\x01\x01\x38\x01\0\0\0\0\0\0\0", 48_000 * 20 + 312);
    // The content says what it is, also with the extension of another type.
    for name in ["voice.opus", "voice.ogg", "voice.oga", "voice.mp3", "voice.m4a"] {
        let probe = check(&write(&dir, name, &opus), &|| panic!("looked for ffmpeg")).unwrap();
        assert_eq!((probe.stored_as, probe.opus, probe.needs_ffmpeg), ("wav", true, None), "{name}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ffmpeg_is_not_looked_for_when_the_file_does_not_need_it() {
    let dir = temp_dir("probe-no-look");
    let never: &dyn Fn() -> bool = &|| panic!("looked for ffmpeg");
    write_wav(&dir.join("a.wav"), 2.0, 1);
    assert_eq!(check(&dir.join("a.wav"), never).unwrap().secs, Some(2.0));
    assert!(check(&write(&dir, "a.m4a", &m4a(CREATED, 9, b"mp4a", 5)), never).is_ok());
    let vorbis = ogg_file(b"\x01vorbis\0\0\0\0\x01\x80\x3e\0\0", 16_000 * 7);
    assert_eq!(check(&write(&dir, "a.ogg", &vorbis), never).unwrap().secs, Some(7.0));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn files_that_margin_cannot_take_say_why() {
    let dir = temp_dir("probe-refused");
    let whole = m4a(CREATED, 95, b"mp4a", 2);
    for (name, bytes, want) in [
        ("empty.m4a", vec![], "is empty"),
        ("half.m4a", whole[..whole.len() / 2].to_vec(), "not complete"),
        ("silent.m4a", m4a(CREATED, 0, b"mp4a", 2), "no sound"),
        ("long.m4a", m4a(CREATED, 5 * 3600, b"mp4a", 2), "longer than 4 hours"),
        ("shop.m4a", m4a(CREATED, 95, b"drms", 2), "protected"),
        ("text.mp3", b"this is not sound at all".repeat(50), "does not hold sound"),
        ("half.wav", b"RIFF\0\0\0\0WAVEfmt ".to_vec(), "not complete"),
        ("adpcm.wav", b"RIFF\0\0\0\0WAVEfmt \x14\0\0\0\x11\0\x01\0".to_vec(), "compressed WAV"),
        ("photo.jpg", vec![1, 2, 3], "not a type"),
        ("layers.qta", vec![1, 2, 3], "Rendered"),
    ] {
        let why = check(&write(&dir, name, &bytes), NONE).unwrap_err();
        assert!(why.contains(want), "{name}: {why}");
    }
    assert!(check(&dir.join("gone.m4a"), NONE).unwrap_err().contains("not there"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_content_decides_the_type_and_not_the_name() {
    let dir = temp_dir("probe-content");
    write_wav(&dir.join("really-wav.mp3"), 3.0, 1);
    let wav = check(&dir.join("really-wav.mp3"), NONE).unwrap();
    assert_eq!((wav.stored_as, wav.decode), ("wav", false));
    assert!(check(&write(&dir, "really-m4a.wav", &m4a(CREATED, 9, b"mp4a", 2)), NONE).unwrap().decode);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn raw_aac_and_mp3_give_a_length() {
    let dir = temp_dir("probe-frames");
    // 100 ADTS frames of 200 bytes, AAC-LC at 16 kHz: 6.4 s.
    let adts = [&[0xFFu8, 0xF1, 0x60, 0x40, 25, 0x1F, 0xFC][..], &[0; 193]].concat().repeat(100);
    let probe = check(&write(&dir, "a.aac", &adts), NONE).unwrap();
    assert_eq!((probe.stored_as, probe.decode, probe.secs), ("wav", true, Some(6.4)));
    // MPEG-1 layer 3, 128 kbit/s, 44.1 kHz: 417 bytes a frame, after an ID3 tag.
    let frame = [&[0xFFu8, 0xFB, 0x90, 0x00][..], &[0; 413]].concat();
    let id3 = [b"ID3\x03\0\0\0\0\0\x14".as_slice(), &[0xFF; 20]].concat();
    let mp3 = [id3.clone(), frame.repeat(383)].concat();
    let secs = check(&write(&dir, "a.mp3", &mp3), NONE).unwrap().secs.unwrap();
    assert!((secs - 10.0).abs() < 0.1, "{secs}");
    // A variable rate: the first frame has the count.
    let mut first = frame.clone();
    first[36..48].copy_from_slice(b"Xing\0\0\0\x01\0\0\x03\xE8");
    let secs = check(&write(&dir, "b.mp3", &[id3, first, frame.repeat(5)].concat()), NONE).unwrap().secs.unwrap();
    assert!((secs - 26.12).abs() < 0.1, "{secs}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A length that the file only seems to say would make Margin report a loss that is not there.
#[test]
fn an_mp3_says_its_length_by_its_size_with_one_bit_rate_only() {
    let dir = temp_dir("probe-rate");
    let frame = |head: u8, size: usize| [&[0xFFu8, 0xFB, head, 0x00][..], &vec![0; size - 4]].concat();
    let (slow, fast) = (frame(0x90, 417), frame(0xB0, 626));
    let stated = |bytes: Vec<u8>| check(&write(&dir, "a.mp3", &bytes), NONE).unwrap().stated;
    let secs = stated(slow.repeat(3000)).unwrap();
    assert!((secs - 78.2).abs() < 0.5, "{secs}");
    // A hole is damage, and not another rate.
    let mut hole = slow.repeat(3000);
    hole[600_000..900_000].fill(0);
    assert_eq!(stated(hole), Some(secs));
    assert_eq!(stated([slow.repeat(1500), fast.repeat(1500)].concat()), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_recording_in_parts_says_its_length_when_its_header_has_it() {
    let dir = temp_dir("probe-parts");
    let in_parts = |mvex: &[u8]| {
        let mut file = m4a(CREATED, 0, b"mp4a", 2);
        let at = file.windows(4).position(|w| w == b"moov").unwrap() - 4;
        let moov = boxed(b"moov", &[&file[at + 8..], &boxed(b"mvex", mvex)].concat());
        file.truncate(at);
        check(&write(&dir, "a.m4a", &[file, moov].concat()), NONE).unwrap().stated
    };
    assert_eq!(in_parts(&boxed(b"mehd", &[[0; 4], 95_000u32.to_be_bytes()].concat())), Some(95.0));
    assert_eq!(in_parts(&boxed(b"trex", &[0; 24])), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_wav_from_a_field_recorder_gives_its_date() {
    let bext = [&[0u8; 320][..], b"2026-12-2410:31:22", &[0; 264]].concat();
    let wav = [b"RIFF\0\0\0\0WAVEbext".as_slice(), &(bext.len() as u32).to_le_bytes(), &bext].concat();
    assert_eq!(wav_date(&wav).unwrap().format("%Y-%m-%d %H:%M:%S").to_string(), "2026-12-24 10:31:22");
    assert_eq!(wav_date(b"RIFF\0\0\0\0WAVEdata\0\0\0\0"), None);
}

#[test]
fn only_audio_counts_in_a_folder() {
    assert!(is_audio(Path::new("a.M4A")) && is_audio(Path::new("a.3gp")));
    assert!(!is_accepted(Path::new("a.3gp")) && !is_audio(Path::new("a.jpg")) && !is_audio(Path::new("m4a")));
}
