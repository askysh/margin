fn main() {
    core_version();
    // minutes-core links a static Swift bridge whose Swift Concurrency dylib lives only in the
    // dyld shared cache. Core's own rpath link-arg does not reach downstream binaries.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bin=margin=-Wl,-rpath,/usr/lib/swift");
        build_speech_helper();
    }
    tauri_build::build()
}

/// Compiles `margin-speech`, the Apple Speech live transcript helper (applespeech.rs, D56),
/// to `binaries/margin-speech-<target>`. Tauri bundles and signs it (`bundle.externalBin`),
/// and copies it next to the `margin` binary in a dev build. It needs the macOS 26 SDK
/// (Xcode 26 or later), as minutes-core does. The helper checks the macOS version at run
/// time, so Margin still runs on macOS 14.
fn build_speech_helper() {
    let source = "speech/margin-speech.swift";
    println!("cargo:rerun-if-changed={source}");
    let target = std::env::var("TARGET").expect("TARGET");
    let arch = target.split('-').next().unwrap_or("arm64").replace("aarch64", "arm64");
    std::fs::create_dir_all("binaries").expect("create binaries/");
    let out = format!("binaries/margin-speech-{target}");
    let status = std::process::Command::new("xcrun")
        .args(["swiftc", "-O", "-parse-as-library", "-target", &format!("{arch}-apple-macos14.4"), source, "-o", &out])
        .status()
        .expect("run xcrun swiftc for margin-speech");
    assert!(status.success(), "swiftc failed for {source}");
}

/// Reads the minutes-core entry of `Cargo.lock` and gives two values to the compiler: the
/// first 7 characters of its commit (`MARGIN_CORE_COMMIT`) and a label for Settings
/// (`MARGIN_CORE_LABEL`, the tag, or the version and the commit for a rev pin). The lock is
/// the one source of the pin, so no hand-kept copy can go stale (issue #26).
fn core_version() {
    println!("cargo:rerun-if-changed=Cargo.lock");
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let lock = std::fs::read_to_string(std::path::Path::new(&dir).join("Cargo.lock")).expect("read Cargo.lock");
    let entry = lock
        .split("[[package]]")
        .find(|block| block.lines().any(|l| l.trim() == "name = \"minutes-core\""))
        .expect("Cargo.lock has no minutes-core package. Run scripts/bump-upstream.sh to seed the lock.");
    let value = |key: &str| {
        entry.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(" = \"")?.strip_suffix('"')).unwrap_or_else(|| panic!("the minutes-core entry of Cargo.lock has no `{key}`"))
    };
    let (version, source) = (value("version"), value("source"));
    // source = "git+https://github.com/silverstein/minutes?tag=v0.34.2#<40-character sha>"
    let (spec, sha) = source.rsplit_once('#').unwrap_or_else(|| panic!("minutes-core source in Cargo.lock has no commit: {source}"));
    assert!(sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()), "minutes-core commit in Cargo.lock is not a sha: {sha}");
    let sha7 = &sha[..7];
    let label = match spec.split_once("?tag=") {
        Some((_, tag)) => tag.to_string(),
        None => format!("{version} + {sha7}"),
    };
    println!("cargo:rustc-env=MARGIN_CORE_COMMIT={sha7}");
    println!("cargo:rustc-env=MARGIN_CORE_LABEL={label}");
}
