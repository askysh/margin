//! Looks into an audio file that the user gives to Margin, before anything is copied
//! (DECISIONS.md D108): the container, the codec, the length and the time it was recorded.
//!
//! Why: core finds out what a file is when it decodes it, minutes later and in the worker.
//! A clean PC has no ffmpeg, and the decoders here do not read every codec. So
//! Margin reads the header first and says at once which file it cannot take, and why. It
//! also says which file Margin turns into a WAV itself: Ogg Opus (opusfile.rs) and every
//! other compressed format (decode.rs).
//!
//! This module reads headers only. It never decodes audio, and it never writes.

use crate::appname::APP_NAME;
use crate::{adts, wavfile};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Core refuses audio over 4 hours (`audio_budget::MAX_AUDIO_SECONDS`, which is private).
pub const MAX_SECS: f64 = 4.0 * 3600.0;

/// The extensions that the file dialog and the phone folder take.
pub const ACCEPTED: &[&str] = &["m4a", "mp3", "wav", "aac", "ogg", "oga", "opus"];

/// Audio that Margin knows and does not take. The phone folder names these files as a
/// problem, and ignores every other file.
const OTHER_AUDIO: &[&str] = &["qta", "3gp", "3gpp", "amr", "awb", "flac", "wma", "aif", "aiff", "caf", "webm", "m4b", "mka"];

/// The extensions that a stored recording can have. Core's "Keep audio" and the Trash must
/// know them, so an added file is stored under one of these and no other.
pub const STORED: &[&str] = &["wav", "m4a", "mp3", "ogg"];

/// The name of this computer in a message to the user.
const DEVICE: &str = if cfg!(windows) { "PC" } else { "Mac" };

#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    /// The extension to store the copy under. It follows the content, not the name.
    pub stored_as: &'static str,
    /// The codec, when core's own decoder cannot read it and ffmpeg can.
    pub needs_ffmpeg: Option<&'static str>,
    /// Ogg Opus: the copy to store is a WAV that Margin makes from it.
    pub opus: bool,
    /// Margin makes the copy to store, a WAV, from this compressed file (decode.rs).
    pub decode: bool,
    /// None when the header does not say. For a WAV it is what the file really has.
    pub secs: Option<f64>,
    /// The length that the file claims and that the sound must have, to find a damaged file.
    /// None when the file claims nothing, or when `secs` is a guess.
    pub stated: Option<f64>,
    /// When the recording was made, from the file's own metadata.
    pub recorded_at: Option<DateTime<Local>>,
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn is_accepted(path: &Path) -> bool {
    ACCEPTED.contains(&extension(path).as_str())
}

pub fn is_audio(path: &Path) -> bool {
    is_accepted(path) || OTHER_AUDIO.contains(&extension(path).as_str())
}

/// What `path` is, or the sentence that says why Margin cannot take it. `has_ffmpeg` runs
/// only for a file that needs it, because the answer starts a program.
pub fn check(path: &Path, has_ffmpeg: &dyn Fn() -> bool) -> Result<Probe, String> {
    look(path, has_ffmpeg).unwrap_or_else(|e| Err(unreadable(&e)))
}

/// The same, and an error of the disk stays apart from a refusal. A file that is only in the
/// cloud, or in use, can be read later, and it is then the same file.
pub fn look(path: &Path, has_ffmpeg: &dyn Fn() -> bool) -> std::io::Result<Result<Probe, String>> {
    if !is_accepted(path) {
        return Ok(Err(match extension(path).as_str() {
            // The "Editable" choice of Voice Memos on the iPhone.
            "qta" => "is an editable recording of Voice Memos. Share it again as Rendered, which gives an m4a file.".into(),
            _ => concat!("is not a type that ", app_name!(), " can add. It takes m4a, mp3, wav, aac, ogg and opus files.").into(),
        }));
    }
    // To open a named pipe waits for a writer, perhaps for ever. A device has no end.
    if !std::fs::metadata(path)?.is_file() {
        return Ok(Err(concat!("is not a normal file. ", app_name!(), " adds sound files only.").into()));
    }
    let probe = match read(&mut File::open(path)?)? {
        Ok(probe) => probe,
        refused => return Ok(refused),
    };
    match probe.secs {
        Some(secs) if secs <= 0.0 => return Ok(Err("has no sound in it.".into())),
        Some(secs) if secs > MAX_SECS => return Ok(Err(concat!("is longer than 4 hours. ", app_name!(), " cannot transcribe a file that long. Cut it into parts and add those.").into())),
        _ => {}
    }
    if let Some(codec) = probe.needs_ffmpeg.filter(|_| !has_ffmpeg()) {
        return Ok(Err(format!(
            "is {codec} audio. {APP_NAME} needs the free program ffmpeg to read it, and ffmpeg is not on this {DEVICE}. Install ffmpeg, or save the recording as m4a, mp3 or wav, and add it again."
        )));
    }
    Ok(Ok(probe))
}

/// The length that `path` claims. See `Probe::stated`.
pub fn stated_secs(path: &Path) -> Option<f64> {
    read(&mut File::open(path).ok()?).ok()?.ok()?.stated
}

/// `secs` is much less than `stated`. An encoder adds or drops a part of a second.
pub fn is_short(secs: f64, stated: f64) -> bool {
    secs < stated - 5.0 || secs < stated * 0.9 - 0.5
}

/// The words for a file that could not be read. A cloud file that cannot come down gives a
/// read error too.
pub fn unreadable(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "is not there any more.".into(),
        std::io::ErrorKind::PermissionDenied => concat!("is in use by another program, or ", app_name!(), " is not allowed to read it. Try again in a moment.").into(),
        _ => format!("could not be read. If it is in a cloud folder, wait until it is on this {DEVICE}, then try again. ({error})"),
    }
}

pub const DAMAGED: &str = "is not complete, or it is damaged. If it is still copying or downloading, add it again when that is done.";

type Checked<T> = std::io::Result<Result<T, String>>;

fn read(file: &mut File) -> Checked<Probe> {
    let len = file.metadata()?.len();
    let head = read_at(file, 0, 64)?;
    match head.as_slice() {
        [] => Ok(Err("is empty.".into())),
        h if h.starts_with(b"RIFF") && h.get(8..12) == Some(b"WAVE") => wav(file),
        h if h.starts_with(b"OggS") => ogg(file, len),
        h if h.get(4..8) == Some(b"ftyp") => mp4(file, len),
        h if adts::is_start(h) => raw_aac(file),
        _ => mp3(file, len),
    }
}

/// Up to `n` bytes at `at`. Fewer at the end of the file.
fn read_at(file: &mut File, at: u64, n: usize) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(at))?;
    let mut bytes = Vec::with_capacity(n.min(1 << 20));
    file.take(n as u64).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A time from a file, unless it cannot be true. Recorders with no clock write 1904 or 1970.
pub fn plausible(at: DateTime<Local>) -> Option<DateTime<Local>> {
    let first = Local.with_ymd_and_hms(2000, 1, 1, 0, 0, 0).single()?;
    (at > first && at < Local::now() + chrono::Duration::days(1)).then_some(at)
}

/// A compressed file. Margin decodes it to a WAV (decode.rs). The exception is a codec that
/// only ffmpeg reads: core gets that file as it is, under the extension `kind`.
fn compressed(kind: &'static str, needs_ffmpeg: Option<&'static str>, secs: Option<f64>, stated: Option<f64>, recorded_at: Option<DateTime<Local>>) -> Probe {
    let decode = needs_ffmpeg.is_none();
    Probe { stored_as: if decode { "wav" } else { kind }, needs_ffmpeg, opus: false, decode, secs, stated, recorded_at }
}

// --- WAV. Core reads it with hound in every case, so hound decides what is possible. ---

fn wav(file: &mut File) -> Checked<Probe> {
    const COMPRESSED: &str = concat!("is a compressed WAV file, which ", app_name!(), " cannot read. Save it as a normal (PCM) WAV, m4a or mp3 file and add that.");
    let head = read_at(file, 0, 64 * 1024)?;
    // The sample format: PCM, float, or one of the two in the extended form.
    let format = head.windows(4).position(|w| w == b"fmt ").and_then(|p| head.get(p + 8..p + 10));
    if format.is_some_and(|f| !matches!(f, [1 | 3, 0] | [0xFE, 0xFF])) {
        return Ok(Err(COMPRESSED.into()));
    }
    let Some(layout) = wavfile::layout(file)? else { return Ok(Err(DAMAGED.into())) };
    if !layout.is_true() && layout.data > MAX_WAV {
        return Ok(Err(concat!("is a WAV file over 4 GB, which ", app_name!(), " cannot read. Save it as m4a or mp3 and add that.").into()));
    }
    // A header with a false length gets the true one in Margin's copy (wavfile.rs).
    if layout.is_true() {
        file.seek(SeekFrom::Start(0))?;
        match hound::WavReader::new(std::io::BufReader::new(&*file)) {
            Ok(_) => {}
            Err(hound::Error::Unsupported) => return Ok(Err(COMPRESSED.into())),
            Err(_) => return Ok(Err(DAMAGED.into())),
        }
    }
    let recorded_at = wav_date(&head);
    Ok(Ok(Probe { stored_as: "wav", needs_ffmpeg: None, opus: false, decode: false, secs: Some(layout.secs()), stated: layout.stated_secs(), recorded_at }))
}

/// The most sound that the header of a WAV can count, less some space for the header.
const MAX_WAV: u64 = u32::MAX as u64 - (1 << 20);

/// The date and time in the `bext` chunk, which field recorders write in local time.
fn wav_date(head: &[u8]) -> Option<DateTime<Local>> {
    let mut at = 12;
    while let (Some(id), Some(size)) = (head.get(at..at + 4), le32(head, at + 4)) {
        if id == b"bext" {
            // 10 characters for the day and 8 for the time. The separators can differ.
            let number = |from: usize, n: usize| std::str::from_utf8(head.get(at + 328 + from..at + 328 + from + n)?).ok()?.parse::<u32>().ok();
            let day = (number(0, 4)? as i32, number(5, 2)?, number(8, 2)?);
            return plausible(Local.with_ymd_and_hms(day.0, day.1, day.2, number(10, 2)?, number(13, 2)?, number(16, 2)?).earliest()?);
        }
        at += 8 + size as usize + (size as usize & 1);
    }
    None
}

// --- MPEG-4 (m4a). The header of the file is its `moov` box, often at the end. ---

const MOOV_MAX: u64 = 64 << 20;

fn mp4(file: &mut File, len: u64) -> Checked<Probe> {
    let mut at = 0u64;
    let mut moov = None;
    while at + 8 <= len {
        let head = read_at(file, at, 16)?;
        let size = match be32(&head, 0) {
            // The last box, up to the end of the file.
            Some(0) => len - at,
            Some(1) => be64(&head, 8).unwrap_or(0),
            Some(n) => u64::from(n),
            None => 0,
        };
        if size < 8 || at.checked_add(size).is_none_or(|end| end > len) {
            return Ok(Err(DAMAGED.into()));
        }
        if head.get(4..8) == Some(b"moov") && size <= MOOV_MAX {
            moov = Some(read_at(file, at + 8, size as usize - 8)?);
        }
        at += size;
    }
    let Some(moov) = moov else { return Ok(Err(DAMAGED.into())) };
    let Some((codec, needs_ffmpeg)) = mp4_codec(&moov) else {
        return Ok(Err("has no sound in it.".into()));
    };
    if codec == Mp4Codec::Protected {
        return Ok(Err(concat!("is protected by its shop or app, so ", app_name!(), " cannot read it.").into()));
    }
    let header = child(&moov, b"mvhd");
    let (created, scale, duration) = header.and_then(mvhd).unwrap_or((0, 0, 0));
    // A recording that was written in parts has its length in the parts, not here.
    let in_parts = child(&moov, b"mvex").is_some();
    let secs = if scale == 0 || (duration == 0 && in_parts) { None } else { Some(duration as f64 / f64::from(scale)) };
    // The film of a video can be longer than its sound, and an edit can hide a part of the
    // sound. The shorter one is the sound that a player plays.
    let sound = sound_track(&moov).and_then(|mdia| mvhd(child(mdia, b"mdhd")?)).filter(|(_, scale, n)| *scale > 0 && *n > 0);
    let sound = sound.map(|(_, scale, n)| n as f64 / f64::from(scale));
    // A recording in parts can have the length of all parts in one box of its header.
    let of_parts = child(&moov, b"mvex").and_then(|mvex| child(mvex, b"mehd")).and_then(|b| if b.first()? == &1 { be64(b, 4) } else { be32(b, 4).map(u64::from) });
    let of_parts = of_parts.filter(|n| scale > 0 && *n > 0).map(|n| n as f64 / f64::from(scale));
    let stated = if in_parts { of_parts } else { secs }.map(|whole| sound.filter(|_| !in_parts).map_or(whole, |sound| sound.min(whole)));
    Ok(Ok(compressed("m4a", needs_ffmpeg, secs, stated, since_1904(created))))
}

/// The body of the first sound track's `mdia` box.
fn sound_track(moov: &[u8]) -> Option<&[u8]> {
    children(moov).filter(|(k, _)| k == b"trak").find_map(|(_, trak)| {
        let mdia = child(trak, b"mdia")?;
        (child(mdia, b"hdlr")?.get(8..12)? == b"soun").then_some(mdia)
    })
}

/// One packet of sound has some hundred bytes, and one of Apple Lossless some thousand.
const MAX_PACKET: u32 = 64 << 20;

/// False when a table in the header of an MPEG-4 file has more rows than bytes, or when it
/// names a packet of gigabytes. Symphonia asks for the memory of all rows, and of a packet,
/// at once, and a program that gets no memory ends.
pub fn tables_fit(file: &mut File) -> std::io::Result<bool> {
    let (len, mut at) = (file.metadata()?.len(), 0u64);
    while at + 8 <= len {
        let head = read_at(file, at, 16)?;
        let size = match be32(&head, 0) {
            Some(0) => len - at,
            Some(1) => be64(&head, 8).unwrap_or(0),
            n => n.unwrap_or(0).into(),
        };
        if size < 8 {
            break;
        }
        if matches!(head.get(4..8), Some(b"moov" | b"moof")) && !rows_fit(&read_at(file, at + 8, (size - 8).min(MOOV_MAX) as usize)?) {
            return Ok(false);
        }
        at = at.saturating_add(size);
    }
    Ok(true)
}

fn rows_fit(body: &[u8]) -> bool {
    children(body).all(|(kind, inner)| {
        // The table has 4 bytes of flags, for `stsz` the size of each sample, then the number.
        let (count_at, row) = match kind {
            b"trak" | b"mdia" | b"minf" | b"stbl" | b"traf" => return rows_fit(inner),
            b"stsz" if be32(inner, 4) != Some(0) => return be32(inner, 4).is_some_and(|size| size <= MAX_PACKET),
            b"stsz" => (8, 4),
            b"stco" => (4, 4),
            b"co64" | b"stts" => (4, 8),
            b"stsc" => (4, 12),
            _ => return true,
        };
        let Some(rows) = be32(inner, count_at).filter(|&rows| u64::from(rows) * row <= (inner.len() - count_at - 4) as u64) else {
            return false;
        };
        let mut sizes = inner[count_at + 4..].chunks_exact(4).take(rows as usize);
        kind != b"stsz" || sizes.all(|size| be32(size, 0).is_some_and(|size| size <= MAX_PACKET))
    })
}

/// The direct child boxes of a box body.
fn children(body: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let size = be32(body, at)? as usize;
        let kind = body.get(at + 4..at + 8)?;
        let inner = body.get(at + 8..at.checked_add(size)?)?;
        at += size.max(8);
        Some((kind, inner))
    })
}

fn child<'a>(body: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    children(body).find(|(k, _)| k == kind).map(|(_, inner)| inner)
}

/// Creation time (seconds since 1904, UTC), time scale and length.
fn mvhd(b: &[u8]) -> Option<(u64, u32, u64)> {
    if b.first()? == &1 {
        Some((be64(b, 4)?, be32(b, 20)?, be64(b, 24)?))
    } else {
        Some((be32(b, 4)?.into(), be32(b, 12)?, be32(b, 16)?.into()))
    }
}

fn since_1904(secs: u64) -> Option<DateTime<Local>> {
    const TO_1970: i64 = 2_082_844_800;
    let at = Utc.timestamp_opt(i64::try_from(secs).ok()?.checked_sub(TO_1970)?, 0).single()?;
    plausible(at.with_timezone(&Local))
}

#[derive(PartialEq)]
enum Mp4Codec {
    Clear,
    Protected,
}

/// The codec of the first sound track, with its name when core needs ffmpeg for it. None
/// when the file has no sound track.
fn mp4_codec(moov: &[u8]) -> Option<(Mp4Codec, Option<&'static str>)> {
    // `stsd` has 8 bytes before its first entry.
    let entry = child(child(child(sound_track(moov)?, b"minf")?, b"stbl")?, b"stsd")?.get(8..)?;
    let needs = match entry.get(4..8)? {
        b"mp4a" => return Some((Mp4Codec::Clear, aac_needs(entry))),
        b".mp3" | b"alac" => None,
        b"enca" | b"drms" => return Some((Mp4Codec::Protected, None)),
        b"Opus" => Some("Opus"),
        b"samr" | b"sawb" => Some("AMR"),
        _ => Some("an unusual kind of"),
    };
    Some((Mp4Codec::Clear, needs))
}

/// Core's decoder reads AAC-LC, and the LC part of HE-AAC. The object type is in `esds`.
fn aac_needs(entry: &[u8]) -> Option<&'static str> {
    let at = entry.windows(4).position(|w| w == b"esds")?;
    // Tag 5 holds the decoder settings, after tag 3 and tag 4. Each length is 1 to 4 bytes.
    let body = entry.get(at + 8..)?;
    let after = |body: &[u8], tag: u8, skip: usize| -> Option<usize> {
        let start = body.iter().position(|b| *b == tag)?;
        let len = body.get(start + 1..)?.iter().take(3).take_while(|b| **b & 0x80 != 0).count() + 1;
        Some(start + 1 + len + skip)
    };
    let config = body.get(after(body, 3, 3)?..)?;
    let kind = *config.get(after(config, 4, 0)?)?;
    let specific = config.get(after(config, 4, 13)?..)?;
    let first = *specific.get(after(specific, 5, 0)?)? >> 3;
    match (kind, first) {
        (0x40, 2 | 5 | 29) => None,
        (0x40, _) => Some("a newer kind of AAC"),
        // MPEG-2 AAC-LC and MP3 in an MPEG-4 file.
        _ => None,
    }
}

// --- Raw AAC (ADTS), which some Android recorders write. ---

/// The file has no length field, so count the frames.
fn raw_aac(file: &mut File) -> Checked<Probe> {
    file.seek(SeekFrom::Start(0))?;
    let mut frames = adts::Frames::new(&*file);
    let mut secs = 0.0;
    while let Some((head, _)) = frames.next()? {
        secs += head.samples as f64 / f64::from(head.rate);
    }
    if secs == 0.0 {
        return Ok(Err(DAMAGED.into()));
    }
    // The sum of many small parts, to the millisecond.
    let secs = (secs * 1000.0).round() / 1000.0;
    // Bytes that are no frame were sound, as far as anyone can tell.
    let stated = secs * (1.0 + frames.skipped as f64 / frames.framed as f64);
    Ok(Ok(compressed("m4a", None, Some(secs), Some(stated), None)))
}

// --- Ogg: Opus (voice notes of messaging apps) or Vorbis. ---

fn ogg(file: &mut File, len: u64) -> Checked<Probe> {
    let head = read_at(file, 0, 4096)?;
    // The first packet starts after the page header and its table of segments.
    let start = 27 + usize::from(head.get(26).copied().unwrap_or(0));
    let packet = head.get(start..).unwrap_or_default();
    // Its length and its position in a chained file come out of the decode.
    if packet.starts_with(b"OpusHead") {
        return Ok(Ok(Probe { stored_as: "wav", needs_ffmpeg: None, opus: true, decode: false, secs: None, stated: None, recorded_at: None }));
    }
    let (needs_ffmpeg, rate) = if packet.starts_with(b"\x01vorbis") {
        (None, le32(packet, 12).unwrap_or(0))
    } else if packet.starts_with(b"Speex   ") {
        (Some("Speex"), 0)
    } else {
        (Some("an unusual kind of"), 0)
    };
    let tail = read_at(file, len.saturating_sub(64 * 1024), 64 * 1024)?;
    let last = tail.windows(4).rposition(|w| w == b"OggS");
    let samples = last.and_then(|p| Some(u64::from_le_bytes(tail.get(p + 6..p + 14)?.try_into().ok()?)));
    let secs = samples.filter(|n| rate > 0 && *n != u64::MAX).map(|n| n as f64 / f64::from(rate));
    Ok(Ok(compressed("ogg", needs_ffmpeg, secs, secs, None)))
}

// --- MP3 ---

fn mp3(file: &mut File, len: u64) -> Checked<Probe> {
    let head = read_at(file, 0, 10)?;
    let start = if head.starts_with(b"ID3") && head.len() == 10 {
        10 + head[6..10].iter().fold(0u64, |n, b| n << 7 | u64::from(b & 0x7F))
    } else {
        0
    };
    let bytes = read_at(file, start, 64 * 1024)?;
    let found = (0..bytes.len().saturating_sub(4)).find_map(|i| {
        let frame = Mp3Frame::parse(&bytes[i..])?;
        // One header can be chance. The next frame must start where this one ends.
        let next = i + frame.size;
        (next + 4 > bytes.len() || Mp3Frame::parse(&bytes[next..]).is_some()).then_some((i, frame))
    });
    let Some((at, frame)) = found else {
        return Ok(Err(concat!("does not hold sound that ", app_name!(), " can read. It can be damaged, or another type of file with this name.").into()));
    };
    let body = &bytes[at..(at + frame.size).min(bytes.len())];
    let counted = frame.count_in(body);
    let secs = match counted {
        Some(frames) => f64::from(frames) * f64::from(frame.samples) / f64::from(frame.rate),
        // No table of contents: a fixed bit rate, as recorders write.
        None => len.saturating_sub(start + at as u64) as f64 * 8.0 / f64::from(frame.bits),
    };
    Ok(Ok(compressed("mp3", None, Some(secs), (counted.is_some() || has_one_rate(file, start + at as u64, len, frame.bits)?).then_some(secs), None)))
}

/// A file with no table of contents says its length by its size, but only when each frame has
/// the same bit rate. Look at the start and at seven places after it. A place with no frame in
/// it is damage, and says nothing.
fn has_one_rate(file: &mut File, start: u64, len: u64, bits: u32) -> std::io::Result<bool> {
    for i in 0..8 {
        let bytes = read_at(file, start + len.saturating_sub(start) / 8 * i, 32 * 1024)?;
        let mut at = 0;
        while at + 4 < bytes.len() {
            match Mp3Frame::parse(&bytes[at..]) {
                // A header can be chance, so it counts when another frame follows it.
                Some(frame) if bytes.get(at + frame.size..).and_then(Mp3Frame::parse).is_some() => {
                    if frame.bits != bits {
                        return Ok(false);
                    }
                    at += frame.size;
                }
                _ => at += 1,
            }
        }
    }
    Ok(true)
}

struct Mp3Frame {
    size: usize,
    samples: u32,
    rate: u32,
    /// Bits for each second.
    bits: u32,
}

impl Mp3Frame {
    /// Layer 3 only: that is what "mp3" means.
    fn parse(b: &[u8]) -> Option<Self> {
        let h = be32(b, 0)?;
        let version = h >> 19 & 3;
        if h >> 21 != 0x7FF || version == 1 || h >> 17 & 3 != 1 {
            return None;
        }
        const V1: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
        const V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
        let first = version == 3;
        let bits = if first { V1 } else { V2 }.get((h >> 12 & 15) as usize).copied().filter(|k| *k > 0)? * 1000;
        let base = [44_100, 48_000, 32_000].get((h >> 10 & 3) as usize)?;
        let rate = match version {
            3 => *base,
            2 => base / 2,
            _ => base / 4,
        };
        let samples = if first { 1152 } else { 576 };
        Some(Mp3Frame { size: (samples / 8 * bits / rate + (h >> 9 & 1)) as usize, samples, rate, bits })
    }

    /// The number of frames, when the first frame is a table of contents (variable rate).
    fn count_in(&self, body: &[u8]) -> Option<u32> {
        if let Some(p) = body.windows(4).position(|w| w == b"Xing" || w == b"Info") {
            return (be32(body, p + 4)? & 1 == 1).then(|| be32(body, p + 8)).flatten();
        }
        let p = body.windows(4).position(|w| w == b"VBRI")?;
        be32(body, p + 14)
    }
}

/// The time in a name such as "2026-12-24 10-31-22", as a local time.
pub fn local(at: NaiveDateTime) -> Option<DateTime<Local>> {
    plausible(Local.from_local_datetime(&at).earliest()?)
}

#[cfg(test)]
#[path = "audiofile_tests.rs"]
pub mod tests;
