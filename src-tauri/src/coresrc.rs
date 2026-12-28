//! Test helper: the source of the pinned minutes-core.
//!
//! Margin keeps a few hand copies of core details, for example core's log texts and the
//! inputs of its checkpoint fingerprint. A test for each copy reads the pinned source here,
//! so the test fails when a new core changes the detail. The source comes from
//! `cargo metadata`, which needs no network (`--offline`).

use std::path::{Path, PathBuf};
use std::process::Command;

/// The text of `crates/core/src/<file>` of the pinned minutes-core.
pub fn core_source(file: &str) -> String {
    let path = core_file(file);
    // A Windows checkout has CRLF endings; the tests look for "\n}\n".
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display())).replace("\r\n", "\n")
}

/// A file of the pinned minutes-core's `src/`, found with `cargo metadata`.
fn core_file(name: &str) -> PathBuf {
    let rustc = Path::new(env!("CARGO")).with_file_name("rustc");
    let rustc = if rustc.exists() { rustc } else { PathBuf::from("rustc") };
    // Only the host's dependencies: the others are not downloaded.
    let version = Command::new(rustc).arg("-vV").output().expect("run rustc -vV");
    let version = String::from_utf8_lossy(&version.stdout);
    let host = version.lines().find_map(|l| l.strip_prefix("host: ")).expect("rustc host");
    let out = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--offline", "--filter-platform", host, "--manifest-path"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .output()
        .expect("run cargo metadata");
    assert!(out.status.success(), "cargo metadata: {}", String::from_utf8_lossy(&out.stderr));
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let manifest = meta["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "minutes-core")
        .and_then(|p| p["manifest_path"].as_str())
        .expect("minutes-core in cargo metadata");
    Path::new(manifest).with_file_name("src").join(name)
}
