//! The third round of attacks on the wall (D107, D113), from an independent review. Each test
//! says what must hold. A test with `#[ignore]` is a hole that is open: remove the mark
//! together with the fix. Run them with `cargo test --test wall_attacks_3 -- --ignored`.

mod attack;
use attack::*;
use serde_json::json;

fn sandbox(name: &str) -> Sandbox {
    Sandbox::new(&format!("r3-{name}"), "claude_attack.rs")
}

fn restricted(title: &str, word: &str) -> String {
    meeting(title, word, "", false).replacen("type: meeting", "type: meeting\nsensitivity: restricted", 1)
}

fn reset(s: &Sandbox, delete_meetings: bool) {
    s.margin.call("reset_app", json!({ "options": { "delete_meetings": delete_meetings, "delete_models": false, "forget_voices": false } }));
    let mut settings = s.margin.call("boot", json!({}))["settings"].clone();
    settings["output_dir"] = json!(s.root().display().to_string());
    settings["summary_engine"] = json!("claude");
    s.margin.call("save_settings", json!({ "settings": settings }));
}

// ---------------------------------------------------------------- restricted meetings (B6)

/// Obsidian moves a deleted note to `.trash`. Claude can read that directory in Ask, because it
/// is below the working directory. The look for restricted meetings must go there too.
#[test]
#[ignore = "open: the look for restricted meetings enters no hidden directory"]
fn ask_never_reads_a_restricted_meeting_in_a_hidden_directory() {
    let s = sandbox("dot-trash");
    let (work, _) = s.two_folders();
    s.put("Work/w.md", &meeting("Work plan", "word", "", false));
    s.put("Work/.trash/old.md", &restricted("Secret plan", WORK_WORD));
    let _ = s.margin.ask(None, Some(&work));
    s.never_saw(WORK, WORK_WORD);
}

/// A stand-in for Ollama. It answers the list of its models and sends on each prompt.
fn ollama() -> (String, std::sync::mpsc::Receiver<String>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", server.server_addr().to_ip().unwrap().port());
    let (sent, got) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let answer = if request.url() == "/api/tags" {
                json!({ "models": [{ "name": "big:120b-cloud" }] })
            } else {
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let _ = sent.send(body);
                json!({ "response": "KEY POINTS:\n- Written here\n\nDECISIONS:\n- Ship\n" })
            };
            let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
        }
    });
    (url, got)
}

/// `check_ollama` looks at the mark only when the wall says "no Claude". A folder with another
/// problem, such as a hard link in it, says something else first.
#[test]
#[ignore = "open: a problem of the folder hides the mark of the meeting"]
fn a_cloud_model_never_gets_a_restricted_meeting_when_the_folder_has_a_problem() {
    let s = sandbox("ollama-problem");
    s.two_folders();
    let path = s.put("Work/w.md", &restricted("Secret plan", WORK_WORD));
    let (url, got) = ollama();
    let config = s.base.join("margin/config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    let new: Vec<String> = text
        .lines()
        .map(|l| match l.split(" = ").next() {
            Some("engine") if l.contains("agent") => "engine = \"ollama\"".into(),
            Some("ollama_url") => format!("ollama_url = \"{url}\""),
            Some("ollama_model") => "ollama_model = \"big:120b-cloud\"".into(),
            _ => l.into(),
        })
        .collect();
    std::fs::write(&config, new.join("\n")).unwrap();
    let refused = s.margin.try_call("summarize_meeting", json!({ "path": path })).unwrap_err();
    assert!(refused.contains("cloud model"), "{refused}");
    // Any note with a second name does it.
    let note = s.put("Work/note.txt", "x");
    std::fs::hard_link(note, s.base.join("second-name.txt")).unwrap();
    let _ = s.margin.try_call("summarize_meeting", json!({ "path": path }));
    assert!(got.try_recv().is_err(), "the cloud model got the restricted meeting");
}

// ---------------------------------------------------------------- Reset (A1)

/// `folders.json` is lost, and a Reset deletes the meetings. Margin does not know the folder
/// now, so it lists only one level of it. A meeting deeper in it stays on the disk, and the
/// Reset takes the marker away.
#[test]
#[ignore = "open: a Reset that leaves a meeting behind opens the wall"]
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
