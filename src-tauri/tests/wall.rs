//! The wall between two Claude accounts (D107), through the real binary: `margin --dev serve`
//! in a sandbox, with a stand-in `claude` that records what it gets and what it could read
//! (tests/fake/claude.rs). Every meeting holds a secret word of its folder. The rule of
//! `Sandbox::check_wall`: a word of one folder never reaches the account of the other, by
//! the prompt, by the arguments or by a file.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const WORK: &str = "maya@example.com";
const HOME: &str = "maya@example.org";
/// The sign-in of `~/.claude`, which every version before folders used.
const DEFAULT: &str = "default@example.net";
const WORK_WORD: &str = "zebrawork";
const HOME_WORD: &str = "otterhome";
const LOOSE_WORD: &str = "lynxloose";

struct Sandbox {
    base: PathBuf,
    port: u16,
    server: Child,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.bin().join("hold"));
        let _ = self.server.kill();
        let _ = self.server.wait();
        std::thread::sleep(Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// One `claude -p` run.
#[derive(Debug)]
struct Call {
    dir: PathBuf,
    account: String,
    args: String,
    cwd: PathBuf,
    env: String,
    stdin: String,
    readable: String,
}

impl Call {
    /// All that this account could learn from the run.
    fn seen(&self) -> String {
        format!("{}\n{}\n{}\n{}", self.stdin, self.args, self.readable, self.cwd.display())
    }
}

fn fake_claude() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fake-claude{}", std::env::consts::EXE_SUFFIX));
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake/claude.rs");
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
        let ok = Command::new(rustc).args(["--edition", "2021", "-o"]).arg(&out).arg(source).status().expect("run rustc");
        assert!(ok.success(), "the fake claude does not compile");
        out
    })
}

/// The port from the first line of the bridge. The rest of its errors is read and dropped, so
/// the pipe never fills.
fn bridge_port(errors: impl std::io::Read + Send + 'static) -> u16 {
    use std::io::BufRead;
    let mut lines = std::io::BufReader::new(errors).lines().map_while(Result::ok);
    let port = lines.by_ref().find_map(|l| l.split("http://127.0.0.1:").nth(1)?.trim().parse().ok()).expect("the bridge did not start");
    std::thread::spawn(move || lines.for_each(drop));
    port
}

fn wait_for<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn meeting(title: &str, word: &str, attendees: &[&str]) -> String {
    let people: String = attendees.iter().map(|a| format!("- {a}\n")).collect();
    let attendees = if people.is_empty() { "attendees: []\n".to_string() } else { format!("attendees:\n{people}") };
    format!("---\ntitle: {title}\ntype: meeting\ndate: 2026-11-10T10:00:00+00:00\nduration: 5m\n{attendees}---\n\n## Notes\n\n- {word} note\n\n## Transcript\n\n[Maya Chen 0:00] we talk about {word}\n[Daniel Okafor 0:09] and we ship on Friday\n")
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        Sandbox::with_env(name, &[])
    }

    fn with_env(name: &str, env: &[(&str, &str)]) -> Sandbox {
        let base = std::env::temp_dir().join(format!("margin-wall-it-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::fs::copy(fake_claude(), home.join(".local/bin").join(format!("claude{}", std::env::consts::EXE_SUFFIX))).unwrap();
        std::fs::create_dir_all(base.join("meetings")).unwrap();
        for (dir, email) in [(".claude", DEFAULT), (".claude-work", WORK), (".claude-home", HOME)] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
            std::fs::write(home.join(dir).join(".claude.json"), "{}").unwrap();
            std::fs::write(home.join(dir).join("who"), format!("{email}\norg-{email}\n")).unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_margin"));
        for (name, _) in std::env::vars().filter(|(k, _)| k.starts_with("CLAUDE") || k.starts_with("ANTHROPIC")) {
            command.env_remove(name);
        }
        let mut server = command
            // The system picks a free port, so two test runs at once cannot clash.
            .args(["--dev", "serve", "0"])
            .env("MARGIN_HOME", base.join("margin"))
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("AppData/Roaming"))
            .env("LOCALAPPDATA", home.join("AppData/Local"))
            // What a terminal can hand down. Both beat the sign-in of a config folder.
            .env("ANTHROPIC_API_KEY", "sk-from-the-shell")
            .env("CLAUDE_CODE_OAUTH_TOKEN", "token-from-the-shell")
            // Only the stand-in is on the PATH. The real `claude` must never start in a test.
            .env("PATH", std::env::join_paths([home.join(".local/bin"), "/usr/bin".into(), "/bin".into()]).unwrap())
            .env("MINUTES_APPLE_FM_HELPER", "/nowhere/apple-fm")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the bridge");
        let port = bridge_port(server.stderr.take().unwrap());
        let sandbox = Sandbox { base, port, server };
        let found = sandbox.call("summary_backends", json!({}))["claude_path"].as_str().map(PathBuf::from).expect("a claude");
        assert!(found.starts_with(&home), "Margin found another claude than the stand-in: {found:?}");
        let mut settings = sandbox.call("boot", json!({}))["settings"].clone();
        settings["output_dir"] = json!(sandbox.root().display().to_string());
        settings["summary_engine"] = json!("claude");
        sandbox.call("save_settings", json!({ "settings": settings }));
        sandbox
    }

    fn root(&self) -> PathBuf {
        self.base.join("meetings")
    }

    fn bin(&self) -> PathBuf {
        self.base.join("home/.local/bin")
    }

    fn config(&self, name: &str) -> String {
        self.base.join("home").join(name).display().to_string()
    }

    fn try_call(&self, cmd: &str, args: Value) -> Result<Value, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).build().into();
        let mut response = agent
            .post(&format!("http://127.0.0.1:{}/invoke", self.port))
            .send(json!({ "cmd": cmd, "args": args }).to_string())
            .map_err(|e| e.to_string())?;
        let body: Value = serde_json::from_str(&response.body_mut().read_to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if body["ok"] == true { Ok(body["value"].clone()) } else { Err(body["error"].as_str().unwrap_or_default().to_string()) }
    }

    fn call(&self, cmd: &str, args: Value) -> Value {
        self.try_call(cmd, args).unwrap_or_else(|e| panic!("{cmd}: {e}"))
    }

    /// Write a meeting file, with the files that belong to it.
    fn add(&self, at: &str, title: &str, word: &str) -> String {
        let path = self.root().join(at);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, meeting(title, word, &[])).unwrap();
        std::fs::write(path.with_extension("wav"), format!("audio {word}")).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        std::fs::write(path.with_file_name(format!(".{name}.pre-resummarize.1784000001.bak")), format!("old {word}")).unwrap();
        path.display().to_string()
    }

    fn folder(&self, name: &str, config: Option<&str>) -> String {
        let id = self.call("create_folder", json!({ "name": name, "color": "clay" }))["id"].as_str().unwrap().to_string();
        if let Some(config) = config {
            self.call("set_folder_claude", json!({ "id": id, "account": { "config_dir": self.config(config) } }));
        }
        id
    }

    /// Work and Personal with one meeting each, and one meeting in no folder.
    fn two_folders(&self) -> (String, String, [String; 3]) {
        let work = self.folder("Work", Some(".claude-work"));
        let home = self.folder("Personal", Some(".claude-home"));
        let files = [self.add("Work/w.md", "Work plan", WORK_WORD), self.add("Personal/p.md", "Garden plan", HOME_WORD), self.add("n.md", "Loose plan", LOOSE_WORD)];
        (work, home, files)
    }

    fn calls(&self) -> Vec<Call> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(self.bin().join("calls")).into_iter().flatten().flatten().map(|e| e.path()).filter(|d| d.join("ready").exists()).collect();
        dirs.sort();
        let read = |d: &Path, f: &str| String::from_utf8_lossy(&std::fs::read(d.join(f)).unwrap()).into_owned();
        dirs.into_iter()
            .map(|d| Call { account: read(&d, "account"), args: read(&d, "args"), cwd: read(&d, "cwd").into(), env: read(&d, "env"), stdin: read(&d, "stdin"), readable: read(&d, "readable"), dir: d })
            .collect()
    }

    fn ask(&self, meeting: Option<&str>, folder: Option<&str>, text: &str) -> Value {
        self.call("chat_send", json!({ "meeting": meeting, "folder": folder, "text": text }));
        let thread = wait_for("the answer", || Some(self.call("chat_thread", json!({ "meeting": meeting, "folder": folder }))).filter(|t| t["running"] == false));
        assert_eq!(thread["messages"].as_array().unwrap().last().unwrap()["error"], Value::Null, "{thread}");
        thread
    }

    /// Every run so far kept to its folder.
    fn check_wall(&self) {
        for call in self.calls() {
            let seen = call.seen();
            assert!(!seen.contains(LOOSE_WORD) && !seen.contains("Loose plan"), "a meeting in no folder reached {}: {}", call.account, call.dir.display());
            let (own, other, title) = match call.account.as_str() {
                WORK => (WORK_WORD, HOME_WORD, "Garden plan"),
                HOME => (HOME_WORD, WORK_WORD, "Work plan"),
                a => panic!("a run with the account {a:?}"),
            };
            assert!(!seen.contains(other) && !seen.contains(title), "{} saw {other}: {}\n{seen}", call.account, call.dir.display());
            assert!(seen.contains(own) || seen.contains("Friday"), "the check looks at the right thing");
            assert!(!call.env.contains("from-the-shell"), "a key of the shell reached claude");
        }
    }

    fn files(&self) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                if e.path().is_dir() { walk(&e.path(), root, out) } else { out.push(e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")) }
            }
        }
        let mut out = Vec::new();
        walk(&self.root(), &self.root(), &mut out);
        out.sort();
        out
    }

    /// A job as core records it: first in the queue, then `end` puts it in the archive.
    fn start_job(&self, id: &str, file: &str, untitled: bool) {
        let jobs = self.base.join("margin/state/jobs");
        std::fs::create_dir_all(jobs.join("archive")).unwrap();
        std::fs::write(jobs.join(format!("{id}.wav")), "x").unwrap();
        if untitled {
            std::fs::write(self.base.join("margin/drafts").join(format!("{id}.untitled")), "").unwrap();
        }
        std::fs::write(jobs.join(format!("{id}.json")), self.job(id, file, "queued").to_string()).unwrap();
        wait_for("the job in the list", || self.call("list_jobs", json!({})).as_array().unwrap().iter().any(|j| j["id"] == id).then_some(()));
        // The watcher polls once a second. It must see the job before it ends.
        std::thread::sleep(Duration::from_millis(1300));
    }

    fn job(&self, id: &str, file: &str, state: &str) -> Value {
        json!({ "id": id, "mode": "meeting", "content_type": "meeting", "title": null, "audio_path": self.base.join("margin/state/jobs").join(format!("{id}.wav")),
            "state": state, "created_at": chrono::Local::now().to_rfc3339(), "output_path": file })
    }

    fn end_job(&self, id: &str, file: &str) {
        let jobs = self.base.join("margin/state/jobs");
        std::fs::write(jobs.join("archive").join(format!("{id}.json")), self.job(id, file, "complete").to_string()).unwrap();
        std::fs::remove_file(jobs.join(format!("{id}.json"))).unwrap();
        wait_for("the watcher", || self.events().iter().any(|e| e["event"] == "meeting-ready" && e["payload"]["job_id"] == id).then_some(()));
    }

    fn events(&self) -> Vec<Value> {
        let mut r = ureq::get(&format!("http://127.0.0.1:{}/events?since=0", self.port)).call().unwrap();
        serde_json::from_str::<Vec<Value>>(&r.body_mut().read_to_string().unwrap()).unwrap()
    }

    fn read(&self, at: &str) -> String {
        // Core locks the file for a moment while it writes it.
        wait_for("the meeting file", || std::fs::read_to_string(self.root().join(at)).ok())
    }

    fn folder_of(&self, title: &str) -> String {
        let list = self.call("list_meetings", json!({}));
        let m = list.as_array().unwrap().iter().find(|m| m["title"] == title).unwrap_or_else(|| panic!("{title} is not in the list"));
        m["folder"].as_str().unwrap().to_string()
    }
}

#[test]
fn without_folders_everything_is_as_before_and_the_first_folder_starts_the_wall() {
    let s = Sandbox::new("upgrade");
    let loose = s.add("n.md", "Loose plan", LOOSE_WORD);
    let sub = s.add("Work/w.md", "Work plan", WORK_WORD);
    s.call("summarize_meeting", json!({ "path": loose }));
    s.ask(None, None, "What is open?");
    s.ask(Some(&sub), None, "What is open?");
    let before = s.calls();
    assert_eq!(before.len(), 3);
    for call in &before {
        assert_eq!(call.account, DEFAULT);
        assert!(call.env.contains("sk-from-the-shell"), "the environment is the one the CLI always had");
        assert!(!call.args.contains("--restricted"), "and so is the command");
    }
    assert_eq!(before[1].cwd.canonicalize().unwrap(), s.root().canonicalize().unwrap());
    assert!(before[1].stdin.contains("Loose plan") && before[1].stdin.contains("Work plan"));
    assert!(s.read("n.md").contains(&format!("Written by {DEFAULT}")));
    assert_eq!(s.call("folders_state", json!({})), json!({ "started": false, "folders": [] }));

    // An answer about all meetings is running. The first folder stops it: it could read on.
    std::fs::write(s.bin().join("hold"), "").unwrap();
    s.call("chat_send", json!({ "text": "Read everything" }));
    let open = wait_for("the open answer", || s.calls().into_iter().nth(3));
    let before = s.calls();

    // The first folder. It takes the subfolder that is there, with no account.
    let id = s.folder("Work", None);
    std::fs::remove_file(s.bin().join("hold")).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!open.dir.join("finished").exists());
    assert_eq!(s.folder_of("Work plan"), id);
    assert_eq!(s.folder_of("Loose plan"), "");
    for path in [&loose, &sub] {
        let error = s.try_call("summarize_meeting", json!({ "path": path })).unwrap_err();
        assert!(error.contains("no Claude account can read it") || error.contains("No Claude account can read “Work”"), "{error}");
        assert!(s.try_call("chat_send", json!({ "meeting": path, "text": "Hi" })).is_err());
    }
    assert!(s.try_call("chat_send", json!({ "text": "Hi" })).unwrap_err().contains("Choose a folder"));
    assert!(s.try_call("connect_claude", json!({ "id": "", "program": "desktop" })).is_err(), "no connection for all meetings");
    assert_eq!(s.calls().len(), before.len(), "no run after the first folder");

    // The last folder goes, and the wall stays: nothing opens again by itself.
    s.call("delete_folder", json!({ "id": id }));
    assert!(s.try_call("summarize_meeting", json!({ "path": loose })).is_err());
    assert_eq!(s.calls().len(), before.len());
}

#[test]
fn each_account_sees_its_own_folder_only() {
    let s = Sandbox::new("cross");
    let (work, home, [w, p, _]) = s.two_folders();
    s.call("summarize_meeting", json!({ "path": w }));
    s.call("summarize_meeting", json!({ "path": p }));
    // Again, with a summary in the file, and at the same time.
    std::thread::scope(|t| {
        t.spawn(|| s.call("summarize_meeting", json!({ "path": w })));
        t.spawn(|| s.call("summarize_meeting", json!({ "path": p })));
    });
    for (path, folder) in [(&w, &work), (&p, &home)] {
        s.ask(Some(path), None, "What did we say?");
        s.ask(Some(path), None, "And then?");
        s.ask(None, Some(folder), "What is open?");
        s.ask(None, Some(folder), "And then?");
    }
    let calls = s.calls();
    assert_eq!(calls.len(), 12);
    s.check_wall();
    assert!(s.read("Work/w.md").contains(&format!("Written by {WORK}")) && s.read("Personal/p.md").contains(&format!("Written by {HOME}")));
    for call in &calls {
        let config = if call.account == WORK { ".claude-work" } else { ".claude-home" };
        assert!(call.env.contains(&format!("CLAUDE_CONFIG_DIR={}\n", s.config(config))));
        let ask = call.args.contains("stream-json");
        let dir = if !ask { s.base.join("margin/state/claude-run") } else { s.root().join(if call.account == WORK { "Work" } else { "Personal" }) };
        assert_eq!(call.cwd.canonicalize().unwrap(), dir.canonicalize().unwrap());
        assert!(!ask || call.args.contains("--restricted") && call.args.contains("dontAsk"));
        assert!(ask || call.args.contains("--tools\n\n"), "a summary has no tools: {}", call.args);
    }
    assert_eq!(calls.iter().filter(|c| c.args.contains("--resume")).count(), 4, "a follow-up goes on in the same folder");
    // The instructions from Settings are all that is beside a summary.
    let left: Vec<_> = std::fs::read_dir(s.base.join("margin/state/claude-run")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, [".minutes"]);
}

#[test]
fn not_sorted_and_hidden_never_start_claude() {
    let s = Sandbox::new("none");
    let (_, _, [w, _, n]) = s.two_folders();
    let hidden = s.call("move_meetings", json!({ "paths": [w], "to": "hidden" }))["moved"][0]["path"].as_str().unwrap().to_string();
    let plain = s.folder("Notes", None);
    let unread = s.add("Notes/x.md", "Notes plan", "word");
    for path in [&n, &hidden, &unread] {
        assert!(s.try_call("summarize_meeting", json!({ "path": path })).is_err());
        assert!(s.try_call("chat_send", json!({ "meeting": path, "text": "Hi" })).is_err());
        let status = s.call("chat_status", json!({ "meeting": path }));
        assert_eq!((&status["ready"], &status["problem"]), (&json!(false), &json!("no-claude")));
    }
    for folder in [json!(plain), json!("hidden"), json!(""), Value::Null] {
        assert!(s.try_call("chat_send", json!({ "folder": folder, "text": "Hi" })).is_err());
    }
    // A meeting that gets ready in Not sorted: no run, and no error message about it.
    let auto = s.add("auto.md", "Auto plan", LOOSE_WORD);
    s.start_job("100", &auto, true);
    s.end_job("100", &auto);
    std::thread::sleep(Duration::from_millis(500));
    assert!(s.calls().is_empty());
    assert!(!s.events().iter().any(|e| e["event"] == "summary-status"));
}

#[test]
fn a_changed_or_missing_sign_in_stops_and_never_falls_back() {
    let s = Sandbox::new("identity");
    let (work, _, [w, ..]) = s.two_folders();
    let who = PathBuf::from(s.config(".claude-work")).join("who");
    let blocked = |part: &str| {
        for error in [
            s.try_call("summarize_meeting", json!({ "path": w })).unwrap_err(),
            s.try_call("chat_send", json!({ "meeting": w, "text": "Hi" })).unwrap_err(),
            s.try_call("chat_send", json!({ "folder": work, "text": "Hi" })).unwrap_err(),
        ] {
            assert!(error.contains(part), "{error}");
        }
        assert!(s.calls().is_empty());
    };
    std::fs::write(&who, format!("{HOME}\norg-{HOME}\n")).unwrap();
    blocked("now signed in as maya@example.org");
    // The same person in another organization is another account.
    std::fs::write(&who, format!("{WORK}\nother-org\n")).unwrap();
    blocked("Choose the account again");
    std::fs::remove_file(&who).unwrap();
    blocked("signed out of maya@example.com");
    std::fs::remove_dir_all(s.config(".claude-work")).unwrap();
    blocked("signed out");
    assert!(s.try_call("set_folder_claude", json!({ "id": work, "account": { "config_dir": s.config(".claude-work") } })).is_err());
    // Back again: it works with no new choice.
    std::fs::create_dir_all(s.config(".claude-work")).unwrap();
    std::fs::write(&who, format!("{WORK}\norg-{WORK}\n")).unwrap();
    s.call("summarize_meeting", json!({ "path": w }));
    s.check_wall();
}

#[test]
fn a_move_stops_the_summary_and_the_new_folder_decides() {
    let s = Sandbox::new("move-run");
    let (_, home, [w, ..]) = s.two_folders();
    // This meeting was put in Work by mistake.
    let wrong = s.add("Work/wrong.md", "Garden walk", HOME_WORD);
    let _ = std::fs::remove_file(&w);
    std::fs::write(s.bin().join("hold"), "").unwrap();
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.try_call("summarize_meeting", json!({ "path": wrong })));
        let first = wait_for("the first run", || s.calls().into_iter().next());
        assert_eq!(first.account, WORK, "it was in Work at that moment");
        // Notes typed during the summary go along.
        s.call("save_notes", json!({ "path": wrong, "notes": "- typed meanwhile" }));
        let report = s.call("move_meetings", json!({ "paths": [wrong], "to": home }));
        assert_eq!(report["failed"], json!([]), "{report}");
        let second = wait_for("the second run", || s.calls().into_iter().nth(1));
        assert_eq!(second.account, HOME);
        std::fs::remove_file(s.bin().join("hold")).unwrap();
        summary.join().unwrap().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(!first.dir.join("finished").exists(), "the first run was stopped");
    });
    let file = s.read("Personal/wrong.md");
    assert!(file.contains(&format!("Written by {HOME}")) && !file.contains(WORK) && file.contains("- typed meanwhile"), "{file}");
    assert!(!s.root().join("Work/wrong.md").exists());
    assert_eq!(s.calls().len(), 2);
}

#[test]
fn a_delete_stops_the_summary_and_takes_the_typed_notes_to_the_trash() {
    let s = Sandbox::new("delete-run");
    let (_, _, [w, ..]) = s.two_folders();
    std::fs::write(s.bin().join("hold"), "").unwrap();
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.try_call("summarize_meeting", json!({ "path": w })));
        let run = wait_for("the run", || s.calls().into_iter().next());
        s.call("save_notes", json!({ "path": w, "notes": "- typed meanwhile" }));
        let started = Instant::now();
        let deleted = s.try_call("trash_meeting", json!({ "path": w }));
        let took = started.elapsed();
        std::fs::remove_file(s.bin().join("hold")).unwrap();
        assert!(deleted.is_ok() && took < Duration::from_secs(15), "{deleted:?} after {took:?}");
        assert_eq!(summary.join().unwrap(), Ok(Value::Null), "the user ended it, so it is no error");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!run.dir.join("finished").exists(), "claude was stopped");
    });
    assert_eq!(s.calls().len(), 1);
    assert!(!Path::new(&w).exists());
    let trashed = std::fs::read_to_string(s.base.join("margin/trash/w.md")).unwrap();
    assert!(trashed.contains("- typed meanwhile"), "{trashed}");
    assert!(s.try_call("save_notes", json!({ "path": w, "notes": "- too late" })).is_err());
}

/// The switch "Show on the home page" (D140) is for the look only.
#[test]
fn the_home_switch_changes_nothing_for_claude() {
    let s = Sandbox::new("home-switch");
    let (work, _, _) = s.two_folders();
    let file = s.base.join("margin/folders.json");
    let saved = || serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap();
    // The file of a version before the switch.
    let mut old = saved();
    for f in old["folders"].as_array_mut().unwrap() {
        f.as_object_mut().unwrap().remove("on_home").unwrap();
    }
    std::fs::write(&file, old.to_string()).unwrap();
    assert!(s.call("folders_state", json!({}))["folders"].as_array().unwrap().iter().all(|f| f["on_home"] == true));
    let set = |on: bool| s.call("set_folder_on_home", json!({ "id": work, "on": on }));
    set(true);
    let mut before = saved();
    set(false);
    assert_eq!(before["folders"][0]["on_home"], true);
    before["folders"][0]["on_home"] = json!(false);
    assert_eq!(saved(), before, "only the switch changed");
    std::thread::sleep(Duration::from_millis(500));
    assert!(s.calls().is_empty(), "no summary starts");
    // The account of the folder still reads it, and no other one does.
    s.ask(None, Some(&work), "What is open?");
    assert_eq!(s.calls().iter().map(|c| c.account.as_str()).collect::<Vec<_>>(), [WORK]);
    s.check_wall();
    assert!(s.try_call("set_folder_on_home", json!({ "id": "gone", "on": false })).is_err());
}

#[test]
fn a_new_account_for_the_folder_stops_the_old_one() {
    let s = Sandbox::new("account-run");
    let (work, _, [w, ..]) = s.two_folders();
    std::fs::write(s.bin().join("hold"), "").unwrap();
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.try_call("summarize_meeting", json!({ "path": w })));
        let first = wait_for("the first run", || s.calls().into_iter().next());
        s.call("set_folder_claude", json!({ "id": work, "account": null }));
        assert!(summary.join().unwrap().unwrap_err().contains("No Claude account can read “Work”"));
        std::fs::remove_file(s.bin().join("hold")).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(!first.dir.join("finished").exists());
    });
    assert!(!s.read("Work/w.md").contains("## Summary"));
}

#[test]
fn an_ask_conversation_never_follows_a_meeting_to_the_other_account() {
    let s = Sandbox::new("ask-move");
    let (_, home, [w, p, _]) = s.two_folders();
    s.ask(Some(&w), None, "firstquestion");
    // The word of the meeting itself is now a word of Personal.
    std::fs::write(&w, meeting("Garden walk", HOME_WORD, &[])).unwrap();
    let moved = s.call("move_meetings", json!({ "paths": [w], "to": home }))["moved"][0]["path"].as_str().unwrap().to_string();
    let thread = s.ask(Some(&moved), None, "secondquestion");
    assert_eq!(thread["messages"].as_array().unwrap().len(), 4, "the user still sees the old turns");
    assert_eq!(thread["fresh_from"], 2);
    s.ask(Some(&moved), None, "thirdquestion");
    let calls = s.calls();
    assert_eq!(calls.iter().map(|c| c.account.as_str()).collect::<Vec<_>>(), [WORK, HOME, HOME]);
    assert!(!calls[1].args.contains("--resume") && calls[2].args.contains("--resume\nsession-002"));
    for call in &calls[1..] {
        assert!(!call.seen().contains("firstquestion") && !call.seen().contains(WORK), "{}", call.seen());
    }
    // The old path still opens it.
    assert_eq!(s.call("read_meeting", json!({ "path": w }))["path"], json!(moved));
    let _ = p;
}

#[test]
fn a_new_meeting_waits_for_its_folder() {
    let s = Sandbox::new("placement");
    let (work, home, _) = s.two_folders();
    s.call("set_folder_rules", json!({ "id": work, "rules": ["@example.com"] }));
    s.call("set_folder_rules", json!({ "id": home, "rules": ["daniel@example.org"] }));
    let write = |name: &str, word: &str, who: &[&str]| {
        let path = s.root().join(name);
        std::fs::write(&path, meeting(name, word, who)).unwrap();
        path.display().to_string()
    };
    // The user picks the folder while core still works. No run starts before the end.
    let chosen = write("chosen.md", HOME_WORD, &["daniel@example.com"]);
    s.start_job("200", &chosen, true);
    let goes_to = |job: &str| s.call("list_jobs", json!({})).as_array().unwrap().iter().find(|j| j["id"] == job).unwrap()["folder"].clone();
    assert_eq!(goes_to("200"), Value::Null, "nobody knows yet");
    let report = s.call("move_meetings", json!({ "paths": [chosen], "to": home }));
    assert_eq!(goes_to("200"), json!(home), "the home page shows it there (D140)");
    assert_eq!((&report["waiting"], &report["moved"]), (&json!(1), &json!([])));
    assert!(s.root().join("chosen.md").exists());
    assert_eq!(s.folder_of("chosen.md"), home, "the list shows the folder that waits");
    assert!(s.try_call("chat_send", json!({ "meeting": chosen, "text": "Hi" })).is_err());
    assert!(s.calls().is_empty());
    s.end_job("200", &chosen);
    let named = wait_for("the title", || Some(s.read("Personal/chosen.md")).filter(|f| f.contains("title: Friday Shipping Plan Review")));
    assert!(named.contains(&format!("Written by {HOME}")), "{named}");
    let calls = s.calls();
    assert_eq!(calls.iter().map(|c| c.account.as_str()).collect::<Vec<_>>(), [HOME, HOME], "the summary and the title");

    // A start by hand never sorts itself, also when one rule matches the people in the file.
    let by_hand = write("by-hand.md", LOOSE_WORD, &["daniel@example.com"]);
    s.start_job("203", &by_hand, false);
    s.end_job("203", &by_hand);
    // After a click on Margin's message, the rules decide by who is invited: one match, then two.
    let clicked = |job: &str, who: &[&str]| {
        let people: Vec<_> = who.iter().map(|email| json!({ "name": "", "email": email })).collect();
        let event = json!({ "title": "Sync", "start": 0, "end": 1800, "people": people, "calendars": [{ "source": "s", "calendar": "0" }] });
        let known = json!({ "seen": { "event": event, "chosen": true, "unsure": false } });
        std::fs::write(s.base.join(format!("margin/drafts/{job}.event")), known.to_string()).unwrap();
    };
    std::fs::write(s.base.join("margin/calendars.json"), json!({ "on": true, "sources": [{ "id": "s", "kind": "link", "provider": "Google", "label": "Team", "on": true, "calendars": [{ "id": "0", "name": "Team", "on": true, "folder": "invites" }] }] }).to_string()).unwrap();
    let ruled = write("ruled.md", WORK_WORD, &["daniel@example.com"]);
    s.start_job("201", &ruled, false);
    clicked("201", &["daniel@example.com"]);
    assert_eq!(goes_to("201"), json!(work), "the event says it before the end");
    s.end_job("201", &ruled);
    wait_for("the summary", || s.read("Work/ruled.md").contains(&format!("Written by {WORK}")).then_some(()));
    let both = write("both.md", LOOSE_WORD, &["daniel@example.com", "daniel@example.org"]);
    s.start_job("202", &both, false);
    clicked("202", &["daniel@example.com", "daniel@example.org"]);
    assert_eq!(goes_to("202"), Value::Null);
    s.end_job("202", &both);
    wait_for("the end of the job", || (!s.base.join("margin/drafts/202.event").exists()).then_some(()));
    std::thread::sleep(Duration::from_millis(500));
    assert!(s.root().join("both.md").exists(), "two folders match: Not sorted");
    assert!(s.root().join("by-hand.md").exists(), "no click: Not sorted");
    assert_eq!(s.calls().len(), 3);
    s.check_wall();
    // The job record follows, so the times and the facts still show, and a retry writes there.
    let record = std::fs::read_to_string(s.base.join("margin/state/jobs/archive/201.json")).unwrap();
    assert!(serde_json::from_str::<Value>(&record).unwrap()["output_path"].as_str().unwrap().contains("Work"));
}

#[test]
fn a_rule_sorts_the_old_meetings_and_undo_puts_them_back() {
    let s = Sandbox::new("sort");
    let work = s.folder("Work", None);
    let home = s.folder("Personal", None);
    for (at, who) in [("a.md", "daniel@example.com"), ("b.md", "sam@example.com"), ("c.md", "sam@example.net"), ("Personal/d.md", "daniel@example.com")] {
        std::fs::write(s.root().join(at), meeting(at, "word", &[who])).unwrap();
    }
    s.call("set_folder_rules", json!({ "id": work, "rules": ["example.com"] }));
    assert!(s.try_call("set_folder_rules", json!({ "id": home, "rules": ["@example.com"] })).unwrap_err().contains("Work"));
    let before = s.files();
    assert_eq!(s.call("folder_matches", json!({ "id": work })), json!(2), "the one in Personal was put there by hand");
    let report = s.call("sort_into_folder", json!({ "id": work }));
    assert_eq!(s.files(), ["Personal/d.md", "Work/a.md", "Work/b.md", "c.md"]);
    let undone = s.call("undo_moves", json!({ "moved": report["moved"] }));
    assert_eq!(undone["failed"], json!([]));
    assert_eq!(s.files(), before);
}

#[test]
fn folders_and_hidden_meetings_keep_every_file() {
    let s = Sandbox::new("files");
    let work = s.folder("Work", Some(".claude-work"));
    let path = s.add("a.md", "Plan", WORK_WORD);
    let names = |dir: &str| [".a.md.pre-resummarize.1784000001.bak", "a.md", "a.wav"].map(|f| format!("{dir}{f}"));
    let move_to = |path: &str, to: &str| {
        let r = s.call("move_meetings", json!({ "paths": [path], "to": to }));
        assert_eq!(r["failed"], json!([]), "{r}");
        r["moved"][0]["path"].as_str().unwrap().to_string()
    };
    let path = move_to(&path, &work);
    assert_eq!(s.files(), names("Work/"));
    let found = |q: &str| s.call("search_meetings", json!({ "query": q }))["hits"].as_array().unwrap().len();
    assert_eq!(found(WORK_WORD), 1);
    let path = move_to(&path, "hidden");
    assert_eq!((s.files(), s.folder_of("Plan").as_str(), found(WORK_WORD)), (names("Hidden/").to_vec(), "hidden", 0));
    let path = move_to(&path, "back");
    assert_eq!((s.files(), s.folder_of("Plan")), (names("Work/").to_vec(), work.clone()));

    // A new name for the folder keeps its account, and the old path keeps working.
    s.call("rename_folder", json!({ "id": work, "name": "Client work" }));
    assert_eq!(s.files(), names("Client work/"));
    s.call("save_notes", json!({ "path": path, "notes": "- late save" }));
    assert!(s.read("Client work/a.md").contains("- late save"));
    s.call("summarize_meeting", json!({ "path": path }));
    assert_eq!(s.calls()[0].account, WORK);
    assert!(s.try_call("create_folder", json!({ "name": "client WORK", "color": "blue" })).is_err());

    // A name that is in use in the target folder.
    s.add("a.md", "Other plan", "word");
    s.call("delete_folder", json!({ "id": work }));
    let files = s.files();
    assert!(files.contains(&"a-2.md".into()) && files.contains(&"a-2.wav".into()) && files.contains(&"a.md".into()), "{files:?}");
    assert!(files.iter().all(|f| !f.contains('/')) && !s.root().join("Client work").exists());
    assert_eq!(s.folder_of("Plan"), "");
}

/// Another program has the audio open, and Windows refuses to move it.
#[cfg(windows)]
#[test]
fn a_move_that_fails_leaves_everything_in_place() {
    use std::os::windows::fs::OpenOptionsExt;
    let s = Sandbox::new("locked");
    let work = s.folder("Work", None);
    let path = s.add("a.md", "Plan", "word");
    let before = s.files();
    let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(s.root().join("a.wav")).unwrap();
    let report = s.call("move_meetings", json!({ "paths": [path], "to": work }));
    assert!(report["failed"][0]["error"].as_str().unwrap().contains("Nothing was moved"), "{report}");
    assert_eq!((s.files(), s.folder_of("Plan").as_str()), (before, ""));
    drop(lock);
    assert_eq!(s.call("move_meetings", json!({ "paths": [path], "to": work }))["failed"], json!([]));
}

#[test]
fn settings_that_cannot_be_read_and_a_reset_open_nothing() {
    let s = Sandbox::new("closed");
    let (_, _, [w, p, _]) = s.two_folders();
    let store = s.base.join("margin/folders.json");
    let good = std::fs::read(&store).unwrap();
    std::fs::write(&store, "{ broken").unwrap();
    for path in [&w, &p] {
        assert!(s.try_call("summarize_meeting", json!({ "path": path })).is_err());
    }
    assert!(s.try_call("chat_send", json!({ "text": "Hi" })).is_err());
    std::fs::write(&store, good).unwrap();

    s.call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } }));
    let state = s.call("folders_state", json!({}));
    assert_eq!(state["started"], true);
    assert_eq!(state["folders"].as_array().unwrap().iter().map(|f| (f["name"].as_str().unwrap(), &f["claude"])).collect::<Vec<_>>(), [("Work", &Value::Null), ("Personal", &Value::Null)]);
    let mut settings = s.call("boot", json!({}))["settings"].clone();
    settings["output_dir"] = json!(s.root().display().to_string());
    settings["summary_engine"] = json!("claude");
    s.call("save_settings", json!({ "settings": settings }));
    assert!(s.try_call("summarize_meeting", json!({ "path": w })).is_err());
    assert!(s.try_call("chat_send", json!({ "text": "Hi" })).is_err());
    assert!(s.calls().is_empty());
}

/// Everything below a folder is in it: in the list, for Ask, for a move and for a delete.
#[test]
fn a_meeting_deep_in_a_folder_belongs_to_the_folder() {
    let s = Sandbox::new("deep");
    let (work, home, _) = s.two_folders();
    let deep = s.add("Work/2025/Q4/d.md", "Deep plan", WORK_WORD);
    assert_eq!(s.folder_of("Deep plan"), work);
    s.ask(Some(&deep), None, "Hi");
    s.ask(None, Some(&work), "Hi");
    assert!(s.calls().iter().all(|c| c.account == WORK && c.seen().contains(WORK_WORD)));
    assert!(s.calls()[1].stdin.contains("Deep plan"), "the list for Claude has it too");
    s.check_wall();
    s.add("Hidden/old/h.md", "Deep hidden", LOOSE_WORD);
    assert_eq!(s.folder_of("Deep hidden"), "hidden");
    // The directory keeps its shape when the folder gets a new name.
    s.call("rename_folder", json!({ "id": work, "name": "Client" }));
    assert!(s.root().join("Client/2025/Q4/d.md").exists());
    assert_eq!(s.call("read_meeting", json!({ "path": deep }))["folder"], json!(work));
    let moved = s.call("move_meetings", json!({ "paths": [deep], "to": home }));
    assert_eq!(moved["failed"], json!([]), "{moved}");
    assert!(s.root().join("Personal/d.md").exists());
    s.add("Client/2025/e.md", "Other deep", WORK_WORD);
    s.call("delete_folder", json!({ "id": work }));
    assert!(s.root().join("e.md").exists() && !s.root().join("Client").exists());
}

/// Ollama has no account. A place that no Claude account may read uses it on this computer
/// only, and with a model that runs here.
#[test]
fn ollama_gets_a_closed_meeting_only_on_this_computer() {
    let s = Sandbox::new("ollama");
    let (_, _, [w, _, n]) = s.two_folders();
    let hidden = s.add("Hidden/h.md", "Hidden plan", LOOSE_WORD);
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let (sent, got) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let answer = if request.url() == "/api/tags" {
                json!({ "models": [{ "name": "llama3.2:latest" }, { "name": "big:120b-cloud" }, { "name": "mine:latest", "remote_host": "https://ollama.com:443" }] })
            } else {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                // The forwarder also asks for the window of the model.
                if request.url() == "/api/generate" {
                    sent.send(body).unwrap();
                }
                json!({ "response": "KEY POINTS:\n- Written here\n\nDECISIONS:\n- Ship\n" })
            };
            let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
        }
    });
    let config = s.base.join("margin/config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    let old_url = text.lines().find(|l| l.starts_with("ollama_url")).unwrap().to_string();
    let old_model = text.lines().find(|l| l.starts_with("ollama_model")).unwrap().to_string();
    let set = |url: &str, model: &str| {
        let new = text.replace("engine = \"agent\"", "engine = \"ollama\"").replace(&old_url, &format!("ollama_url = \"{url}\"")).replace(&old_model, &format!("ollama_model = \"{model}\""));
        std::fs::write(&config, new).unwrap();
    };
    let here = format!("http://127.0.0.1:{port}");
    for (url, model, why) in [(&here, "big:120b-cloud", "cloud model"), (&here, "mine", "cloud model"), (&format!("http://localhost.:{port}"), "llama3.2", "another computer")] {
        set(url, model);
        for path in [&n, &hidden] {
            let error = s.try_call("summarize_meeting", json!({ "path": path })).unwrap_err();
            assert!(error.contains(why), "{model} at {url}: {error}");
        }
    }
    assert!(got.try_recv().is_err(), "Ollama got a closed meeting");
    set(&here, "llama3.2");
    s.call("summarize_meeting", json!({ "path": hidden }));
    assert!(got.recv().unwrap().contains(LOOSE_WORD) && s.read("Hidden/h.md").contains("Written here"));
    // A folder with an account goes out in any case, so the user's Ollama may have it.
    set(&here, "big:120b-cloud");
    s.call("summarize_meeting", json!({ "path": w }));
    assert!(got.recv().unwrap().contains(WORK_WORD));
    // A restricted meeting stays here, also in a folder with an account.
    restrict(&w);
    let error = s.try_call("summarize_meeting", json!({ "path": w })).unwrap_err();
    assert!(error.contains("cloud model") && error.contains("restricted"), "{error}");
    assert!(got.try_recv().is_err());
    set(&here, "llama3.2");
    s.call("summarize_meeting", json!({ "path": w }));
    assert!(got.recv().unwrap().contains(WORK_WORD));
    assert!(s.calls().is_empty(), "no claude");
}

/// Core drops the reason of a failed summary, so it must come from the forwarder (D230).
#[test]
fn the_message_says_if_ollama_was_too_slow_or_had_an_error() {
    let s = Sandbox::with_env("ollama-slow", &[("MARGIN_OLLAMA_PART_MS", "1500")]);
    let meeting = s.add("m.md", "Plan", LOOSE_WORD);
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", server.server_addr().to_ip().unwrap().port());
    let config = s.base.join("margin/config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    let lines = text.lines().map(|line| match line.split(" =").next() {
        Some("engine") if line.contains("agent") => "engine = \"ollama\"".into(),
        Some("ollama_url") => format!("ollama_url = \"{url}\""),
        Some("ollama_model") => "ollama_model = \"llama3.2\"".into(),
        _ => line.to_string(),
    });
    std::fs::write(&config, lines.collect::<Vec<_>>().join("\n")).unwrap();
    let broken = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let now_broken = broken.clone();
    std::thread::spawn(move || {
        let mut never_answered = Vec::new();
        for request in server.incoming_requests() {
            let (status, answer) = match request.url() {
                "/api/tags" => (200, json!({ "models": [{ "name": "llama3.2:latest" }] })),
                "/api/generate" if now_broken.load(std::sync::atomic::Ordering::SeqCst) => (500, json!({ "error": "timed out waiting for llama runner to start" })),
                "/api/generate" => {
                    never_answered.push(request);
                    continue;
                }
                _ => (200, json!({})),
            };
            let _ = request.respond(tiny_http::Response::from_string(answer.to_string()).with_status_code(status));
        }
    });
    let before = s.read("m.md");
    let slow = s.try_call("summarize_meeting", json!({ "path": meeting })).unwrap_err();
    assert!(slow.contains("Ollama didn't finish the summary") && slow.contains("up to 10 minutes") && slow.contains("HTTP 504"), "{slow}");
    broken.store(true, std::sync::atomic::Ordering::SeqCst);
    let error = s.try_call("summarize_meeting", json!({ "path": meeting })).unwrap_err();
    assert!(error.contains("Ollama couldn't write the summary") && error.contains("HTTP 500: timed out waiting for llama runner"), "{error}");
    assert_eq!(s.read("m.md"), before);
}

/// The relay stands between core and `claude`: it checks the account for each part, and it
/// uses its own arguments.
#[test]
fn every_part_of_a_long_summary_is_checked() {
    let s = Sandbox::new("parts");
    let (_, _, [w, ..]) = s.two_folders();
    let line = format!("[Maya Chen 0:00] we talk about {WORK_WORD} @/etc/passwd\n");
    let long = s.read("Work/w.md") + &line.repeat(220_000 / line.len());
    std::fs::write(&w, long).unwrap();
    s.call("summarize_meeting", json!({ "path": w }));
    let calls = s.calls();
    assert!(calls.len() >= 3, "{} parts", calls.len());
    for call in &calls {
        assert_eq!(call.account, WORK);
        assert!(call.args.contains("--restricted") && call.args.contains("--safe-mode") && call.args.contains("--tools\n\n"));
        for mode in ["CLAUDE_CODE_RESTRICTED=1", "CLAUDE_CODE_SAFE_MODE=1", "CLAUDE_CODE_DISABLE_ATTACHMENTS=1"] {
            assert!(call.env.contains(mode), "{mode}");
        }
        assert!(!call.stdin.contains("@/etc") && !call.env.contains("MARGIN_RELAY"));
    }
    s.check_wall();
    let left: Vec<_> = std::fs::read_dir(s.base.join("margin/state/claude-relay")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 1, "only the script stays: {left:?}");
}

/// A CLI from before the restricted mode would ignore the variables that hold the run.
#[test]
fn an_old_claude_does_not_run_behind_the_wall() {
    let s = Sandbox::new("old-cli");
    let (work, _, [w, ..]) = s.two_folders();
    std::fs::write(s.bin().join("old"), "").unwrap();
    // The answer of `--help` is kept until the program changes.
    let program = s.bin().join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    std::fs::File::options().write(true).open(&program).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
    for error in [
        s.try_call("summarize_meeting", json!({ "path": w })).unwrap_err(),
        s.try_call("chat_send", json!({ "folder": work, "text": "Hi" })).unwrap_err(),
        s.try_call("set_folder_claude", json!({ "id": work, "account": { "config_dir": s.config(".claude-work") } })).unwrap_err(),
    ] {
        assert!(error.contains("claude update"), "{error}");
    }
    assert!(s.calls().is_empty());
}

/// The list in Settings: each config folder with the email that the CLI reports.
#[test]
fn the_accounts_are_listed_by_their_email() {
    let s = Sandbox::new("accounts");
    std::fs::remove_file(PathBuf::from(s.config(".claude-home")).join("who")).unwrap();
    let list = s.call("claude_accounts", json!({}));
    let found: Vec<_> = list["accounts"].as_array().unwrap().iter().map(|a| (a["email"].as_str(), a["state"].as_str().unwrap())).collect();
    assert_eq!(found, [(Some(DEFAULT), "ok"), (None, "signed-out"), (Some(WORK), "ok")]);
    assert!(list["add"].as_str().unwrap().contains(".claude-2"));
    assert!(s.calls().is_empty());
}

/// A call as core writes it, with a name in `speaker_map` that the transcript does not have.
fn call_file(title: &str, word: &str, person: &str) -> String {
    format!(
        "---\ntitle: {title}\ntype: meeting\ndate: 2026-11-10T10:00:00+00:00\nduration: 5m\nattendees:\n- Maya Chen\n- '{person}'\nspeaker_map:\n- speaker_label: SPEAKER_2\n  name: '{person}'\n  confidence: high\n  source: manual\n---\n\n## Transcript\n\n[SPEAKER_0 0:00] [MICROPHONE] we talk about {word}\n[SPEAKER_2 0:05] [SYSTEM] and we ship on Friday\n[SYSTEM 0:09] that is right\n"
    )
}

/// Ask gives Claude the names that the page shows (D106). They come from the file of the one
/// meeting, also when a meeting of the other folder has the same labels.
#[test]
fn the_names_that_ask_sends_are_of_the_one_meeting() {
    let s = Sandbox::new("names");
    let (_, home, [w, p, n]) = s.two_folders();
    std::fs::write(&w, call_file("Work plan", WORK_WORD, "Daniel Okafor")).unwrap();
    // A name can hold a path. It goes through the same guard as the text of the meeting.
    std::fs::write(&p, call_file("Garden plan", HOME_WORD, &format!("@/etc/{HOME_WORD}"))).unwrap();
    std::fs::write(&n, call_file("Loose plan", LOOSE_WORD, &format!("Sam {LOOSE_WORD}"))).unwrap();
    s.ask(Some(&w), None, "Who said what?");
    s.ask(Some(&p), None, "Who said what?");
    s.ask(None, Some(&home), "Who said what?");
    let calls = s.calls();
    assert!(calls[0].stdin.contains("- You = SPEAKER_0\n- Daniel Okafor = SPEAKER_2, SYSTEM\n"), "{}", calls[0].stdin);
    assert!(calls[1].stdin.contains(&format!("- @ /etc/{HOME_WORD} = SPEAKER_2, SYSTEM\n")), "{}", calls[1].stdin);
    assert!(!calls[1].stdin.contains("@/etc") && !calls[1].stdin.contains("Daniel Okafor"));
    assert!(!calls[2].stdin.contains("The app shows these names"), "a question about a folder has no names");
    s.check_wall();
}

/// The search is for the user, so it looks in every folder but Hidden. A correction of a typo
/// must not show a word that only a hidden meeting has. Nothing of it goes to Claude.
#[test]
fn a_search_and_its_correction_leave_hidden_meetings_out() {
    let s = Sandbox::new("search");
    s.two_folders();
    std::fs::write(s.root().join("Personal/p.md"), meeting("Garden plan", HOME_WORD, &["Daniel Okafor"])).unwrap();
    s.add("Hidden/h.md", "Quokkaplan", "wombatword");
    std::fs::write(s.root().join("Hidden/h.md"), meeting("Quokkaplan", "wombatword", &["Numbatname"])).unwrap();
    let search = |q: &str| {
        let r = s.call("search_meetings", json!({ "query": q }));
        let found: Vec<String> = r["hits"].as_array().unwrap().iter().map(|h| Path::new(h["path"].as_str().unwrap()).file_name().unwrap().to_string_lossy().into_owned()).collect();
        (found, r["corrected"].as_str().map(String::from))
    };
    assert_eq!(search("friday").0.len(), 3, "every folder, and Not sorted");
    assert_eq!(search("okafor garden"), (vec!["p.md".into()], None), "the words of a title and of a person");
    assert_eq!(search("zebrawrok"), (vec!["w.md".into()], Some(WORK_WORD.into())), "a correction in a folder");
    for hidden in ["wombatword", "wombatwrod", "quokkaplan", "quokkapaln", "numbatname", "numbatnmae"] {
        assert_eq!(search(hidden), (vec![], None), "{hidden}");
    }
    assert!(s.calls().is_empty());
}

/// The wiki is one wiki for all meetings. A merge reads every meeting of a person, so with
/// folders it would put Work, Personal and Hidden on one page (D214).
#[test]
fn review_and_merge_do_nothing_once_there_are_folders() {
    let s = Sandbox::new("review");
    let wiki = s.base.join("wiki");
    let mut settings = s.call("boot", json!({}))["settings"].clone();
    settings["knowledge_enabled"] = json!(true);
    settings["knowledge_path"] = json!(wiki.display().to_string());
    s.call("save_settings", json!({ "settings": settings }));
    for (at, person) in [("a.md", "Daniel Okafor"), ("b.md", "Danielokafor")] {
        std::fs::write(s.root().join(at), meeting("Plan", LOOSE_WORD, &[person])).unwrap();
    }
    let open = s.call("knowledge_review", json!({}));
    assert_eq!((open["people"].as_array().unwrap().len(), &open["folders"]), (1, &json!(false)), "one wiki, one group to review: {open}");
    s.call("knowledge_merge", json!({ "from": "Danielokafor", "into": "Daniel Okafor" }));
    let kept = || std::fs::read_to_string(s.base.join("margin/state/knowledge-review.json")).unwrap().to_lowercase();
    assert!(kept().contains("okafor"));

    s.two_folders();
    for (at, person) in [("Work/w.md", "Maya Numbat"), ("Personal/p.md", "Mayanumbat"), ("Hidden/h.md", "Maya Num Bat")] {
        std::fs::create_dir_all(s.root().join(at).parent().unwrap()).unwrap();
        std::fs::write(s.root().join(at), meeting("Plan", LOOSE_WORD, &[person])).unwrap();
    }
    assert_eq!(s.call("knowledge_review", json!({})), json!({ "facts": [], "people": [], "folders": true }));
    let merged = s.try_call("knowledge_merge", json!({ "from": "Mayanumbat", "into": "Maya Numbat" }));
    assert!(merged.as_ref().is_err_and(|e| e.contains("wiki is off")), "{merged:?}");
    let decided = s.try_call("knowledge_decide", json!({ "id": "any", "accept": true, "text": "x" }));
    assert!(decided.as_ref().is_err_and(|e| e.contains("wiki is off")), "{decided:?}");
    assert!(!kept().contains("numbat"), "{}", kept());
}

/// Core's update of the wiki takes out the facts of each meeting whose file changed, so it must
/// also read those meetings again (UPSTREAM-PATCHES #68).
#[test]
fn an_edited_meeting_keeps_its_facts_in_the_wiki() {
    let s = Sandbox::new("wiki-edit");
    let wiki = s.base.join("wiki");
    let mut settings = s.call("boot", json!({}))["settings"].clone();
    settings["knowledge_enabled"] = json!(true);
    settings["knowledge_path"] = json!(wiki.display().to_string());
    s.call("save_settings", json!({ "settings": settings }));
    let with_task = |person: &str, task: &str| {
        meeting("Plan", LOOSE_WORD, &[person]).replacen("---\n\n", &format!("action_items:\n- assignee: {person}\n  task: {task}\n  status: open\n---\n\n"), 1)
    };
    let edited = s.root().join("a.md");
    std::fs::write(&edited, with_task("Danielokafor", "Send the deck")).unwrap();
    std::fs::write(s.root().join("b.md"), with_task("Mayanumbat", "Book the room")).unwrap();
    std::fs::write(s.root().join("c.md"), with_task("Leo Quokka", "Call the bank")).unwrap();
    s.call("knowledge_merge", json!({ "from": "Danielokafor", "into": "Daniel Okafor" }));
    let page = |slug: &str| std::fs::read_to_string(wiki.join(format!("people/{slug}.md"))).unwrap_or_default();
    assert!(page("daniel-okafor").contains("Send the deck"));

    std::fs::write(&edited, with_task("Danielokafor", "Send the budget")).unwrap();
    s.call("knowledge_merge", json!({ "from": "Mayanumbat", "into": "Maya Numbat" }));
    assert!(page("maya-numbat").contains("Book the room"));
    let daniel = page("daniel-okafor");
    assert!(daniel.contains("Send the budget") && !daniel.contains("Send the deck"), "{daniel}");
    assert!(!page("leo-quokka").contains("Call the bank"), "a meeting that is not in the wiki stays out");

    for (edit, into) in [("a typed note", "Maya One"), ("another title", "Maya Two")] {
        match edit {
            "a typed note" => s.call("save_notes", json!({ "path": edited, "notes": "- typed later" })),
            _ => s.call("set_meeting_title", json!({ "path": edited, "title": "Budget plan" })),
        };
        s.call("knowledge_merge", json!({ "from": "Mayanumbat", "into": into }));
        assert!(page("daniel-okafor").contains("Send the budget"), "{edit}: {}", page("daniel-okafor"));
    }

    // Another program has the file for a moment, for example a sync.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let readable = |mode| std::fs::set_permissions(&edited, std::fs::Permissions::from_mode(mode)).unwrap();
        readable(0o000);
        s.call("knowledge_merge", json!({ "from": "Mayanumbat", "into": "Maya Num" }));
        readable(0o600);
        s.call("knowledge_merge", json!({ "from": "Mayanumbat", "into": "Maya Numb" }));
        assert!(page("daniel-okafor").contains("Send the budget"), "{}", page("daniel-okafor"));
    }

    std::fs::remove_file(&edited).unwrap();
    s.call("knowledge_merge", json!({ "from": "Mayanumbat", "into": "Maya N" }));
    assert!(!page("daniel-okafor").contains("Send the budget"), "a deleted meeting leaves the wiki");
}

/// The same for a new meeting: its update of the wiki also reads the meeting that changed.
#[test]
fn a_new_meeting_leaves_the_facts_of_an_edited_one_in_the_wiki() {
    let s = queue_sandbox("wiki-new");
    let wiki = s.base.join("wiki");
    s.set("knowledge_path", json!(wiki.display().to_string()));
    s.set("knowledge_enabled", json!(true));
    // Without a summary the meeting goes in as it is, so its own action items reach the wiki.
    std::fs::write(s.bin().join("fail"), "").unwrap();
    let ready = |id: &str, person: &str, task: &str| {
        let path = s.root().join(format!("{id}.md"));
        let text = meeting("Plan", LOOSE_WORD, &[person]).replacen("---\n\n", &format!("action_items:\n- assignee: {person}\n  task: {task}\n  status: open\n---\n\n"), 1);
        std::fs::write(&path, text).unwrap();
        let path = path.display().to_string();
        s.start_job(id, &path, false);
        s.end_job(id, &path);
        path
    };
    let page = |slug: &str| std::fs::read_to_string(wiki.join(format!("people/{slug}.md"))).unwrap_or_default();
    let has = |slug: &str, task: &str| wait_for(task, || page(slug).contains(task).then_some(()));
    let first = ready("j1", "Daniel Okafor", "Send the deck");
    has("daniel-okafor", "Send the deck");
    // Core writes the page before it records the file, and an edit in between is no later edit.
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    s.call("save_notes", json!({ "path": first, "notes": "- typed later" }));
    assert!(s.read("j1.md").contains("- typed later"));
    ready("j2", "Maya Numbat", "Book the room");
    has("maya-numbat", "Book the room");
    has("daniel-okafor", "Send the deck");
}

/// The pictures of the screen are in Margin's own folder, and the meeting names them (D222). The
/// list of summaries to try again has the path of the meeting, so it follows a move, and a
/// meeting in the Trash leaves both.
#[test]
fn the_pictures_and_the_tries_of_a_meeting_go_with_it_to_the_trash() {
    let s = Sandbox::new("screens");
    let (_, _, [w, ..]) = s.two_folders();
    let pictures = s.base.join("margin/audio/screens/job-1");
    std::fs::create_dir_all(&pictures).unwrap();
    std::fs::write(pictures.join("103215.png"), b"png").unwrap();
    std::fs::write(pictures.join("screens.md"), "### 10:32:15 · zoom.us\n\n![Screen at 10:32](103215.png)\n\n> Q4 plan").unwrap();
    let text = s.read("Work/w.md").replacen("type: meeting\n", "type: meeting\nlocal_screens: \"job-1\"\n", 1);
    std::fs::write(&w, text).unwrap();
    let queue = s.base.join("margin/state/summary-queue.json");
    std::fs::write(&queue, json!({ &w: { "attempts": 1, "last_try": 5, "last_error": "x" } }).to_string()).unwrap();
    let tries = || std::fs::read_to_string(&queue).unwrap();

    let shown = s.call("read_meeting", json!({ "path": &w }));
    assert!(shown["screens"]["text"].as_str().unwrap().ends_with("> Q4 plan"), "{shown}");
    assert!(!shown["sections"].to_string().contains("Q4 plan"));

    let hidden = s.call("move_meetings", json!({ "paths": [&w], "to": "hidden" }))["moved"][0]["path"].clone();
    assert!(tries().contains("Hidden") && !tries().contains("Work"), "{}", tries());
    assert!(pictures.join("103215.png").is_file(), "a move leaves them out of the meetings folder");

    s.call("trash_meeting", json!({ "path": hidden }));
    assert!(!pictures.exists());
    assert!(!tries().contains("w.md"), "{}", tries());
}

/// A failure or a crash leaves the pictures of a finished job in the drafts folder. And a
/// recording that is too short has no meeting for them.
#[test]
fn pictures_reach_their_meeting_later_or_go() {
    let s = queue_sandbox("pictures-later");
    s.set("summary_engine", json!("none"));
    let drafts = s.base.join("margin/drafts");
    let path = s.add_unsummarized("w.md", "Work plan", WORK_WORD);
    s.start_job("j1", &path, false);
    s.end_job("j1", &path);
    let waiting = drafts.join("screens-20261228-100000");
    std::fs::create_dir_all(&waiting).unwrap();
    std::fs::write(waiting.join("100001.png"), b"png").unwrap();
    let snap = json!({ "at": chrono::Local::now(), "at_secs": 1, "file": "100001.png", "app": "", "title": "", "text": "" });
    std::fs::write(drafts.join("j1.capture.json"), json!({ "holds": [], "screens_dir": waiting, "snaps": [snap] }).to_string()).unwrap();
    wait_for("the pictures", || (s.read("w.md").contains("local_screens: \"j1\"") && !waiting.exists()).then_some(()));
    assert!(s.base.join("margin/audio/screens/j1/100001.png").is_file());

    std::fs::write(s.base.join("capture.wav"), b"").unwrap();
    // The folder has the second of the start in its name.
    let now = chrono::Local::now();
    let folders: Vec<PathBuf> = (0..5).map(|n| drafts.join(format!("screens-{}", (now + chrono::Duration::seconds(n)).format("%Y%m%d-%H%M%S")))).collect();
    folders.iter().for_each(|dir| std::fs::create_dir_all(dir).unwrap());
    s.call("start_recording", json!({ "kind": "in-person", "title": "Standup" }));
    let error = s.try_call("stop_recording", json!({ "notes": "", "title": "" })).unwrap_err();
    assert!(error.contains("too short") || error.contains("Recording failed"), "{error}");
    assert_eq!(folders.iter().filter(|dir| dir.exists()).count(), folders.len() - 1, "only its own pictures go");
}

/// A queue that fails leaves the audio for the start page, so the pictures wait for the meeting
/// that the user makes from it.
#[test]
fn the_pictures_of_a_recording_that_was_not_queued_wait_for_its_meeting() {
    let s = queue_sandbox("pictures-not-queued");
    let drafts = s.base.join("margin/drafts");
    let now = chrono::Local::now();
    let folders: Vec<PathBuf> = (0..5).map(|n| drafts.join(format!("screens-{}", (now + chrono::Duration::seconds(n)).format("%Y%m%d-%H%M%S")))).collect();
    for dir in &folders {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("100001.png"), b"png").unwrap();
    }
    s.call("start_recording", json!({ "kind": "in-person", "title": "Standup" }));
    let snap = json!({ "at": now, "at_secs": 1, "file": "100001.png", "app": "", "title": "", "text": "" });
    std::fs::write(drafts.join("current.capture.json"), json!({ "holds": [], "screens_dir": folders[0], "snaps": [snap] }).to_string()).unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    let jobs = s.base.join("margin/state/jobs");
    let _ = std::fs::remove_dir_all(&jobs);
    std::fs::write(&jobs, "in the way").unwrap();
    let error = s.try_call("stop_recording", json!({ "notes": "", "title": "" })).unwrap_err();
    assert!(error.contains("The audio is safe"), "{error}");
    assert!(folders.iter().all(|dir| dir.join("100001.png").is_file()), "the pictures stay");

    std::fs::remove_file(&jobs).unwrap();
    let audio = s.call("home_notes", json!({}))["audio"][0]["path"].as_str().unwrap().to_string();
    let job = s.call("kept_audio_to_meeting", json!({ "path": audio }))["job_id"].as_str().unwrap().to_string();
    let log: Value = serde_json::from_slice(&std::fs::read(drafts.join(format!("{job}.capture.json"))).unwrap()).unwrap();
    assert_eq!(log["screens_dir"], json!(folders[0]));
    assert!(!drafts.join("current.capture.json").exists());
}

/// The log of a recording is on disk before the queue takes the audio, and it stays with a side
/// that has sound when the mix has none.
#[test]
fn the_holds_and_the_audio_of_a_recording_that_failed_stay_together() {
    let s = queue_sandbox("log-not-queued");
    let state = s.base.join("margin/state");
    let hold_and_stop = |recorded_ms, before_stop: &dyn Fn()| {
        s.call("start_recording", json!({ "kind": "in-person", "title": "Standup" }));
        std::thread::sleep(Duration::from_millis(recorded_ms));
        s.call("hold_recording", json!({ "held": true }));
        before_stop();
        s.try_call("stop_recording", json!({ "notes": "", "title": "" })).unwrap_err()
    };
    let kept_with_its_hold = |end: &str| {
        let audio = PathBuf::from(s.call("home_notes", json!({}))["audio"][0]["path"].as_str().unwrap());
        assert!(audio.is_file() && audio.display().to_string().ends_with(end), "{audio:?}");
        let log = s.base.join(format!("margin/drafts/{}.capture.json", audio.file_stem().unwrap().to_str().unwrap()));
        let log: Value = serde_json::from_slice(&std::fs::read(log).unwrap()).unwrap();
        assert_eq!(log["holds"].as_array().unwrap().len(), 1, "{log}");
    };

    let error = hold_and_stop(2000, &|| {
        let _ = std::fs::remove_dir_all(state.join("jobs"));
        std::fs::write(state.join("jobs"), "in the way").unwrap();
    });
    assert!(error.contains("The audio is safe"), "{error}");
    std::fs::remove_file(state.join("jobs")).unwrap();
    kept_with_its_hold("-interrupted.wav");

    let error = hold_and_stop(0, &|| std::fs::write(state.join("current.voice.wav"), vec![1; 64_000]).unwrap());
    assert!(error.contains("The audio is safe"), "{error}");
    kept_with_its_hold("-interrupted.voice.wav");
}

/// Core's job record keeps the calendar event of a recording (D105). It is in Margin's own
/// folder, which no run can read, and a folder cannot be that place.
#[test]
fn the_event_in_a_job_record_never_reaches_claude() {
    let s = Sandbox::new("event");
    let (work, home, _) = s.two_folders();
    s.call("set_folder_rules", json!({ "id": work, "rules": ["@example.com"] }));
    let file = s.root().join("invited.md");
    std::fs::write(&file, meeting("Garden walk", HOME_WORD, &["daniel@example.com"])).unwrap();
    let file = file.display().to_string();
    s.start_job("300", &file, false);
    // The rule was wrong, and the user says so before any run.
    s.call("move_meetings", json!({ "paths": [file], "to": home }));
    s.end_job("300", &file);
    wait_for("the summary", || s.read("Personal/invited.md").contains(&format!("Written by {HOME}")).then_some(()));
    let record = s.base.join("margin/state/jobs/archive/300.json");
    let mut job: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    job["calendar_event"] = json!({ "title": format!("Garden {HOME_WORD}"), "start": "2026-11-10 10:00", "minutes_until": 0, "attendees": [format!("{HOME_WORD}@example.com")] });
    std::fs::write(&record, job.to_string()).unwrap();
    s.ask(None, Some(&work), "Who was invited?");
    s.call("summarize_meeting", json!({ "path": s.root().join("Work/w.md") }));
    assert_eq!(s.calls().iter().filter(|c| c.account == WORK).count(), 2);
    s.check_wall();

    // The meetings folder is above Margin's own folder. That one cannot become a folder.
    let mut settings = s.call("boot", json!({}))["settings"].clone();
    settings["output_dir"] = json!(s.base.display().to_string());
    s.call("save_settings", json!({ "settings": settings }));
    let error = s.try_call("create_folder", json!({ "name": "margin", "color": "blue" })).unwrap_err();
    assert!(error.contains("its own files"), "{error}");
}

/// A Note is core's memo type, in `memos` (D108). The place is not a folder of the user, and
/// a Note goes in and out of a folder as a meeting does.
#[test]
fn a_note_is_not_sorted_until_it_is_in_a_folder() {
    let s = Sandbox::new("memo");
    let (work, ..) = s.two_folders();
    let note = s.add("memos/idea.md", "Idea", WORK_WORD);
    std::fs::write(&note, meeting("Idea", WORK_WORD, &[]).replace("type: meeting", "type: memo")).unwrap();
    assert_eq!(s.folder_of("Idea"), "");
    assert!(s.try_call("chat_send", json!({ "meeting": note, "text": "Hi" })).unwrap_err().contains("in no folder"));
    assert!(s.try_call("create_folder", json!({ "name": "Memos", "color": "blue" })).is_err());
    assert_eq!(s.call("folders_state", json!({}))["folders"].as_array().unwrap().len(), 2);
    // A job with no invite ends: no rule places it, so no account gets it.
    s.call("set_folder_rules", json!({ "id": work, "rules": ["@example.com"] }));
    s.start_job("400", &note, false);
    s.end_job("400", &note);
    std::thread::sleep(Duration::from_millis(500));
    assert!(Path::new(&note).exists() && s.calls().is_empty());
    let moved = s.call("move_meetings", json!({ "paths": [note], "to": work }))["moved"][0]["path"].as_str().unwrap().to_string();
    assert_eq!(s.folder_of("Idea"), work);
    s.ask(Some(&moved), None, "Hi");
    assert_eq!(s.calls()[0].account, WORK);
    s.check_wall();
}

/// Mark the meeting as the user would, in the frontmatter.
fn restrict(path: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    std::fs::write(path, text.replacen("type: meeting", "type: meeting\nsensitivity: restricted", 1)).unwrap();
}

/// `sensitivity: restricted` keeps a meeting from Claude, with folders and without: for its
/// summary, its title, a question about it, and a question about the meetings beside it.
#[test]
fn a_restricted_meeting_never_reaches_claude() {
    let s = Sandbox::new("restricted");
    let refused = |cmd: &str, args: Value| {
        let error = s.try_call(cmd, args).unwrap_err();
        assert!(error.contains("sensitivity: restricted"), "{error}");
    };
    let loose = s.add("n.md", "Loose plan", LOOSE_WORD);
    let open = s.add("o.md", "Open plan", "word");
    restrict(&loose);
    refused("summarize_meeting", json!({ "path": loose }));
    for about in [json!({ "meeting": loose, "text": "Hi" }), json!({ "meeting": open, "text": "Hi" }), json!({ "text": "Hi" })] {
        refused("chat_send", about);
    }
    assert_eq!(s.call("chat_status", json!({ "meeting": loose }))["problem"], "no-claude");
    // A summary has no tools, so the other meeting still gets one.
    s.call("summarize_meeting", json!({ "path": open }));
    assert_eq!(s.calls().len(), 1);
    assert!(!s.calls()[0].seen().contains(LOOSE_WORD));

    let (work, home, [w, ..]) = s.two_folders();
    restrict(&w);
    refused("summarize_meeting", json!({ "path": w }));
    refused("chat_send", json!({ "meeting": w, "text": "Hi" }));
    refused("chat_send", json!({ "folder": work, "text": "Hi" }));
    s.ask(None, Some(&home), "What is open?");
    // The automatic summary and title say nothing: the user chose this.
    s.start_job("500", &w, true);
    s.end_job("500", &w);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!s.events().iter().any(|e| e["event"] == "summary-status" && e["payload"]["error"].is_string()));
    assert_eq!(s.calls().len(), 2);
    assert!(s.calls().iter().all(|c| !c.seen().contains(WORK_WORD)));
    // With no mark, everything is as before.
    std::fs::write(&w, meeting("Work plan", WORK_WORD, &[])).unwrap();
    // An old copy with the mark does not count while its meeting is there. Alone, it does.
    let marked = meeting("Work plan", WORK_WORD, &[]).replacen("type: meeting", "type: meeting\nsensitivity: restricted", 1);
    std::fs::write(s.root().join("Work/.w.md.pre-resummarize.1784000001.bak"), &marked).unwrap();
    s.ask(None, Some(&work), "What is open?");
    assert_eq!(s.calls().last().unwrap().account, WORK);
    let alone = s.root().join("Work/.gone.md.pre-resummarize.1784000001.bak");
    std::fs::write(&alone, &marked).unwrap();
    refused("chat_send", json!({ "folder": work, "text": "Hi" }));
    std::fs::remove_file(alone).unwrap();
    std::fs::write(s.root().join("Work/UPPER.MD"), &marked).unwrap();
    refused("chat_send", json!({ "folder": work, "text": "Hi" }));
}

/// A bridge that looks into the summary queue five times a second.
fn queue_sandbox(name: &str) -> Sandbox {
    let wav = std::env::temp_dir().join(format!("margin-wall-it-{name}-{}.wav", std::process::id()));
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut writer = hound::WavWriter::create(&wav, spec).unwrap();
    (0..16_000 * 60).for_each(|_| writer.write_sample(0i16).unwrap());
    writer.finalize().unwrap();
    let sandbox = Sandbox::with_env(name, &[("MARGIN_SUMMARY_QUEUE_MS", "200"), ("MARGIN_SIMULATE_CAPTURE", wav.to_str().unwrap())]);
    std::fs::rename(wav, sandbox.base.join("capture.wav")).unwrap();
    // A recording needs the models in their place, and the simulated one never loads them.
    let models = sandbox.base.join("margin/state/models");
    let cfg = minutes_core::config::Config::default();
    let voices = [minutes_core::diarize::diarization_model_for_config(&cfg).segmentation_filename, minutes_core::diarize::embedding_model_for_config(&cfg).filename];
    let files = ["ggml-small.bin", "ggml-silero-v6.2.0.bin"].map(|f| models.join(f)).into_iter().chain(voices.map(|f| models.join("diarization").join(f)));
    std::fs::create_dir_all(models.join("diarization")).unwrap();
    files.for_each(|file| std::fs::write(file, "x").unwrap());
    std::fs::write(sandbox.base.join("margin/e2e-capture-source"), sandbox.base.join("capture.wav").display().to_string()).unwrap();
    sandbox
}

impl Sandbox {
    /// A finished meeting with a transcript and no summary.
    fn add_unsummarized(&self, at: &str, title: &str, word: &str) -> String {
        let path = self.root().join(at);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = meeting(title, &vec![word; 200].join(" "), &[]).replace("type: meeting", "type: meeting\nstatus: transcript-only");
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    }

    fn queue_file(&self) -> PathBuf {
        self.base.join("margin/state/summary-queue.json")
    }

    fn failed_once(&self, path: &str) {
        std::fs::write(self.queue_file(), json!({ path: { "attempts": 1, "last_try": 0, "last_error": "x", "after_meeting": true } }).to_string()).unwrap();
    }

    fn tries(&self, path: &str) -> Value {
        std::fs::read(self.queue_file()).ok().map_or(Value::Null, |list| serde_json::from_slice::<Value>(&list).unwrap()[path]["attempts"].clone())
    }
}

const SOME_LOOKS_OF_THE_QUEUE: Duration = Duration::from_millis(2000);

#[test]
fn the_summary_queue_waits_for_the_sign_in_and_leaves_the_archive_alone() {
    let s = queue_sandbox("queue-sign-in");
    let who = s.base.join("home/.claude/who");
    let account = std::fs::read(&who).unwrap();
    std::fs::remove_file(&who).unwrap();
    s.add_unsummarized("2025-old.md", "Loose plan", LOOSE_WORD);
    let failed = s.add_unsummarized("2026-new.md", "Work plan", WORK_WORD);
    s.failed_once(&failed);
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    assert_eq!((s.calls().len(), s.tries(&failed)), (0, json!(1)), "signed out uses up no try");

    std::fs::write(&who, account).unwrap();
    wait_for("the summary", || s.read("2026-new.md").contains(&format!("Written by {DEFAULT}")).then_some(()));
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    assert!(!s.read("2025-old.md").contains("Written by"));
    assert!(s.calls().iter().all(|call| !call.stdin.contains(LOOSE_WORD)), "nobody asked for the summary of the old meeting");
}

#[test]
fn no_claude_uses_up_no_try_of_the_summary_queue() {
    let s = queue_sandbox("queue-no-claude");
    s.folder("Work", None);
    let path = s.add_unsummarized("Work/w.md", "Work plan", WORK_WORD);
    s.failed_once(&path);
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    assert_eq!((s.calls().len(), s.tries(&path)), (0, json!(1)));
    assert!(s.events().iter().all(|e| e["event"] != "summary-status"), "a choice is no error");
}

#[test]
fn a_recording_stops_the_summary_queue_but_not_a_click() {
    let s = queue_sandbox("queue-recording");
    let path = s.add_unsummarized("w.md", "Work plan", WORK_WORD);
    std::fs::write(s.bin().join("hold"), "").unwrap();
    s.failed_once(&path);
    let run = wait_for("the run of the queue", || s.calls().into_iter().next());
    s.call("start_recording", json!({ "kind": "in-person", "title": "Standup" }));
    let ended = |s: &Sandbox| s.events().iter().any(|e| e["event"] == "summary-status" && e["payload"]["running"] == false);
    wait_for("the end of the run", || ended(&s).then_some(()));
    std::fs::remove_file(s.bin().join("hold")).unwrap();
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    assert!(!run.dir.join("finished").exists(), "claude was stopped");
    assert_eq!((s.calls().len(), s.tries(&path)), (1, json!(1)), "no new run, and no try used up");
    assert!(s.events().iter().all(|e| e["payload"]["error"].is_null()), "nothing to tell the user");
    s.call("summarize_meeting", json!({ "path": path }));
    assert!(s.read("w.md").contains(&format!("Written by {DEFAULT}")));
}

/// The meetings folder is a link, and the job names the real place of the file.
#[cfg(unix)]
#[test]
fn a_first_summary_that_fails_goes_into_the_queue() {
    let s = queue_sandbox("queue-first");
    let link = s.base.join("link");
    std::os::unix::fs::symlink(s.root(), &link).unwrap();
    let mut settings = s.call("boot", json!({}))["settings"].clone();
    settings["output_dir"] = json!(link.display().to_string());
    s.call("save_settings", json!({ "settings": settings }));
    let real = Path::new(&s.add_unsummarized("w.md", "Work plan", WORK_WORD)).canonicalize().unwrap().display().to_string();
    let listed = s.call("list_meetings", json!({}))[0]["path"].as_str().unwrap().to_string();
    assert_ne!(listed, real);

    std::fs::write(s.bin().join("fail"), "").unwrap();
    s.start_job("j1", &real, false);
    s.end_job("j1", &real);
    wait_for("the failed try", || (s.tries(&listed) == json!(1)).then_some(()));

    std::fs::remove_file(s.bin().join("fail")).unwrap();
    s.failed_once(&listed);
    wait_for("the summary", || s.read("w.md").contains(&format!("Written by {DEFAULT}")).then_some(()));
}

/// Settings with a command after each meeting. It writes the file it got into `ran`.
#[cfg(unix)]
fn command_sandbox(name: &str, engine: &str) -> Sandbox {
    let s = queue_sandbox(name);
    let script = s.base.join("after.sh");
    std::fs::write(&script, format!("cat \"$1\" >> '{0}'\necho 'the command ran' >> '{0}'\n", s.base.join("ran").display())).unwrap();
    s.set("post_record", json!(format!("/bin/sh {}", script.display())));
    s.set("summary_engine", json!(engine));
    s
}

#[cfg(unix)]
impl Sandbox {
    /// The command after these meetings did not run yet, as a Quit leaves it.
    fn owes(&self, paths: &[&str]) {
        let entry = json!({ "attempts": 0, "last_try": 0, "last_error": "", "after_meeting": false, "command_since": chrono::Local::now().timestamp() });
        std::fs::write(self.queue_file(), paths.iter().map(|path| (path.to_string(), entry.clone())).collect::<Value>().to_string()).unwrap();
    }

    fn ran(&self) -> Option<String> {
        std::fs::read_to_string(self.base.join("ran")).ok().filter(|text| text.contains("the command ran"))
    }

    fn ran_once(&self) -> String {
        wait_for("the command after the meeting", || self.ran());
        std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
        let text = self.ran().unwrap();
        assert_eq!(text.matches("the command ran").count(), 1);
        text
    }
}

#[cfg(unix)]
#[test]
fn the_command_after_a_meeting_gets_the_file_with_its_summary() {
    let s = command_sandbox("command-summary", "claude");
    let path = s.add_unsummarized("w.md", "Work plan", WORK_WORD);
    std::fs::write(s.bin().join("hold"), "").unwrap();
    s.start_job("j1", &path, false);
    s.end_job("j1", &path);
    wait_for("the summary run", || s.calls().into_iter().next());
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    assert_eq!(s.ran(), None, "the summary is not in the file yet");
    std::fs::remove_file(s.bin().join("hold")).unwrap();
    assert!(s.ran_once().contains(&format!("Written by {DEFAULT}")));
    s.call("summarize_meeting", json!({ "path": path }));
    s.ran_once();
}

/// A Quit during the first summary: the meeting is in the queue from the start, with no try used
/// up, and the command waits for the summary of the next start.
#[cfg(unix)]
#[test]
fn a_quit_during_the_first_summary_loses_neither_the_summary_nor_the_command() {
    let s = command_sandbox("quit-first", "claude");
    let path = s.add_unsummarized("w.md", "Work plan", WORK_WORD);
    let without_summary = std::fs::read(&path).unwrap();
    std::fs::write(s.bin().join("hold"), "").unwrap();
    s.start_job("j1", &path, false);
    s.end_job("j1", &path);
    wait_for("the summary run", || s.calls().into_iter().next());
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    assert_eq!((s.tries(&path), s.calls().len()), (json!(0), 1), "the queue leaves the first run alone");
    let after_a_quit = std::fs::read(s.queue_file()).unwrap();
    std::fs::remove_file(s.bin().join("hold")).unwrap();
    s.ran_once();
    assert_eq!(s.tries(&path), Value::Null, "the summary is written");

    std::fs::remove_file(s.base.join("ran")).unwrap();
    std::fs::write(&path, without_summary).unwrap();
    std::fs::write(s.queue_file(), after_a_quit).unwrap();
    assert!(s.ran_once().contains(&format!("Written by {DEFAULT}")));
}

/// The first folder waits for the command that runs, not for those of the other meetings. The
/// other meetings stay in the list until their command starts.
#[cfg(unix)]
#[test]
fn the_first_folder_waits_for_one_command_and_says_so() {
    let s = command_sandbox("command-wall", "none");
    let (started, go_on) = (s.base.join("started"), s.base.join("go-on"));
    let script = s.base.join("slow.sh");
    std::fs::write(&script, format!("echo x >> '{}'\nwhile [ ! -e '{}' ]; do sleep 0.1; done\n", started.display(), go_on.display())).unwrap();
    s.set("post_record", json!(format!("/bin/sh {}", script.display())));
    let [a, b] = ["a.md", "b.md"].map(|at| s.add_unsummarized(at, "Work plan", WORK_WORD));
    s.owes(&[&a, &b]);
    wait_for("the first command", || started.exists().then_some(()));
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    let list = std::fs::read_to_string(s.queue_file()).unwrap();
    assert!(!list.contains("a.md") && list.contains("b.md"), "{list}");
    let error = s.try_call("create_folder", json!({ "name": "Work", "color": "clay" })).unwrap_err();
    assert!(error.contains("your command after a meeting"), "{error}");
    std::thread::scope(|t| {
        let folder = t.spawn(|| s.try_call("create_folder", json!({ "name": "Work", "color": "clay" })));
        std::thread::sleep(Duration::from_secs(1));
        std::fs::write(&go_on, "").unwrap();
        folder.join().unwrap().unwrap();
    });
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    assert_eq!(std::fs::read_to_string(&started).unwrap(), "x\n", "no command once there are folders");
}

#[cfg(unix)]
#[test]
fn the_command_after_a_meeting_waits_for_the_second_try() {
    let s = command_sandbox("command-second-try", "claude");
    let path = s.add_unsummarized("w.md", "Work plan", WORK_WORD);
    std::fs::write(s.bin().join("fail"), "").unwrap();
    s.start_job("j1", &path, false);
    s.end_job("j1", &path);
    let queue = || serde_json::from_slice::<Value>(&std::fs::read(s.queue_file()).ok()?).ok();
    let mut entry = wait_for("the failed try", || queue().filter(|q| q[&path]["attempts"] == 1));
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    assert_eq!(s.ran(), None, "the queue tries again");
    std::fs::remove_file(s.bin().join("fail")).unwrap();
    entry[&path]["last_try"] = json!(0);
    std::fs::write(s.queue_file(), entry.to_string()).unwrap();
    assert!(s.ran_once().contains(&format!("Written by {DEFAULT}")));
}

#[cfg(unix)]
#[test]
fn the_command_after_a_meeting_runs_without_summaries_and_not_with_folders() {
    let s = command_sandbox("command-off", "none");
    let path = s.add_unsummarized("w.md", "Work plan", WORK_WORD);
    s.start_job("j1", &path, false);
    s.end_job("j1", &path);
    assert!(s.ran_once().contains(WORK_WORD));

    s.folder("Work", None);
    let second = s.add_unsummarized("x.md", "Home plan", LOOSE_WORD);
    s.start_job("j2", &second, false);
    s.end_job("j2", &second);
    std::thread::sleep(SOME_LOOKS_OF_THE_QUEUE);
    s.ran_once();
}

/// The brain model holds several GB. It leaves the memory for a recording, and not before.
#[test]
fn a_recording_takes_the_brain_model_out_of_memory() {
    let s = queue_sandbox("ollama-let-go");
    let path = s.add_unsummarized("w.md", "Work plan", WORK_WORD);
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", server.server_addr().to_ip().unwrap().port());
    let (sent, got) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            if request.url() == "/api/generate" {
                sent.send(serde_json::from_reader(request.as_reader()).unwrap()).unwrap();
            }
            let answer = json!({ "models": [{ "name": "llama3.2:latest" }], "response": "KEY POINTS:\n- Written here\n" });
            let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
        }
    });
    let config = s.base.join("margin/config.toml");
    let of = |line: &str| match line.split(" = ").next() {
        Some("engine") if line.contains("agent") => "engine = \"ollama\"".to_string(),
        Some("ollama_url") => format!("ollama_url = \"{url}\""),
        Some("ollama_model") => "ollama_model = \"llama3.2\"".to_string(),
        _ => line.to_string(),
    };
    let text = std::fs::read_to_string(&config).unwrap().lines().map(of).collect::<Vec<_>>().join("\n");
    std::fs::write(&config, text).unwrap();
    s.call("summarize_meeting", json!({ "path": path }));
    assert_eq!(got.try_iter().filter(|body| body["keep_alive"] == 0).count(), 0, "the model stays for the next question");
    s.call("start_recording", json!({ "kind": "in-person", "title": "Standup" }));
    let body = got.recv_timeout(Duration::from_secs(20)).expect("a request to let go");
    assert_eq!(body, json!({ "model": "llama3.2", "keep_alive": 0 }));
}

/// The commands behind *Show* and *Put back*: the first line of an untitled call is speech, and
/// a line that the clean-up took can go back.
#[test]
fn a_line_that_the_clean_up_took_can_go_back() {
    let s = Sandbox::new("put-back");
    s.set("summary_engine", json!("none"));
    let path = s.root().join("w.md");
    let text = "---\ntitle: Can You Hear Me\ntype: meeting\ndate: 2026-07-01T10:00:00Z\nduration: 10m\nstatus: complete\n---\n\n## Transcript\n\n[SPEAKER_1 0:00] Can you hear me?\n[SPEAKER_2 0:02] Can you hear me?\n[SPEAKER_1 0:05] Thanks for watching!\n[SPEAKER_2 0:09] We ship on Friday. Thank you.\n[SPEAKER_1 0:12] Thank you for listening.\n";
    std::fs::write(&path, text).unwrap();
    let path = path.display().to_string();
    s.start_job("j1", &path, true);
    std::fs::write(s.base.join("margin/drafts/j1.clean"), "").unwrap();
    s.end_job("j1", &path);
    assert_eq!(s.call("removed_lines", json!({ "path": path })), json!(["[SPEAKER_1 0:05] Thanks for watching!"]));
    assert!(s.try_call("put_lines_back", json!({ "path": "/etc/hosts", "lines": [] })).is_err());
    s.call("put_lines_back", json!({ "path": path, "lines": ["[SPEAKER_1 0:05] Thanks for watching!"] }));
    assert_eq!(s.call("removed_lines", json!({ "path": path })), json!([]));
    assert_eq!(s.read("w.md").split_once("## Transcript").unwrap().1, text.split_once("## Transcript").unwrap().1);
}

impl Sandbox {
    fn set(&self, key: &str, value: Value) {
        let mut settings = self.call("boot", json!({}))["settings"].clone();
        settings[key] = value;
        self.call("save_settings", json!({ "settings": settings }));
    }
}

/// *Keep* uses the Trash of trashcan.rs, as every delete does. In a sandbox that is a folder.
#[test]
fn a_conflict_copy_goes_to_the_trash_of_the_sandbox() {
    let s = Sandbox::new("conflict");
    let original = s.add("Plan.md", "Plan", WORK_WORD);
    let copy = s.root().join("Plan (1).md");
    std::fs::copy(&original, &copy).unwrap();
    let listed = |title: &str| s.call("list_meetings", json!({})).as_array().unwrap().iter().filter(|m| m["title"] == title && !m["conflict_of"].is_null()).count();
    assert_eq!(listed("Plan"), 1);
    s.call("keep_conflict", json!({ "path": copy, "keepCopy": false }));
    assert!(!copy.exists() && Path::new(&original).exists());
    let trash = std::fs::read_dir(s.base.join("margin/trash")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect::<Vec<_>>();
    assert!(trash.iter().any(|name| name.contains("Plan (1)")), "{trash:?}");
    let later = std::fs::read_to_string(&original).unwrap().lines().map(|l| if l.starts_with("date:") { "date: 2031-01-01T10:00:00Z" } else { l }).collect::<Vec<_>>().join("\n");
    std::fs::write(&copy, later).unwrap();
    assert_eq!(listed("Plan"), 0, "another meeting with the same name");
}

/// Core follows the file `mic_mute`, not Margin. When it goes, the call records the microphone,
/// and the user must hear of it.
#[cfg(unix)]
#[test]
fn a_mute_that_ends_by_itself_is_shown() {
    let s = queue_sandbox("mute");
    s.call("start_recording", json!({ "kind": "call", "title": "Standup" }));
    assert_eq!(s.call("set_mic_muted", json!({ "muted": true }))["muted"], json!(true));
    let sentinel = s.base.join("home/.minutes/mic_mute");
    std::thread::sleep(Duration::from_millis(1500));
    let told = || s.events().iter().any(|e| e["event"] == "error-toast" && e["payload"].as_str().is_some_and(|text| text.contains("Your microphone is on again")));
    assert!(sentinel.exists() && !told());
    std::fs::remove_file(&sentinel).unwrap();
    wait_for("the warning", || told().then_some(()));
    let last = s.events().into_iter().rfind(|e| e["event"] == "recorder").unwrap();
    assert_eq!(last["payload"]["muted"], json!(false));
    // A folder in its place: the file cannot be written, and Margin does not say "muted".
    let minutes = sentinel.parent().unwrap();
    std::fs::rename(minutes, minutes.with_extension("away")).unwrap();
    std::fs::write(minutes, "").unwrap();
    let error = s.try_call("set_mic_muted", json!({ "muted": true })).unwrap_err();
    assert!(error.contains("still recorded"), "{error}");
}
