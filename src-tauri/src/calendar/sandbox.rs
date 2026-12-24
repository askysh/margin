//! Runs a test in a process of its own, with a home folder of its own. The code under test reads
//! and writes the real places of Margin, and a test must never touch those of the developer.
//!
//! Every secret in these tests has the word `SECRET` in it. After the test, the whole sandbox
//! and all that the process printed must not have that word.

use std::path::{Path, PathBuf};

pub fn run(test: &str, body: impl FnOnce()) {
    if std::env::var("CALENDAR_SANDBOX").as_deref() == Ok(test) {
        crate::paths::install_env();
        log_all();
        let mut cfg = crate::corecfg::fresh();
        crate::corecfg::save(&mut cfg).unwrap();
        return body();
    }
    let dir = std::env::temp_dir().join(format!("margin-{}-{}", test.replace("::", "-"), std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("margin")).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--include-ignored"])
        .env("CALENDAR_SANDBOX", test)
        .env("HOME", &dir)
        .env("USERPROFILE", &dir)
        .env("MARGIN_HOME", dir.join("margin"))
        // A debug build takes the Google client from here (google.rs).
        .env("MARGIN_GOOGLE_CLIENT_ID", "test-client")
        .env("MARGIN_GOOGLE_CLIENT_SECRET", "SECRET-of-the-client")
        .output()
        .unwrap();
    let printed = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let (files, found) = search(&dir, b"SECRET");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{printed}");
    assert!(printed.contains("1 passed"), "no such test: {test}");
    assert!(files > 2, "the search saw only {files} files");
    assert!(found.is_empty(), "a secret is on the disk in {found:?}");
    assert!(!printed.contains("SECRET"), "a secret was printed: {printed}");
}

/// The log as in the app, at its most talkative.
fn log_all() {
    let dir = crate::paths::state_dir().join("logs");
    std::fs::create_dir_all(&dir).unwrap();
    let file = crate::logs::open_private(&dir.join("margin.log")).unwrap();
    let filter = tracing_subscriber::EnvFilter::new(crate::logs::filter(Some("trace,ureq=trace".into())));
    tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::sync::Mutex::new(file)).init();
    log_works();
}

fn log_works() {
    tracing::trace!("the log works");
    let log = std::fs::read_to_string(crate::paths::state_dir().join("logs/margin.log")).unwrap();
    assert!(log.contains("the log works"));
}

/// How many files a folder has, and those with these bytes in the name or the content.
fn search(dir: &Path, bytes: &[u8]) -> (usize, Vec<PathBuf>) {
    let (mut files, mut found, mut stack) = (0, Vec::new(), vec![dir.to_path_buf()]);
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            files += 1;
            let content = std::fs::read(&path).unwrap_or_default();
            if content.windows(bytes.len()).any(|w| w == bytes) || path.to_string_lossy().as_bytes().windows(bytes.len()).any(|w| w == bytes) {
                found.push(path);
            }
        }
    }
    (files, found)
}
