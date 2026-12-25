//! What a WAV file really holds (DECISIONS.md D108).
//!
//! Why: the header of a WAV says how long the sound is, and it is not always true. A recorder
//! that stops hard, or that writes to a pipe, leaves the length at 0 or at the highest number.
//! A copy that was cut has less than the header says. Core reads a WAV with hound, which
//! believes the header: it finds no sound, or it fails at the end of the file, minutes later.
//!
//! So Margin counts the bytes that are there, and writes the true lengths into the header of
//! its own copy. The file of the user is only read.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// More chunks than any program writes before the sound.
const MAX_CHUNKS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    bytes_per_sec: u32,
    /// The size of one sample of every channel.
    block: u32,
    /// Where the sound starts, after the 8 bytes of its chunk header.
    data_at: u64,
    /// The bytes of sound that are in the file, in whole blocks.
    pub data: u64,
    /// The length in the header.
    header: u32,
    /// The header gives a length that can be true: it is not the mark of a length that was never
    /// written, and no sound follows after it.
    has_length: bool,
}

impl Layout {
    pub fn secs(&self) -> f64 {
        self.data as f64 / f64::from(self.bytes_per_sec.max(1))
    }

    /// The length that the header claims, when it claims one.
    pub fn stated_secs(&self) -> Option<f64> {
        self.has_length.then(|| f64::from(self.header) / f64::from(self.bytes_per_sec.max(1)))
    }

    /// The header says what the file has, so every reader reads it to its end.
    pub fn is_true(&self) -> bool {
        u64::from(self.header) == self.data
    }
}

fn number(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The header of a chunk: its name and its size. None at the end of the file.
fn chunk(file: &mut File, at: u64) -> std::io::Result<Option<([u8; 4], u32)>> {
    let mut head = [0u8; 8];
    file.seek(SeekFrom::Start(at))?;
    match file.read_exact(&mut head) {
        Ok(()) => Ok(Some(([head[0], head[1], head[2], head[3]], number(&head, 4)))),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(e),
    }
}

/// None when the file has no sound chunk that a reader could find.
pub fn layout(file: &mut File) -> std::io::Result<Option<Layout>> {
    let len = file.metadata()?.len();
    let mut at = 12u64;
    let mut format = None;
    for _ in 0..MAX_CHUNKS {
        let Some((name, size)) = chunk(file, at)? else { return Ok(None) };
        let body = at + 8;
        match (&name, format) {
            (b"fmt ", _) => {
                let mut fmt = [0u8; 16];
                if size < 16 || file.read_exact(&mut fmt).is_err() {
                    return Ok(None);
                }
                format = Some((number(&fmt, 8), u32::from(u16::from_le_bytes([fmt[12], fmt[13]]))));
            }
            (b"data", Some((bytes_per_sec, block))) => {
                if bytes_per_sec == 0 || block == 0 {
                    return Ok(None);
                }
                let there = len - body.min(len);
                // Chunks can follow the sound, with or without a byte that fills an odd size. When
                // something else follows, it is sound: the recorder stopped before it wrote the
                // length again, or the length was over 4 GB and the header has the rest of it.
                let end = body + u64::from(size);
                let never_written = is_mark(size, there) || (u64::from(size) < there && !only_chunks(file, end + u64::from(size & 1), len)? && !only_chunks(file, end, len)?);
                let data = if never_written { there } else { there.min(size.into()) };
                let data = data - data % u64::from(block);
                return Ok(Some(Layout { bytes_per_sec, block, data_at: body, data, header: size, has_length: !never_written }));
            }
            _ => {}
        }
        at = body + u64::from(size) + u64::from(size & 1);
    }
    Ok(None)
}

/// The numbers that programs write when they do not know the length yet: the highest one,
/// also less the size of the header, and the ones of sox and of 32-bit signed counters.
fn is_mark(size: u32, there: u64) -> bool {
    u64::from(size) > there && (size >= 0xFFFF_FF00 || matches!(size, 0x7FFF_F000 | 0x7FFF_FFFF | 0x8000_0000) || (0x7FFF_FF00..0x7FFF_FFFF).contains(&size))
}

/// The rest of the file is other chunks, or nothing.
fn only_chunks(file: &mut File, from: u64, len: u64) -> std::io::Result<bool> {
    let mut at = from;
    for _ in 0..MAX_CHUNKS {
        if at >= len {
            return Ok(true);
        }
        match chunk(file, at)? {
            Some((name, size)) if name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b' ' || *c == b'_') => at += 8 + u64::from(size) + u64::from(size & 1),
            _ => return Ok(false),
        }
        // A chunk that goes past the end is not a chunk. One byte is the padding.
        if at > len + 1 {
            return Ok(false);
        }
    }
    Ok(false)
}

/// Write the true lengths into `path`, which is Margin's own copy. A file that has them
/// already does not change.
pub fn set_true_lengths(path: &Path) -> std::io::Result<()> {
    let mut file = File::options().read(true).write(true).open(path)?;
    let Some(layout) = layout(&mut file)?.filter(|l| !l.is_true()) else { return Ok(()) };
    let end = layout.data_at + layout.data;
    let too_long = |_| std::io::Error::other("the sound is over 4 GB");
    let (whole, data) = (u32::try_from(end - 8).map_err(too_long)?, u32::try_from(layout.data).map_err(too_long)?);
    // What follows is less than one block. A chunk after the sound is only there when the
    // length was not on a whole block, and it has no sound.
    file.set_len(end)?;
    for (at, value) in [(4, whole), (layout.data_at - 4, data)] {
        file.seek(SeekFrom::Start(at))?;
        file.write_all(&value.to_le_bytes())?;
    }
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiofile::tests::{temp_dir, write_wav};

    /// A WAV of 2 s whose header says `size`, with `tail` after the sound.
    fn wav(path: &Path, size: Option<u32>, tail: &[u8]) -> u64 {
        write_wav(path, 2.0, 1);
        let mut bytes = std::fs::read(path).unwrap();
        if let Some(size) = size {
            bytes[40..44].copy_from_slice(&size.to_le_bytes());
        }
        let sound = bytes.len() as u64 - 44;
        bytes.extend_from_slice(tail);
        std::fs::write(path, bytes).unwrap();
        sound
    }

    fn read(path: &Path) -> Layout {
        layout(&mut File::open(path).unwrap()).unwrap().unwrap()
    }

    #[test]
    fn a_length_that_was_never_written_is_counted() {
        let dir = temp_dir("wav-open");
        let path = dir.join("a.wav");
        for size in [0, u32::MAX, u32::MAX - 36, 0x7FFF_F000, 0x7FFF_FFFF, 0x8000_0000] {
            let sound = wav(&path, Some(size), b"");
            let l = read(&path);
            assert_eq!((l.data, l.stated_secs(), l.is_true()), (sound, None, false), "{size:#x}");
            set_true_lengths(&path).unwrap();
            assert_eq!(hound::WavReader::open(&path).unwrap().into_samples::<i16>().filter(|s| s.is_ok()).count(), 16_000, "{size:#x}");
            assert!(read(&path).is_true());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_header_that_says_too_little_does_not_hide_the_rest() {
        let dir = temp_dir("wav-short-header");
        let path = dir.join("a.wav");
        for size in [2, 1000, 16_000] {
            let sound = wav(&path, Some(size), b"");
            assert_eq!((read(&path).data, read(&path).stated_secs()), (sound, None), "{size}");
        }
        // A chunk after an odd number of bytes, with the byte that fills it and without.
        write_wav(&path, 1.0, 1);
        let bytes = std::fs::read(&path).unwrap();
        for fill in [&b"\0"[..], b""] {
            std::fs::write(&path, [&bytes[..40], &999u32.to_le_bytes(), &bytes[44..44 + 999], fill, b"LIST\x04\0\0\0INFO"].concat()).unwrap();
            assert_eq!(read(&path).data, 998);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cut_file_keeps_what_it_has_and_says_what_is_missing() {
        let dir = temp_dir("wav-cut");
        let path = dir.join("a.wav");
        wav(&path, None, b"");
        let bytes = std::fs::read(&path).unwrap();
        // In the middle of a sample.
        std::fs::write(&path, &bytes[..44 + 16_001]).unwrap();
        let l = read(&path);
        assert_eq!((l.data, l.secs(), l.stated_secs()), (16_000, 1.0, Some(2.0)));
        set_true_lengths(&path).unwrap();
        assert!(hound::WavReader::open(&path).unwrap().into_samples::<i16>().all(|s| s.is_ok()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_true_header_and_the_chunks_after_the_sound_stay() {
        let dir = temp_dir("wav-true");
        let path = dir.join("a.wav");
        wav(&path, None, b"LIST\x04\0\0\0INFO");
        let before = std::fs::read(&path).unwrap();
        set_true_lengths(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // No sound, and only a chunk of information after it: the length of 0 is true.
        std::fs::write(&path, [&before[..40], &[0; 4], b"LIST\x04\0\0\0INFO".as_slice()].concat()).unwrap();
        assert_eq!((read(&path).data, read(&path).is_true()), (0, true));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
