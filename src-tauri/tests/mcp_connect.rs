//! "Connect Claude" (D113) through the real backend (`margin --dev serve`) in a sandbox, with
//! a stand-in `claude` (tests/fake/claude_mcp.rs) and made-up Claude settings files. Then
//! the entry that Margin wrote is started as a Claude program would start it.

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const WORK: &str = "maya@example.com";
const HOME: &str = "maya@example.org";

fn fake_claude() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fake-claude-mcp{}", std::env::consts::EXE_SUFFIX));
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake/claude_mcp.rs");
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
        let ok = Command::new(rustc).args(["--edition", "2021", "-o"]).arg(&out).arg(source).status().expect("run rustc");
        assert!(ok.success(), "the fake claude does not compile");
        out
    })
}

/// The variables of a sandbox. PATH has the stand-in and the system tools, on every system,
/// so a real `claude` cannot be found.
fn sandbox_env(command: &mut Command, base: &Path) {
    let home = base.join("home");
    for (name, _) in std::env::vars().filter(|(k, _)| k.starts_with("CLAUDE") || k.starts_with("ANTHROPIC")) {
        command.env_remove(name);
    }
    command.env("HOME", &home).env("USERPROFILE", &home).env("APPDATA", home.join("AppData/Roaming")).env("LOCALAPPDATA", home.join("AppData/Local"));
    command.env("PATH", std::env::join_paths([home.join(".local/bin"), "/usr/bin".into(), "/bin".into()]).unwrap());
}

struct Sandbox {
    base: PathBuf,
    port: u16,
    server: Child,
    work: String,
    personal: String,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        std::thread::sleep(Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Sandbox {
    /// Work with the work account and Personal with the other one, one meeting each.
    fn new(name: &str) -> Sandbox {
        let base = std::env::temp_dir().join(format!("margin-connect-it-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::fs::copy(fake_claude(), home.join(".local/bin").join(format!("claude{}", std::env::consts::EXE_SUFFIX))).unwrap();
        std::fs::create_dir_all(base.join("meetings")).unwrap();
        for (dir, email) in [(".claude", "default@example.net"), (".claude-work", WORK), (".claude-home", HOME)] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
            std::fs::write(home.join(dir).join(".claude.json"), "{}").unwrap();
            std::fs::write(home.join(dir).join("who"), format!("{email}\norg-{email}\n")).unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_margin"));
        sandbox_env(&mut command, &base);
        let mut server = command
            // The system picks a free port, so two tests at once cannot get one server.
            .args(["--dev", "serve", "0"])
            .env("MARGIN_HOME", base.join("margin"))
            // What a terminal can hand down. Neither must reach claude.
            .env("ANTHROPIC_API_KEY", "sk-from-the-shell")
            .env("CLAUDE_CODE_OAUTH_TOKEN", "token-from-the-shell")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the bridge");
        let mut lines = std::io::BufRead::lines(std::io::BufReader::new(server.stderr.take().unwrap())).map_while(Result::ok);
        let port = lines.by_ref().find_map(|l| l.split("http://127.0.0.1:").nth(1)?.trim().parse().ok()).expect("the bridge");
        // Read the rest, so that the pipe never fills.
        std::thread::spawn(move || lines.for_each(drop));
        let mut s = Sandbox { base, port, server, work: String::new(), personal: String::new() };
        let start = Instant::now();
        while s.try_call("boot", json!({})).is_err() {
            assert!(start.elapsed() < Duration::from_secs(30), "the bridge did not start");
            std::thread::sleep(Duration::from_millis(30));
        }
        let mut settings = s.call("boot", json!({}))["settings"].clone();
        settings["output_dir"] = json!(s.base.join("meetings").display().to_string());
        s.call("save_settings", json!({ "settings": settings }));
        let found = s.call("summary_backends", json!({}))["claude_path"].as_str().map(PathBuf::from).expect("a claude");
        assert!(found.starts_with(&s.base), "Margin found another claude than the stand-in: {found:?}");
        s.work = s.folder("Work", ".claude-work");
        s.personal = s.folder("Personal", ".claude-home");
        for (at, title) in [("Work/w.md", "Pricing review"), ("Personal/p.md", "Garden plan")] {
            std::fs::write(s.base.join("meetings").join(at), format!("---\ntitle: {title}\ntype: meeting\ndate: 2026-12-22T10:00:00+00:00\n---\n\n## Notes\n\n- note\n")).unwrap();
        }
        s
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

    fn config(&self, name: &str) -> String {
        self.base.join("home").join(name).display().to_string()
    }

    fn folder(&self, name: &str, config: &str) -> String {
        let id = self.call("create_folder", json!({ "name": name, "color": "clay" }))["id"].as_str().unwrap().to_string();
        self.account(&id, Some(config));
        id
    }

    fn account(&self, id: &str, config: Option<&str>) {
        let account = config.map(|c| json!({ "config_dir": self.config(c) }));
        self.call("set_folder_claude", json!({ "id": id, "account": account }));
    }

    fn connect(&self, folder: &str, program: &str) {
        self.call("connect_claude", json!({ "id": folder, "program": program }));
    }

    fn link(&self, folder: &str, program: &str) -> Value {
        self.call("connect_state", json!({ "id": folder }))[program]["link"].clone()
    }

    fn connections(&self) -> Vec<Value> {
        let store: Value = serde_json::from_slice(&std::fs::read(self.base.join("margin/folders.json")).unwrap()).unwrap();
        store["connections"].as_array().cloned().unwrap_or_default()
    }

    /// The `mcp` calls of the stand-in: (config folder, working folder, arguments).
    fn calls(&self) -> Vec<(String, String, Vec<String>)> {
        std::fs::read_to_string(self.base.join("home/.local/bin/calls.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| {
                let mut f = l.split('\t').map(String::from);
                let (config, cwd, key) = (f.next().unwrap(), f.next().unwrap(), f.next().unwrap());
                assert_eq!(key, "false", "a key of the shell reached claude");
                (config, cwd, f.collect())
            })
            .collect()
    }

    /// The entries of a Claude settings file.
    fn entries(&self, file: &Path) -> Value {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).map_or(Value::Null, |v| v["mcpServers"].clone())
    }

    fn work_entries(&self) -> Value {
        self.entries(&self.base.join("home/.claude-work/.claude.json"))
    }

    fn desktop_file(&self) -> PathBuf {
        let dir = if cfg!(target_os = "macos") { "home/Library/Application Support/Claude" } else if cfg!(windows) { "home/AppData/Roaming/Claude" } else { "home/.config/Claude" };
        self.base.join(dir).join("claude_desktop_config.json")
    }

    /// Start the entry as a Claude program does, and ask for the meetings.
    fn start(&self, entry: &Value) -> (bool, String) {
        let mut command = Command::new(entry["command"].as_str().unwrap());
        sandbox_env(&mut command, &self.base);
        command.args(entry["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()));
        command.envs(entry["env"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())));
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("start the entry");
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "list_meetings", "arguments": {} } });
        writeln!(child.stdin.take().unwrap(), "{call}").unwrap();
        let out = child.wait_with_output().unwrap();
        let answer: Value = serde_json::from_slice(&out.stdout).expect("one message");
        (answer["result"]["isError"] == true, answer["result"]["content"][0]["text"].as_str().unwrap().to_string())
    }
}

#[test]
fn claude_code_gets_an_entry_for_one_folder_and_loses_it_with_the_account() {
    let s = Sandbox::new("code");
    assert_eq!(s.link(&s.work, "code"), Value::Null);
    let plan = s.call("connect_plan", json!({ "id": s.work, "program": "code" }));
    assert!(plan["steps"].to_string().contains(WORK) && plan["warning"].is_null(), "{plan}");
    assert!(plan["steps"].to_string().contains("leaves this computer"), "{plan}");
    s.connect(&s.work, "code");
    let calls = s.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let (config, cwd, args) = &calls[0];
    assert_eq!(config, &s.config(".claude-work"));
    assert!(!Path::new(cwd).starts_with(s.base.join("meetings")), "not in the meetings: {cwd}");
    let id = s.connections()[0]["id"].as_str().unwrap().to_string();
    assert_eq!(args[..5], ["mcp", "add", "--scope", "user", "margin-work"].map(String::from));
    assert_eq!(args[args.len() - 4..], [env!("CARGO_BIN_EXE_margin"), "--mcp", "--connection", &id].map(String::from));
    assert_eq!(s.entries(&s.base.join("home/.claude-home/.claude.json")), Value::Null, "the other account has nothing");

    let link = s.link(&s.work, "code");
    assert!(link["account"].as_str().unwrap().contains(WORK) && link["last_read"].is_null() && link["problem"].is_null(), "{link}");
    let entry = s.work_entries()["margin-work"].clone();
    let (error, text) = s.start(&entry);
    assert!(!error && text.contains("Pricing review") && !text.contains("Garden"), "{text}");
    assert!(s.link(&s.work, "code")["last_read"].is_string());

    // Connect again: one connection, a new id, and the old one is dead.
    s.connect(&s.work, "code");
    assert_eq!(s.connections().len(), 1);
    assert_ne!(s.connections()[0]["id"], json!(id));
    assert!(s.start(&entry).0);
    let entry = s.work_entries()["margin-work"].clone();
    assert!(!s.start(&entry).0);

    // The folder gets another account: the entry goes, and an old copy of it gets nothing.
    s.account(&s.work, Some(".claude-home"));
    assert_eq!(s.work_entries(), json!({}), "removed from the config folder of the old account");
    assert!(s.calls().iter().any(|(c, _, a)| c == &s.config(".claude-work") && a[..2] == ["mcp", "remove"].map(String::from)));
    assert!(s.start(&entry).0);
    assert_eq!(s.link(&s.work, "code"), Value::Null);
    assert!(s.connections().is_empty());
    // And back: nothing opens again by itself.
    s.account(&s.work, Some(".claude-work"));
    assert!(s.start(&entry).0);

    // No Claude, Disconnect and Delete folder.
    for end in ["none", "disconnect", "delete"] {
        s.account(&s.work, Some(".claude-work"));
        s.connect(&s.work, "code");
        let entry = s.work_entries()["margin-work"].clone();
        match end {
            "none" => s.account(&s.work, None),
            "disconnect" => assert_eq!(s.call("disconnect_claude", json!({ "connection": s.connections()[0]["id"] })), Value::Null),
            _ => drop(s.call("delete_folder", json!({ "id": s.work }))),
        }
        assert_eq!(s.work_entries(), json!({}), "{end}");
        assert!(s.connections().is_empty(), "{end}");
        assert!(s.start(&entry).0, "{end}");
    }
}

/// A copy of the entry in the config of another account: a copied config folder, or an
/// import from Claude Desktop. Margin then gives the connection nothing.
#[test]
fn a_copy_of_the_entry_in_another_config_closes_the_connection() {
    let s = Sandbox::new("copy");
    for program in ["code", "desktop"] {
        s.connect(&s.work, program);
        let file = if program == "code" { s.base.join("home/.claude-work/.claude.json") } else { s.desktop_file() };
        let entry = s.entries(&file)["margin-work"].clone();
        assert!(!s.start(&entry).0, "{program}");
        for (at, settings) in [
            ("home/.claude-home/.claude.json", json!({ "mcpServers": { "other-name": entry } })),
            ("home/.claude.json", json!({ "projects": { "/somewhere": { "mcpServers": { "margin-work": entry } } } })),
        ] {
            let at = s.base.join(at);
            let before = std::fs::read(&at).ok();
            std::fs::write(&at, settings.to_string()).unwrap();
            assert!(s.start(&entry).0, "{program}: {}", at.display());
            assert!(s.link(&s.work, program)["problem"].as_str().is_some_and(|p| p.contains("another Claude config")), "{program}");
            match before {
                Some(bytes) => std::fs::write(&at, bytes).unwrap(),
                None => std::fs::remove_file(&at).unwrap(),
            }
            assert!(!s.start(&entry).0, "{program}");
        }
        s.call("disconnect_claude", json!({ "connection": s.link(&s.work, program)["id"] }));
    }
}

#[test]
fn a_click_that_cannot_work_changes_nothing() {
    let s = Sandbox::new("refused");
    let store = s.base.join("margin/folders.json");
    let connect = |folder: &str| s.try_call("connect_claude", json!({ "id": folder, "program": "code" })).unwrap_err();
    // Signed in to someone else.
    std::fs::write(s.base.join("home/.claude-work/who"), "daniel@example.com\norg-other\n").unwrap();
    assert!(connect(&s.work).contains("daniel@example.com"));
    std::fs::write(s.base.join("home/.claude-work/who"), format!("{WORK}\norg-{WORK}\n")).unwrap();
    // Claude Code refuses the entry.
    std::fs::write(s.base.join("home/.local/bin/fail"), "").unwrap();
    assert!(connect(&s.work).contains("The config cannot be written."));
    std::fs::remove_file(s.base.join("home/.local/bin/fail")).unwrap();
    // No Claude.
    s.account(&s.personal, None);
    assert!(connect(&s.personal).contains("No Claude account"));
    assert!(s.connections().is_empty(), "{:?}", s.connections());
    assert_eq!(s.work_entries(), Value::Null);
    assert!(store.is_file());
}

#[test]
fn claude_desktop_keeps_every_other_byte_and_a_copy() {
    let s = Sandbox::new("desktop");
    let file = s.desktop_file();
    let plan = s.call("connect_plan", json!({ "id": s.work, "program": "desktop" }));
    assert!(plan["warning"].as_str().unwrap().contains("cannot see which account"), "{plan}");
    assert!(plan["steps"].to_string().contains("quit Claude Desktop"), "{plan}");

    // A missing file is made.
    s.connect(&s.work, "desktop");
    let entry = s.entries(&file)["margin-work"].clone();
    let (error, text) = s.start(&entry);
    assert!(!error && text.contains("Pricing review") && !text.contains("Garden"), "{text}");
    s.call("disconnect_claude", json!({ "connection": s.connections()[0]["id"] }));
    assert_eq!(s.entries(&file), json!({}));
    assert!(s.start(&entry).0);

    let others = "{\n  \"globalShortcut\": \"Alt+Space\",\n  \"mcpServers\": {\n    \"margin-work\": {\"command\": \"mine\", \"args\": [ 1.50 ]}\n  },\n  \"preferences\": {\"a\" :null}\n}\n";
    std::fs::write(&file, others).unwrap();
    s.connect(&s.work, "desktop");
    assert_eq!(std::fs::read_to_string(file.with_file_name("claude_desktop_config.json.margin-backup")).unwrap(), others);
    let added = std::fs::read_to_string(&file).unwrap();
    let id = s.connections()[0]["id"].as_str().unwrap().to_string();
    let name = s.connections()[0]["entry"].as_str().unwrap().to_string();
    assert_eq!(name, format!("margin-work-{}", &id[..4]), "the name was taken");
    assert!(added.contains("\"margin-work\": {\"command\": \"mine\", \"args\": [ 1.50 ]}"), "{added}");
    s.call("disconnect_claude", json!({ "connection": id }));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), others);

    // A broken file is not written over.
    for broken in ["{ \"mcpServers\": ", "[]", "// mine\n{}\n"] {
        std::fs::write(&file, broken).unwrap();
        let error = s.try_call("connect_claude", json!({ "id": s.work, "program": "desktop" })).unwrap_err();
        assert!(error.contains("claude_desktop_config.json"), "{error}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        assert!(s.connections().is_empty());
    }
    // A config that is a link stays a link.
    #[cfg(unix)]
    {
        let kept = s.base.join("dotfiles.json");
        std::fs::write(&kept, "{}").unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&kept, &file).unwrap();
        s.connect(&s.work, "desktop");
        assert!(std::fs::symlink_metadata(&file).unwrap().file_type().is_symlink());
        assert!(std::fs::read_to_string(&kept).unwrap().contains("margin-work"));
    }
    // The stand-in was never asked to change anything for Claude Desktop.
    assert!(s.calls().is_empty());
}

#[test]
fn the_old_minutes_entry_is_named_and_goes_only_when_asked() {
    let s = Sandbox::new("old");
    let home = s.base.join("home");
    let project = s.base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    // Claude Code writes a path with no `\\?\`, which Rust puts before it on Windows.
    let project = project.canonicalize().unwrap().display().to_string().trim_start_matches(r"\\?\").to_string();
    // As `claude mcp add` would have left them.
    std::fs::write(home.join(".claude-work/servers"), format!("user\tminutes\tnpx\t-y\tminutes-mcp\nuser\tother\tx\nlocal:{}\tnotes\tnpx\tminutes-mcp\n", project)).unwrap();
    std::fs::write(
        home.join(".claude-work/.claude.json"),
        json!({ "mcpServers": { "minutes": { "command": "npx", "args": ["-y", "minutes-mcp"] }, "other": { "command": "x", "args": [] } },
                "projects": { project.as_str(): { "mcpServers": { "notes": { "command": "npx", "args": ["minutes-mcp"] } } } } })
        .to_string(),
    )
    .unwrap();
    let file = s.desktop_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let desktop = "{\n  \"mcpServers\": {\n    \"other\": {\"command\": \"x\"},\n    \"minutes\": {\"command\": \"npx\"}\n  }\n}\n";
    std::fs::write(&file, desktop).unwrap();
    s.connect(&s.work, "desktop");

    let listed = s.call("old_claude_entries", json!({}));
    let labels: Vec<&str> = listed.as_array().unwrap().iter().map(|e| e["label"].as_str().unwrap()).collect();
    assert_eq!(labels.len(), 3, "{labels:?}");
    assert!(labels.iter().any(|l| l.contains("Claude Desktop")) && labels.iter().any(|l| l.contains("project")), "{labels:?}");
    assert!(s.calls().is_empty() && std::fs::read_to_string(&file).unwrap().contains("\"minutes\""), "a look removes nothing");

    assert!(s.try_call("remove_old_claude_entry", json!({ "key": r#"{"program":"code","config_dir":null,"project":null,"name":"other"}"# })).is_err(), "only a listed one");
    for entry in listed.as_array().unwrap() {
        s.call("remove_old_claude_entry", json!({ "key": entry["key"] }));
    }
    assert_eq!(s.call("old_claude_entries", json!({})), json!([]));
    assert_eq!(s.work_entries(), json!({ "other": { "command": "x", "args": [], "env": {} } }));
    let kept = s.entries(&file);
    assert_eq!(kept["other"], json!({ "command": "x" }));
    assert!(kept["margin-work"].is_object() && kept["minutes"].is_null(), "{kept}");
}

/// Claude Desktop has one sign-in at a time.
#[test]
fn claude_desktop_takes_a_second_folder_only_with_the_same_account() {
    let s = Sandbox::new("one-sign-in");
    s.connect(&s.work, "desktop");
    let before = std::fs::read(s.desktop_file()).unwrap();
    for cmd in ["connect_plan", "connect_claude"] {
        let error = s.try_call(cmd, json!({ "id": s.personal, "program": "desktop" })).unwrap_err();
        assert!(error.contains("connected to “Work”") && error.contains("one sign-in") && error.contains("Disconnect"), "{error}");
    }
    assert_eq!(std::fs::read(s.desktop_file()).unwrap(), before, "nothing was written");
    assert_eq!(s.connections().len(), 1);
    // Claude Code has a sign-in for each config folder, so it can have both.
    s.connect(&s.personal, "code");
    let notes = s.folder("Notes", ".claude-work");
    s.connect(&notes, "desktop");
    let entries = s.entries(&s.desktop_file());
    assert!(!s.start(&entries["margin-work"]).0 && !s.start(&entries["margin-notes"]).0, "one account for both");

    // A file from an earlier build, or a hand edit, can still have two accounts. Neither works.
    let store = s.base.join("margin/folders.json");
    let mut file: Value = serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
    let personal = file["folders"][1].clone();
    for c in file["connections"].as_array_mut().unwrap().iter_mut().filter(|c| c["entry"] == "margin-notes") {
        c["folder"] = personal["id"].clone();
        for key in ["config_dir", "email", "org_id"] {
            c[key] = personal["claude"][key].clone();
        }
    }
    std::fs::write(&store, file.to_string()).unwrap();
    assert!(s.start(&entries["margin-work"]).0 && s.start(&entries["margin-notes"]).0);
    assert!(s.link(&s.work, "desktop")["problem"].as_str().unwrap().contains("another Claude account"));
}

/// An id that ended stays dead, whatever `folders.json` comes back.
#[test]
fn a_reset_ends_every_id_for_good() {
    let s = Sandbox::new("dead");
    let store = s.base.join("margin/folders.json");
    s.connect(&s.work, "code");
    let entry = s.work_entries()["margin-work"].clone();
    let old = std::fs::read(&store).unwrap();
    assert!(!s.start(&entry).0);
    // Margin cannot see the id in this Reset: the file is lost.
    std::fs::remove_file(&store).unwrap();
    s.call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } }));
    let mut settings = s.call("boot", json!({}))["settings"].clone();
    settings["output_dir"] = json!(s.base.join("meetings").display().to_string());
    s.call("save_settings", json!({ "settings": settings }));
    std::fs::write(&store, &old).unwrap();
    assert!(s.start(&entry).0, "the old id reads again after a Reset");
    // A new click gives a new id that works, and a second Reset ends that one too.
    s.call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } }));
    s.call("save_settings", json!({ "settings": settings }));
    std::fs::write(&store, &old).unwrap();
    s.connect(&s.work, "code");
    let names = s.work_entries();
    let entry = names.as_object().unwrap().values().find(|e| *e != &entry).unwrap().clone();
    assert!(!s.start(&entry).0);
}

/// Margin looks who is signed in to Claude Code. When it cannot, that is a doubt.
#[test]
fn a_sign_in_file_that_cannot_be_read_closes_the_connection() {
    let s = Sandbox::new("unread");
    s.connect(&s.work, "code");
    let file = s.base.join("home/.claude-work/.claude.json");
    let entry = s.work_entries()["margin-work"].clone();
    let good = std::fs::read_to_string(&file).unwrap();
    assert!(!s.start(&entry).0);
    for broken in ["", "{ \"oauthAccount\": ", "not json"] {
        std::fs::write(&file, broken).unwrap();
        assert!(s.start(&entry).0, "{broken:?}");
        assert!(s.link(&s.work, "code")["problem"].as_str().unwrap().contains("could not read who is signed in"));
    }
    // A mark at the start of the file hides nothing.
    let other = json!({ "oauthAccount": { "emailAddress": "daniel@example.com" } });
    std::fs::write(&file, format!("\u{feff}{other}")).unwrap();
    assert!(s.start(&entry).0);
    std::fs::write(&file, format!("\u{feff}{good}")).unwrap();
    assert!(!s.start(&entry).0, "a readable file with nobody else in it");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(s.start(&entry).0, "it is there and cannot be read");
}

/// `folders.json` is damaged at the Reset, and the clock was ahead at the click. The Reset
/// still finds the id in the text.
#[test]
fn a_reset_ends_an_id_in_a_damaged_file() {
    let s = Sandbox::new("damaged");
    let store = s.base.join("margin/folders.json");
    s.connect(&s.work, "code");
    let entry = s.work_entries()["margin-work"].clone();
    let mut later: Value = serde_json::from_slice(&std::fs::read(&store).unwrap()).unwrap();
    later["connections"][0]["created"] = json!((chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339());
    std::fs::write(&store, later.to_string()).unwrap();
    assert!(!s.start(&entry).0);
    std::fs::write(&store, format!("{later}, cut")).unwrap();
    s.call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } }));
    let mut settings = s.call("boot", json!({}))["settings"].clone();
    settings["output_dir"] = json!(s.base.join("meetings").display().to_string());
    s.call("save_settings", json!({ "settings": settings }));
    std::fs::write(&store, later.to_string()).unwrap();
    assert!(s.start(&entry).0);
}

#[test]
fn an_old_entry_is_found_in_a_file_with_a_mark_at_its_start() {
    let s = Sandbox::new("old-bom");
    let text = json!({ "mcpServers": { "minutes": { "command": "npx", "args": ["minutes-mcp"] } } });
    std::fs::write(s.base.join("home/.claude-home/.claude.json"), format!("\u{feff}{text}")).unwrap();
    assert_eq!(s.call("old_claude_entries", json!({})).as_array().unwrap().len(), 1);
}

/// Windows has two versions of Claude Desktop, and each has its own settings file.
#[cfg(windows)]
#[test]
fn a_copy_in_the_other_claude_desktop_closes_the_connection() {
    let s = Sandbox::new("two-desktops");
    std::fs::create_dir_all(s.base.join("home/AppData/Local/Packages/Claude_pzs8sxrjxfjjc")).unwrap();
    s.connect(&s.work, "desktop");
    let packaged = s.base.join("home/AppData/Local/Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude/claude_desktop_config.json");
    let entry = s.entries(&packaged)["margin-work"].clone();
    assert!(!s.start(&entry).0);
    std::fs::create_dir_all(s.desktop_file().parent().unwrap()).unwrap();
    std::fs::write(s.desktop_file(), json!({ "mcpServers": { "x": entry } }).to_string()).unwrap();
    assert!(s.start(&entry).0);
}
