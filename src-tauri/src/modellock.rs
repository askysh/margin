//! At most one copy of the transcription model in all of Margin's processes (DECISIONS.md
//! D114).
//!
//! Two parts of Margin load it. Rolling transcription loads it in the app while a meeting
//! records, and the processing worker loads it in its own process after Stop. The large
//! model takes about 2 GB, so the two must never hold it at the same time.
//!
//! Two lock files in the state folder decide who holds it:
//!
//! - `model.lock`: whoever has the model in memory holds it.
//! - `model.want`: the processing worker holds it while it waits for the model or has it.
//!
//! The worker goes first. The person waits for it, and rolling transcription only saves time
//! later. Rolling transcription looks at `model.want` between two pieces and gives up the
//! model when the worker wants it. A recording never waits: only its rolling text comes later.
//!
//! The locks are advisory file locks, so the system frees them when a process ends, also
//! after a crash or a Quit. Nothing has to clean them up.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

const MODEL: &str = "model.lock";
const WANT: &str = "model.want";
/// Reset leaves these files: another process can hold one of them.
pub const FILES: [&str; 2] = [MODEL, WANT];
/// The worker waits at most this long. Core ends a Whisper call with no progress after 20
/// minutes, so a longer wait means that the app hangs where nothing ends it. Without a limit,
/// the meeting would then wait until the person quits Margin.
const WORKER_WAIT: Duration = Duration::from_secs(25 * 60);

/// Proof that this process may hold the model. Drop it only after the model is out of memory.
pub struct Hold {
    model: Option<File>,
    want: Option<File>,
}

impl Drop for Hold {
    /// Unlocks, and does not only close the file. While another thread starts a child process,
    /// that child has a copy of each open file for a moment, and a close leaves the lock held.
    /// The model lock goes first, so that the worker's wish ends only when the model is free.
    fn drop(&mut self) {
        for file in [&self.model, &self.want].into_iter().flatten() {
            let _ = file.unlock();
        }
    }
}

/// For rolling transcription: the model, when nobody has it and no worker wants it. `None`
/// means wait. A lock file that cannot be opened also gives `None`: the final pass then
/// transcribes the audio, which costs time and no words.
pub fn try_rolling(dir: &Path) -> Option<Hold> {
    if worker_wants(dir) {
        return None;
    }
    let file = open(dir, MODEL)?;
    match file.try_lock() {
        Ok(()) => Some(Hold { model: Some(file), want: None }),
        Err(TryLockError::WouldBlock) => None,
        Err(TryLockError::Error(error)) => {
            tracing::warn!(%error, "could not lock the model");
            None
        }
    }
}

/// True while the processing worker waits for the model or has it.
pub fn worker_wants(dir: &Path) -> bool {
    let Some(file) = open(dir, WANT) else { return false };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Error(_)) => false,
    }
}

/// For the processing worker: waits until the model is free. When a lock fails, or is not
/// free after `WORKER_WAIT`, that is logged and the worker goes on: the meeting matters more
/// than the memory.
pub fn acquire_worker(dir: &Path) -> Hold {
    acquire_worker_within(dir, WORKER_WAIT)
}

fn acquire_worker_within(dir: &Path, limit: Duration) -> Hold {
    let until = Instant::now() + limit;
    let lock = |name| {
        let file = open(dir, name)?;
        loop {
            match file.try_lock() {
                Ok(()) => return Some(file),
                Err(TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(100)),
                Err(error) => {
                    tracing::warn!(%error, name, "could not lock the model; the worker goes on without the lock");
                    return None;
                }
            }
        }
    };
    let want = lock(WANT);
    let model = lock(MODEL);
    Hold { model, want }
}

fn open(dir: &Path, name: &str) -> Option<File> {
    let _ = std::fs::create_dir_all(dir);
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(name))
        .map_err(|error| tracing::warn!(%error, "could not open a model lock file"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-modellock-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rolling_gets_the_model_only_when_it_is_free() {
        let dir = temp_dir("free");
        let first = try_rolling(&dir).expect("free");
        assert!(try_rolling(&dir).is_none(), "one holder at a time");
        assert!(!worker_wants(&dir));
        drop(first);
        let worker = acquire_worker(&dir);
        assert!(worker_wants(&dir));
        assert!(try_rolling(&dir).is_none());
        drop(worker);
        assert!(!worker_wants(&dir));
        assert!(try_rolling(&dir).is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_waiting_worker_shows_that_it_wants_the_model_and_then_gets_it() {
        let dir = temp_dir("want");
        let rolling = try_rolling(&dir).expect("free");
        let got = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let worker = {
            let (dir, got, release) = (dir.clone(), got.clone(), release.clone());
            std::thread::spawn(move || {
                let _hold = acquire_worker(&dir);
                got.store(true, Ordering::SeqCst);
                while !release.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        wait_until("the worker asks", || worker_wants(&dir));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!got.load(Ordering::SeqCst), "rolling still holds the model");
        drop(rolling);
        wait_until("the worker gets it", || got.load(Ordering::SeqCst));
        release.store(true, Ordering::SeqCst);
        worker.join().unwrap();
        std::fs::remove_dir_all(dir).ok();
    }

    /// The app hangs with the model. The meeting must not wait for it without end.
    #[test]
    fn a_worker_goes_on_when_the_model_never_gets_free() {
        let dir = temp_dir("hung");
        let hung = try_rolling(&dir).expect("free");
        let worker = acquire_worker_within(&dir, Duration::from_millis(300));
        assert!(worker.model.is_none());
        assert!(worker_wants(&dir), "rolling loads no new model while the worker runs");
        drop((worker, hung));
        assert!(try_rolling(&dir).is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    fn wait_until(what: &str, ok: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(Instant::now() < until, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    const HOLD_DIR: &str = "MARGIN_TEST_HOLD_MODEL";

    /// The other process of the next test. Alone it does nothing.
    #[test]
    fn hold_the_model_for_another_test() {
        let Some(dir) = std::env::var_os(HOLD_DIR).map(std::path::PathBuf::from) else { return };
        let _hold = acquire_worker(&dir);
        std::fs::write(dir.join("held"), b"").unwrap();
        std::thread::sleep(Duration::from_secs(60));
    }

    /// A Quit or a crash of the process that holds the model frees it.
    #[test]
    fn the_model_of_a_process_that_died_is_free() {
        let dir = temp_dir("dead");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "modellock::tests::hold_the_model_for_another_test"])
            .env(HOLD_DIR, &dir)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        wait_until("the other process has the model", || dir.join("held").exists());
        assert!(worker_wants(&dir));
        assert!(try_rolling(&dir).is_none());
        child.kill().unwrap();
        child.wait().unwrap();
        wait_until("the model is free", || try_rolling(&dir).is_some());
        std::fs::remove_dir_all(dir).ok();
    }
}
