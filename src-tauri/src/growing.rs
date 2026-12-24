//! Reads an audio file that core still writes: the meeting file and its stems, for rolling
//! transcription, the live names and the checks of the audio.
//!
//! Core holds an exclusive lock on each of these files. On macOS a lock stops nobody who
//! does not ask for one. On Windows it does: a read from any other handle fails with error
//! 33, also inside the same process. So nothing that reads a file during a recording worked
//! on Windows. A mapped view is the documented way past such a lock ("byte range locks are
//! ignored when using memory mapped files"). UPSTREAM-PATCHES.md #28 has the better fix.

use std::fs::File;
use std::io;
use std::path::Path;

pub struct Growing {
    file: File,
    /// The length when it was opened. The file can be longer now.
    len: u64,
}

impl Growing {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Growing { file, len })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// Up to `max` bytes from `offset`. Fewer when the file ends before that.
    pub fn read(&mut self, offset: u64, max: usize) -> io::Result<Vec<u8>> {
        let count = self.len.saturating_sub(offset).min(max as u64) as usize;
        if count == 0 {
            return Ok(Vec::new());
        }
        self.copy(offset, count)
    }

    #[cfg(not(windows))]
    fn copy(&mut self, offset: u64, count: usize) -> io::Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        self.file.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0u8; count];
        self.file.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    /// `offset + count` is inside the file, and core never makes a file shorter.
    #[cfg(windows)]
    fn copy(&mut self, offset: u64, count: usize) -> io::Result<Vec<u8>> {
        crate::win::read_mapped(&self.file, offset, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_file_that_its_writer_has_locked_can_be_read_while_it_grows() {
        let path = std::env::temp_dir().join(format!("margin-growing-{}", std::process::id()));
        let mut writer = File::create(&path).unwrap();
        // As core does: an exclusive lock on the whole file for as long as it records.
        writer.lock().unwrap();
        assert!(Growing::open(&path).unwrap().read(0, 10).unwrap().is_empty(), "an empty file");
        // Longer than one unit of a mapped view (64 KB), so that an offset inside a unit counts.
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        writer.write_all(&bytes).unwrap();
        writer.flush().unwrap();
        #[cfg(windows)]
        assert_eq!(std::fs::read(&path).unwrap_err().raw_os_error(), Some(33), "a plain read passes the lock now");
        let mut reader = Growing::open(&path).unwrap();
        assert_eq!(reader.len(), 200_000);
        assert_eq!(reader.read(0, 44).unwrap(), &bytes[..44]);
        assert_eq!(reader.read(70_001, 80_000).unwrap(), &bytes[70_001..150_001]);
        assert_eq!(reader.read(199_990, 100).unwrap(), &bytes[199_990..]);
        assert!(reader.read(200_000, 10).unwrap().is_empty());
        // The writer goes on while the file is open here.
        writer.write_all(b"more").unwrap();
        writer.flush().unwrap();
        assert_eq!(Growing::open(&path).unwrap().read(200_000, 10).unwrap(), b"more");
        drop((reader, writer));
        std::fs::remove_file(&path).unwrap();
    }
}
