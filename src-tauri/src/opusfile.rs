//! Turns an Ogg Opus recording (the voice notes of messaging apps) into a 16 kHz mono
//! 16-bit WAV, the form that Margin's own recordings have (DECISIONS.md D108).
//!
//! Why: core reads Opus only with ffmpeg, and a clean PC or Mac has none. The Opus decoder
//! gives 16 kHz mono by itself, so nothing resamples here.
//!
//! The file is read one Ogg page at a time, so a long recording needs little memory. A page
//! that is cut or damaged is skipped, and the rest is kept. The source is only read.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom};
use std::path::Path;

/// The rate of the WAV.
const RATE: u32 = 16_000;
/// Opus counts positions in 48 kHz units, whatever the rate of the input was.
const UNITS: u64 = 48_000 / RATE as u64;
/// The longest packet of one or two channels is under 62 KB.
const MAX_PACKET: usize = 128 * 1024;
/// The longest Opus packet is 120 ms.
const MAX_FRAME: usize = RATE as usize * 120 / 1000;
/// The longest hole in a damaged file that becomes silence.
const MAX_GAP: u64 = 60 * RATE as u64;

/// The largest Ogg page: its header, 255 lengths and 255 parts of 255 bytes.
const MAX_PAGE: u64 = 27 + 255 + 255 * 255;

const BOS: u8 = 2;
const CONTINUED: u8 = 1;
const EOS: u8 = 4;
/// The position of a page on which no packet ends.
const NO_POSITION: u64 = u64::MAX;

/// Why there is no WAV. `Refused` completes the sentence that starts with the file name.
#[derive(Debug)]
pub enum Fault {
    Refused(String),
    Io(std::io::Error),
}

impl From<std::io::Error> for Fault {
    fn from(e: std::io::Error) -> Self {
        Fault::Io(e)
    }
}

const DAMAGED: &str = "is not complete, or it is damaged. If it is still copying or downloading, add it again when that is done.";

/// Decode `source` into the new file `wav` and return the length in seconds. A file longer
/// than `max_secs` is refused. The caller removes `wav` after a fault.
pub fn to_wav(source: &Path, wav: &Path, max_secs: f64) -> Result<f64, Fault> {
    let file = File::open(source)?;
    // A damaged page is read once for its checksum, and the search then goes on inside it. In a
    // real file that is at most the whole file.
    let budget = 2 * file.metadata()?.len() + MAX_PAGE;
    let mut pages = Pages { reader: BufReader::new(file), at: 0, budget };
    let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let file = BufWriter::new(create_private(wav)?);
    let mut out = Out { wav: hound::WavWriter::new(file, spec).map_err(wav_fault)?, written: 0, max: (max_secs * f64::from(RATE)) as u64 };
    let mut link: Option<Link> = None;
    while let Some(page) = pages.next()? {
        if page.flags & BOS != 0 {
            // A chained file starts a new stream after the last one. A stream that starts
            // before the first one has sound runs beside it, and is left alone.
            let over = link.as_ref().is_none_or(|l| l.ended || l.decoded > 0);
            if over && page.body.starts_with(b"OpusHead") {
                link = Some(Link::open(&page)?);
            }
        }
        if let Some(link) = link.as_mut().filter(|l| l.serial == page.serial && !l.ended) {
            link.page(&page, &mut out)?;
        }
    }
    let written = out.written;
    out.wav.finalize().map_err(wav_fault)?;
    if written == 0 {
        return Err(Fault::Refused(DAMAGED.into()));
    }
    Ok(written as f64 / f64::from(RATE))
}

/// A new file that only the user can read. Not `logs::open_private`: it appends, and the
/// lengths in the header of a WAV are written last.
fn create_private(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn wav_fault(e: hound::Error) -> Fault {
    match e {
        hound::Error::IoError(e) => Fault::Io(e),
        other => Fault::Io(std::io::Error::other(other)),
    }
}

struct Out {
    wav: hound::WavWriter<BufWriter<File>>,
    written: u64,
    max: u64,
}

impl Out {
    fn write(&mut self, samples: &[i16]) -> Result<(), Fault> {
        self.written += samples.len() as u64;
        if self.written > self.max {
            return Err(Fault::Refused(concat!("is longer than 4 hours. ", app_name!(), " cannot transcribe a file that long. Cut it into parts and add those.").into()));
        }
        samples.iter().try_for_each(|s| self.wav.write_sample(*s)).map_err(wav_fault)
    }
}

/// One Opus stream: the whole file, or one part of a chained file. All counts are 16 kHz
/// samples.
struct Link {
    serial: u32,
    decoder: ropus::Decoder,
    /// Samples at the start that the encoder added.
    skip: u64,
    gain: f32,
    /// The start of a packet that goes on in the next page.
    partial: Vec<u8>,
    /// The number of the next page.
    next: u32,
    decoded: u64,
    /// The position of the first sample. A recording of a live stream does not start at 0.
    start: Option<u64>,
    ended: bool,
}

impl Link {
    fn open(page: &Page) -> Result<Link, Fault> {
        let head = &page.body;
        let channels = head.get(9).copied().unwrap_or(0);
        let version = head.get(8).copied().unwrap_or(255);
        if head.len() < 19 || version >> 4 != 0 || channels == 0 {
            return Err(Fault::Refused(DAMAGED.into()));
        }
        // Mapping family 0 and 1 have one plain Opus stream for up to 2 channels.
        if channels > 2 {
            return Err(Fault::Refused(concat!("has more than two channels, which ", app_name!(), " cannot read. Save it as a mono or stereo file and add that.").into()));
        }
        let gain = i16::from_le_bytes([head[16], head[17]]);
        Ok(Link {
            serial: page.serial,
            // One channel out: the decoder mixes stereo down.
            decoder: ropus::Decoder::new(RATE, ropus::Channels::Mono).map_err(|e| Fault::Io(std::io::Error::other(e)))?,
            skip: u64::from(u16::from_le_bytes([head[10], head[11]])) / UNITS,
            gain: 10f32.powf(f32::from(gain) / (20.0 * 256.0)),
            partial: Vec::new(),
            next: page.sequence,
            decoded: 0,
            start: None,
            ended: false,
        })
    }

    fn page(&mut self, page: &Page, out: &mut Out) -> Result<(), Fault> {
        let lost = page.sequence != self.next;
        self.next = page.sequence.wrapping_add(1);
        if lost {
            self.partial.clear();
            // Sound is lost before the first that is here, so the position of that one
            // does not say where the recording starts. Nearly every recording starts at 0.
            if self.decoded == 0 {
                self.start = Some(0);
            }
        }
        // The rest of a packet whose start is lost.
        let mut orphan = page.flags & CONTINUED != 0 && self.partial.is_empty();
        let mut pcm = Vec::new();
        let mut frame = [0i16; MAX_FRAME];
        let mut at = 0;
        for &lacing in &page.segments {
            let part = &page.body[at..at + usize::from(lacing)];
            at += part.len();
            if !orphan && self.partial.len() + part.len() <= MAX_PACKET {
                self.partial.extend_from_slice(part);
            }
            if lacing == 255 {
                continue;
            }
            if std::mem::take(&mut orphan) {
                continue;
            }
            // The two header packets are not sound. A packet that the decoder cannot read is
            // left out.
            let header = self.partial.starts_with(b"OpusHead") || self.partial.starts_with(b"OpusTags");
            if !header && !self.partial.is_empty() {
                // The decoder is young and the file is anyone's, so a panic in it costs one
                // packet and not the app.
                let decode = || self.decoder.decode(&self.partial, &mut frame, ropus::DecodeMode::Normal);
                if let Ok(Ok(n)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode)) {
                    pcm.extend_from_slice(&frame[..n]);
                }
            }
            self.partial.clear();
        }
        self.ended = page.flags & EOS != 0;
        self.keep(pcm, page.position, out)
    }

    /// Write the sound of one page: without the samples that the encoder added at the start
    /// and at the end, and with silence for pages that are lost.
    fn keep(&mut self, mut pcm: Vec<i16>, position: u64, out: &mut Out) -> Result<(), Fault> {
        // A page with no sound, such as the headers, says nothing about where the sound is.
        let position = (position != NO_POSITION && !pcm.is_empty()).then(|| position / UNITS);
        if let Some(position) = position {
            let have = self.decoded + pcm.len() as u64;
            // The last page can end before its last packet does, so it says nothing about
            // the start.
            let start = *self.start.get_or_insert(if self.ended { 0 } else { position.saturating_sub(have) });
            let end = position.saturating_sub(start);
            // Also before the last page: the pages that are lost can be the ones before it.
            if end > have && end - have <= MAX_GAP {
                let mut silence = vec![0; (end - have) as usize];
                silence.append(&mut pcm);
                pcm = silence;
            }
            if self.ended {
                pcm.truncate(end.saturating_sub(self.decoded) as usize);
            }
        }
        let from = self.skip.saturating_sub(self.decoded).min(pcm.len() as u64) as usize;
        self.decoded += pcm.len() as u64;
        let samples = &mut pcm[from..];
        if self.gain != 1.0 {
            samples.iter_mut().for_each(|s| *s = (f32::from(*s) * self.gain) as i16);
        }
        out.write(samples)
    }
}

struct Page {
    flags: u8,
    position: u64,
    serial: u32,
    sequence: u32,
    /// The lengths of the parts of the body. A part of 255 bytes goes on in the next one.
    segments: Vec<u8>,
    body: Vec<u8>,
}

struct Pages<R> {
    reader: R,
    /// Where the next search starts.
    at: u64,
    /// The bytes of false pages that can still be read. A file that is made of "OggS" would
    /// else be read thousands of times.
    budget: u64,
}

impl<R: Read + Seek> Pages<R> {
    /// The next page that is complete and has the right checksum.
    fn next(&mut self) -> Result<Option<Page>, Fault> {
        loop {
            if self.budget == 0 {
                return Err(Fault::Refused(DAMAGED.into()));
            }
            let Some(found) = self.find()? else { return Ok(None) };
            match self.read(found) {
                Ok(Some(page)) => return Ok(Some(page)),
                Ok(None) => {}
                // A page that the file ends in the middle of. Another can start inside it.
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {}
                Err(e) => return Err(e.into()),
            }
            self.at = found + 1;
        }
    }

    /// The place of the next "OggS".
    fn find(&mut self) -> std::io::Result<Option<u64>> {
        self.reader.seek(SeekFrom::Start(self.at))?;
        let mut last = [0u8; 4];
        let mut at = self.at;
        for byte in (&mut self.reader).bytes() {
            last = [last[1], last[2], last[3], byte?];
            at += 1;
            if &last == b"OggS" {
                return Ok(Some(at - 4));
            }
        }
        Ok(None)
    }

    /// The page at `found`, where the reader has just read "OggS". None when it is damaged.
    fn read(&mut self, found: u64) -> std::io::Result<Option<Page>> {
        let mut head = [0u8; 27];
        head[..4].copy_from_slice(b"OggS");
        self.reader.read_exact(&mut head[4..])?;
        // Version 0, and the three flags that exist.
        if head[4] != 0 || head[5] & !(CONTINUED | BOS | EOS) != 0 {
            return Ok(None);
        }
        let mut segments = vec![0; usize::from(head[26])];
        self.reader.read_exact(&mut segments)?;
        let mut body = vec![0; segments.iter().map(|&n| usize::from(n)).sum()];
        let size = (head.len() + segments.len() + body.len()) as u64;
        let budget = self.budget;
        self.budget = budget.saturating_sub(size);
        self.reader.read_exact(&mut body)?;
        let stated = u32::from_le_bytes([head[22], head[23], head[24], head[25]]);
        head[22..26].fill(0);
        if stated != checksum(&[&head, &segments, &body]) {
            return Ok(None);
        }
        self.budget = budget;
        self.at = found + size;
        Ok(Some(Page {
            flags: head[5],
            position: u64::from_le_bytes(head[6..14].try_into().expect("8 bytes")),
            serial: u32::from_le_bytes(head[14..18].try_into().expect("4 bytes")),
            sequence: u32::from_le_bytes(head[18..22].try_into().expect("4 bytes")),
            segments,
            body,
        }))
    }
}

/// The checksum of an Ogg page: CRC-32 with the polynomial 0x04C11DB7, not reflected.
fn checksum(parts: &[&[u8]]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut crc = (i as u32) << 24;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 0x8000_0000 != 0 { crc << 1 ^ 0x04C1_1DB7 } else { crc << 1 };
                bit += 1;
            }
            table[i] = crc;
            i += 1;
        }
        table
    };
    parts.iter().flat_map(|p| p.iter()).fold(0, |crc, &byte| crc << 8 ^ TABLE[usize::from((crc >> 24) as u8 ^ byte)])
}

#[cfg(test)]
#[path = "opusfile_tests.rs"]
mod tests;
