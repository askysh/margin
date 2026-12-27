//! The log files in `state/logs`: `margin.log`, which the app and the worker write, and
//! `margin-worker.log`, which gets only what the worker prints outside of tracing.
//!
//! The logs hold paths, and a path holds the title of a meeting. So the files are private
//! to the user (mode 0600) and `margin.log` does not grow without a limit (issue 30).

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

/// The app rotates `margin.log` at its start when the file is larger than this. A log can
/// grow past it while the app runs, because nothing rotates it then.
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;

/// How many rotated files stay: `.1` is the newest and `.3` the oldest.
pub const KEEP: u32 = 3;

/// What goes to the log. `asked` is `MARGIN_LOG`. The HTTP library can write addresses at the
/// levels debug and trace, and a calendar link is a secret (D118), so it never writes here.
pub fn filter(asked: Option<String>) -> String {
    let asked = asked.filter(|a| !a.trim().is_empty()).unwrap_or_else(|| "info,whisper_rs=warn,ggml=warn,ort=warn".into());
    let kept: Vec<&str> = asked.split(',').map(str::trim).filter(|part| !part.contains("ureq") && !part.contains("rustls")).collect();
    kept.into_iter().chain(["ureq=off", "ureq_proto=off", "rustls=off"]).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(",")
}

fn numbered(path: &Path, n: u32) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{n}"));
    PathBuf::from(name)
}

/// Move `path` to `path.1` when it is larger than `max_bytes`, and shift the older files
/// up. The oldest one goes. A worker that started before the move still holds the file it
/// opened, so it goes on writing to `.1` until it ends. That is fine: the worker is short,
/// and the next one opens the new file.
pub fn rotate(path: &Path, max_bytes: u64, keep: u32) {
    let Ok(meta) = std::fs::metadata(path) else { return };
    if meta.len() <= max_bytes || keep == 0 {
        return;
    }
    let _ = std::fs::remove_file(numbered(path, keep));
    for n in (1..keep).rev() {
        let _ = std::fs::rename(numbered(path, n), numbered(path, n + 1));
    }
    let _ = std::fs::rename(path, numbered(path, 1));
    // A rename keeps the mode. A file from an older Margin has the mode of the umask, and
    // it holds paths with titles. So every rotated file becomes private here.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for n in 1..=keep {
            let _ = std::fs::set_permissions(numbered(path, n), std::fs::Permissions::from_mode(0o600));
        }
    }
}

/// Open `path` for appending, and make it private to the user. A file from an earlier
/// version, made with the mode of the umask, is changed too.
pub fn open_private(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-logs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_http_library_never_writes_to_the_log() {
        for asked in [None, Some("trace"), Some("ureq=trace,info"), Some("info,ureq::run=debug, ureq_proto=trace,rustls=debug"), Some("")] {
            let filter = filter(asked.map(String::from));
            let (rest, last) = filter.split_at(filter.find("ureq").unwrap());
            assert_eq!(last, "ureq=off,ureq_proto=off,rustls=off", "{asked:?}");
            assert!(!rest.contains("rustls") && !rest.is_empty() || asked == Some("ureq=trace"), "{filter}");
            assert!(tracing_subscriber::EnvFilter::try_new(&filter).is_ok(), "{filter}");
        }
    }

    #[test]
    fn a_small_log_stays_and_a_large_one_is_moved_with_three_old_files_kept() {
        let dir = temp_dir("rotate");
        let log = dir.join("margin.log");
        std::fs::write(&log, "12345").unwrap();
        rotate(&log, 5, 3);
        assert!(log.exists() && !numbered(&log, 1).exists(), "a file at the limit stays");
        // Five rotations: the files hold the five generations, and only three old ones stay.
        for generation in 1..=5 {
            std::fs::write(&log, format!("generation {generation} is long")).unwrap();
            rotate(&log, 5, 3);
            assert!(!log.exists());
        }
        let text = |n: u32| std::fs::read_to_string(numbered(&log, n)).unwrap();
        assert_eq!(text(1), "generation 5 is long");
        assert_eq!(text(2), "generation 4 is long");
        assert_eq!(text(3), "generation 3 is long");
        assert!(!numbered(&log, 4).exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn every_rotated_file_is_private_even_when_it_was_not() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("rotate-mode");
        let log = dir.join("margin.log");
        let open = std::fs::Permissions::from_mode(0o644);
        for path in [log.clone(), numbered(&log, 1), numbered(&log, 2)] {
            std::fs::write(&path, "a long old log").unwrap();
            std::fs::set_permissions(&path, open.clone()).unwrap();
        }
        rotate(&log, 5, 3);
        for n in 1..=3 {
            let mode = std::fs::metadata(numbered(&log, n)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "file .{n}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_missing_log_is_not_an_error() {
        let dir = temp_dir("missing");
        rotate(&dir.join("margin.log"), 5, 3);
        std::fs::remove_dir_all(dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn the_log_is_private_to_the_user_new_or_old() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("mode");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let fresh = dir.join("new.log");
        open_private(&fresh).unwrap();
        assert_eq!(mode(&fresh), 0o600);
        let old = dir.join("old.log");
        std::fs::write(&old, "x").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
        open_private(&old).unwrap();
        assert_eq!(mode(&old), 0o600);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "x", "the text stays");
        std::fs::remove_dir_all(dir).ok();
    }
}
