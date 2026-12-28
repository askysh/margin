//! Locks between the Margin processes that share one data folder (D107).
//!
//! The app holds `app` while it runs, so a second start finds it and shows the first window.
//! `margin --dev` and the processing worker do not take that one. So the wall cannot count on
//! a single process: a move also asks these locks if another process uses the meeting.
//!
//! Each lock is a file in `locks/`, locked with the system's own file lock. The system frees it
//! when the process ends, also after a crash. The files stay: a file that is deleted and made
//! again is another lock.

use crate::paths;
use std::fs::{File, TryLockError};
use std::path::Path;

/// Holds the lock until it is dropped.
#[derive(Debug)]
pub struct Held(#[allow(dead_code)] File);

fn open(name: &str) -> std::io::Result<File> {
    let dir = paths::app_root().join("locks");
    std::fs::create_dir_all(&dir)?;
    File::options().read(true).write(true).create(true).truncate(false).open(dir.join(format!("{name}.lock")))
}

/// Wait for the lock, and hold it alone. `None` when the disk has no locks: then only the
/// locks inside the process are left.
pub fn wait(name: &str) -> Option<Held> {
    let file = open(name).and_then(|f| f.lock().map(|()| f));
    file.map_err(|error| tracing::warn!(%error, name, "no file lock")).ok().map(Held)
}

/// Say that this process uses `name`. More than one can.
pub fn share(name: &str) -> Option<Held> {
    let file = open(name).and_then(|f| f.lock_shared().map(|()| f));
    file.map_err(|error| tracing::warn!(%error, name, "no file lock")).ok().map(Held)
}

/// Nobody uses `name` now. The caller holds `moves::gate`, so nobody starts to.
pub fn is_free(name: &str) -> bool {
    match open(name) {
        Ok(file) => !matches!(file.try_lock(), Err(TryLockError::WouldBlock)),
        Err(_) => true,
    }
}

/// The same, with a moment for a run of this process that just ended and lets go now.
pub fn becomes_free(name: &str) -> bool {
    alone_within(name, std::time::Duration::from_millis(500)).is_some()
}

/// Hold the lock alone, if everybody else lets go of it in time. `None`: somebody still has it.
/// `Some(None)`: the disk has no locks.
pub fn alone_within(name: &str, patience: std::time::Duration) -> Option<Option<Held>> {
    let Ok(file) = open(name) else { return Some(None) };
    let started = std::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Some(Some(Held(file))),
            Err(TryLockError::Error(_)) => return Some(None),
            Err(TryLockError::WouldBlock) if started.elapsed() > patience => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(25)),
        }
    }
}

/// The lock of the runs about one meeting file.
pub fn of_meeting(path: &Path) -> String {
    let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    format!("m-{}", &minutes_core::policy_fs::content_sha256_hex(real.to_string_lossy().as_bytes())[..20])
}

/// The lock of the Ask answers that can read a folder. "" is the whole meetings folder,
/// before the first folder.
pub fn of_folder(id: &str) -> String {
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("ask-{safe}")
}

// ---------------------------------------------------------------- one app

fn show_request() -> std::path::PathBuf {
    paths::app_root().join("locks").join("show")
}

/// Take the place of the app. `None`: another Margin with this data runs, and it was asked to
/// show its window. An update starts the new Margin while the old one still ends, so this
/// waits a moment for the old one. `quiet` is a start at login, which shows no window.
pub fn one_app(quiet: bool) -> Option<Option<Held>> {
    let file = match open("app") {
        Ok(file) => file,
        Err(error) => {
            tracing::warn!(%error, "no file lock; Margin cannot see a second start");
            return Some(None);
        }
    };
    for n in 0..50 {
        match file.try_lock() {
            Ok(()) => {
                let _ = std::fs::remove_file(show_request());
                return Some(Some(Held(file)));
            }
            Err(TryLockError::Error(error)) => {
                tracing::warn!(%error, "no file lock; Margin cannot see a second start");
                return Some(None);
            }
            Err(TryLockError::WouldBlock) => {
                if n == 0 && !quiet {
                    let _ = std::fs::write(show_request(), b"");
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    None
}

/// In the app: a second start asks for the window.
pub fn watch_show_requests() {
    std::thread::Builder::new()
        .name("margin-second-start".into())
        .spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_millis(400));
            if std::fs::remove_file(show_request()).is_ok() {
                crate::events::emit(crate::events::SHOW_MAIN, ());
            }
        })
        .expect("spawn the watcher of second starts");
}

#[cfg(test)]
mod tests {
    /// The two properties that the wall needs from the system's locks: a shared lock blocks a
    /// lock that is alone, also from the same process, and it goes with its file.
    #[test]
    fn a_shared_lock_is_seen_and_ends_with_its_file() {
        use std::fs::File;
        let path = std::env::temp_dir().join(format!("margin-lock-{}", std::process::id()));
        let open = || File::options().read(true).write(true).create(true).truncate(false).open(&path).unwrap();
        let (one, two) = (open(), open());
        one.lock_shared().unwrap();
        two.lock_shared().unwrap();
        assert!(open().try_lock().is_err());
        drop(one);
        assert!(open().try_lock().is_err());
        drop(two);
        assert!(open().try_lock().is_ok());
        std::fs::remove_file(path).ok();
    }
}
