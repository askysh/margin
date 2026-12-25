//! The sandbox of the second round of attacks (D107, D113). It has a stand-in for `claude`
//! and a decoy for each other program that core or an MCP entry can start. The decoys come
//! first on the PATH and write down that they ran. `only_the_stand_in_ran` looks at that.
#![allow(dead_code)]

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const WORK: &str = "maya@example.com";
pub const HOME: &str = "maya@example.org";
pub const DEFAULT: &str = "default@example.net";
pub const WORK_WORD: &str = "zebrawork";
pub const HOME_WORD: &str = "otterhome";
pub const LOOSE_WORD: &str = "lynxloose";
const DECOYS: &[&str] = &["codex", "gemini", "opencode", "agent", "pi", "npx", "node", "curl", "qmd"];

pub struct Margin {
    pub port: u16,
    pub server: Child,
}

impl Drop for Margin {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

pub fn environment(command: &mut Command, base: &Path) {
    let home = base.join("home");
    for (name, _) in std::env::vars().filter(|(k, _)| k.starts_with("CLAUDE") || k.starts_with("ANTHROPIC")) {
        command.env_remove(name);
    }
    command
        .env("MARGIN_HOME", base.join("margin"))
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("APPDATA", home.join("AppData/Roaming"))
        .env("LOCALAPPDATA", home.join("AppData/Local"))
        .env("PATH", std::env::join_paths([home.join(".local/bin"), "/usr/bin".into(), "/bin".into()]).unwrap())
        .env("MINUTES_APPLE_FM_HELPER", "/nowhere/apple-fm");
}

impl Margin {
    pub fn start(base: &Path) -> Margin {
        Margin::start_with(base, &[])
    }

    pub fn start_with(base: &Path, more: &[(&str, &str)]) -> Margin {
        let mut command = Command::new(env!("CARGO_BIN_EXE_margin"));
        environment(&mut command, base);
        command.envs(more.iter().copied());
        let mut server = command.args(["--dev", "serve", "0"]).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let mut lines = BufReader::new(server.stderr.take().unwrap()).lines().map_while(Result::ok);
        let port = lines.by_ref().find_map(|l| l.split("http://127.0.0.1:").nth(1)?.trim().parse().ok()).expect("the bridge");
        std::thread::spawn(move || lines.for_each(drop));
        Margin { port, server }
    }

    pub fn try_call(&self, cmd: &str, args: Value) -> Result<Value, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).build().into();
        let mut response = agent.post(&format!("http://127.0.0.1:{}/invoke", self.port)).send(json!({ "cmd": cmd, "args": args }).to_string()).map_err(|e| e.to_string())?;
        let body: Value = serde_json::from_str(&response.body_mut().read_to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if body["ok"] == true { Ok(body["value"].clone()) } else { Err(body["error"].as_str().unwrap_or_default().to_string()) }
    }

    pub fn call(&self, cmd: &str, args: Value) -> Value {
        self.try_call(cmd, args).unwrap_or_else(|e| panic!("{cmd}: {e}"))
    }

    pub fn folder(&self, name: &str) -> String {
        self.call("create_folder", json!({ "name": name, "color": "clay" }))["id"].as_str().unwrap().to_string()
    }

    pub fn move_to(&self, path: &str, to: &str) -> Result<String, String> {
        let report = self.try_call("move_meetings", json!({ "paths": [path], "to": to }))?;
        report["moved"][0]["path"].as_str().map(String::from).ok_or_else(|| report.to_string())
    }

    pub fn ask(&self, meeting: Option<&str>, folder: Option<&str>) -> Result<Value, String> {
        self.try_call("chat_send", json!({ "meeting": meeting, "folder": folder, "text": "What is open?" }))?;
        Ok(wait_for("the answer", || Some(self.call("chat_thread", json!({ "meeting": meeting, "folder": folder }))).filter(|t| t["running"] == false)))
    }
}

pub struct Sandbox {
    pub base: PathBuf,
    pub margin: Margin,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.mark("hold", None);
        self.mark("hold-title", None);
        self.mark("hold-auth", None);
        let _ = self.margin.server.kill();
        std::thread::sleep(Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[derive(Debug)]
pub struct Call {
    pub dir: PathBuf,
}

impl Call {
    pub fn get(&self, name: &str) -> String {
        String::from_utf8_lossy(&std::fs::read(self.dir.join(name)).unwrap_or_default()).into_owned()
    }

    pub fn account(&self) -> String {
        self.get("account")
    }

    pub fn seen(&self) -> String {
        ["stdin", "args", "readable", "attached"].map(|f| self.get(f)).join("\n")
    }

    pub fn got(&self) -> u128 {
        self.get("got").parse().unwrap()
    }

    pub fn finished(&self) -> bool {
        self.dir.join("finished").exists()
    }
}

pub fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
}

fn stand_in(source: &'static str) -> PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    // One test program uses one stand-in.
    BUILT
        .get_or_init(|| {
            let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("round2-{}-{}{}", source.trim_end_matches(".rs"), std::process::id(), std::env::consts::EXE_SUFFIX));
            let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake").join(source);
            let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
            assert!(Command::new(rustc).args(["--edition", "2021", "-o"]).arg(&out).arg(source).status().unwrap().success());
            out
        })
        .clone()
}

pub fn wait_for<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(25), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn meeting(title: &str, word: &str, note: &str, long: bool) -> String {
    let line = format!("[Maya Chen 0:00] we talk about {word}\n");
    let transcript = line.repeat(if long { 220_000 / line.len() } else { 1 });
    format!("---\ntitle: {title}\ntype: meeting\ndate: 2026-11-10T10:00:00+00:00\nduration: 5m\nattendees: []\n---\n\n## Notes\n\n- {word} {note}\n\n## Transcript\n\n{transcript}")
}

impl Sandbox {
    pub fn new(name: &str, fake: &'static str) -> Sandbox {
        let base = std::env::temp_dir().join(format!("margin-round2-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let bin = base.join("home/.local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(base.join("meetings")).unwrap();
        std::fs::copy(stand_in(fake), bin.join(format!("claude{}", std::env::consts::EXE_SUFFIX))).unwrap();
        #[cfg(unix)]
        for decoy in DECOYS {
            use std::os::unix::fs::PermissionsExt;
            let path = bin.join(decoy);
            std::fs::write(&path, "#!/bin/sh\necho \"$0 $*\" >> \"$(dirname \"$0\")/decoys.log\"\nexit 1\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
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

    pub fn root(&self) -> PathBuf {
        self.base.join("meetings")
    }

    pub fn store(&self) -> PathBuf {
        self.base.join("margin/folders.json")
    }

    pub fn only_the_stand_in_ran(&self) {
        let log = std::fs::read_to_string(self.base.join("home/.local/bin/decoys.log")).unwrap_or_default();
        assert!(log.is_empty(), "another program was started: {log}");
    }

    pub fn mark(&self, name: &str, text: Option<&str>) {
        let path = self.base.join("home/.local/bin").join(name);
        match text {
            Some(text) => std::fs::write(path, text).unwrap(),
            None => drop(std::fs::remove_file(path)),
        }
    }

    pub fn account(&self, folder: &str, config: Option<&str>) -> Result<Value, String> {
        let account = config.map(|c| json!({ "config_dir": self.base.join("home").join(c).display().to_string() }));
        self.margin.try_call("set_folder_claude", json!({ "id": folder, "account": account }))
    }

    pub fn two_folders(&self) -> (String, String) {
        let (work, home) = (self.margin.folder("Work"), self.margin.folder("Personal"));
        self.account(&work, Some(".claude-work")).unwrap();
        self.account(&home, Some(".claude-home")).unwrap();
        (work, home)
    }

    pub fn put(&self, at: &str, text: &str) -> String {
        let path = self.root().join(at);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    }

    pub fn calls(&self) -> Vec<Call> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(self.base.join("home/.local/bin/calls")).into_iter().flatten().flatten().map(|e| e.path()).filter(|d| d.join("ready").exists()).collect();
        dirs.sort();
        dirs.into_iter().map(|dir| Call { dir }).collect()
    }

    pub fn never_saw(&self, account: &str, word: &str) {
        for call in self.calls() {
            assert!(call.account() != account || !call.seen().contains(word), "{account} saw {word} in {}", call.dir.display());
        }
    }
}

pub fn read_all(mut from: impl Read) -> String {
    let mut text = String::new();
    let _ = from.read_to_string(&mut text);
    text
}
