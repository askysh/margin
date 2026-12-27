fn main() {
    core_version();
    // minutes-core links a static Swift bridge whose Swift Concurrency dylib lives only in the
    // dyld shared cache. Core's own rpath link-arg does not reach downstream binaries.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bin=margin=-Wl,-rpath,/usr/lib/swift");
        build_speech_helper();
        build_screens_helper();
        build_calendar_helper();
        build_calendar_access_bridge();
    }
    tauri_build::build()
}

/// Compiles `margin-screens`, the screen snapshot helper (screens.rs, D207), to
/// `binaries/margin-screens-<target>`, the way `margin-speech` is built. Tauri bundles and
/// signs it (`bundle.externalBin`) and copies it next to the `margin` binary in a dev build.
/// ScreenCaptureKit's one-shot capture needs macOS 14, Margin's lowest version.
/// `screens/screens-tests.swift` tests the pure part with swiftc alone.
fn build_screens_helper() {
    let sources = ["screens/screens-core.swift", "screens/margin-screens.swift"];
    for source in sources {
        println!("cargo:rerun-if-changed={source}");
    }
    let target = std::env::var("TARGET").expect("TARGET");
    std::fs::create_dir_all("binaries").expect("create binaries/");
    let out = format!("binaries/margin-screens-{target}");
    let status = std::process::Command::new("xcrun")
        .args(["swiftc", "-O", "-parse-as-library", "-target", &format!("{}-apple-macos14.4", swift_arch(&target))])
        .args(sources)
        .args(["-o", &out])
        .status()
        .expect("run xcrun swiftc for margin-screens");
    assert!(status.success(), "swiftc failed for margin-screens");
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

/// Compiles `calendar-events`, minutes-core's EventKit helper, from the pinned core
/// checkout to `binaries/calendar-events-<target>` (D67). Tauri bundles and signs it
/// (`bundle.externalBin`) and copies it next to the `margin` binary in a dev build. Core looks
/// for it there first. No core file is copied into this repository. Margin's own
/// `calendar/calendar-margin.swift` goes before core's script, and answers the questions that
/// core's part cannot (D118). Core's part stays as it is. The compile flags are
/// core's own (`stage_calendar_helper`): the Info.plist goes into the binary so that the
/// helper has a bundle identity for macOS. The helper only reads. It never asks for access:
/// `calendar-access.swift` does that, in Margin's process.
fn build_calendar_helper() {
    println!("cargo:rerun-if-changed=Cargo.lock");
    let root = core_checkout_root();
    let source = root.join("scripts/calendar-events.swift");
    let plist = root.join("scripts/calendar-helper-Info.plist");
    let own = "calendar/calendar-margin.swift";
    println!("cargo:rerun-if-changed={own}");
    for file in [&source, &plist] {
        println!("cargo:rerun-if-changed={}", file.display());
        assert!(
            file.is_file(),
            "{} is missing. Margin builds the Calendar helper from the pinned minutes-core, which \
             should have this file. Check the minutes-core pin in src-tauri/Cargo.toml.",
            file.display()
        );
    }
    let target = std::env::var("TARGET").expect("TARGET");
    std::fs::create_dir_all("binaries").expect("create binaries/");
    let core = std::fs::read_to_string(&source).expect("read calendar-events.swift");
    // Swift takes a `#!` line only as the first line of a script.
    let core = if core.starts_with("#!") { core.split_once('\n').map_or("", |(_, rest)| rest) } else { &core };
    let script = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("calendar-events.swift");
    let own = std::fs::read_to_string(own).expect("read calendar-margin.swift");
    std::fs::write(&script, own + core).expect("write calendar-events.swift");
    let out = format!("binaries/calendar-events-{target}");
    let status = std::process::Command::new("xcrun")
        .args(["swiftc", "-O", "-target", &format!("{}-apple-macos14.4", swift_arch(&target))])
        .args(["-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__info_plist", "-Xlinker"])
        .arg(&plist)
        .arg(&script)
        .args(["-o", &out])
        .status()
        .expect("run xcrun swiftc for calendar-events");
    assert!(status.success(), "swiftc failed for {}", source.display());
}

/// Compiles `calendar/calendar-access.swift` to a static library and links it, with EventKit.
/// Settings calls `margin_request_calendar_access` (calendar_access.rs) so that the macOS
/// prompt comes from Margin, in the foreground.
fn build_calendar_access_bridge() {
    let source = "calendar/calendar-access.swift";
    println!("cargo:rerun-if-changed={source}");
    let target = std::env::var("TARGET").expect("TARGET");
    let out_dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let status = std::process::Command::new("xcrun")
        .args(["swiftc", "-parse-as-library", "-O", "-whole-module-optimization", "-emit-library", "-static"])
        .args(["-module-name", "MarginCalendar"])
        .args(["-target", &format!("{}-apple-macos14.4", swift_arch(&target))])
        .arg(source)
        .arg("-o")
        .arg(out_dir.join("libmargin_calendar_access.a"))
        .status()
        .expect("run xcrun swiftc for the Calendar access bridge");
    assert!(status.success(), "swiftc failed for {source}");
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=margin_calendar_access");
    println!("cargo:rustc-link-lib=framework=EventKit");
}

fn swift_arch(target: &str) -> String {
    target.split('-').next().unwrap_or("arm64").replace("aarch64", "arm64")
}

/// The root of the pinned minutes-core checkout, found with `cargo metadata` (offline, host
/// dependencies only), as `src/coresrc.rs` does for tests. The `manifest_path` of
/// `minutes-core` is `<root>/crates/core/Cargo.toml`.
fn core_checkout_root() -> std::path::PathBuf {
    let cargo = std::env::var("CARGO").expect("CARGO");
    let host = std::env::var("HOST").expect("HOST");
    let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let out = std::process::Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--offline", "--filter-platform", &host, "--manifest-path"])
        .arg(&manifest)
        .output()
        .expect("run cargo metadata to find the pinned minutes-core");
    assert!(
        out.status.success(),
        "cargo metadata failed, so Margin cannot find the pinned minutes-core that holds the Calendar helper: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).expect("parse cargo metadata");
    let core = meta["packages"]
        .as_array()
        .and_then(|packages| packages.iter().find(|p| p["name"] == "minutes-core"))
        .and_then(|p| p["manifest_path"].as_str())
        .expect("cargo metadata lists no minutes-core package, which holds the Calendar helper");
    std::path::Path::new(core)
        .ancestors()
        .nth(3)
        .unwrap_or_else(|| panic!("unexpected minutes-core manifest path: {core}"))
        .to_path_buf()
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
    let version = value("version");
    let has_source = entry.lines().any(|l| l.starts_with("source = "));
    let (label, sha) = if has_source {
        let source = value("source");
        // source = "git+https://github.com/silverstein/minutes?tag=v0.34.2#<40-character sha>"
        let (spec, sha) = source.rsplit_once('#').unwrap_or_else(|| panic!("minutes-core source in Cargo.lock has no commit: {source}"));
        let label = spec.split_once("?tag=").map(|(_, tag)| tag.to_string());
        (label, sha.to_string())
    } else {
        // The vendored, patched core (DECISIONS.md D80): a path package with no source.
        let (tag, commit) = vendored_upstream_ref(&dir);
        // A rev pin has no tag; the manifest then names the commit twice.
        let base = if tag == commit { format!("{version} + {}", &commit[..7.min(commit.len())]) } else { tag };
        (Some(format!("{base} + Margin patches")), commit)
    };
    assert!(sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()), "minutes-core commit is not a sha: {sha}");
    let sha7 = &sha[..7];
    let label = label.unwrap_or_else(|| format!("{version} + {sha7}"));
    println!("cargo:rustc-env=MARGIN_CORE_COMMIT={sha7}");
    println!("cargo:rustc-env=MARGIN_CORE_LABEL={label}");
}

/// The upstream tag and commit of the vendored minutes-core, from
/// `[workspace.metadata.upstream]` of `vendor/minutes-core/Cargo.toml`.
fn vendored_upstream_ref(manifest_dir: &str) -> (String, String) {
    let path = std::path::Path::new(manifest_dir).join("../vendor/minutes-core/Cargo.toml");
    println!("cargo:rerun-if-changed={}", path.display());
    let manifest = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("minutes-core is a path package, but {} cannot be read: {e}", path.display()));
    let table = manifest
        .split_once("[workspace.metadata.upstream]")
        .map(|(_, rest)| rest.split("\n[").next().unwrap_or(rest))
        .unwrap_or_else(|| panic!("{} has no [workspace.metadata.upstream]", path.display()));
    let value = |key: &str| {
        table
            .lines()
            .find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix("= \"")?.strip_suffix('"'))
            .unwrap_or_else(|| panic!("[workspace.metadata.upstream] of {} has no `{key}`", path.display()))
            .to_string()
    };
    (value("tag"), value("commit"))
}
