//! Turns a compressed recording (m4a, mp3, raw AAC, Ogg Vorbis and Apple Lossless) into a
//! mono 16-bit WAV, the form of Margin's own recordings (DECISIONS.md D108). Opus has
//! its own module (opusfile.rs).
//!
//! Why: core reads these with ffmpeg, which a clean computer does not have. Without ffmpeg it
//! decodes them in a worker process, and it starts that worker only from a binary that is
//! named `minutes` or `minutes-app`. So in Margin every compressed file failed
//! (UPSTREAM-PATCHES.md). Core reads a WAV in its own process.
//!
//! On macOS `afconvert`, which is part of the system, does the work with Apple's decoders.
//! Windows, and a file that `afconvert` refuses or gives only a part of, use Symphonia, the
//! decoder that core has, with its Apple Lossless part, which core leaves out.
//!
//! A file can be damaged, and it can be made to do harm. So a packet that cannot be read
//! becomes silence and the rest goes on, a panic is an answer, and each decoder has a limit
//! for its time and for its output.

use crate::opusfile::Fault;
use crate::{adts, audiofile};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CodecParameters, Decoder, CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as Broken;
use symphonia::core::formats::{FormatOptions, FormatReader, Packet};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::probe::Hint;

const DAMAGED: &str = concat!("has sound that ", app_name!(), " cannot read. It can be damaged, or not complete.");
const TOO_LONG: &str = concat!("is longer than 4 hours. ", app_name!(), " cannot transcribe a file that long. Cut it into parts and add those.");
const TOO_SLOW: &str = concat!("could not be read in 10 minutes, so ", app_name!(), " stopped. It can be damaged. Save it as a WAV or mp3 file and add that.");

/// Three hours of sound take some seconds. A file that needs this long is not a recording.
const TIME_LIMIT: Duration = Duration::from_secs(600);
/// Faults in a row while the reader looks for the next packet.
const MAX_FAULTS: u32 = 1000;
/// The samples in one packet of Apple Lossless. Its encoder writes 4096.
const MAX_ALAC_FRAMES: u32 = 1 << 16;

/// When a decoder must stop.
#[derive(Clone, Copy)]
struct Limit {
    end: Instant,
    go_on: fn() -> bool,
}

impl Limit {
    fn is_over(&self) -> bool {
        Instant::now() > self.end || !(self.go_on)()
    }
}

fn refused(reason: &str) -> Fault {
    Fault::Refused(reason.into())
}

/// Decode `source` into the new file `wav` and return the length in seconds. A file longer
/// than `max_secs` is refused. The caller removes `wav` after a fault.
pub fn to_wav(source: &Path, wav: &Path, max_secs: f64) -> Result<f64, Fault> {
    to_wav_while(source, wav, max_secs, || true)
}

/// The same for work that can wait (voicesagain.rs). It fails soon after `go_on` says no.
pub fn to_wav_while(source: &Path, wav: &Path, max_secs: f64, go_on: fn() -> bool) -> Result<f64, Fault> {
    let limit = Limit { end: Instant::now() + TIME_LIMIT, go_on };
    let apple = if cfg!(target_os = "macos") { afconvert(source, wav, max_secs, limit)? } else { None };
    let stated = audiofile::stated_secs(source);
    let secs = match apple {
        Some(secs) if !stated.is_some_and(|stated| audiofile::is_short(secs, stated)) => secs,
        // `afconvert` stops at a damaged spot and says that all is well. Symphonia goes on
        // after it. Keep the one that has more.
        _ => {
            let second = wav.with_extension("again.part");
            let other = symphonia_while(source, &second, max_secs, Limit { end: Instant::now() + TIME_LIMIT, go_on });
            let better = matches!((&other, apple), (Ok(secs), first) if *secs > first.unwrap_or(0.0));
            let kept = if better { std::fs::rename(&second, wav) } else { Ok(()) };
            let _ = std::fs::remove_file(&second);
            kept?;
            match (other, apple) {
                (Ok(secs), first) => secs.max(first.unwrap_or(0.0)),
                (Err(_), Some(first)) => first,
                (Err(fault), None) => return Err(fault),
            }
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(wav, std::fs::Permissions::from_mode(0o600))?;
    }
    if secs > max_secs {
        return Err(refused(TOO_LONG));
    }
    Ok(secs)
}

/// The length of the WAV that `afconvert` made. None when it cannot read the file. It stops
/// when the output is over `max_secs`, whatever the header of the source says.
fn afconvert(source: &Path, wav: &Path, max_secs: f64, limit: Limit) -> Result<Option<f64>, Fault> {
    use std::process::{Command, Stdio};
    // `--mix` mixes the channels. `-c 1` alone keeps the first channel and drops the rest.
    let mut command = Command::new("/usr/bin/afconvert");
    // Two bytes for each sample, and some space for the header.
    let max_bytes = (max_secs * 32_000.0) as u64 + 64 * 1024;
    // The system stops the program at the first byte over the limit. To look at the size now
    // and then is too late, because it writes an hour of sound in a second.
    #[cfg(target_os = "macos")]
    unsafe {
        use std::os::unix::process::CommandExt;
        // Between fork and exec only a call that is safe in a signal handler is allowed, and
        // `setrlimit` is one.
        command.pre_exec(move || {
            let limit = libc::rlimit { rlim_cur: max_bytes, rlim_max: max_bytes };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
        });
    }
    let mut child = command
        .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1", "--mix"])
        .arg(source)
        .arg(wav)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let done = loop {
        if let Some(done) = child.try_wait()? {
            break done;
        }
        if limit.is_over() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(refused(TOO_SLOW));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if !done.success() {
        let full = std::fs::metadata(wav).is_ok_and(|m| m.len() >= max_bytes);
        let _ = std::fs::remove_file(wav);
        return if full { Err(refused(TOO_LONG)) } else { Ok(None) };
    }
    Ok(length_of(wav).filter(|secs| *secs > 0.0))
}

fn length_of(wav: &Path) -> Option<f64> {
    let reader = hound::WavReader::open(wav).ok()?;
    Some(f64::from(reader.duration()) / f64::from(reader.spec().sample_rate.max(1)))
}

/// Decode with Symphonia, and return the length. The WAV keeps the rate of the source. Core
/// resamples when it reads it.
#[cfg(test)]
pub(crate) fn symphonia(source: &Path, wav: &Path, max_secs: f64) -> Result<f64, Fault> {
    symphonia_while(source, wav, max_secs, Limit { end: Instant::now() + TIME_LIMIT, go_on: || true })
}

fn symphonia_while(source: &Path, wav: &Path, max_secs: f64, limit: Limit) -> Result<f64, Fault> {
    // Numbers in a damaged header make its reader panic.
    let decoded = catch_unwind(AssertUnwindSafe(|| decode(source, wav, max_secs, limit)));
    decoded.unwrap_or_else(|_| Err(refused(DAMAGED)))
}

fn decode(source: &Path, wav: &Path, max_secs: f64, limit: Limit) -> Result<f64, Fault> {
    let mut out = Out { wav, writer: None, rate: 0, frames: 0, lost: 0.0, max_secs };
    let mut file = File::open(source)?;
    let mut start = [0u8; 12];
    let n = file.read(&mut start)?;
    let is_mp4 = start.get(4..8) == Some(b"ftyp");
    if is_mp4 && !audiofile::tables_fit(&mut file)? {
        return Err(refused(DAMAGED));
    }
    file.seek(SeekFrom::Start(0))?;
    let file = Timed { file, limit };
    if adts::is_start(&start[..n]) {
        raw_aac(file, &mut out)?;
    } else {
        container(file, &mut out)?;
    }
    if limit.is_over() {
        return Err(refused(TOO_SLOW));
    }
    out.finish()
}

/// A file with a reader of its own in Symphonia: m4a, mp3 and Ogg Vorbis.
fn container(file: Timed, out: &mut Out) -> Result<(), Fault> {
    let damaged = || refused(DAMAGED);
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let options = FormatOptions { enable_gapless: true, ..Default::default() };
    let mut format = symphonia::default::get_probe().format(&Hint::new(), stream, &options, &Default::default()).map_err(|_| damaged())?.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or_else(damaged)?;
    let (id, tick) = (track.id, track.codec_params.time_base.map_or(0.0, |t| f64::from(t.numer) / f64::from(t.denom.max(1))));
    if track.codec_params.codec == CODEC_TYPE_ALAC && !alac_fits(&track.codec_params) {
        return Err(damaged());
    }
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &Default::default()).map_err(|_| damaged())?;
    while let Some(packet) = next_packet(&mut *format) {
        if packet.track_id() == id {
            out.packet(&mut *decoder, &packet, packet.dur as f64 * tick)?;
        }
    }
    Ok(())
}

/// False when the settings of an Apple Lossless file ask for very large packets. Symphonia asks
/// for the memory of one packet at the start, and a program that gets no memory ends.
fn alac_fits(track: &CodecParameters) -> bool {
    let frames = track.extra_data.as_deref().and_then(|settings| settings.first_chunk::<4>());
    frames.is_some_and(|frames| u32::from_be_bytes(*frames) <= MAX_ALAC_FRAMES)
}

/// The next packet that can be read. None at the end of the file, which is an error too.
fn next_packet(format: &mut dyn FormatReader) -> Option<Packet> {
    (0..MAX_FAULTS).find_map(|_| match format.next_packet() {
        Ok(packet) => Some(Some(packet)),
        Err(Broken::DecodeError(_)) => None,
        Err(_) => Some(None),
    })?
}

fn raw_aac(file: Timed, out: &mut Out) -> Result<(), Fault> {
    let mut frames = adts::Frames::new(file);
    let mut decoder: Option<([u8; 2], Box<dyn Decoder>)> = None;
    // An error is the end of the time.
    while let Ok(Some((head, sound))) = frames.next() {
        if decoder.as_ref().is_none_or(|(config, _)| *config != head.config) {
            let mut settings = CodecParameters::new();
            settings.for_codec(CODEC_TYPE_AAC).with_sample_rate(head.rate).with_extra_data(head.config.into());
            // A header that is damaged asks for a kind of AAC that does not exist.
            let Ok(new) = symphonia::default::get_codecs().make(&settings, &Default::default()) else {
                out.lose(head.samples as f64 / f64::from(head.rate));
                continue;
            };
            decoder = Some((head.config, new));
        }
        if let Some((_, decoder)) = &mut decoder {
            let packet = Packet::new_from_slice(0, 0, head.samples, sound);
            out.packet(&mut **decoder, &packet, head.samples as f64 / f64::from(head.rate))?;
        }
    }
    Ok(())
}

/// The WAV that Symphonia fills.
struct Out<'a> {
    wav: &'a Path,
    writer: Option<hound::WavWriter<BufWriter<File>>>,
    rate: u32,
    frames: u64,
    /// The seconds of the packets that could not be read since the last one that could.
    lost: f64,
    max_secs: f64,
}

fn wav_fault(e: hound::Error) -> Fault {
    match e {
        hound::Error::IoError(e) => Fault::Io(e),
        _ => refused(DAMAGED),
    }
}

impl Out<'_> {
    /// Decode one packet of `secs` seconds. When it cannot be read, silence takes its place, so
    /// that the words after it keep their times.
    fn packet(&mut self, decoder: &mut dyn Decoder, packet: &Packet, secs: f64) -> Result<(), Fault> {
        // The decoder says "end of file" for a packet that is too short, so no error here is
        // the end of the recording.
        let decoded = catch_unwind(AssertUnwindSafe(|| {
            let audio = decoder.decode(packet).ok()?;
            let spec = *audio.spec();
            let mut samples = SampleBuffer::<f32>::new(audio.capacity() as u64, spec);
            samples.copy_interleaved_ref(audio);
            Some((samples, spec.rate, spec.channels.count().max(1)))
        }));
        let Ok(Some((samples, rate, channels))) = decoded else {
            self.lose(secs);
            return Ok(());
        };
        if self.writer.is_none() {
            let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
            self.writer = Some(hound::WavWriter::create(self.wav, spec).map_err(wav_fault)?);
            self.rate = rate;
        }
        // A false length in the header of a packet must not fill the disk.
        let silence = (std::mem::take(&mut self.lost).min(self.max_secs) * f64::from(self.rate)) as u64;
        self.count(silence + (samples.len() / channels) as u64)?;
        let Some(writer) = &mut self.writer else { return Ok(()) };
        for _ in 0..silence {
            writer.write_sample(0i16).map_err(wav_fault)?;
        }
        for frame in samples.samples().chunks(channels) {
            let mixed = frame.iter().sum::<f32>() / channels as f32;
            writer.write_sample((mixed.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16).map_err(wav_fault)?;
        }
        Ok(())
    }

    fn lose(&mut self, secs: f64) {
        self.lost += secs;
    }

    fn count(&mut self, frames: u64) -> Result<(), Fault> {
        self.frames += frames;
        if self.secs() > self.max_secs {
            return Err(refused(TOO_LONG));
        }
        Ok(())
    }

    fn secs(&self) -> f64 {
        self.frames as f64 / f64::from(self.rate.max(1))
    }

    fn finish(mut self) -> Result<f64, Fault> {
        let secs = self.secs();
        self.writer.take().filter(|_| secs > 0.0).ok_or_else(|| refused(DAMAGED))?.finalize().map_err(wav_fault)?;
        Ok(secs)
    }
}

/// A file that gives an error after its limit, so that a search in a made-up file ends too.
struct Timed {
    file: File,
    limit: Limit,
}

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.limit.is_over() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.file.read(buffer)
    }
}

impl Seek for Timed {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

impl MediaSource for Timed {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.file.metadata().ok().map(|m| m.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiofile::tests::temp_dir;

    /// Two seconds of a tone, from the encoder of Windows.
    const ALAC: &[u8] = include_bytes!("../testdata/tone-alac.m4a");

    /// The decoder of Windows. macOS takes `afconvert` first, so the test calls it directly.
    #[test]
    fn symphonia_reads_an_aac_recording() {
        let dir = temp_dir("decode-symphonia");
        let (aac, wav) = (dir.join("a.m4a"), dir.join("out.wav"));
        std::fs::write(&aac, include_bytes!("../testdata/tone.m4a")).unwrap();
        let said = symphonia(&aac, &wav, 60.0).unwrap();
        let mut reader = hound::WavReader::open(&wav).unwrap();
        // Two seconds, and the samples that the encoder adds before and after them.
        let secs = f64::from(reader.duration()) / f64::from(reader.spec().sample_rate);
        assert!((2.0..2.4).contains(&secs) && (said - secs).abs() < 0.001, "{secs} s, {said} s");
        assert!(reader.samples::<i16>().any(|s| s.unwrap().unsigned_abs() > 3_000), "no sound");
    }

    /// The sound of this file is in the right channel only.
    #[test]
    fn symphonia_reads_apple_lossless_and_mixes_the_channels() {
        let dir = temp_dir("decode-alac");
        let (alac, wav) = (dir.join("a.m4a"), dir.join("out.wav"));
        std::fs::write(&alac, ALAC).unwrap();
        let probe = audiofile::check(&alac, &|| false).unwrap();
        assert!(probe.decode && probe.stored_as == "wav" && probe.needs_ffmpeg.is_none(), "{probe:?}");
        let secs = symphonia(&alac, &wav, 60.0).unwrap();
        assert!((secs - 2.0).abs() < 0.3, "{secs} s");
        assert!(hound::WavReader::open(&wav).unwrap().samples::<i16>().any(|s| s.unwrap().unsigned_abs() > 3_000), "no sound");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The memory for one packet is not asked for before its size is checked.
    #[test]
    fn apple_lossless_with_a_false_packet_size_is_refused() {
        let dir = temp_dir("decode-alac-size");
        let mut bytes = ALAC.to_vec();
        // The settings: the name of the box, its version, and 4096 samples in a packet.
        let at = bytes.windows(12).position(|w| w == b"alac\0\0\0\0\0\0\x10\0").unwrap() + 8;
        bytes[at..at + 4].copy_from_slice(&[0x7F, 0xFF, 0xFF, 0xFF]);
        std::fs::write(dir.join("a.m4a"), &bytes).unwrap();
        assert!(matches!(symphonia(&dir.join("a.m4a"), &dir.join("a.wav"), 60.0), Err(Fault::Refused(_))));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Sound in the right channel only must stay after the mix to mono.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_stereo_recording_keeps_both_channels() {
        let dir = temp_dir("alac-mix");
        let (stereo, alac, wav) = (dir.join("right.wav"), dir.join("right.m4a"), dir.join("out.wav"));
        let spec = hound::WavSpec { channels: 2, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(&stereo, spec).unwrap();
        for i in 0..44_100u32 {
            writer.write_sample(0i16).unwrap();
            writer.write_sample(if i / 100 % 2 == 0 { 12_000i16 } else { -12_000 }).unwrap();
        }
        writer.finalize().unwrap();
        let made = std::process::Command::new("/usr/bin/afconvert").args(["-f", "m4af", "-d", "alac"]).arg(&stereo).arg(&alac).status().unwrap();
        assert!(made.success());
        let probe = crate::audiofile::check(&alac, &|| false).unwrap();
        assert!(probe.decode && probe.stored_as == "wav" && probe.needs_ffmpeg.is_none(), "{probe:?}");
        let secs = to_wav(&alac, &wav, 60.0).unwrap();
        assert!((secs - 1.0).abs() < 0.05, "{secs} s");
        let samples: Vec<i16> = hound::WavReader::open(&wav).unwrap().into_samples().map(Result::unwrap).collect();
        assert!(samples.iter().any(|s| s.unsigned_abs() > 3_000), "the right channel is gone");
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let dir = temp_dir("alac-bad");
        std::fs::write(dir.join("bad.m4a"), b"not audio").unwrap();
        assert!(matches!(to_wav(&dir.join("bad.m4a"), &dir.join("out.wav"), 60.0), Err(Fault::Refused(_))));
    }

    /// 60 s of a tone in `kind`, with 3 KB of noise in the middle.
    #[cfg(target_os = "macos")]
    fn damaged(dir: &Path, name: &str, args: &[&str]) -> std::path::PathBuf {
        let (wav, out) = (dir.join("tone.wav"), dir.join(name));
        crate::audiofile::tests::write_wav(&wav, 60.0, 1);
        assert!(std::process::Command::new("/usr/bin/afconvert").args(args).arg(&wav).arg(&out).status().unwrap().success());
        let mut bytes = std::fs::read(&out).unwrap();
        let mid = bytes.len() / 2;
        for (i, b) in bytes[mid..mid + 3000].iter_mut().enumerate() {
            *b = (i * 7919 >> 3) as u8;
        }
        std::fs::write(&out, bytes).unwrap();
        out
    }

    /// The decoder of Windows goes on after a damaged spot, in m4a and in raw AAC, and the end
    /// of the recording keeps its time.
    #[cfg(target_os = "macos")]
    #[test]
    fn symphonia_goes_on_after_a_damaged_spot() {
        let dir = temp_dir("decode-hole");
        for (name, args) in [("a.m4a", ["-f", "m4af", "-d", "aac"]), ("a.aac", ["-f", "adts", "-d", "aac"])] {
            let secs = symphonia(&damaged(&dir, name, &args), &dir.join(format!("{name}.wav")), 90.0).unwrap();
            assert!((58.0..60.7).contains(&secs), "{name}: {secs} s of 60 s");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The memory for a table is not asked for before its size is checked.
    #[test]
    fn a_header_with_a_false_count_is_refused() {
        let dir = temp_dir("decode-count");
        let mut bytes = include_bytes!("../testdata/tone.m4a").to_vec();
        for table in [b"stsz", b"stsc", b"stts", b"stco"] {
            let at = bytes.windows(4).position(|w| w == table).unwrap();
            let count = at + if table == b"stsz" { 12 } else { 8 };
            let good: [u8; 4] = bytes[count..count + 4].try_into().unwrap();
            bytes[count..count + 4].copy_from_slice(&[0xFF; 4]);
            std::fs::write(dir.join("a.m4a"), &bytes).unwrap();
            assert!(!audiofile::tables_fit(&mut File::open(dir.join("a.m4a")).unwrap()).unwrap(), "{table:?}");
            assert!(matches!(symphonia(&dir.join("a.m4a"), &dir.join("a.wav"), 60.0), Err(Fault::Refused(_))));
            bytes[count..count + 4].copy_from_slice(&good);
        }
        // One damaged bit gives a packet a size of 2 GB.
        let size = bytes.windows(4).position(|w| w == b"stsz").unwrap() + 16;
        bytes[size] |= 0x80;
        std::fs::write(dir.join("a.m4a"), &bytes).unwrap();
        assert!(!audiofile::tables_fit(&mut File::open(dir.join("a.m4a")).unwrap()).unwrap());
        bytes[size] &= 0x7F;
        std::fs::write(dir.join("a.m4a"), &bytes).unwrap();
        assert!(audiofile::tables_fit(&mut File::open(dir.join("a.m4a")).unwrap()).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Damage at random places, on the path of Windows: no panic, an end, and the length that it
    /// says is the length that it wrote. A release build does not stop at a number that is too
    /// large, so this ran once, for 1500 rounds, with `overflow-checks = false` for the Symphonia crates too.
    #[test]
    fn symphonia_ends_with_an_answer_for_any_damage() {
        let dir = temp_dir("decode-fuzz");
        let (source, wav) = (dir.join("a.m4a"), dir.join("a.wav"));
        let kinds = [include_bytes!("../testdata/tone.m4a").as_slice(), ALAC];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        let start = Instant::now();
        let mut read = 0;
        for round in 0..500 {
            let mut bytes = kinds[round % 2].to_vec();
            for _ in 0..1 + next() % 6 {
                let n = bytes.len();
                // The header is in the last part. Hit it more often.
                let at = if next() % 2 == 0 { n - 1 - next() % 1200 } else { next() % n };
                bytes[at] = [0, 0xFF, 0x7F, 0x80, next() as u8][next() % 5];
            }
            std::fs::write(&source, &bytes).unwrap();
            if let Ok(secs) = symphonia(&source, &wav, 60.0) {
                assert!((length_of(&wav).unwrap() - secs).abs() < 0.001, "round {round}");
                read += 1;
            }
            let _ = std::fs::remove_file(&wav);
        }
        assert!(read > 150 && start.elapsed() < Duration::from_secs(120), "{read} read in {:?}", start.elapsed());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
