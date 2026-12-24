//! The third round of attacks on "Connect Claude" (D113), from an independent review. Each test
//! says what must hold. A test with `#[ignore]` is a hole that is open: remove the mark
//! together with the fix. Run them with `cargo test --test mcp_attacks_3 -- --ignored`.

mod attack;
use attack::*;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn mcp_sandbox(name: &str) -> (Sandbox, String) {
    let s = Sandbox::new(&format!("r3-{name}"), "claude_mcp.rs");
    let (work, _) = s.two_folders();
    s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", false));
    s.margin.call("connect_claude", json!({ "id": work, "program": "code" }));
    (s, work)
}

fn settings(s: &Sandbox) {
    let mut settings = s.margin.call("boot", json!({}))["settings"].clone();
    settings["output_dir"] = json!(s.root().display().to_string());
    s.margin.call("save_settings", json!({ "settings": settings }));
}

fn entry(s: &Sandbox) -> Value {
    let settings: Value = serde_json::from_slice(&std::fs::read(s.base.join("home/.claude-work/.claude.json")).unwrap()).unwrap();
    settings["mcpServers"]["margin-work"].clone()
}

/// True when the entry gets the meetings.
fn reads(s: &Sandbox, entry: &Value) -> bool {
    let mut command = Command::new(entry["command"].as_str().unwrap());
    environment(&mut command, &s.base);
    let mut child = command.args(entry["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap())).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "list_meetings", "arguments": {} } })).unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    line.contains("Work plan")
}

/// The list of accounts finds each `~/.claude*`. The look for a copy finds `~/.claude-*` only.
#[test]
#[ignore = "open: the look for a copy knows fewer config folders than the list of accounts"]
fn a_copy_in_any_config_folder_that_margin_lists_closes_the_connection() {
    let (s, _) = mcp_sandbox("underscore");
    let entry = entry(&s);
    assert!(reads(&s, &entry));
    let other = s.base.join("home/.claude_other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("who"), format!("{HOME}\norg-{HOME}\n")).unwrap();
    std::fs::write(other.join(".claude.json"), json!({ "mcpServers": { "x": entry } }).to_string()).unwrap();
    let accounts = s.margin.call("claude_accounts", json!({})).to_string();
    assert!(accounts.contains(".claude_other"), "Margin knows this config folder: {accounts}");
    assert!(!reads(&s, &entry), "another account has the entry and reads the folder");
}

/// The clock was ahead at the click and is right at the Reset. The Reset ends "every
/// connection from before", by time alone, although it can read the ids.
#[test]
#[ignore = "open: a Reset ends a connection by its time and not by its id"]
fn a_reset_ends_a_connection_that_has_a_later_time() {
    let (s, _) = mcp_sandbox("clock");
    let entry = entry(&s);
    let mut store: Value = serde_json::from_slice(&std::fs::read(s.store()).unwrap()).unwrap();
    store["connections"][0]["created"] = json!((chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339());
    std::fs::write(s.store(), store.to_string()).unwrap();
    assert!(reads(&s, &entry));
    s.margin.call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } }));
    // The Reset forgets the meetings folder. Without this line, that alone closes the server.
    settings(&s);
    assert!(!reads(&s, &entry));
    std::fs::write(s.store(), store.to_string()).unwrap();
    assert!(!reads(&s, &entry), "the id from before the Reset reads again");
}

/// The window still shows the connection, and `folders.json` is an older one without it at that
/// moment. The click says nothing is wrong, so the id must be dead.
#[test]
#[ignore = "open: Disconnect does not end an id that has no record at that moment"]
fn disconnect_ends_the_id_also_when_its_record_is_gone() {
    let (s, _) = mcp_sandbox("no-record");
    let entry = entry(&s);
    let good = std::fs::read(s.store()).unwrap();
    let mut store: Value = serde_json::from_slice(&good).unwrap();
    let id = store["connections"][0]["id"].clone();
    store["connections"] = json!([]);
    std::fs::write(s.store(), store.to_string()).unwrap();
    s.margin.call("disconnect_claude", json!({ "connection": id }));
    std::fs::write(s.store(), good).unwrap();
    assert!(!reads(&s, &entry), "the id reads again after Disconnect");
}
