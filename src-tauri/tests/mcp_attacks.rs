//! Attacks on "Connect Claude" (D113), from an independent review. Each test says what must
//! hold, so a test that fails is a hole. They use the real backend, the real entry that it
//! writes, and a stand-in for `claude` (tests/fake/claude_mcp.rs).

mod attack;
use attack::*;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

struct Rig {
    s: Sandbox,
    work: String,
    home: String,
}

fn rig(name: &str) -> Rig {
    let s = Sandbox::new(&format!("mcp-{name}"), "claude_mcp.rs");
    let (work, home) = s.two_folders();
    s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", false));
    s.put("Personal/p.md", &meeting("Garden plan", HOME_WORD, "", false));
    s.put("n.md", &meeting("Loose plan", LOOSE_WORD, "", false));
    Rig { s, work, home }
}

/// A Claude program that started the entry and keeps it running.
struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    /// (refused, the text)
    fn tool(&mut self, name: &str, arguments: Value) -> (bool, String) {
        writeln!(self.input, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": arguments } })).unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        (answer["result"]["isError"] == true, answer["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string())
    }

    fn list(&mut self) -> (bool, String) {
        self.tool("list_meetings", json!({}))
    }
}

impl Rig {
    fn connect(&self, folder: &str, program: &str) -> Result<Value, String> {
        self.s.margin.try_call("connect_claude", json!({ "id": folder, "program": program }))
    }

    fn desktop(&self) -> PathBuf {
        let dir = if cfg!(target_os = "macos") { "home/Library/Application Support/Claude" } else if cfg!(windows) { "home/AppData/Roaming/Claude" } else { "home/.config/Claude" };
        self.s.base.join(dir).join("claude_desktop_config.json")
    }

    fn put_desktop(&self, bytes: &[u8]) {
        std::fs::create_dir_all(self.desktop().parent().unwrap()).unwrap();
        std::fs::write(self.desktop(), bytes).unwrap();
    }

    fn code_entry(&self) -> Value {
        let text = std::fs::read_to_string(self.s.base.join("home/.claude-work/.claude.json")).unwrap();
        let settings: Value = serde_json::from_str(&text).unwrap();
        settings["mcpServers"]["margin-work"].clone()
    }

    fn connection_id(&self, folder: &str, program: &str) -> String {
        self.s.margin.call("connect_state", json!({ "id": folder }))[program]["link"]["id"].as_str().unwrap().to_string()
    }

    fn disconnect(&self, folder: &str, program: &str) {
        self.s.margin.call("disconnect_claude", json!({ "connection": self.connection_id(folder, program) }));
    }

    fn start(&self, entry: &Value) -> Client {
        let mut command = Command::new(entry["command"].as_str().unwrap());
        environment(&mut command, &self.s.base);
        command.args(entry["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()));
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        Client { input: child.stdin.take().unwrap(), output: BufReader::new(child.stdout.take().unwrap()), child }
    }
}

// ---------------------------------------------------------------- can it come back?

/// "Disconnect ends the connection, and it does not come back" (D113). A backup program puts
/// the old `folders.json` there, and a copy of the entry is still somewhere.
#[test]
fn a_disconnected_id_stays_dead_when_an_old_folders_file_returns() {
    let r = rig("restore");
    r.connect(&r.work, "code").unwrap();
    let entry = r.code_entry();
    let old = std::fs::read(r.s.store()).unwrap();
    assert!(!r.start(&entry).list().0);
    r.disconnect(&r.work, "code");
    assert!(r.start(&entry).list().0, "dead after Disconnect");
    std::fs::write(r.s.store(), old).unwrap();
    let (refused, text) = r.start(&entry).list();
    assert!(refused, "the old id reads again: {text}");
}

#[test]
fn a_reset_and_an_old_margin_end_every_connection() {
    let r = rig("reset");
    r.connect(&r.work, "code").unwrap();
    let entry = r.code_entry();
    // A Margin from before D113 does not know the records, and writes the file without them.
    let before = std::fs::read(r.s.store()).unwrap();
    let mut store: Value = serde_json::from_slice(&before).unwrap();
    store.as_object_mut().unwrap().remove("connections");
    std::fs::write(r.s.store(), store.to_string()).unwrap();
    assert!(r.start(&entry).list().0);
    std::fs::write(r.s.store(), before).unwrap();
    let mut open = r.start(&entry);
    assert!(!open.list().0);
    r.s.margin.call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } }));
    assert!(open.list().0, "a server that runs is closed too");
}

#[test]
fn a_folder_that_takes_the_name_of_another_one_does_not_take_its_connection() {
    let r = rig("swap");
    r.connect(&r.work, "code").unwrap();
    let mut client = r.start(&r.code_entry());
    r.s.margin.call("rename_folder", json!({ "id": r.work, "name": "Client" }));
    r.s.margin.call("rename_folder", json!({ "id": r.home, "name": "Work" }));
    let (refused, text) = client.list();
    assert!(!refused && text.contains("\"Client\"") && text.contains("Work plan") && !text.contains("Garden"), "{text}");
}

// ---------------------------------------------------------------- another account

/// The other account has a copy of the entry. Margin looks for it, and cannot always read
/// the file, or does not know the form of the entry.
#[test]
fn a_copy_in_a_file_with_a_bom_closes_the_connection() {
    let r = rig("bom");
    r.connect(&r.work, "code").unwrap();
    let entry = r.code_entry();
    let copy = json!({ "mcpServers": { "x": entry } }).to_string();
    let other = r.s.base.join("home/.claude-home/.claude.json");
    std::fs::write(&other, &copy).unwrap();
    assert!(r.start(&entry).list().0, "found in a plain file");
    std::fs::write(&other, format!("\u{feff}{copy}")).unwrap();
    assert!(r.start(&entry).list().0, "a file that Margin cannot read counts as no copy");
}

#[test]
fn a_copy_that_a_shell_starts_closes_the_connection() {
    let r = rig("shell");
    r.connect(&r.work, "code").unwrap();
    let entry = r.code_entry();
    let line = format!("margin {}", entry["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect::<Vec<_>>().join(" "));
    std::fs::write(r.s.base.join("home/.claude-home/.claude.json"), json!({ "mcpServers": { "x": { "command": "sh", "args": ["-c", line] } } }).to_string()).unwrap();
    assert!(r.start(&entry).list().0, "the id is in the other config, inside a longer argument");
}

/// Two config folders with one settings file, as people make it to share their servers. Each
/// folder has its own sign-in.
#[test]
fn a_settings_file_that_two_accounts_share_gets_no_connection() {
    let r = rig("shared");
    r.connect(&r.work, "code").unwrap();
    let entry = r.code_entry();
    let other = r.s.base.join("home/.claude-home/.claude.json");
    std::fs::remove_file(&other).unwrap();
    let shared = r.s.base.join("home/.claude-work/.claude.json");
    #[cfg(unix)]
    std::os::unix::fs::symlink(shared, &other).unwrap();
    // Windows lets a normal user do this only in Developer Mode.
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(shared, &other).is_err() {
        return println!("not tested: this computer allows no file links");
    }
    assert!(r.start(&entry).list().0, "the other account has the entry too");
}

/// Claude Desktop has one sign-in at a time. With both folders there, one of them reaches the
/// account of the other for sure. Margin has both records, so it can see that.
#[test]
fn claude_desktop_never_gets_two_folders_with_two_accounts() {
    let r = rig("both");
    r.connect(&r.work, "desktop").unwrap();
    let second = r.connect(&r.home, "desktop");
    let config: Value = serde_json::from_slice(&std::fs::read(r.desktop()).unwrap()).unwrap();
    let read: Vec<String> = config["mcpServers"].as_object().unwrap().values().map(|entry| r.start(entry).list().1).collect();
    let all = read.join("\n");
    assert!(second.is_err() && !(all.contains("Work plan") && all.contains("Garden plan")), "one Claude Desktop reads both folders");
}

// ---------------------------------------------------------------- during a call

/// One meeting goes between the two folders while Claude lists, searches and reads. No call
/// that starts after it left may show it.
#[test]
fn a_meeting_that_moves_during_the_calls_never_shows_after_it_left() {
    let r = rig("churn");
    r.connect(&r.work, "code").unwrap();
    let entry = r.code_entry();
    let mut path = r.s.put("Work/moving.md", &meeting("Moving plan", "molemeep", "", false));
    let done = AtomicBool::new(false);
    // (the time before the request, the tool)
    let shown: Mutex<Vec<(u128, u128, &str)>> = Mutex::new(vec![]);
    let mut away: Vec<(u128, u128)> = vec![];
    let count = Mutex::new(0);
    std::thread::scope(|t| {
        for (tool, arguments) in [("list_meetings", json!({})), ("search_meetings", json!({ "query": "molemeep" })), ("read_meeting", json!({ "id": "moving" }))] {
            let (entry, shown, done, count, r) = (&entry, &shown, &done, &count, &r);
            t.spawn(move || {
                let mut client = r.start(entry);
                while !done.load(Ordering::SeqCst) {
                    let from = now();
                    let (_, text) = client.tool(tool, arguments.clone());
                    assert!(!text.contains("Garden") && !text.contains(HOME_WORD) && !text.contains(LOOSE_WORD), "{text}");
                    *count.lock().unwrap() += 1;
                    if text.contains("Moving plan") || text.contains("molemeep") {
                        shown.lock().unwrap().push((from, now(), tool));
                    }
                }
            });
        }
        for n in 0..24 {
            std::thread::sleep(Duration::from_millis(n * 37 % 150));
            let before = now();
            path = r.s.margin.move_to(&path, if n % 2 == 0 { &r.home } else { &r.work }).unwrap();
            if n % 2 == 0 {
                away.push((now(), u128::MAX));
            } else {
                away.last_mut().unwrap().1 = before;
            }
        }
        done.store(true, Ordering::SeqCst);
    });
    let shown = shown.into_inner().unwrap();
    assert!(shown.len() > 20, "{} of {} answers had it", shown.len(), count.into_inner().unwrap());
    for (from, to, tool) in shown {
        // The clock has whole milliseconds.
        assert!(!away.iter().any(|(left, back)| from > *left + 1 && to + 1 < *back), "{tool} showed a meeting that was in the other folder");
    }
}

/// Another program changes a file of the folder into a link, a hard link and a directory
/// link to Personal, and back, as fast as it can.
#[cfg(unix)]
#[test]
fn a_file_that_turns_into_a_link_during_a_call_is_never_read() {
    let r = rig("links");
    r.connect(&r.work, "code").unwrap();
    let entry = r.code_entry();
    let (root, tmp) = (r.s.root(), r.s.base.join("tmp"));
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::create_dir_all(root.join("Personal/d")).unwrap();
    std::fs::write(root.join("Personal/d/x.md"), meeting("Garden plan", HOME_WORD, "", false)).unwrap();
    std::fs::create_dir_all(root.join("Work/d")).unwrap();
    std::fs::write(root.join("Work/d/x.md"), meeting("Fine plan", WORK_WORD, "", false)).unwrap();
    let done = AtomicBool::new(false);
    let (open, calls) = (Mutex::new(0), Mutex::new(0));
    std::thread::scope(|t| {
        t.spawn(|| {
            let mut n = 0;
            while !done.load(Ordering::SeqCst) {
                n += 1;
                let next = tmp.join("next");
                let _ = match n % 3 {
                    0 => std::os::unix::fs::symlink(root.join("Personal/p.md"), &next),
                    1 => std::fs::hard_link(root.join("Personal/p.md"), &next),
                    _ => Ok(()),
                };
                if next.symlink_metadata().is_ok() {
                    let _ = std::fs::rename(&next, root.join("Work/x.md"));
                }
                let _ = std::fs::write(&next, meeting("Fine plan", WORK_WORD, "", false));
                let _ = std::fs::rename(&next, root.join("Work/x.md"));
                let _ = std::fs::rename(root.join("Work/d"), tmp.join("d"));
                let _ = std::os::unix::fs::symlink(root.join("Personal/d"), root.join("Work/d"));
                let _ = std::fs::remove_file(root.join("Work/d"));
                let _ = std::fs::rename(tmp.join("d"), root.join("Work/d"));
                if n % 4 == 0 {
                    std::thread::sleep(Duration::from_millis(3));
                }
            }
        });
        let mut readers = vec![];
        for _ in 0..3 {
            readers.push(t.spawn(|| {
                let mut client = r.start(&entry);
                for _ in 0..150 {
                    for (tool, arguments) in [("list_meetings", json!({})), ("search_meetings", json!({ "query": "plan" })), ("read_meeting", json!({ "id": "x" })), ("read_meeting", json!({ "id": "d/x" }))] {
                        let (refused, text) = client.tool(tool, arguments);
                        *calls.lock().unwrap() += 1;
                        *open.lock().unwrap() += usize::from(!refused);
                        if text.contains("Garden") || text.contains(HOME_WORD) {
                            return Err(format!("{tool} read Personal: {text}"));
                        }
                    }
                }
                Ok(())
            }));
        }
        let results: Vec<_> = readers.into_iter().map(|r| r.join().unwrap()).collect();
        done.store(true, Ordering::SeqCst);
        for result in results {
            result.unwrap();
        }
    });
    let (open, calls) = (open.into_inner().unwrap(), calls.into_inner().unwrap());
    println!("{open} of {calls} calls got through the checks");
    assert!(open > 20, "the test must reach the read: {open} of {calls}");
}

// ---------------------------------------------------------------- the entry

#[test]
fn the_entry_has_the_id_and_nothing_else_about_the_user() {
    let r = rig("entry");
    r.connect(&r.work, "code").unwrap();
    r.connect(&r.work, "desktop").unwrap();
    let desktop: Value = serde_json::from_slice(&std::fs::read(r.desktop()).unwrap()).unwrap();
    for entry in [r.code_entry(), desktop["mcpServers"]["margin-work"].clone()] {
        let keys: Vec<&str> = entry["env"].as_object().into_iter().flatten().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["MARGIN_HOME"], "only in a sandbox");
        assert_eq!(entry["args"].as_array().unwrap().len(), 3);
        let text = entry.to_string();
        for private in [WORK, HOME, "org-", "meetings", "Personal", r.work.as_str()] {
            assert!(!text.contains(private), "{private}: {text}");
        }
    }
    r.s.only_the_stand_in_ran();
}

// ---------------------------------------------------------------- the config of Claude Desktop

/// Each form of the file: connect and disconnect leave every other byte, or refuse and
/// change nothing.
#[test]
fn the_desktop_config_survives_every_form() {
    let r = rig("forms");
    let mut kept = 0;
    let forms: Vec<Vec<u8>> = [
        "{\r\n  \"a\": 1,\r\n  \"mcpServers\": {\r\n    \"x\": {\"command\": \"y\"}\r\n  }\r\n}\r\n",
        "\u{feff}{\n\t\"mcpServers\": {\n\t\t\"x\": {}\n\t}\n}",
        "{\"mcpServers\":{\"x\":{\"command\":\"y\"}},\"b\":[1.0,1e3,-0.0,12345678901234567890123]}",
        "{\"mcpServers\":{\"x\":{\"e\":\"\\\\\\\"}{][,\\u0000\"}},\"c\":\"\\ud83d\\ude00 \u{1f600}\"}",
        "{ \"m\\u0063pServers\" : { \"x\" : { } } }",
        "{\"z\":{\"mcpServers\":{\"margin-work\":{\"command\":\"not mine\"}}},\"mcpServers\":{\"x\":{}}}",
        "{\"mcpServers\":{\"margin-work\":{\"command\":\"mine\"},\"MARGIN-WORK\":{}}}",
        "{\"mcpServers\":{},\"mcpServers\":{\"x\":{}}}",
        "{\"mcpServers\":{\"x\":{},\"x\":{}}}",
        "{\"mcpServers\":null}",
        "{\"mcpServers\":[]}",
        "// a comment\n{\"mcpServers\":{}}",
        "{\"mcpServers\":{\"x\":{},}}",
        "{\"mcpServers\":{\"x\":{}}} trailing",
        "{\"mcpServers\":{\"x\":{\"big\":1e999}}}",
        "not json",
    ]
    .iter()
    .map(|t| t.as_bytes().to_vec())
    .chain([vec![0xff, 0xfe, b'{', 0, b'}', 0], b"{\"a\":\"\xff\"}".to_vec(), format!("{{\"mcpServers\":{{\"x\":{}1{}}}}}", "[".repeat(300), "]".repeat(300)).into_bytes()])
    .collect();
    for form in forms {
        r.put_desktop(&form);
        let shown = String::from_utf8_lossy(&form).chars().take(60).collect::<String>();
        match r.connect(&r.work, "desktop") {
            Err(_) => assert_eq!(std::fs::read(r.desktop()).unwrap(), form, "refused, and changed: {shown}"),
            Ok(_) => {
                kept += 1;
                let text = String::from_utf8(std::fs::read(r.desktop()).unwrap()).unwrap();
                assert!(serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).is_ok(), "{shown}");
                r.disconnect(&r.work, "desktop");
                assert_eq!(String::from_utf8(std::fs::read(r.desktop()).unwrap()).unwrap(), String::from_utf8(form).unwrap(), "{shown}");
            }
        }
    }
    assert!(kept >= 7, "only {kept} forms were accepted");
}

#[cfg(unix)]
#[test]
fn a_desktop_config_that_cannot_be_written_stays_and_leaves_no_record() {
    use std::os::unix::fs::PermissionsExt;
    let r = rig("rights");
    r.put_desktop(b"{\"mcpServers\":{}}");
    let dir = r.desktop().parent().unwrap().to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let refused = r.connect(&r.work, "desktop");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(refused.is_err());
    assert_eq!(std::fs::read(r.desktop()).unwrap(), b"{\"mcpServers\":{}}");
    assert!(!std::fs::read_to_string(r.s.store()).unwrap().contains("\"program\""));
    // The rights of the file stay as they are, because it can hold keys.
    std::fs::set_permissions(r.desktop(), std::fs::Permissions::from_mode(0o640)).unwrap();
    r.connect(&r.work, "desktop").unwrap();
    assert_eq!(std::fs::metadata(r.desktop()).unwrap().permissions().mode() & 0o777, 0o640);
}

/// Claude Desktop saves a setting between Margin's read and Margin's write. The new backup is
/// the sign that Margin has read the file.
#[test]
fn a_write_by_claude_desktop_at_the_same_moment_is_not_lost() {
    let r = rig("same-moment");
    let backup = r.desktop().with_file_name("claude_desktop_config.json.margin-backup");
    let mut lost = 0;
    for n in 0..5 {
        let _ = std::fs::remove_file(&backup);
        r.put_desktop(b"{\"mcpServers\":{},\"theme\":\"light\"}");
        std::thread::scope(|t| {
            let click = t.spawn(|| r.connect(&r.work, "desktop"));
            while !backup.exists() && !click.is_finished() {
                std::hint::spin_loop();
            }
            let next = r.desktop().with_file_name("claude.tmp");
            std::fs::write(&next, format!("{{\"mcpServers\":{{}},\"theme\":\"dark{n}\"}}")).unwrap();
            std::fs::rename(&next, r.desktop()).unwrap();
            let _ = click.join().unwrap();
        });
        lost += usize::from(!std::fs::read_to_string(r.desktop()).unwrap().contains(&format!("dark{n}")));
    }
    assert_eq!(lost, 0, "the setting of Claude Desktop was lost {lost} times of 5");
}

/// "Keeps a copy of the file from before", also when the user connects again.
#[test]
fn the_copy_of_the_file_from_before_margin_stays() {
    let r = rig("backup");
    let original = b"{\"mcpServers\":{\"x\":{\"env\":{\"KEY\":\"v\"}}}}";
    r.put_desktop(original);
    r.connect(&r.work, "desktop").unwrap();
    // Again, as after a problem. It writes the file two more times.
    r.connect(&r.work, "desktop").unwrap();
    let backup = r.desktop().with_file_name("claude_desktop_config.json.margin-backup");
    assert_eq!(String::from_utf8_lossy(&std::fs::read(backup).unwrap()), String::from_utf8_lossy(original), "the copy already has an entry of Margin");
}
