use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Write via a hidden temp file in the same directory, then rename. Keeps `mode` when
/// given, else the existing file's mode, else 0600 (minutes-core writes meetings 0600).
///
/// Windows has no file modes, so `mode` does nothing there. A new file takes the access
/// list of its folder. Margin writes to its data folder and to the meetings folder, and
/// both are inside the user's own profile unless the user chose another place.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: Option<u32>) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{name}.margin-tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    #[cfg(not(unix))]
    let _ = mode;
    #[cfg(unix)]
    let mode = mode
        .or_else(|| std::fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o777))
        .unwrap_or(0o600);
    // Any failure removes the temp file, so a full disk leaves no hidden copies in the
    // meetings folder.
    let written = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(unix)]
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        replace(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(not(windows))]
fn replace(tmp: &Path, path: &Path) -> std::io::Result<()> {
    std::fs::rename(tmp, path)
}

/// Windows refuses the rename while another program has the file open without the right to
/// replace it. An editor or a virus scan does that for a moment. Try for half a second.
#[cfg(windows)]
fn replace(tmp: &Path, path: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(tmp, path) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && path.is_file() && tries < 10 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// Rename a file or a folder, and wait up to half a second on Windows while another program
/// has it open. An existing file at `to` is replaced: the caller made sure that it may be.
pub fn rename_patient(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            // 5 is "access denied" and 32 is "in use by another process".
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32)) && tries < 10 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// A symlink, or a junction on Windows. A file that OneDrive keeps online is not a link.
/// `meta` comes from `symlink_metadata`.
pub fn is_link(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Two paths name one directory. Two names that differ can do that: another case, another
/// Unicode form, or a short name on Windows. So this asks the file system.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev() && x.ino() == y.ino())
    }
    // Windows answers with the name as it is on the disk.
    #[cfg(not(unix))]
    {
        matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
    }
}

/// How many names in the file system lead to the bytes of this file.
#[cfg(unix)]
pub fn names_of_file(path: &Path) -> std::io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).map(|m| m.nlink())
}

/// Opens the file with no right to read it, so OneDrive does not download it for this.
#[cfg(windows)]
pub fn names_of_file(path: &Path) -> std::io::Result<u64> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT};
    let file = std::fs::OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    // SAFETY: the struct is plain data, and the handle is open while `file` is.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(info.nNumberOfLinks.into())
    }
}

/// One lock per meeting file, held for a whole read-modify-write, so the notes autosave,
/// a title edit, a speaker rename and the processing watcher can't undo each other.
pub fn with_file_lock<T>(path: &Path, f: impl FnOnce() -> T) -> T {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static LOCKS: OnceLock<Mutex<HashMap<std::path::PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let lock = LOCKS.get_or_init(Default::default).lock().unwrap().entry(key).or_default().clone();
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_write_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!("margin-fsutil-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The rename fails: the target is a folder that is not empty.
        let target = dir.join("note.md");
        std::fs::create_dir_all(target.join("inside")).unwrap();
        assert!(write_atomic(&target, b"x", None).is_err());
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("note.md")]);
        let ok = dir.join("ok.md");
        write_atomic(&ok, b"y", None).unwrap();
        assert_eq!(std::fs::read(&ok).unwrap(), b"y");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
