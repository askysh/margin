//! Screen snapshots during a recording (D207).
//!
//! The Swift helper `margin-screens` (src-tauri/screens) captures the frontmost window that
//! is not Margin's with ScreenCaptureKit, reads its text with Vision and prints one JSON
//! line. Margin passes its own process id, so its main window and the chip are never in a
//! snapshot, whatever "Hide Margin from screen sharing" says (screenshare.rs).
//!
//! - The snap button (chip, live view) takes the frontmost window now. The first snap asks
//!   macOS for Screen Recording, with the reason in the error when access is missing.
//! - Auto-capture (Settings, off by default, calls only, D222) checks the window of the call
//!   every 10 s with a hash-only capture, and keeps a snapshot when its content changed
//!   (`AutoPolicy`). The helper takes only a window that is a meeting for sure
//!   (`isMeetingWindow` in screens-core.swift), and nothing when there is none.
//!
//! Only a click asks for Screen Recording: Snap, or the switch in Settings. A recording that
//! starts never does.
//!
//! The images wait in the recording's folder in the drafts until the meeting file exists.
//! Then capturelog.rs keeps them in Margin's own folder. There is no helper on Windows.

use crate::capturelog::Snap;
use crate::{permissions, prefs, recorder::recorder};
use chrono::Local;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often auto-capture looks at the meeting window.
pub const AUTO_EVERY: Duration = Duration::from_secs(10);
/// Two kept snapshots are at least this far apart.
pub const MIN_GAP: Duration = Duration::from_secs(20);
/// Bits of the 64-bit image hash that must differ from the last kept snapshot. A moving
/// cursor or a video tile flips a few, a new slide many more.
pub const MIN_CHANGED_BITS: u32 = 10;
/// The helper gets this long before it is stopped.
const HELPER_TIMEOUT: Duration = Duration::from_secs(20);

pub const ACCESS_TEXT: &str = "To snap the shared screen, Margin needs Screen Recording. Allow Margin in System Settings → Privacy & Security → Screen & System Audio Recording, then quit and reopen Margin.";

const MAC_ONLY: &str = "Screen snapshots work only on a Mac.";

/// The helper's JSON line (`SnapAnswer` in screens-core.swift).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Answer {
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub hash: Option<String>,
    pub image: Option<String>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SnapError {
    NoAccess,
    NoWindow,
    Failed(String),
}

impl SnapError {
    pub fn text(&self) -> String {
        match self {
            SnapError::NoAccess => ACCESS_TEXT.into(),
            SnapError::NoWindow => "No window to snap. Bring the shared screen to the front, then try again.".into(),
            SnapError::Failed(why) => format!("Margin could not snap the screen: {why}"),
        }
    }
}

/// The last line of the helper's output that is JSON. A line that says `ok: false` is the
/// helper's error, named by its `error` field.
pub fn parse_answer(stdout: &str) -> Result<Answer, SnapError> {
    let answer: Answer = stdout
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str(line.trim()).ok())
        .ok_or_else(|| SnapError::Failed("the helper gave no answer".into()))?;
    if answer.ok {
        return Ok(answer);
    }
    Err(match answer.error.as_deref() {
        Some("no-access") => SnapError::NoAccess,
        Some("no-window") => SnapError::NoWindow,
        _ => SnapError::Failed(answer.message.clone().or(answer.error.clone()).unwrap_or_else(|| "unknown error".into())),
    })
}

pub fn parse_hash(hex: &str) -> Option<u64> {
    (hex.len() == 16).then(|| u64::from_str_radix(hex, 16).ok()).flatten()
}

/// When auto-capture keeps a snapshot. The clock is an argument, for tests. A snap from the
/// button counts as kept too, so auto-capture does not take the same screen again.
#[derive(Debug, Clone, Default)]
pub struct AutoPolicy {
    last_kept: Option<(Instant, u64)>,
}

impl AutoPolicy {
    pub fn due(&self, now: Instant, hash: u64) -> bool {
        match self.last_kept {
            None => true,
            Some((at, last)) => now.saturating_duration_since(at) >= MIN_GAP && (hash ^ last).count_ones() >= MIN_CHANGED_BITS,
        }
    }

    pub fn kept(&mut self, now: Instant, hash: Option<u64>) {
        match hash {
            Some(hash) => self.last_kept = Some((now, hash)),
            // Without a hash only the time is known: keep the old hash, move the time.
            None => {
                if let Some((at, _)) = self.last_kept.as_mut() {
                    *at = now;
                }
            }
        }
    }
}

/// A file name in `dir` for a snapshot at `time` (`HHMMSS`): `103215.png`, then
/// `103215-2.png` when two land in the same second.
pub fn image_name(dir: &Path, time: &str) -> String {
    let mut name = format!("{time}.png");
    let mut n = 2;
    while dir.join(&name).exists() {
        name = format!("{time}-{n}.png");
        n += 1;
    }
    name
}

fn helper() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.parent()?.join("margin-screens");
    path.is_file().then_some(path)
}

fn run_helper(args: &[String]) -> Result<Answer, SnapError> {
    let helper = helper().ok_or_else(|| SnapError::Failed("the screen helper is missing from this copy of Margin".into()))?;
    let mut child = std::process::Command::new(helper)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| SnapError::Failed(e.to_string()))?;
    let deadline = Instant::now() + HELPER_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SnapError::Failed("the screen helper took too long".into()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(SnapError::Failed(e.to_string())),
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.read_to_string(&mut out);
    }
    parse_answer(&out)
}

/// The helper's arguments. `meeting` limits it to the window of a call (auto-capture).
fn helper_args(out: Option<&Path>, meeting: bool) -> Vec<String> {
    let mut args = vec!["snap".to_string(), "--exclude-pid".into(), std::process::id().to_string()];
    match out {
        Some(path) => args.extend(["--out".into(), path.display().to_string()]),
        None => args.push("--hash-only".into()),
    }
    if meeting {
        args.push("--meeting".into());
    }
    args
}

fn has_access() -> bool {
    permissions::state().screen_recording == "granted"
}

/// Snap now, from the button. The first snap asks for access.
pub fn snap_now() -> Result<Snap, String> {
    if !cfg!(target_os = "macos") {
        return Err(MAC_ONLY.into());
    }
    if !has_access() && permissions::request_screen_recording() != "granted" {
        return Err(ACCESS_TEXT.into());
    }
    take(false).map_err(|e| e.text())
}

/// One snap at a time. The name is picked before the helper writes the image, up to 20 s
/// later, so a toolbar Snap and an auto-capture in the same second would get the same name.
static TAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Capture, keep the image, and give the snapshot to the recorder.
fn take(meeting: bool) -> Result<Snap, SnapError> {
    let _one_at_a_time = TAKING.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, at_secs) = recorder().snap_target().map_err(SnapError::Failed)?;
    std::fs::create_dir_all(&dir).map_err(|e| SnapError::Failed(e.to_string()))?;
    let now = Local::now();
    let file = image_name(&dir, &now.format("%H%M%S").to_string());
    let answer = run_helper(&helper_args(Some(&dir.join(&file)), meeting))?;
    let snap = Snap {
        at: now,
        at_secs,
        file,
        app: answer.app.unwrap_or_default(),
        title: answer.title.unwrap_or_default(),
        text: answer.text.unwrap_or_default(),
    };
    if !recorder().add_snap(snap.clone(), answer.hash.as_deref().and_then(parse_hash), Instant::now()) {
        let _ = std::fs::remove_file(dir.join(&snap.file));
        return Err(SnapError::Failed("The recording stopped or went on hold before the snapshot was ready.".into()));
    }
    Ok(snap)
}

/// Auto-capture for the recording `session`, while it runs. The setting is read each turn,
/// so turning it on or off during a call takes effect within `AUTO_EVERY`.
pub fn spawn_auto(session: u64) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let spawned = std::thread::Builder::new().name("margin-screens-auto".into()).spawn(move || auto_loop(session));
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not start auto-capture");
    }
}

fn auto_loop(session: u64) {
    loop {
        std::thread::sleep(AUTO_EVERY);
        if !recorder().is_session(session) {
            return;
        }
        if !prefs::load().screen_auto_capture() || !has_access() || helper().is_none() {
            continue;
        }
        let probe = match run_helper(&helper_args(None, true)) {
            Ok(probe) => probe,
            Err(SnapError::NoWindow) => continue,
            Err(error) => {
                tracing::info!(?error, "auto-capture could not look at the meeting window");
                continue;
            }
        };
        let Some(hash) = probe.hash.as_deref().and_then(parse_hash) else { continue };
        if !recorder().snap_due(hash, Instant::now()) {
            continue;
        }
        match take(true) {
            Ok(_) => tracing::info!("auto-capture kept a snapshot of the meeting window"),
            Err(error) => tracing::info!(?error, "auto-capture could not keep a snapshot"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_of_the_helper_reads_back() {
        let line = r#"{"app":"zoom.us","hash":"30e038e8f8186c6c","height":1846,"image":"/t/a.png","ok":true,"pid":4,"text":"Q4\nplan","title":"Sync","width":2940}"#;
        let answer = parse_answer(&format!("noise\n{line}\n")).unwrap();
        assert_eq!(answer.app.as_deref(), Some("zoom.us"));
        assert_eq!(answer.text.as_deref(), Some("Q4\nplan"));
        assert_eq!(answer.hash.as_deref().and_then(parse_hash), Some(0x30e0_38e8_f818_6c6c));
        // A hash-only answer has no image and no text.
        let probe = parse_answer(r#"{"app":"zoom.us","hash":"0000000000000001","ok":true}"#).unwrap();
        assert_eq!((probe.image, probe.text), (None, None));
        assert_eq!(parse_answer(r#"{"error":"no-access","message":"x","ok":false}"#), Err(SnapError::NoAccess));
        assert_eq!(parse_answer(r#"{"error":"no-window","message":"x","ok":false}"#), Err(SnapError::NoWindow));
        assert_eq!(parse_answer(r#"{"error":"capture-failed","message":"The window closed.","ok":false}"#), Err(SnapError::Failed("The window closed.".into())));
        assert!(matches!(parse_answer(""), Err(SnapError::Failed(_))));
        assert_eq!(parse_hash("123"), None);
        assert_eq!(parse_hash("zzzzzzzzzzzzzzzz"), None);
    }

    #[test]
    fn the_errors_say_what_to_do() {
        assert!(SnapError::NoAccess.text().contains("Screen Recording"));
        assert!(SnapError::NoWindow.text().starts_with("No window to snap."));
        assert_eq!(SnapError::Failed("x".into()).text(), "Margin could not snap the screen: x");
    }

    #[test]
    fn auto_capture_keeps_a_changed_screen_at_most_every_20_seconds() {
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        let mut policy = AutoPolicy::default();
        assert!(policy.due(at(0), 0), "the first look keeps one");
        policy.kept(at(0), Some(0));
        let changed = (1u64 << MIN_CHANGED_BITS) - 1; // exactly MIN_CHANGED_BITS bits differ
        let same_ish = (1u64 << (MIN_CHANGED_BITS - 1)) - 1;
        assert!(!policy.due(at(10), changed), "too soon");
        assert!(policy.due(at(20), changed));
        assert!(!policy.due(at(60), same_ish), "the same slide with a moved cursor");
        // A snap from the button resets the time, also without a hash.
        policy.kept(at(30), None);
        assert!(!policy.due(at(45), changed));
        assert!(policy.due(at(50), changed));
    }

    #[test]
    fn images_get_the_time_and_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("margin-screens-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(image_name(&dir, "103215"), "103215.png");
        std::fs::write(dir.join("103215.png"), b"").unwrap();
        assert_eq!(image_name(&dir, "103215"), "103215-2.png");
        std::fs::write(dir.join("103215-2.png"), b"").unwrap();
        assert_eq!(image_name(&dir, "103215"), "103215-3.png");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_helper_never_sees_margin_and_auto_capture_wants_a_meeting() {
        let pid = std::process::id().to_string();
        assert_eq!(helper_args(Some(Path::new("/t/a b.png")), false), ["snap", "--exclude-pid", &pid, "--out", "/t/a b.png"]);
        assert_eq!(helper_args(None, true), ["snap", "--exclude-pid", &pid, "--hash-only", "--meeting"]);
    }

    /// The prompt of macOS comes only after a click: Snap here, and the button and the switch in
    /// Settings, which both go through the `request_permission` command. The bridge of the
    /// end-to-end pass refuses both commands, so no prompt can appear in it.
    #[test]
    fn only_a_click_asks_for_screen_recording() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut callers: Vec<(String, usize)> = std::fs::read_dir(src)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file())
            .filter_map(|e| {
                let text = std::fs::read_to_string(e.path()).ok()?;
                let calls = text.matches("permissions::request_screen_recording()").count();
                Some((e.file_name().to_string_lossy().into_owned(), calls)).filter(|(_, calls)| *calls > 0)
            })
            .collect();
        callers.sort();
        // This file has the call in `snap_now`, and the text of this test.
        assert_eq!(callers, [("commands.rs".to_string(), 1), ("screens.rs".to_string(), 2)]);
        let here = include_str!("screens.rs");
        let snap = here.split_once("pub fn snap_now()").unwrap().1.split_once("\n}").unwrap().0;
        assert!(snap.contains("request_screen_recording()"));
        let bridge = include_str!("commands.rs");
        assert!(bridge.contains(r#""snap_screen" => Err("#) && bridge.contains(r#""request_permission" => Err("#));
    }

    /// Which window is a meeting is a rule of the helper. Its checks need only swiftc.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_checks_of_the_helper_pass() {
        let dir = std::env::temp_dir().join(format!("margin-screens-checks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("checks");
        let built = std::process::Command::new("xcrun")
            .args(["swiftc", "-parse-as-library", "screens/screens-core.swift", "screens/screens-tests.swift", "-module-cache-path"])
            .arg(dir.join("modules"))
            .arg("-o")
            .arg(&program)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let ran = std::process::Command::new(&program).output().unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
    }
}
