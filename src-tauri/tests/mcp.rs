//! `margin --mcp` (D113), through the real binary and its real protocol, in a sandbox.
//!
//! Every meeting holds a secret word of its place. The one rule: a connection gets the words
//! and the titles of its own folder, and nothing of any other place, in no answer and in no
//! error text.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const WORK_WORD: &str = "zebrawork";
const HOME_WORD: &str = "otterhome";
const LOOSE_WORD: &str = "lynxloose";
const HIDDEN_WORD: &str = "yakhidden";

/// Nothing of these may show up for the Work connection.
const FOREIGN: &[&str] = &[HOME_WORD, LOOSE_WORD, HIDDEN_WORD, "Garden", "Loose plan", "Secret salary", "Personal", "Not sorted"];

const WORK_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HOME_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn meeting(title: &str, word: &str, date: &str, extra: &str) -> String {
    format!(
        "---\ntitle: {title}\ntype: meeting\ndate: {date}\nduration: 25m\nattendees:\n- Maya Chen\n- Daniel Okafor\n{extra}---\n\n## Summary\n\n- We decided about {word}.\n\n## Action Items\n\n- [ ] @Maya Chen: send the {word} deck\n\n## Notes\n\n- {word} note\n\n## Transcript\n\n[SPEAKER_0 0:00] we talk about {word}\n[SPEAKER_1 0:09] and we ship on Friday\n"
    )
}

struct Sandbox {
    base: PathBuf,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let base = std::env::temp_dir().join(format!("margin-mcp-it-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for dir in ["margin", "home/.claude-work", "home/.claude-home", "meetings/Work", "meetings/Personal", "meetings/Hidden"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        let s = Sandbox { base };
        std::fs::write(s.base.join("margin/config.toml"), format!("output_dir = '{}'\n", s.root().display())).unwrap();
        s.put("Work/w.md", &meeting("Pricing review", WORK_WORD, "2026-12-22T15:00:00+00:00", ""));
        s.put("Personal/p.md", &meeting("Garden plan", HOME_WORD, "2026-12-21T10:00:00+00:00", ""));
        s.put("loose.md", &meeting("Loose plan", LOOSE_WORD, "2026-12-20T10:00:00+00:00", ""));
        s.put("Hidden/h.md", &meeting("Secret salary", HIDDEN_WORD, "2026-12-19T10:00:00+00:00", ""));
        s.write_store(&s.store());
        s
    }

    fn root(&self) -> PathBuf {
        self.base.join("meetings")
    }

    fn put(&self, at: &str, text: &str) -> PathBuf {
        let path = self.root().join(at);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn choice(&self, folder: &str, account: &str) -> Value {
        let dir = self.root().join(folder).canonicalize().unwrap();
        json!({ "config_dir": self.base.join("home").join(format!(".claude-{account}")), "email": format!("maya@{account}.example.com"), "org_id": format!("org-{account}"), "org_name": null, "dir": dir })
    }

    fn connection(&self, id: &str, folder: &str, account: &str) -> Value {
        json!({ "id": id, "folder": folder, "program": "code", "entry": "margin-x", "config_dir": self.base.join("home").join(format!(".claude-{account}")),
            "email": format!("maya@{account}.example.com"), "org_id": format!("org-{account}"), "created": "2026-12-24T09:00:00Z" })
    }

    fn store(&self) -> Value {
        json!({ "started": true, "hidden_from": {}, "claude_dirs": [], "folders": [
            { "id": "w", "name": "Work", "color": "clay", "rules": [], "claude": self.choice("Work", "work") },
            { "id": "p", "name": "Personal", "color": "blue", "rules": [], "claude": self.choice("Personal", "home") },
        ], "connections": [self.connection(WORK_ID, "w", "work"), self.connection(HOME_ID, "p", "home")] })
    }

    fn write_store(&self, store: &Value) {
        std::fs::write(self.base.join("margin/folders.json"), store.to_string()).unwrap();
    }

    fn change_store(&self, change: impl FnOnce(&mut Value)) {
        let mut store: Value = serde_json::from_slice(&std::fs::read(self.base.join("margin/folders.json")).unwrap()).unwrap();
        change(&mut store);
        self.write_store(&store);
    }

    fn serve(&self, connection: &str) -> Server {
        self.serve_with(connection, &[])
    }

    fn serve_with(&self, connection: &str, env: &[(&str, &Path)]) -> Server {
        let mut command = Command::new(env!("CARGO_BIN_EXE_margin"));
        // The tests may run inside a Claude Code session.
        for (name, _) in std::env::vars().filter(|(k, _)| k.starts_with("CLAUDE")) {
            command.env_remove(name);
        }
        let mut child = command
            .args(["--mcp", "--connection", connection])
            .envs(env.iter().map(|(k, v)| (*k, v.as_os_str())))
            .env("MARGIN_HOME", self.base.join("margin"))
            .env("HOME", self.base.join("home"))
            .env("USERPROFILE", self.base.join("home"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start margin --mcp");
        let input = child.stdin.take().unwrap();
        let (tx, lines) = mpsc::channel();
        let output = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let (etx, errors) = mpsc::channel();
        let stderr = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = etx.send(line);
            }
        });
        Server { child, input: Some(input), lines, errors, seen: String::new(), next: 0 }
    }

    /// Every file under the sandbox, with its size and time.
    fn tree(&self) -> Vec<(String, u64, std::time::SystemTime)> {
        let mut out = Vec::new();
        let mut stack = vec![self.base.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let meta = std::fs::symlink_metadata(e.path()).unwrap();
                if meta.is_dir() {
                    stack.push(e.path());
                } else {
                    out.push((e.path().strip_prefix(&self.base).unwrap().display().to_string(), meta.len(), meta.modified().unwrap()));
                }
            }
        }
        out.sort();
        out
    }
}

struct Server {
    child: Child,
    input: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    errors: mpsc::Receiver<String>,
    /// Every byte that the server wrote, out and err.
    seen: String,
    next: u64,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn send(&mut self, line: &str) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{line}").unwrap();
        input.flush().unwrap();
    }

    fn line(&mut self) -> Value {
        let line = self.lines.recv_timeout(Duration::from_secs(60)).expect("an answer");
        self.seen.push_str(&line);
        self.seen.push('\n');
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("stdout holds something else than a message: {e}: {line}"))
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string());
        let answer = self.line();
        assert_eq!(answer["id"], json!(id), "{answer}");
        answer
    }

    /// A tool call in the old protocol: (is it an error, the text).
    fn tool(&mut self, name: &str, arguments: Value) -> (bool, String) {
        let answer = self.request("tools/call", json!({ "name": name, "arguments": arguments }));
        let result = &answer["result"];
        assert!(result.is_object(), "{answer}");
        (result["isError"] == true, result["content"][0]["text"].as_str().unwrap().to_string())
    }

    fn list(&mut self) -> String {
        let (error, text) = self.tool("list_meetings", json!({}));
        assert!(!error, "{text}");
        text
    }

    fn read(&mut self, id: &str) -> (bool, String) {
        self.tool("read_meeting", json!({ "id": id }))
    }

    /// Refused: every tool answers the same error.
    fn refused(&mut self) -> String {
        let answers = [self.tool("list_meetings", json!({})), self.tool("search_meetings", json!({ "query": "plan" })), self.read("w")];
        assert!(answers.iter().all(|(error, _)| *error), "{answers:?}");
        assert!(answers.iter().all(|(_, text)| *text == answers[0].1), "{answers:?}");
        answers[0].1.clone()
    }

    fn drain_errors(&mut self) {
        while let Ok(line) = self.errors.recv_timeout(Duration::from_millis(100)) {
            self.seen.push_str(&line);
            self.seen.push('\n');
        }
    }

    fn never_saw(&mut self, words: &[&str]) {
        self.drain_errors();
        for word in words {
            assert!(!self.seen.contains(word), "the server wrote {word:?}:\n{}", self.seen);
        }
    }
}

// ---------------------------------------------------------------- the folder is the limit

#[test]
fn a_connection_sees_its_folder_only() {
    let s = Sandbox::new("only");
    let mut work = s.serve(WORK_ID);
    let list = work.list();
    assert!(list.contains("Pricing review") && list.contains("Maya Chen") && list.contains("25m"), "{list}");
    assert!(list.contains("1 meeting"), "{list}");
    let (error, found) = work.tool("search_meetings", json!({ "query": "friday ship" }));
    assert!(!error && found.contains("Pricing review"), "{found}");
    for query in [HOME_WORD, HIDDEN_WORD, "Garden plan", "loose"] {
        let (error, found) = work.tool("search_meetings", json!({ "query": query }));
        assert!(!error && !found.contains("Pricing review"), "{found}");
    }
    // A typo is corrected with the words of this folder only.
    let (_, found) = work.tool("search_meetings", json!({ "query": "otterhom" }));
    assert!(!found.contains(HOME_WORD), "{found}");
    let (_, found) = work.tool("search_meetings", json!({ "query": "zebrawrk" }));
    assert!(found.contains("Pricing review") && found.contains(WORK_WORD), "the typo is corrected inside the folder: {found}");
    let (error, text) = work.read("w");
    assert!(!error, "{text}");
    for part in [WORK_WORD, "send the", "Speaker 1", "and we ship on Friday", "Pricing review"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    work.never_saw(FOREIGN);
}

#[test]
fn an_id_never_names_a_file_outside_the_folder() {
    let s = Sandbox::new("ids");
    let mut work = s.serve(WORK_ID);
    let absolute = s.root().join("Personal/p.md").display().to_string();
    let answers: Vec<String> = [
        "p", "h", "loose", "../Personal/p", "..", ".", "", "Personal/p", "../loose", "w/../../Personal/p", &absolute, "..\\Personal\\p",
        "W", "w.md", "Work/w", "%2e%2e/Personal/p", "w\u{0}", " w", "w ", "p.md", "Hidden/h", "../Hidden/h",
    ]
    .iter()
    .map(|id| {
        let (error, text) = work.read(id);
        assert!(error, "{id:?}: {text}");
        text
    })
    .collect();
    assert!(answers.iter().all(|a| *a == answers[0]), "one answer for all of them: {answers:?}");
    for bad in [json!({}), json!({ "id": 7 }), json!({ "id": ["w"] }), json!({ "id": null }), json!({ "id": "w", "part": 0 }), json!({ "id": "w", "part": 99 }), json!({ "id": "w", "path": absolute })] {
        let (error, text) = work.tool("read_meeting", bad.clone());
        // An argument that the tool does not have changes nothing.
        assert!(error || text.contains(WORK_WORD), "{bad}: {text}");
    }
    work.never_saw(FOREIGN);
}

#[cfg(unix)]
#[test]
fn links_that_stay_in_the_folder_and_hard_links_are_not_meetings() {
    let s = Sandbox::new("links");
    std::os::unix::fs::symlink(s.root().join("Work/w.md"), s.root().join("Work/again.md")).unwrap();
    std::fs::hard_link(s.root().join("Personal/p.md"), s.root().join("Work/hard.md")).unwrap();
    // Everything below a folder belongs to it (D107), but no hidden directory.
    s.put("Work/Old/deep.md", &meeting("Deep talk", "molemeep", "2026-12-01T10:00:00+00:00", ""));
    s.put("Work/.trash/gone.md", &meeting("Loose plan", LOOSE_WORD, "2026-12-01T10:00:00+00:00", ""));
    s.put("Work/.w.md.margin-tmp-1-1", &meeting("Loose plan", LOOSE_WORD, "2026-12-01T10:00:00+00:00", ""));
    s.put("Work/.hidden.md", &meeting("Loose plan", LOOSE_WORD, "2026-12-01T10:00:00+00:00", ""));
    let mut work = s.serve(WORK_ID);
    // The hard link stops the whole connection, as it stops Ask.
    work.refused();
    std::fs::remove_file(s.root().join("Work/hard.md")).unwrap();
    let list = work.list();
    assert!(list.contains("2 meetings") && list.contains("- id: Old/deep"), "{list}");
    let (error, text) = work.read("Old/deep");
    assert!(!error && text.contains("molemeep"), "{text}");
    for id in ["again", "hard", "deep", "Old/Deep", "old/deep", "Old\\deep", "Old//deep", ".hidden", ".trash/gone"] {
        assert!(work.read(id).0, "{id}");
    }
    let (_, found) = work.tool("search_meetings", json!({ "query": HOME_WORD }));
    assert!(!found.contains("Garden"), "{found}");
    work.never_saw(FOREIGN);
}

#[cfg(unix)]
#[test]
fn a_link_that_leads_out_closes_the_connection() {
    let s = Sandbox::new("out");
    let mut work = s.serve(WORK_ID);
    work.list();
    for (at, to) in [("Work/p.md", "Personal/p.md"), ("Work/other", "Personal"), ("Work/dangling.md", "nowhere.md")] {
        std::os::unix::fs::symlink(s.root().join(to), s.root().join(at)).unwrap();
        let text = work.refused();
        assert!(!text.contains("other") && !text.contains("dangling") && !text.contains("p.md"), "{text}");
        std::fs::remove_file(s.root().join(at)).unwrap();
        work.list();
    }
    // The folder itself is a link to another folder.
    std::fs::rename(s.root().join("Work"), s.base.join("kept")).unwrap();
    std::os::unix::fs::symlink(s.root().join("Personal"), s.root().join("Work")).unwrap();
    work.refused();
    work.never_saw(FOREIGN);
}

#[test]
fn a_file_name_with_another_case_is_not_the_meeting() {
    let s = Sandbox::new("case");
    s.put("Work/Team-Sync.md", &meeting("Team sync", WORK_WORD, "2026-12-23T10:00:00+00:00", ""));
    let mut work = s.serve(WORK_ID);
    assert!(!work.read("Team-Sync").0);
    for id in ["team-sync", "TEAM-SYNC"] {
        assert!(work.read(id).0, "{id}");
    }
}

// ---------------------------------------------------------------- every call checks again

#[test]
fn a_folder_that_turns_to_no_claude_closes_between_two_calls() {
    let s = Sandbox::new("noclaude");
    let mut work = s.serve(WORK_ID);
    work.list();
    let good = s.store();
    s.change_store(|v| v["folders"][0]["claude"] = Value::Null);
    let text = work.refused();
    assert!(!text.contains("Work"), "{text}");
    s.write_store(&good);
    work.list();
    // Another account, another organization, another config folder.
    for (key, value) in [("email", "daniel@example.com"), ("org_id", "org-other"), ("config_dir", "/somewhere/else")] {
        s.change_store(|v| v["folders"][0]["claude"][key] = json!(value));
        work.refused();
        s.write_store(&good);
    }
    // The folder is now in another place than the choice was made for.
    s.change_store(|v| v["folders"][0]["claude"]["dir"] = json!(s.root().join("Personal")));
    work.refused();
    work.never_saw(FOREIGN);
}

#[test]
fn a_removed_connection_and_a_deleted_folder_get_nothing() {
    let s = Sandbox::new("removed");
    let mut work = s.serve(WORK_ID);
    work.list();
    s.change_store(|v| {
        v["connections"].as_array_mut().unwrap().remove(0);
    });
    work.refused();
    s.write_store(&s.store());
    work.list();
    s.change_store(|v| {
        v["folders"].as_array_mut().unwrap().remove(0);
    });
    work.refused();
    s.write_store(&s.store());
    std::fs::rename(s.root().join("Work"), s.root().join("Renamed by hand")).unwrap();
    work.refused();
    // Ids that were never given.
    for id in ["", "cccccccccccccccccccccccccccccccc", "../folders", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "w"] {
        s.serve(id).refused();
    }
    work.never_saw(FOREIGN);
}

#[test]
fn a_connection_never_changes_to_another_folder() {
    let s = Sandbox::new("swap");
    let mut work = s.serve(WORK_ID);
    // An entry of the folder list that names the directory of another folder.
    s.change_store(|v| {
        let mut same = v["folders"][0].clone();
        same["id"] = json!("x");
        same["name"] = json!("work");
        v["folders"].as_array_mut().unwrap().push(same);
    });
    if s.root().join("work").exists() {
        work.refused();
    }
    s.write_store(&s.store());
    // The connection now points at Personal, with the account of Work: not the same account.
    s.change_store(|v| v["connections"][0]["folder"] = json!("p"));
    work.refused();
    work.never_saw(FOREIGN);
}

#[test]
fn a_meeting_that_moves_out_or_goes_is_gone_at_the_next_call() {
    let s = Sandbox::new("moved");
    s.put("Work/x.md", &meeting("Budget talk", "ibexbudget", "2026-12-23T10:00:00+00:00", ""));
    let mut work = s.serve(WORK_ID);
    assert!(work.list().contains("2 meetings"));
    assert!(!work.read("x").0);
    for to in ["Personal/x.md", "Hidden/x.md", "x.md"] {
        std::fs::rename(s.root().join("Work/x.md"), s.root().join(to)).unwrap();
        assert!(!work.list().contains("Budget talk"), "{to}");
        assert!(work.read("x").0, "{to}");
        let (_, found) = work.tool("search_meetings", json!({ "query": "ibexbudget" }));
        assert!(!found.contains("Budget talk"), "{to}: {found}");
        std::fs::rename(s.root().join(to), s.root().join("Work/x.md")).unwrap();
        assert!(!work.read("x").0, "{to}");
    }
    // Deleted.
    std::fs::remove_file(s.root().join("Work/x.md")).unwrap();
    assert!(work.read("x").0);
    assert!(work.list().contains("1 meeting"));
    // Another file takes the name of the one that left: the new one is read, never a copy.
    s.put("Work/x.md", &meeting("Budget walk", "ibexbudget", "2026-12-23T10:00:00+00:00", ""));
    assert!(work.list().contains("Budget walk"));
    work.never_saw(FOREIGN);
}

/// Core still writes the file, and the user already hid the meeting or gave it to another
/// folder (placement.rs). The file is still here, and it counts as gone.
#[test]
fn a_meeting_that_waits_to_move_out_is_gone_already() {
    let s = Sandbox::new("waiting");
    let x = s.put("Work/x.md", &meeting("Budget talk", "ibexbudget", "2026-12-23T10:00:00+00:00", ""));
    let jobs = s.base.join("margin/state/jobs");
    std::fs::create_dir_all(&jobs).unwrap();
    std::fs::create_dir_all(s.base.join("margin/drafts")).unwrap();
    let job = json!({ "id": "job1", "mode": "meeting", "content_type": "meeting", "title": null, "audio_path": jobs.join("job1.wav"), "state": "queued",
        "created_at": "2026-12-23T10:00:00+00:00", "output_path": x });
    std::fs::write(jobs.join("job1.json"), job.to_string()).unwrap();
    let mut work = s.serve(WORK_ID);
    assert!(work.list().contains("Budget talk"));
    for place in ["hidden", "p", ""] {
        std::fs::write(s.base.join("margin/drafts/job1.folder"), place).unwrap();
        assert!(!work.list().contains("Budget talk"), "{place:?}");
        assert!(work.read("x").0, "{place:?}");
    }
    std::fs::write(s.base.join("margin/drafts/job1.folder"), "w").unwrap();
    assert!(work.list().contains("Budget talk"));
}

#[test]
fn a_restricted_meeting_is_not_for_an_agent() {
    let s = Sandbox::new("restricted");
    for (file, line) in [("r1", "sensitivity: restricted\n"), ("r2", "sensitivity: Restricted\n"), ("r3", "sensitivity:\n"), ("r4", "sensitivity: top-secret\n")] {
        s.put(&format!("Work/{file}.md"), &meeting("Loose plan", LOOSE_WORD, "2026-12-23T10:00:00+00:00", line));
    }
    s.put("Work/n.md", &meeting("Open talk", "gnuopen", "2026-12-23T11:00:00+00:00", "sensitivity: normal\n"));
    let mut work = s.serve(WORK_ID);
    let list = work.list();
    assert!(list.contains("2 meetings") && list.contains("Open talk"), "{list}");
    for id in ["r1", "r2", "r3", "r4"] {
        assert!(work.read(id).0, "{id}");
    }
    work.tool("search_meetings", json!({ "query": LOOSE_WORD }));
    let (_, found) = work.tool("search_meetings", json!({ "query": "lynxloos" }));
    assert!(!found.contains(LOOSE_WORD), "{found}");
    work.seen.clear();
    work.list();
    work.never_saw(&[LOOSE_WORD]);
}

/// The first builds with snapshots of the screen wrote their text into the meeting file (D222).
#[test]
fn what_was_on_the_screen_is_not_for_an_agent() {
    let s = Sandbox::new("screens");
    let text = meeting("Work plan", WORK_WORD, "2026-12-23T10:00:00+00:00", "")
        .replace("## Transcript", "## Screens\n\n### 10:32:15 · zoom.us\n\n![Screen at 10:32](w.screens/103215.png)\n\n> gnuscreen\n\n## Transcript");
    s.put("Work/w.md", &text);
    let mut work = s.serve(WORK_ID);
    let (error, read) = work.read("w");
    assert!(!error && read.contains(WORK_WORD) && read.contains("we ship on Friday"), "{read}");
    work.tool("search_meetings", json!({ "query": "ship on friday" }));
    let (_, found) = work.tool("search_meetings", json!({ "query": "gnuscreem" }));
    assert!(!found.contains("gnuscreen"), "{found}");
    work.never_saw(&["gnuscreen"]);
}

#[test]
fn a_broken_folder_file_closes_everything() {
    let s = Sandbox::new("broken");
    let mut work = s.serve(WORK_ID);
    let file = s.base.join("margin/folders.json");
    let good = s.store();
    let mut off = good.clone();
    off["started"] = json!(false);
    let cut = good.to_string()[..good.to_string().len() / 2].to_string();
    for bad in ["".to_string(), "{".into(), "[]".into(), "{}".into(), cut] {
        std::fs::write(&file, &bad).unwrap();
        work.refused();
    }
    std::fs::remove_file(&file).unwrap();
    work.refused();
    // Folders in the file count as the wall, whatever `started` says (D107).
    std::fs::write(&file, off.to_string()).unwrap();
    work.list();
    s.write_store(&good);
    work.list();
    // A config with another meetings folder: the choice was for another place.
    std::fs::write(s.base.join("margin/config.toml"), "output_dir = '/nowhere'\n").unwrap();
    work.refused();
    std::fs::write(s.base.join("margin/config.toml"), "output_dir = [\n").unwrap();
    work.refused();
    work.never_saw(FOREIGN);
}

/// Claude Code writes who is signed in to its config folder. When that names another person
/// than the folder's account, the connection closes.
#[test]
fn another_sign_in_in_the_config_folder_closes_the_connection() {
    let s = Sandbox::new("signin");
    let file = s.base.join("home/.claude-work/.claude.json");
    let mut work = s.serve(WORK_ID);
    let who = |email: &str, org: &str| json!({ "oauthAccount": { "emailAddress": email, "organizationUuid": org } }).to_string();
    for (email, org, open) in [("maya@work.example.com", "org-work", true), ("MAYA@work.example.com", "org-work", true), ("maya@home.example.com", "org-home", false), ("maya@work.example.com", "org-personal", false)] {
        std::fs::write(&file, who(email, org)).unwrap();
        assert_eq!(!work.tool("list_meetings", json!({})).0, open, "{email} {org}");
    }
    // The entry runs under the config folder of another account.
    std::fs::write(&file, "{}").unwrap();
    let mine = s.base.join("home/.claude-work");
    let other = s.base.join("home/.claude-home");
    assert!(!s.serve_with(WORK_ID, &[("CLAUDE_CONFIG_DIR", &mine)]).tool("list_meetings", json!({})).0);
    assert!(s.serve_with(WORK_ID, &[("CLAUDE_CONFIG_DIR", &other)]).tool("list_meetings", json!({})).0);
    // No word about an account: nothing to compare with.
    for text in ["{}", r#"{"oauthAccount": null}"#] {
        std::fs::write(&file, text).unwrap();
        work.list();
    }
    // A file that is there and cannot be read is a doubt, not a pass.
    std::fs::write(&file, "not json").unwrap();
    work.refused();
}

#[test]
fn two_connections_work_side_by_side() {
    let s = Sandbox::new("two");
    let (mut work, mut home) = (s.serve(WORK_ID), s.serve(HOME_ID));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..25 {
                assert!(work.list().contains("Pricing review"));
                assert!(work.read("p").0);
            }
        });
        scope.spawn(|| {
            for _ in 0..25 {
                assert!(home.list().contains("Garden plan"));
                assert!(home.read("w").0);
            }
        });
    });
    work.never_saw(FOREIGN);
    home.never_saw(&[WORK_WORD, LOOSE_WORD, HIDDEN_WORD, "Pricing", "Loose plan", "Secret salary"]);
}

#[test]
fn reading_changes_no_file_of_a_meeting() {
    let s = Sandbox::new("readonly");
    let before = s.tree();
    let mut work = s.serve(WORK_ID);
    work.list();
    work.tool("search_meetings", json!({ "query": "friday" }));
    work.read("w");
    drop(work.input.take());
    assert!(work.child.wait().unwrap().success(), "the server ends when its input closes");
    let after = s.tree();
    let new: Vec<&String> = after.iter().filter(|a| !before.contains(a)).map(|(name, ..)| name).collect();
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].replace('\\', "/").starts_with("margin/mcp-reads/"), "{new:?}");
    assert!(before.iter().all(|b| after.contains(b)), "a file changed or went");
}

#[test]
fn a_connection_that_is_refused_leaves_no_time_of_a_read() {
    let s = Sandbox::new("nostamp");
    s.change_store(|v| v["folders"][0]["claude"] = Value::Null);
    s.serve(WORK_ID).refused();
    assert!(!s.base.join("margin/mcp-reads").exists());
}

// ---------------------------------------------------------------- the protocol

#[test]
fn the_old_handshake_and_the_tool_list() {
    let s = Sandbox::new("legacy");
    let mut work = s.serve(WORK_ID);
    for (asked, given) in [("2025-11-25", "2025-11-25"), ("2025-06-18", "2025-06-18"), ("2024-11-05", "2024-11-05"), ("1900-01-01", "2025-11-25")] {
        let answer = work.request("initialize", json!({ "protocolVersion": asked, "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }));
        let result = &answer["result"];
        assert_eq!(result["protocolVersion"], given);
        assert!(result["capabilities"]["tools"].is_object() && result["serverInfo"]["name"] == "margin");
        assert!(result["instructions"].as_str().unwrap().contains("Work"));
    }
    work.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string());
    work.send(&json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 1 } }).to_string());
    assert!(work.request("ping", json!({}))["result"].is_object(), "a notification gets no answer");
    let answer = work.request("tools/list", json!({}));
    let tools = answer["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.iter().map(|t| t["name"].as_str().unwrap()).collect::<Vec<_>>(), ["list_meetings", "search_meetings", "read_meeting"]);
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert!(tool["description"].as_str().unwrap().len() > 60);
    }
}

#[test]
fn the_current_protocol_needs_no_handshake() {
    let s = Sandbox::new("modern");
    let mut work = s.serve(WORK_ID);
    let meta = |version: &str| json!({ "io.modelcontextprotocol/protocolVersion": version, "io.modelcontextprotocol/clientCapabilities": {}, "io.modelcontextprotocol/clientInfo": { "name": "t", "version": "1" } });
    let answer = work.request("server/discover", json!({ "_meta": meta("2026-07-28") }));
    let result = &answer["result"];
    assert_eq!(result["resultType"], "complete");
    assert_eq!(result["supportedVersions"][0], "2026-07-28");
    assert!(result["capabilities"]["tools"].is_object() && result["ttlMs"].is_u64() && result["cacheScope"] == "private");
    let answer = work.request("tools/list", json!({ "_meta": meta("2026-07-28") }));
    assert!(answer["result"]["resultType"] == "complete" && answer["result"]["ttlMs"].is_u64() && answer["result"]["cacheScope"] == "private");
    let answer = work.request("tools/call", json!({ "_meta": meta("2026-07-28"), "name": "list_meetings", "arguments": {} }));
    assert!(answer["result"]["resultType"] == "complete" && answer["result"]["content"][0]["text"].as_str().unwrap().contains("Pricing review"), "{answer}");
    let answer = work.request("tools/list", json!({ "_meta": meta("2031-01-01") }));
    assert_eq!(answer["error"]["code"], -32022);
    assert_eq!(answer["error"]["data"]["requested"], "2031-01-01");
    assert!(answer["error"]["data"]["supported"].as_array().unwrap().contains(&json!("2026-07-28")));
    let answer = work.request("tools/list", json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } }));
    assert_eq!(answer["error"]["code"], -32602);
}

#[test]
fn bad_messages_get_an_error_and_the_server_goes_on() {
    let s = Sandbox::new("bad");
    let mut work = s.serve(WORK_ID);
    for (line, code) in [("{", -32700), ("[1]", -32600), ("42", -32600), (r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, -32600), (r#"{"jsonrpc":"2.0","id":1}"#, -32600)] {
        work.send(line);
        assert_eq!(work.line()["error"]["code"], code, "{line}");
    }
    assert_eq!(work.request("resources/list", json!({}))["error"]["code"], -32601);
    assert_eq!(work.request("tools/call", json!({ "name": "delete_meeting", "arguments": {} }))["error"]["code"], -32602);
    work.send("");
    work.send(&format!(r#"{{"jsonrpc":"2.0","id":"big","method":"ping","params":{{"x":"{}"}}}}"#, "y".repeat(3_000_000)));
    assert_eq!(work.line()["error"]["code"], -32600, "a line over the limit");
    work.list();
}

// ---------------------------------------------------------------- size

#[test]
fn a_very_large_library_answers_fast() {
    let s = Sandbox::new("large");
    for n in 0..3000 {
        let date = format!("2025-{:02}-{:02}T10:00:00+00:00", n % 12 + 1, n % 28 + 1);
        s.put(&format!("Work/m{n:04}.md"), &meeting(&format!("Weekly {n}"), WORK_WORD, &date, ""));
        s.put(&format!("Personal/m{n:04}.md"), &meeting(&format!("Garden {n}"), HOME_WORD, &date, ""));
    }
    let mut work = s.serve(WORK_ID);
    let started = Instant::now();
    let list = work.list();
    let first = started.elapsed();
    assert!(list.contains("3001 meetings") && list.len() < 20_000, "{} bytes", list.len());
    let started = Instant::now();
    work.list();
    let again = started.elapsed();
    let started = Instant::now();
    let (_, found) = work.tool("search_meetings", json!({ "query": "Weekly 1234" }));
    let search = started.elapsed();
    assert!(found.contains("Weekly 1234") && found.len() < 20_000, "{found}");
    println!("3001 meetings: first list {first:?}, next list {again:?}, search {search:?}");
    assert!(first < Duration::from_secs(20) && again < Duration::from_secs(5) && search < Duration::from_secs(10));
    work.never_saw(FOREIGN);
}

#[test]
fn a_long_list_comes_in_pages() {
    let s = Sandbox::new("pages");
    for n in 0..120 {
        s.put(&format!("Work/m{n:03}.md"), &meeting(&format!("Standup {n:03}"), WORK_WORD, &format!("2026-11-{:02}T{:02}:00:00+00:00", n % 28 + 1, n % 24), ""));
    }
    let mut work = s.serve(WORK_ID);
    let mut seen = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let args = if cursor.is_null() { json!({}) } else { json!({ "cursor": cursor }) };
        let (error, text) = work.tool("list_meetings", args);
        assert!(!error, "{text}");
        seen.extend(text.lines().filter_map(|l| l.strip_prefix("- id: ")).map(String::from));
        match text.split("cursor \"").nth(1).and_then(|r| r.split('"').next()) {
            Some(next) => cursor = json!(next),
            None => break,
        }
    }
    assert_eq!(seen.len(), 121);
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 121);
    assert_eq!(seen[0], "w", "newest first");
    let (_, text) = work.tool("list_meetings", json!({ "from": "2026-12-22", "to": "2026-12-22" }));
    assert!(text.contains("Pricing review") && !text.contains("Standup"), "{text}");
    let (_, text) = work.tool("list_meetings", json!({ "person": "okaf" }));
    assert!(text.contains("121 meetings"), "{text}");
    let (_, text) = work.tool("list_meetings", json!({ "person": "nobody" }));
    assert!(text.contains("No meetings"), "{text}");
    for bad in [json!({ "from": "yesterday" }), json!({ "to": "2026-13-01" }), json!({ "cursor": "x" }), json!({ "from": 5 })] {
        assert!(work.tool("list_meetings", bad.clone()).0, "{bad}");
    }
}

#[test]
fn a_very_long_meeting_comes_in_parts() {
    let s = Sandbox::new("long");
    let mut text = meeting("All day", WORK_WORD, "2026-12-23T10:00:00+00:00", "speaker_map:\n- speaker_label: SPEAKER_0\n  name: Maya Chen\n  confidence: high\n  source: manual\n");
    for n in 0..4000 {
        text.push_str(&format!("[SPEAKER_{} {}:{:02}] turn number{n:05} \u{915}\u{93e}\u{92e} and more words here\n", n % 3, n / 6, n % 6 * 10));
    }
    s.put("Work/long.md", &text);
    let mut work = s.serve(WORK_ID);
    let (error, first) = work.read("long");
    assert!(!error, "{first}");
    let parts: usize = first.split("Part 1 of ").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).unwrap().parse().unwrap();
    assert!(parts > 5 && first.contains("Maya Chen 0:00]") && first.contains("part 2"), "{parts}");
    let mut all = String::new();
    for part in 1..=parts {
        let (error, text) = work.tool("read_meeting", json!({ "id": "long", "part": part }));
        assert!(!error && text.chars().count() <= 21_000, "part {part}: {}", text.chars().count());
        all.push_str(&text);
    }
    for n in 0..4000 {
        assert_eq!(all.matches(&format!("number{n:05}")).count(), 1, "turn {n}");
    }
    assert!(all.contains("Speaker 3") && all.contains("Maya Chen"));
    let (_, short) = work.tool("read_meeting", json!({ "id": "long", "transcript": false }));
    assert!(short.contains("send the") && !short.contains("number00007"), "{short}");
}
