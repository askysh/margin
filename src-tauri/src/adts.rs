//! Raw AAC (ADTS), which some Android recorders and macOS write: the frames of a file, one at
//! a time (DECISIONS.md D108).
//!
//! Why Margin reads the frames itself: Symphonia's reader takes the MPEG-4 header only
//! (`FF F1`), and calls the same sound with an MPEG-2 header (`FF F9`) damaged. Its AAC
//! decoder reads both. This reader also goes on after a damaged spot.

use std::io::Read;

const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Head {
    pub rate: u32,
    /// Samples of one channel in the frame.
    pub samples: u64,
    /// The settings for the decoder: the kind of AAC, the rate and the channels.
    pub config: [u8; 2],
    size: usize,
    /// Where the sound starts in the frame.
    start: usize,
}

/// The mark at the start of each frame, in either version of the header.
pub fn is_start(b: &[u8]) -> bool {
    matches!(b, [0xFF, b, ..] if b & 0xF6 == 0xF0)
}

impl Head {
    fn parse(b: &[u8]) -> Option<Head> {
        if b.len() < 7 || !is_start(b) {
            return None;
        }
        let (kind, rate_index, channels) = (b[2] >> 6, b[2] >> 2 & 0x0F, (b[2] & 1) << 2 | b[3] >> 6);
        let size = usize::from(b[3] & 3) << 11 | usize::from(b[4]) << 3 | usize::from(b[5] >> 5);
        // Without the bit, a checksum of 2 bytes follows the header.
        let start = if b[1] & 1 == 1 { 7 } else { 9 };
        let rate = *RATES.get(usize::from(rate_index))?;
        (size > start).then_some(Head {
            rate,
            samples: 1024 * (u64::from(b[6] & 3) + 1),
            config: [(kind + 1) << 3 | rate_index >> 1, rate_index << 7 | channels << 3],
            size,
            start,
        })
    }
}

pub struct Frames<R> {
    reader: R,
    buffer: Vec<u8>,
    at: usize,
    over: bool,
    /// The last frame ended where the search is now.
    in_step: bool,
    /// The bytes of all frames, and the bytes between them that are no frame.
    pub framed: u64,
    pub skipped: u64,
}

impl<R: Read> Frames<R> {
    pub fn new(reader: R) -> Self {
        Frames { reader, buffer: Vec::new(), at: 0, over: false, in_step: false, framed: 0, skipped: 0 }
    }

    /// Have `n` bytes from the current place in the buffer. False at the end of the file.
    fn have(&mut self, n: usize) -> std::io::Result<bool> {
        while self.buffer.len() - self.at < n && !self.over {
            self.buffer.drain(..self.at);
            self.at = 0;
            let before = self.buffer.len();
            (&mut self.reader).take(1 << 16).read_to_end(&mut self.buffer)?;
            self.over = self.buffer.len() == before;
        }
        Ok(self.buffer.len() - self.at >= n)
    }

    /// The next whole frame: its header and its sound.
    pub fn next(&mut self) -> std::io::Result<Option<(Head, &[u8])>> {
        loop {
            if !self.have(7)? {
                self.skipped += (self.buffer.len() - self.at) as u64;
                self.at = self.buffer.len();
                return Ok(None);
            }
            if let Some(head) = Head::parse(&self.buffer[self.at..]) {
                let whole = self.have(head.size)?;
                // A mark can be chance, so the next frame must start where this one ends.
                let sure = self.in_step || !self.have(head.size + 2)? || is_start(&self.buffer[self.at + head.size..]);
                if whole && sure {
                    let from = self.at;
                    self.at += head.size;
                    self.framed += head.size as u64;
                    self.in_step = true;
                    return Ok(Some((head, &self.buffer[from + head.start..from + head.size])));
                }
            }
            self.in_step = false;
            self.at += 1;
            self.skipped += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AAC-LC at 16 kHz in one channel, 200 bytes.
    fn frame(version: u8) -> Vec<u8> {
        [&[0xFFu8, version, 0x60, 0x40, 25, 0x1F, 0xFC][..], &[0; 193]].concat()
    }

    fn count(bytes: &[u8]) -> (usize, u64) {
        let mut frames = Frames::new(bytes);
        let mut n = 0;
        while let Some((head, sound)) = frames.next().unwrap() {
            assert_eq!((head.rate, head.samples, sound.len(), head.config), (16_000, 1024, 193, [0x14, 0x08]));
            n += 1;
        }
        assert_eq!(frames.framed + frames.skipped, bytes.len() as u64);
        (n, frames.skipped)
    }

    #[test]
    fn both_versions_of_the_header_are_read() {
        assert_eq!(count(&frame(0xF1).repeat(1000)), (1000, 0));
        assert_eq!(count(&frame(0xF9).repeat(1000)), (1000, 0));
    }

    #[test]
    fn a_damaged_spot_costs_its_own_frames() {
        let mut bytes = frame(0xF1).repeat(100);
        bytes[5_000..5_500].fill(0);
        let (n, _) = count(&bytes);
        assert!((95..=98).contains(&n), "{n}");
        // The last frame is cut, and what is before the first one is no sound.
        assert_eq!(count(&[&[1, 2, 3][..], &frame(0xF9).repeat(10), &frame(0xF9)[..50]].concat()), (10, 53));
        assert_eq!(count(&[0xFF; 5000]).0, 0);
    }
}
