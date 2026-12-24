//! The third round of attacks on the wall (D107, D113), from an independent review. Each test
//! says what must hold.

mod attack;
use attack::*;
use serde_json::json;

fn sandbox(name: &str) -> Sandbox {
    Sandbox::new(&format!("r3-{name}"), "claude_attack.rs")
}

fn reset(s: &Sandbox, delete_meetings: bool) {
    s.margin.call("reset_app", json!({ "options": { "delete_meetings": delete_meetings, "delete_models": false, "forget_voices": false } }));
    let mut settings = s.margin.call("boot", json!({}))["settings"].clone();
    settings["output_dir"] = json!(s.root().display().to_string());
    settings["summary_engine"] = json!("claude");
    s.margin.call("save_settings", json!({ "settings": settings }));
}

// ---------------------------------------------------------------- Reset (A1)

/// `folders.json` is lost, and a Reset deletes the meetings. Margin does not know the folder
/// now, so it lists only one level of it. A meeting deeper in it stays on the disk, and the
/// Reset takes the marker away.
#[test]
fn a_reset_that_leaves_a_meeting_behind_opens_nothing() {
    let s = sandbox("reset-deep");
    s.two_folders();
    // No meeting is in the list, so this Reset puts nothing in the Trash of the computer.
    let deep = s.put("Personal/2025/p.md", &meeting("Garden plan", HOME_WORD, "", false));
    std::fs::remove_file(s.store()).unwrap();
    assert_eq!(s.margin.call("list_meetings", json!({})), json!([]), "Margin does not see it");
    reset(&s, true);
    assert!(std::path::Path::new(&deep).exists());
    let _ = s.margin.ask(None, None);
    s.never_saw(DEFAULT, HOME_WORD);
}
