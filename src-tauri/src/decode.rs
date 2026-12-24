//! Turns a compressed recording (m4a, mp3, raw AAC, Ogg Vorbis, and Apple Lossless on macOS)
//! into a mono 16-bit WAV, the form of Margin's own recordings (DECISIONS.md D108). Opus has
//! its own module (opusfile.rs).
//!
//! Why: core reads these with ffmpeg, which a clean computer does not have. Without ffmpeg it
//! decodes them in a worker process, and it starts that worker only from a binary that is
//! named `minutes` or `minutes-app`. So in Margin every compressed file failed
//! (UPSTREAM-PATCHES.md). Core reads a WAV in its own process.
//!
//! On macOS `afconvert`, which is part of the system, does the work with Apple's decoders.
//! Windows, and a file that `afconvert` refuses, use Symphonia, the decoder that core has.

use crate::opusfile::Fault;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::CODEC_TYPE_NULL;
use symphonia::core::errors::Error as Broken;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::probe::Hint;

const DAMAGED: &str = "has sound that Margin cannot read. It can be damaged, or not complete.";
const TOO_LONG: &str = "is longer than 4 hours. Margin cannot transcribe a file that long. Cut it into parts and add those.";

/// Decode `source` into the new file `wav` and return the length in seconds. A file longer
/// than `max_secs` is refused. The caller removes `wav` after a fault.
pub fn to_wav(source: &Path, wav: &Path, max_secs: f64) -> Result<f64, Fault> {
    if !(cfg!(target_os = "macos") && afconvert(source, wav)?) {
        symphonia(source, wav, max_secs)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(wav, std::fs::Permissions::from_mode(0o600))?;
    }
    let damaged = || Fault::Refused(DAMAGED.into());
    let reader = hound::WavReader::open(wav).map_err(|_| damaged())?;
    let secs = f64::from(reader.duration()) / f64::from(reader.spec().sample_rate.max(1));
    if secs <= 0.0 {
        return Err(damaged());
    }
    if secs > max_secs {
        return Err(Fault::Refused(TOO_LONG.into()));
    }
    Ok(secs)
}

/// False when `afconvert` cannot read the file.
fn afconvert(source: &Path, wav: &Path) -> std::io::Result<bool> {
    use std::process::{Command, Stdio};
    // `--mix` mixes the channels. `-c 1` alone keeps the first channel and drops the rest.
    let done = Command::new("/usr/bin/afconvert")
        .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1", "--mix"])
        .arg(source)
        .arg(wav)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(done.success())
}

/// The WAV keeps the rate of the source. Core resamples when it reads it.
fn symphonia(source: &Path, wav: &Path, max_secs: f64) -> Result<(), Fault> {
    let damaged = || Fault::Refused(DAMAGED.into());
    let stream = MediaSourceStream::new(Box::new(File::open(source)?), Default::default());
    let options = FormatOptions { enable_gapless: true, ..Default::default() };
    let mut format = symphonia::default::get_probe().format(&Hint::new(), stream, &options, &Default::default()).map_err(|_| damaged())?.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or_else(damaged)?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &Default::default()).map_err(|_| damaged())?;
    let write_fault = |e: hound::Error| match e {
        hound::Error::IoError(e) => Fault::Io(e),
        _ => Fault::Refused(DAMAGED.into()),
    };
    let mut out: Option<hound::WavWriter<BufWriter<File>>> = None;
    let mut frames = 0u64;
    // The end of the file is an error too. What was decoded before a fault is kept.
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != id {
            continue;
        }
        let audio = match decoder.decode(&packet) {
            Ok(audio) => audio,
            Err(Broken::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *audio.spec();
        let channels = spec.channels.count().max(1);
        let mut samples = SampleBuffer::<f32>::new(audio.capacity() as u64, spec);
        samples.copy_interleaved_ref(audio);
        let writer = match &mut out {
            Some(writer) => writer,
            none => {
                let wav_spec = hound::WavSpec { channels: 1, sample_rate: spec.rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
                none.insert(hound::WavWriter::create(wav, wav_spec).map_err(write_fault)?)
            }
        };
        for frame in samples.samples().chunks(channels) {
            let mixed = frame.iter().sum::<f32>() / channels as f32;
            writer.write_sample((mixed.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16).map_err(write_fault)?;
        }
        frames += (samples.len() / channels) as u64;
        if frames as f64 / f64::from(spec.rate.max(1)) > max_secs {
            return Err(Fault::Refused(TOO_LONG.into()));
        }
    }
    out.ok_or_else(damaged)?.finalize().map_err(write_fault)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiofile::tests::temp_dir;

    /// The decoder of Windows. macOS takes `afconvert` first, so the test calls it directly.
    #[test]
    fn symphonia_reads_an_aac_recording() {
        let dir = temp_dir("decode-symphonia");
        let (aac, wav) = (dir.join("a.m4a"), dir.join("out.wav"));
        std::fs::write(&aac, include_bytes!("../testdata/tone.m4a")).unwrap();
        symphonia(&aac, &wav, 60.0).unwrap();
        let mut reader = hound::WavReader::open(&wav).unwrap();
        // Two seconds, and the samples that the encoder adds before and after them.
        let secs = f64::from(reader.duration()) / f64::from(reader.spec().sample_rate);
        assert!((2.0..2.4).contains(&secs), "{secs} s");
        assert!(reader.samples::<i16>().any(|s| s.unwrap().unsigned_abs() > 3_000), "no sound");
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
}
