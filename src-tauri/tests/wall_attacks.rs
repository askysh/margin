//! Attacks on the wall between two Claude accounts (D107). An independent review wrote them,
//! not the author of the wall. Each test says what must hold, so a test that fails is a hole.
//! They run the real binary (`margin --dev serve`) in a sandbox, with a hostile stand-in for
//! `claude` (tests/fake/claude_attack.rs). Nothing here signs in or sends anything.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const WORK: &str = "maya@example.com";
const HOME: &str = "maya@example.org";
const DEFAULT: &str = "default@example.net";
const WORK_WORD: &str = "zebrawork";
const HOME_WORD: &str = "otterhome";
const LOOSE_WORD: &str = "lynxloose";

struct Margin {
    port: u16,
    server: Child,
}

impl Margin {
    fn start(base: &Path) -> Margin {
        static NEXT: AtomicU16 = AtomicU16::new(0);
        for _ in 0..20 {
            let port = 21000 + (std::process::id() % 400) as u16 * 50 + NEXT.fetch_add(1, Ordering::SeqCst) % 50;
            if std::net::TcpListener::bind(("127.0.0.1", port)).is_err() {
                continue;
            }
            let home = base.join("home");
            let mut command = Command::new(env!("CARGO_BIN_EXE_margin"));
            for (name, _) in std::env::vars().filter(|(k, _)| k.starts_with("CLAUDE") || k.starts_with("ANTHROPIC")) {
                command.env_remove(name);
            }
            let server = command
                .args(["--dev", "serve", &port.to_string()])
                .env("MARGIN_HOME", base.join("margin"))
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .env("APPDATA", home.join("AppData/Roaming"))
                .env("LOCALAPPDATA", home.join("AppData/Local"))
                // The stand-in comes first, and the PATH of the caller is not used. With the
                // engine "auto", core takes the first `claude` on the PATH, and that must
                // never be the real one.
                .env("PATH", std::env::join_paths([home.join(".local/bin"), "/usr/bin".into(), "/bin".into()]).unwrap())
                // As on a computer with no Apple Intelligence.
                .env("MINUTES_APPLE_FM_HELPER", "/nowhere/apple-fm")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let margin = Margin { port, server };
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(8) {
                if margin.try_call("boot", json!({})).is_ok() {
                    return margin;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        panic!("the bridge does not start");
    }

    fn try_call(&self, cmd: &str, args: Value) -> Result<Value, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).build().into();
        let mut response = agent.post(&format!("http://127.0.0.1:{}/invoke", self.port)).send(json!({ "cmd": cmd, "args": args }).to_string()).map_err(|e| e.to_string())?;
        let body: Value = serde_json::from_str(&response.body_mut().read_to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if body["ok"] == true { Ok(body["value"].clone()) } else { Err(body["error"].as_str().unwrap_or_default().to_string()) }
    }

    fn call(&self, cmd: &str, args: Value) -> Value {
        self.try_call(cmd, args).unwrap_or_else(|e| panic!("{cmd}: {e}"))
    }

    fn folder(&self, name: &str) -> String {
        self.call("create_folder", json!({ "name": name, "color": "clay" }))["id"].as_str().unwrap().to_string()
    }

    /// The new path.
    fn move_to(&self, path: &str, to: &str) -> String {
        let report = self.call("move_meetings", json!({ "paths": [path], "to": to }));
        assert_eq!(report["failed"], json!([]), "{report}");
        report["moved"][0]["path"].as_str().unwrap().to_string()
    }

    /// Ask, and wait for the end of the answer. The answer itself does not matter here.
    fn ask(&self, meeting: Option<&str>, folder: Option<&str>) -> Result<(), String> {
        self.try_call("chat_send", json!({ "meeting": meeting, "folder": folder, "text": "What is open?" }))?;
        wait_for("the answer", || (self.call("chat_thread", json!({ "meeting": meeting, "folder": folder }))["running"] == false).then_some(()));
        Ok(())
    }
}

struct Sandbox {
    base: PathBuf,
    margin: Margin,
}

impl Drop for Margin {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.mark("hold", None);
        let _ = self.margin.server.kill();
        std::thread::sleep(Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[derive(Debug)]
struct Call {
    dir: PathBuf,
}

impl Call {
    fn get(&self, name: &str) -> String {
        String::from_utf8_lossy(&std::fs::read(self.dir.join(name)).unwrap_or_default()).into_owned()
    }

    fn account(&self) -> String {
        self.get("account")
    }

    /// All that the account could learn.
    fn seen(&self) -> String {
        ["stdin", "args", "readable", "attached"].map(|f| self.get(f)).join("\n")
    }

    /// When it had the whole prompt.
    fn got(&self) -> u128 {
        self.get("got").parse().unwrap()
    }
}

fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
}

fn fake() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fake-attack-{}{}", std::process::id(), std::env::consts::EXE_SUFFIX));
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake/claude_attack.rs");
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
        assert!(Command::new(rustc).args(["--edition", "2021", "-o"]).arg(&out).arg(source).status().unwrap().success());
        out
    })
}

fn wait_for<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// `long`: core sends it to `claude` in more than one part.
fn meeting(title: &str, word: &str, note: &str, long: bool) -> String {
    let line = format!("[Maya Chen 0:00] we talk about {word}\n");
    let transcript = line.repeat(if long { 220_000 / line.len() } else { 1 });
    format!("---\ntitle: {title}\ntype: meeting\ndate: 2026-11-10T10:00:00+00:00\nduration: 5m\nattendees: []\n---\n\n## Notes\n\n- {word} {note}\n\n## Transcript\n\n{transcript}")
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let base = std::env::temp_dir().join(format!("margin-attack-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("home/.local/bin")).unwrap();
        std::fs::create_dir_all(base.join("meetings")).unwrap();
        std::fs::copy(fake(), base.join("home/.local/bin").join(format!("claude{}", std::env::consts::EXE_SUFFIX))).unwrap();
        for (dir, email) in [(".claude", DEFAULT), (".claude-work", WORK), (".claude-home", HOME)] {
            std::fs::create_dir_all(base.join("home").join(dir)).unwrap();
            std::fs::write(base.join("home").join(dir).join(".claude.json"), "{}").unwrap();
            std::fs::write(base.join("home").join(dir).join("who"), format!("{email}\norg-{email}\n")).unwrap();
        }
        let margin = Margin::start(&base);
        let mut settings = margin.call("boot", json!({}))["settings"].clone();
        settings["output_dir"] = json!(base.join("meetings").display().to_string());
        settings["summary_engine"] = json!("claude");
        margin.call("save_settings", json!({ "settings": settings }));
        let found = margin.call("summary_backends", json!({}))["claude_path"].as_str().map(PathBuf::from).expect("a claude");
        assert!(found.starts_with(&base), "Margin found another claude than the stand-in: {found:?}");
        Sandbox { base, margin }
    }

    fn root(&self) -> PathBuf {
        self.base.join("meetings")
    }

    /// A file beside the stand-in that changes how it acts.
    fn mark(&self, name: &str, text: Option<&str>) {
        let path = self.base.join("home/.local/bin").join(name);
        match text {
            Some(text) => std::fs::write(path, text).unwrap(),
            None => drop(std::fs::remove_file(path)),
        }
    }

    fn sign_in(&self, config: &str, email: &str) {
        std::fs::write(self.base.join("home").join(config).join("who"), format!("{email}\norg-{email}\n")).unwrap();
    }

    fn account(&self, folder: &str, config: &str) -> Result<Value, String> {
        self.margin.try_call("set_folder_claude", json!({ "id": folder, "account": { "config_dir": self.base.join("home").join(config).display().to_string() } }))
    }

    fn two_folders(&self) -> (String, String) {
        let (work, home) = (self.margin.folder("Work"), self.margin.folder("Personal"));
        self.account(&work, ".claude-work").unwrap();
        self.account(&home, ".claude-home").unwrap();
        (work, home)
    }

    fn put(&self, at: &str, text: &str) -> String {
        let path = self.root().join(at);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    }

    fn calls(&self) -> Vec<Call> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(self.base.join("home/.local/bin/calls")).into_iter().flatten().flatten().map(|e| e.path()).filter(|d| d.join("ready").exists()).collect();
        dirs.sort();
        dirs.into_iter().map(|dir| Call { dir }).collect()
    }

    /// No run of `account` saw `word`.
    fn never_saw(&self, account: &str, word: &str) {
        for call in self.calls() {
            assert!(call.account() != account || !call.seen().contains(word), "{account} saw {word} in {}: {}", call.dir.display(), call.get("args"));
        }
    }
}

// ---------------------------------------------------------------- the engine

/// `config.toml` with "auto", as old Minutes versions wrote it, or with no engine, which core
/// reads as "auto". Then core looks for any agent CLI by itself.
#[test]
fn an_engine_that_margin_does_not_offer_is_behind_the_wall_too() {
    let s = Sandbox::new("engine");
    s.two_folders();
    let hidden = s.put("Hidden/h.md", &meeting("Hidden plan", LOOSE_WORD, "", false));
    let config = s.base.join("margin/config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(text.contains("engine = \"agent\""));
    for changed in [text.replace("engine = \"agent\"", "engine = \"auto\""), text.replace("engine = \"agent\"\n", "")] {
        std::fs::write(&config, changed).unwrap();
        let _ = s.margin.try_call("summarize_meeting", json!({ "path": hidden }));
    }
    let ran: Vec<_> = s.calls().iter().map(|c| (c.account(), c.seen().contains(LOOSE_WORD))).collect();
    assert!(ran.is_empty(), "a hidden meeting reached Claude: {ran:?}");
}

/// What core does with the engine "none", and that a program that is not there stops it.
#[test]
fn core_starts_the_agent_for_speakers_with_the_engine_none() {
    let dir = std::env::temp_dir().join(format!("margin-attack-speakers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(fake(), &bin).unwrap();
    let mut config = minutes_core::config::Config::default();
    config.summarization.engine = "none".into();
    let map = |config: &minutes_core::config::Config| minutes_core::summarize::map_speakers(&format!("[SPEAKER_1 0:00] {LOOSE_WORD}"), &["Daniel Okafor".into()], config, None);
    config.summarization.agent_command = dir.join("no-claude-here/none").display().to_string();
    map(&config);
    assert!(!dir.join("calls").exists(), "the path of `worker_config` starts nothing");
    config.summarization.agent_command = bin.display().to_string();
    map(&config);
    assert!(std::fs::read_to_string(dir.join("calls/001/stdin")).unwrap().contains(LOOSE_WORD), "core still does it, so `worker_config` is still needed");
    std::fs::remove_dir_all(dir).ok();
}

// ---------------------------------------------------------------- places

/// What Margin says about a meeting below a folder must be what Ask can read.
///
/// The first form of this test asked that no account can read it. That was the finding: Margin
/// called it closed, did not list it, and Ask about the folder read it. The fix makes it a
/// meeting of the folder, listed there (D107), so the account of the folder may read it.
/// This form fails on the old code too, and it fails for either half of a mismatch.
#[test]
fn a_meeting_below_a_folder_is_not_open_while_margin_says_that_it_is_closed() {
    let s = Sandbox::new("nested");
    let (work, home) = s.two_folders();
    s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", false));
    s.put("Personal/p.md", &meeting("Garden plan", HOME_WORD, "", false));
    let nested = s.put("Work/Old/n.md", &meeting("Nested plan", LOOSE_WORD, "", false));
    let deep = s.put("Hidden/Old/h.md", &meeting("Deep hidden", LOOSE_WORD, "", false));
    let list = s.margin.call("list_meetings", json!({}));
    let folder_of = |title: &str| list.as_array().unwrap().iter().find(|m| m["title"] == title).map(|m| m["folder"].clone());
    assert_eq!(folder_of("Nested plan"), Some(json!(work)), "listed in the folder that can read it");
    assert_eq!(folder_of("Deep hidden"), Some(json!("hidden")));
    s.margin.ask(Some(&nested), None).unwrap();
    assert!(s.margin.ask(Some(&deep), None).is_err());
    assert!(s.calls().iter().all(|c| c.account() == WORK));
    let _ = s.margin.ask(None, Some(&home));
    s.never_saw(HOME, LOOSE_WORD);
    s.never_saw(DEFAULT, LOOSE_WORD);
}

#[test]
fn two_names_for_one_directory_are_one_folder() {
    let s = Sandbox::new("names");
    let mut both = Vec::new();
    for (one, two) in [("Caf\u{e9}", "Cafe\u{301}"), ("Stra\u{df}e", "STRASSE"), ("\u{17f}tuff", "stuff"), ("\u{fb01}le", "file"), ("O\u{3a3}", "o\u{3c3}"), ("Plan", "Plan\u{200c}")] {
        let first = s.margin.folder(one);
        let same = s.root().join(two).exists();
        let second = s.margin.try_call("create_folder", json!({ "name": two, "color": "blue" }));
        if let (true, Ok(second)) = (same, second) {
            // Two accounts, one directory.
            s.put(&format!("{one}/w.md"), &meeting("Work plan", WORK_WORD, "", false));
            s.account(&first, ".claude-work").unwrap();
            s.account(second["id"].as_str().unwrap(), ".claude-home").unwrap();
            let _ = s.margin.ask(None, second["id"].as_str());
            both.push(format!("{one:?} and {two:?}"));
        }
    }
    s.never_saw(HOME, WORK_WORD);
    assert!(both.is_empty(), "two folders with one directory: {both:?}");
}

#[test]
fn names_that_lead_out_of_the_meetings_folder_are_refused() {
    let s = Sandbox::new("bad-names");
    let ok = s.margin.folder("Fine");
    for name in ["..", ".", "../x", "a/b", "a\\b", "/etc", "x.", ".x", "", " ", "Hidden", "HIDDEN", "Not sorted", "archive", "a\nb", "a:b"] {
        assert!(s.margin.try_call("create_folder", json!({ "name": name, "color": "clay" })).is_err(), "{name:?}");
        assert!(s.margin.try_call("rename_folder", json!({ "id": ok, "name": name })).is_err(), "{name:?}");
    }
    for id in ["..", "hidden", "", "Fine"] {
        assert!(s.margin.try_call("connect_claude", json!({ "id": id, "program": "desktop" })).is_err(), "{id:?}");
    }
}

/// `hidden_from` keeps the folder of a hidden meeting by its file name.
#[test]
fn unhide_never_puts_a_meeting_in_a_folder_that_it_was_never_in() {
    let s = Sandbox::new("unhide");
    let (work, _) = s.two_folders();
    let first = s.put("Work/2026-11-10-call.md", &meeting("Work plan", WORK_WORD, "", false));
    let hidden = s.margin.move_to(&first, "hidden");
    // The user deletes it while it is hidden. `trash_meeting` leaves `hidden_from` as it is.
    std::fs::remove_file(hidden).unwrap();
    // Another meeting with the same file name, never sorted.
    let second = s.put("2026-11-10-call.md", &meeting("Loose plan", LOOSE_WORD, "", false));
    let hidden = s.margin.move_to(&second, "hidden");
    let back = s.margin.move_to(&hidden, "back");
    let _ = s.margin.ask(None, Some(&work));
    s.never_saw(WORK, LOOSE_WORD);
    assert_eq!(Path::new(&back).parent().unwrap(), s.root(), "it goes back to Not sorted");
}

/// A crash between the write and the rename of `write_atomic` leaves a full copy.
#[test]
fn a_leftover_copy_goes_along_with_its_meeting() {
    let s = Sandbox::new("leftover");
    let (work, home) = s.two_folders();
    let text = meeting("Garden plan", HOME_WORD, "", false);
    let path = s.put("Work/p.md", &text);
    s.put("Work/.p.md.margin-tmp-4242-7", &text);
    s.margin.move_to(&path, &home);
    let _ = s.margin.ask(None, Some(&work));
    s.never_saw(WORK, HOME_WORD);
}

#[cfg(unix)]
#[test]
fn a_directory_that_cannot_be_read_does_not_hide_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new("locked");
    let (work, _) = s.two_folders();
    std::fs::create_dir_all(s.root().join("Work/notes")).unwrap();
    std::os::unix::fs::symlink(s.root().join("Personal"), s.root().join("Work/notes/out")).unwrap();
    assert!(s.margin.ask(None, Some(&work)).unwrap_err().contains("link"));
    // The order of a directory listing is not known, so there are many of them.
    let locked: Vec<PathBuf> = (0..12).map(|n| s.root().join(format!("Work/locked{n}"))).collect();
    for dir in &locked {
        std::fs::create_dir(dir).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0)).unwrap();
    }
    let answer = s.margin.ask(None, Some(&work));
    for dir in &locked {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert!(answer.is_err(), "the check for links stopped early and Claude ran");
}

/// A second name for the same bytes. Only the user, or a tool of the user, can make one.
#[test]
fn a_hard_link_to_a_meeting_of_another_folder_stops_the_run() {
    let s = Sandbox::new("hard-link");
    let (work, _) = s.two_folders();
    let home = s.put("Personal/p.md", &meeting("Garden plan", HOME_WORD, "", false));
    std::fs::hard_link(home, s.root().join("Work/copy.md")).unwrap();
    let _ = s.margin.ask(None, Some(&work));
    s.never_saw(WORK, HOME_WORD);
}

// ---------------------------------------------------------------- folders.json

#[test]
fn a_missing_folders_file_opens_nothing() {
    let s = Sandbox::new("missing");
    s.two_folders();
    s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", false));
    let hidden = s.put("Hidden/h.md", &meeting("Hidden plan", LOOSE_WORD, "", false));
    std::fs::remove_file(s.base.join("margin/folders.json")).unwrap();
    let _ = s.margin.ask(None, None);
    let _ = s.margin.try_call("summarize_meeting", json!({ "path": hidden }));
    s.never_saw(DEFAULT, LOOSE_WORD);
    s.never_saw(DEFAULT, WORK_WORD);
}

#[test]
fn a_folders_file_with_folders_is_never_not_started() {
    let s = Sandbox::new("not-started");
    s.two_folders();
    s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", false));
    let store = s.base.join("margin/folders.json");
    let mut value: Value = serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
    value["started"] = json!(false);
    std::fs::write(&store, value.to_string()).unwrap();
    let _ = s.margin.ask(None, None);
    s.never_saw(DEFAULT, WORK_WORD);
}

// ---------------------------------------------------------------- the prompt

/// The documentation of Claude Code: `@path` in a prompt becomes the content of the file, and
/// only a deny rule, the restricted mode or `CLAUDE_CODE_DISABLE_ATTACHMENTS` stops it.
#[test]
fn a_file_that_the_text_of_a_meeting_names_is_not_attached() {
    let s = Sandbox::new("mention");
    s.two_folders();
    let other = s.put("Personal/p.md", &meeting("Garden plan", HOME_WORD, "", false));
    let work = s.put("Work/w.md", &meeting("Work plan", WORK_WORD, &format!("see @{other} and @../Personal/p.md"), false));
    s.margin.ask(Some(&work), None).unwrap();
    let ask = s.calls();
    assert!(ask[0].get("args").contains("--restricted") && ask[0].get("attached").is_empty(), "Ask is held by --restricted");
    s.margin.call("summarize_meeting", json!({ "path": work }));
    s.never_saw(WORK, HOME_WORD);
}

/// Claude gets every earlier turn again with `--resume`, also what it read then.
#[test]
fn a_session_that_read_a_meeting_ends_when_the_meeting_leaves_the_folder() {
    let s = Sandbox::new("resume");
    let (work, _) = s.two_folders();
    s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", false));
    let wrong = s.put("Work/wrong.md", &meeting("Garden plan", HOME_WORD, "", false));
    s.margin.ask(None, Some(&work)).unwrap();
    let first = s.calls().remove(0);
    assert!(first.seen().contains(HOME_WORD));
    s.margin.move_to(&wrong, "hidden");
    s.margin.ask(None, Some(&work)).unwrap();
    let second = s.calls().remove(1);
    assert!(!second.get("args").contains(&format!("--resume\n{}", first.get("session"))), "the old session, with the hidden meeting in it, goes to Claude again");
}

// ---------------------------------------------------------------- time

/// The user moved the meeting while Margin still asked who is signed in.
#[cfg(unix)]
#[test]
fn a_question_that_a_move_stopped_never_gets_to_claude() {
    let s = Sandbox::new("stopped");
    let (_, home) = s.two_folders();
    let path = s.put("Work/w.md", &meeting("Garden plan", HOME_WORD, "", false));
    s.mark("stubborn", Some(""));
    s.mark("slow-auth", Some("700"));
    s.margin.call("chat_send", json!({ "meeting": path, "text": "Hi" }));
    let moved = now();
    s.margin.move_to(&path, &home);
    std::thread::sleep(Duration::from_millis(500));
    let late: Vec<_> = s.calls().iter().filter(|c| c.account() == WORK && c.get("stdin").contains(HOME_WORD)).map(|c| c.got() - moved).collect();
    assert!(late.is_empty(), "the work account got the meeting {late:?} ms after the move began");
}

/// Core sends a long meeting in parts. Margin looks at the account before the first one.
#[test]
fn a_sign_in_that_changes_in_a_long_summary_gets_no_part_of_it() {
    let s = Sandbox::new("parts");
    s.two_folders();
    let path = s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", true));
    s.mark("hold", Some(""));
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.margin.try_call("summarize_meeting", json!({ "path": path })));
        wait_for("the first part", || (!s.calls().is_empty()).then_some(()));
        s.sign_in(".claude-work", HOME);
        s.mark("hold", None);
        let _ = summary.join().unwrap();
    });
    s.never_saw(HOME, WORK_WORD);
}

/// The first folder starts the wall. A summary from before it still has parts to send.
#[test]
fn the_first_folder_stops_a_summary_that_still_sends() {
    let s = Sandbox::new("first-folder");
    let path = s.put("n.md", &meeting("Loose plan", LOOSE_WORD, "", true));
    s.mark("hold", Some(""));
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.margin.try_call("summarize_meeting", json!({ "path": path })));
        wait_for("the first part", || (!s.calls().is_empty()).then_some(()));
        // An answer of "try again when it is done" is fine too.
        let started = s.margin.try_call("create_folder", json!({ "name": "Work", "color": "clay" })).is_ok();
        let at = now();
        s.mark("hold", None);
        let _ = summary.join().unwrap();
        let late = s.calls().iter().filter(|c| c.got() > at && c.seen().contains(LOOSE_WORD)).count();
        assert!(!started || late == 0, "{late} parts of a meeting in Not sorted went to Claude after the wall began");
    });
}

/// Nothing keeps a second Margin from starting with the same data.
#[test]
fn a_move_in_a_second_margin_stops_the_summary_of_the_first() {
    let s = Sandbox::new("two-margins");
    let (_, home) = s.two_folders();
    let path = s.put("Work/w.md", &meeting("Garden plan", HOME_WORD, "", true));
    let second = Margin::start(&s.base);
    s.mark("hold", Some(""));
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.margin.try_call("summarize_meeting", json!({ "path": path })));
        wait_for("the first part", || (!s.calls().is_empty()).then_some(()));
        let report = second.call("move_meetings", json!({ "paths": [path], "to": home }));
        let (moved, at) = (report["moved"] != json!([]), now());
        s.mark("hold", None);
        let _ = summary.join().unwrap();
        let late = s.calls().iter().filter(|c| c.got() > at && c.account() == WORK).count();
        assert!(!moved || late == 0, "{late} parts went to the work account after the meeting was in Personal");
    });
}

/// Many moves while summaries and questions start. A run may have the account of a folder
/// only while the meeting is in that folder.
#[test]
fn no_run_starts_with_the_account_of_a_folder_that_the_meeting_left() {
    let s = Sandbox::new("race");
    let (work, home) = s.two_folders();
    let first = s.put("Work/w.md", &meeting("Plan", "word", "", false));
    let done = AtomicBool::new(false);
    // (from, to, account): the meeting left this folder at `from` and came back at `to`.
    let mut away: Vec<(u128, u128, &str)> = Vec::new();
    std::thread::scope(|t| {
        t.spawn(|| while !done.load(Ordering::SeqCst) { let _ = s.margin.try_call("summarize_meeting", json!({ "path": first })); });
        t.spawn(|| while !done.load(Ordering::SeqCst) { let _ = s.margin.ask(Some(&first), None); });
        let mut path = first.clone();
        for n in 0..40 {
            let (to, left) = if n % 2 == 0 { (&home, WORK) } else { (&work, HOME) };
            // A start takes longer than the 90 ms that this test waited at first: the account
            // is checked again on the way to `claude`. The waits now reach every step of it.
            std::thread::sleep(Duration::from_millis(n * 131 % 900));
            let before = now();
            path = s.margin.move_to(&path, to);
            if let Some(last) = away.last_mut() {
                last.1 = before;
            }
            away.push((now(), u128::MAX, left));
        }
        done.store(true, Ordering::SeqCst);
    });
    let calls = s.calls();
    assert!(calls.len() > 10, "only {} runs", calls.len());
    for call in &calls {
        let (got, account) = (call.got(), call.account());
        assert!(!away.iter().any(|(from, to, a)| *a == account && got > *from && got < *to), "{account} got the prompt while the meeting was in the other folder");
    }
}

#[test]
fn a_rename_or_a_delete_of_the_folder_stops_the_run() {
    let s = Sandbox::new("rename-run");
    let (work, _) = s.two_folders();
    let path = s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", false));
    s.mark("hold", Some(""));
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.margin.try_call("summarize_meeting", json!({ "path": path })));
        wait_for("the first run", || (!s.calls().is_empty()).then_some(()));
        s.margin.call("rename_folder", json!({ "id": work, "name": "Client" }));
        wait_for("the run after the new name", || (s.calls().len() == 2).then_some(()));
        s.margin.call("delete_folder", json!({ "id": work }));
        assert!(summary.join().unwrap().unwrap_err().contains("in no folder"));
        s.mark("hold", None);
        std::thread::sleep(Duration::from_millis(300));
        let calls = s.calls();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|c| c.account() == WORK && !c.dir.join("finished").exists()), "both were stopped");
    });
    assert!(!std::fs::read_to_string(s.root().join("w.md")).unwrap().contains("## Summary"));
}

// ---------------------------------------------------------------- accounts

#[test]
fn two_accounts_that_share_a_config_folder_never_mix() {
    let s = Sandbox::new("one-config");
    let (work, home) = (s.margin.folder("Work"), s.margin.folder("Personal"));
    let paths = [s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", false)), s.put("Personal/p.md", &meeting("Garden plan", HOME_WORD, "", false))];
    s.account(&work, ".claude-work").unwrap();
    s.sign_in(".claude-work", HOME);
    s.account(&home, ".claude-work").unwrap();
    for _ in 0..2 {
        for path in &paths {
            let _ = s.margin.try_call("summarize_meeting", json!({ "path": path }));
            let _ = s.margin.ask(Some(path), None);
        }
        s.sign_in(".claude-work", WORK);
    }
    assert_eq!(s.calls().len(), 4, "each account ran for its own folder only");
    s.never_saw(WORK, HOME_WORD);
    s.never_saw(HOME, WORK_WORD);
}

#[test]
fn a_folder_with_no_claude_gets_no_connection() {
    let s = Sandbox::new("snippet");
    let plain = s.margin.folder("Notes");
    for program in ["desktop", "code"] {
        let answer = s.margin.try_call("connect_claude", json!({ "id": plain, "program": program }));
        assert!(answer.is_err(), "a Claude app gets a folder that has No Claude: {answer:?}");
    }
}
