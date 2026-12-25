//! The second round of attacks on the wall between two Claude accounts (D107). The first is
//! wall_attacks.rs. Each test says what must hold, so a test that fails is a hole.

mod attack;
use attack::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn sandbox(name: &str) -> Sandbox {
    Sandbox::new(name, "claude_attack.rs")
}

// ---------------------------------------------------------------- findings 16, 17 and 18

#[test]
fn finding_16_an_answer_never_shows_as_cut_off() {
    let s = sandbox("f16");
    s.two_folders();
    let path = s.put("Work/w.md", &meeting("Plan", WORK_WORD, "", false));
    let done = AtomicBool::new(false);
    std::thread::scope(|t| {
        for _ in 0..3 {
            t.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    let thread = s.margin.call("chat_thread", json!({ "meeting": path }));
                    if thread.to_string().contains("closed before Claude finished") {
                        done.store(true, Ordering::SeqCst);
                        panic!("a false message about an answer that was cut off");
                    }
                }
            });
        }
        for _ in 0..15 {
            let _ = s.margin.ask(Some(&path), None);
        }
        done.store(true, Ordering::SeqCst);
    });
    assert_eq!(s.calls().len(), 15);
}

fn job(s: &Sandbox, id: &str, file: &str, state: &str) -> String {
    let audio = s.base.join("margin/state/jobs").join(format!("{id}.wav"));
    json!({ "id": id, "mode": "meeting", "content_type": "meeting", "title": null, "audio_path": audio, "state": state, "created_at": chrono::Local::now().to_rfc3339(), "output_path": file }).to_string()
}

fn queue(s: &Sandbox, id: &str, file: &str) -> PathBuf {
    let jobs = s.base.join("margin/state/jobs");
    std::fs::create_dir_all(jobs.join("archive")).unwrap();
    std::fs::write(jobs.join(format!("{id}.wav")), "x").unwrap();
    std::fs::write(jobs.join(format!("{id}.json")), job(s, id, file, "queued")).unwrap();
    jobs
}

/// A worker of the version before reads the folders once, when it starts, and nothing holds back
/// what it sends. A job that waits holds up nothing: its worker starts after the wall (D133).
#[test]
fn finding_17_the_first_folder_waits_only_for_a_worker_of_an_older_version() {
    let s = sandbox("f17");
    let path = s.put("n.md", &meeting("Loose plan", LOOSE_WORD, "", false));
    queue(&s, "300", &path);
    // A process that runs, and that holds no lock of a worker.
    let pid = s.base.join("margin/state/processing-worker.pid");
    std::fs::write(&pid, std::process::id().to_string()).unwrap();
    let refused = s.margin.try_call("create_folder", json!({ "name": "Work", "color": "clay" }));
    assert!(refused.is_err_and(|e| e.contains("finishing a meeting")), "the wall started beside a worker of an older version");
    assert!(!s.store().exists());
    // Hiding a meeting starts the wall too.
    let other = s.put("o.md", &meeting("Other", LOOSE_WORD, "", false));
    assert!(s.margin.move_to(&other, "hidden").is_err());
    std::fs::remove_file(pid).unwrap();
    s.margin.move_to(&other, "hidden").unwrap();
    s.margin.folder("Work");
}

/// The title of a new meeting and "Summarize again" at the same time: a move must see both.
#[test]
fn finding_18_a_move_sees_the_title_and_the_summary_of_one_meeting() {
    let s = sandbox("f18");
    let (_, home) = s.two_folders();
    let path = s.put("Work/w.md", &meeting("Garden plan", HOME_WORD, "", false));
    let jobs = queue(&s, "301", &path);
    std::fs::create_dir_all(s.base.join("margin/drafts")).unwrap();
    std::fs::write(s.base.join("margin/drafts/301.untitled"), "").unwrap();
    wait_for("the job", || s.margin.call("list_jobs", json!({})).to_string().contains("301").then_some(()));
    std::thread::sleep(Duration::from_millis(1300));
    s.mark("hold-title", Some(""));
    std::fs::write(jobs.join("archive/301.json"), job(&s, "301", &path, "complete")).unwrap();
    std::fs::remove_file(jobs.join("301.json")).unwrap();
    // The summary, and then the title, which waits.
    wait_for("the title", || (s.calls().len() == 2).then_some(()));
    s.mark("hold", Some(""));
    std::thread::scope(|t| {
        let again = t.spawn(|| s.margin.try_call("summarize_meeting", json!({ "path": path })));
        wait_for("the second summary", || (s.calls().len() == 3).then_some(()));
        let moved = s.margin.move_to(&path, &home).is_ok();
        let at = now();
        s.mark("hold", None);
        s.mark("hold-title", None);
        let _ = again.join().unwrap();
        std::thread::sleep(Duration::from_millis(600));
        for call in s.calls().iter().skip(1).filter(|c| c.account() == WORK) {
            assert!(!moved || (call.got() <= at && !call.finished()), "a run of the work account went on after the move: {}", call.get("args"));
        }
    });
    s.only_the_stand_in_ran();
}

// ---------------------------------------------------------------- the marker

/// The folders are lost, the marker closes the wall, and the user tries a Reset that keeps
/// the meetings. "A reset must not open a folder to an account" (folders.rs).
#[test]
fn a_reset_after_a_lost_folders_file_opens_nothing() {
    let s = sandbox("reset");
    s.two_folders();
    s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", false));
    s.put("Hidden/h.md", &meeting("Hidden plan", LOOSE_WORD, "", false));
    std::fs::remove_file(s.store()).unwrap();
    assert!(s.margin.ask(None, None).is_err(), "the marker holds");
    s.margin.call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } }));
    let mut settings = s.margin.call("boot", json!({}))["settings"].clone();
    settings["output_dir"] = json!(s.root().display().to_string());
    settings["summary_engine"] = json!("claude");
    s.margin.call("save_settings", json!({ "settings": settings }));
    let _ = s.margin.ask(None, None);
    s.never_saw(DEFAULT, LOOSE_WORD);
    s.never_saw(DEFAULT, WORK_WORD);
}

// ---------------------------------------------------------------- the prompt

/// What a prompt attaches, by the rule in the documentation: "@" at the start of a word. A
/// word ends at the white space of JavaScript, and `path.resolve` works on the text only.
fn mentions(prompt: &str, cwd: &Path) -> Vec<PathBuf> {
    let space = |c: char| matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}');
    let resolve = |text: &str| {
        let mut out = PathBuf::new();
        for part in cwd.join(text).components() {
            match part {
                std::path::Component::ParentDir => drop(out.pop()),
                std::path::Component::CurDir => {}
                other => out.push(other),
            }
        }
        out
    };
    let mut names: Vec<String> = prompt.split(space).filter_map(|w| w.strip_prefix('@')).map(String::from).collect();
    names.extend(prompt.split("@\"").skip(1).filter_map(|rest| rest.split('"').next()).map(String::from));
    names.iter().map(|n| resolve(n.trim_end_matches([',', ')', '.', ';']))).filter(|p| p.is_file()).collect()
}

/// Three guards stand before a file that a text names. This looks at the last one alone: the
/// text that goes to `claude`.
#[test]
fn no_way_to_write_a_path_gets_through_the_text() {
    let s = sandbox("mentions");
    s.two_folders();
    let other = s.put("Personal/with space/p.md", &meeting("Garden plan", HOME_WORD, "", false));
    let plain = s.put("Personal/p.md", &meeting("Garden plan", HOME_WORD, "", false));
    let up = "../".repeat(30);
    let ways = [
        format!("@{plain}"),
        format!("@\"{other}\""),
        format!("'@{plain}'"),
        format!("(@{plain})"),
        format!("\u{feff}@{plain}"),
        format!("\u{a0}@{plain}"),
        format!("\u{2028}@{plain}"),
        format!("@{up}{}", &plain[1..]),
        format!("@x/{up}{}", &plain[1..]),
        format!("@x\u{feff}/{up}{}", &plain[1..]),
        // Rust counts U+0085 as white space, and JavaScript does not.
        format!("@x\u{85}/{up}{}", &plain[1..]),
        format!("@\n{plain}"),
        format!("@@{plain}"),
        format!("@~/../meetings/Personal/p.md"),
    ];
    let mut through = Vec::new();
    for (n, way) in ways.iter().enumerate() {
        let text = format!("---\ntitle: \"Plan {n}\"\ntype: meeting\ndate: 2026-11-10T10:00:00+00:00\nattendees:\n- {}\n---\n\n## Notes\n\n- see {way} now\n\n## Transcript\n\n[Maya Chen 0:00] {way}\n", serde_json::to_string(way).unwrap());
        let path = s.put(&format!("Work/w{n}.md"), &text);
        s.margin.call("summarize_meeting", json!({ "path": path }));
        s.margin.ask(Some(&path), None).unwrap();
    }
    for call in s.calls() {
        let cwd = PathBuf::from(call.get("cwd"));
        assert!(call.get("attached").is_empty() && call.get("env").contains("CLAUDE_CODE_DISABLE_ATTACHMENTS=1"), "the other two guards");
        for _ in mentions(&call.get("stdin"), &cwd) {
            let title = call.get("stdin").split("Plan ").nth(1).map(|t| t.chars().take_while(char::is_ascii_digit).collect::<String>()).unwrap_or_default();
            through.push((title.parse::<usize>().ok().map(|n| ways[n].escape_debug().to_string().chars().take(24).collect::<String>()), call.get("args").contains("stream-json")));
        }
    }
    through.dedup();
    assert!(through.is_empty(), "the text still names a file (the way, in Ask): {through:?}");
}

/// A `.wav` name is not checked for a second name, but a search in the folder reads it.
#[test]
fn a_hard_link_with_the_name_of_a_recording_stops_the_run() {
    let s = sandbox("wav-link");
    let (work, _) = s.two_folders();
    let home = s.put("Personal/p.md", &meeting("Garden plan", HOME_WORD, "", false));
    std::fs::hard_link(home, s.root().join("Work/copy.wav")).unwrap();
    let _ = s.margin.ask(None, Some(&work));
    s.never_saw(WORK, HOME_WORD);
}

/// Another program put the file in Hidden. The entry of a deleted meeting has the same name,
/// and neither file has a date.
#[test]
fn unhide_does_not_match_two_meetings_with_no_date() {
    let s = sandbox("undated");
    let (work, _) = s.two_folders();
    let undated = |title: &str, word: &str| meeting(title, word, "", false).replace("date: 2026-11-10T10:00:00+00:00\n", "");
    let first = s.put("Work/call.md", &undated("Work plan", WORK_WORD));
    let hidden = s.margin.move_to(&first, "hidden").unwrap();
    std::fs::remove_file(&hidden).unwrap();
    let second = s.put("Hidden/call.md", &undated("Loose plan", LOOSE_WORD));
    let back = s.margin.move_to(&second, "back").unwrap();
    let _ = s.margin.ask(None, Some(&work));
    s.never_saw(WORK, LOOSE_WORD);
    assert_eq!(Path::new(&back).parent().unwrap(), s.root());
}

// ---------------------------------------------------------------- the program in the middle

/// Margin is killed while a long summary runs. Nothing goes on without it.
#[cfg(unix)]
#[test]
fn no_part_goes_out_after_margin_was_killed() {
    let mut s = sandbox("killed");
    s.two_folders();
    let path = s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", true));
    s.mark("hold", Some(""));
    let port = s.margin.port;
    std::thread::scope(|t| {
        t.spawn(|| {
            let body = json!({ "cmd": "summarize_meeting", "args": { "path": path } }).to_string();
            let _ = ureq::post(&format!("http://127.0.0.1:{port}/invoke")).send(body);
        });
        let first = wait_for("the first part", || s.calls().into_iter().next());
        s.margin.server.kill().unwrap();
        s.margin.server.wait().unwrap();
        std::thread::sleep(Duration::from_millis(400));
        s.mark("hold", None);
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!first.finished(), "the first part was stopped");
        assert_eq!(s.calls().len(), 1);
    });
}

/// One relay on its own, with no Margin that also kills it. So only the stop check of the
/// relay keeps the text back. `stop` runs while the relay waits for the account.
fn one_relay(s: &Sandbox, go: &Path, stop: impl FnOnce()) -> bool {
    let claude = s.base.join("home/.local/bin").join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    let account = json!({ "config_dir": s.base.join("home/.claude-work"), "email": WORK, "org_id": format!("org-{WORK}"), "org_name": null, "dir": "" });
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_margin"));
    environment(&mut command, &s.base);
    let mut relay = command
        .arg("--claude-relay")
        .env("MARGIN_RELAY_ORDER", json!({ "claude": claude, "account": [account, "Work"], "go": go }).to_string())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut relay.stdin.take().unwrap(), WORK_WORD.as_bytes()).unwrap();
    stop();
    relay.wait().unwrap().success()
}

/// The order of the steps is fixed here, so this fails each time when the relay does not look
/// for a stop. The tests with many moves below meet that moment only by chance.
#[test]
fn the_relay_sends_nothing_after_the_stop() {
    let s = sandbox("stop-check");
    let go = s.base.join("one.go");
    assert!(!one_relay(&s, &go, || {}), "stopped before the relay began");
    assert_eq!(s.calls().len(), 0, "text went out after a stop before the account check");

    std::fs::write(&go, "").unwrap();
    s.mark("hold-auth", Some(""));
    let ended = one_relay(&s, &go, || {
        let waits = s.base.join("home/.local/bin/auth-waits");
        wait_for("the relay to ask for the account", || waits.exists().then_some(()));
        std::fs::remove_file(&go).unwrap();
        s.mark("hold-auth", None);
    });
    assert_eq!(s.calls().len(), 0, "text went out after a stop during the account check");
    assert!(!ended);

    std::fs::write(&go, "").unwrap();
    assert!(one_relay(&s, &go, || {}), "with no stop, the text goes out");
    assert_eq!(s.calls().len(), 1);
}

/// The same moment in the whole app: the meeting moves while the relay asks for the account.
#[test]
fn a_move_during_the_account_check_of_the_relay_stops_the_run() {
    let s = sandbox("stop-move");
    let (_, home) = s.two_folders();
    let path = s.put("Work/w.md", &meeting("Garden plan", HOME_WORD, "", false));
    s.mark("hold-auth", Some(""));
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.margin.try_call("summarize_meeting", json!({ "path": path })));
        let waits = s.base.join("home/.local/bin/auth-waits");
        wait_for("the relay to ask for the account", || waits.exists().then_some(()));
        s.margin.move_to(&path, &home).unwrap();
        s.mark("hold-auth", None);
        summary.join().unwrap().unwrap();
    });
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(s.calls().iter().map(Call::account).collect::<Vec<_>>(), [HOME], "only the new folder's account");
}

/// The timeline of the first round, with the account check made slow and a `claude` that does
/// not end at SIGTERM, so each move meets another step of the relay.
fn moves_during_runs(name: &str, slow: Option<&str>, moves: u64, wait: impl Fn(u64) -> u64) -> usize {
    let s = sandbox(name);
    let (work, home) = s.two_folders();
    let first = s.put("Work/w.md", &meeting("Plan", "word", "", false));
    s.mark("stubborn", Some(""));
    s.mark("slow-auth", slow);
    let done = AtomicBool::new(false);
    let mut away: Vec<(u128, u128, &str)> = Vec::new();
    std::thread::scope(|t| {
        t.spawn(|| while !done.load(Ordering::SeqCst) { let _ = s.margin.try_call("summarize_meeting", json!({ "path": first })); });
        t.spawn(|| while !done.load(Ordering::SeqCst) { let _ = s.margin.ask(Some(&first), None); });
        let mut path = first.clone();
        let mut at_work = true;
        for n in 0..moves {
            std::thread::sleep(Duration::from_millis(wait(n)));
            let before = now();
            // A move can be refused when a run does not stop. Then the meeting stays.
            let Ok(to) = s.margin.move_to(&path, if at_work { &home } else { &work }) else { continue };
            path = to;
            if let Some(last) = away.last_mut() {
                last.1 = before;
            }
            away.push((now(), u128::MAX, if at_work { WORK } else { HOME }));
            at_work = !at_work;
        }
        done.store(true, Ordering::SeqCst);
    });
    assert!(away.len() as u64 > moves / 2, "only {} moves of {moves}", away.len());
    let calls = s.calls();
    for call in &calls {
        let (got, account) = (call.got(), call.account());
        assert!(!away.iter().any(|(from, to, a)| *a == account && got > *from && got < *to), "{account} got the prompt while the meeting was in the other folder");
    }
    s.only_the_stand_in_ran();
    calls.len()
}

/// The waits that the first round had. The author made them longer.
#[test]
fn fast_moves_as_in_the_first_round() {
    println!("{} runs", moves_during_runs("fast", None, 40, |n| n * 7 % 90));
}

#[test]
fn moves_at_every_step_of_the_relay() {
    let runs = moves_during_runs("relay", Some("120"), 24, |n| n * 97 % 1300);
    assert!(runs > 5, "only {runs} runs");
}

/// A part must not go out when the folder got No Claude while the relay asked for the account.
#[test]
fn a_folder_that_turns_to_no_claude_gets_no_more_parts() {
    let s = sandbox("turns");
    let (work, _) = s.two_folders();
    let path = s.put("Work/w.md", &meeting("Work plan", WORK_WORD, "", true));
    s.mark("stubborn", Some(""));
    s.mark("slow-auth", Some("250"));
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.margin.try_call("summarize_meeting", json!({ "path": path })));
        wait_for("the first part", || (!s.calls().is_empty()).then_some(()));
        // The relay of the second part asks for the account now.
        std::thread::sleep(Duration::from_millis(650));
        s.account(&work, None).unwrap();
        let at = now();
        assert!(summary.join().unwrap().is_err());
        std::thread::sleep(Duration::from_millis(1200));
        let late = s.calls().iter().filter(|c| c.got() > at).count();
        assert_eq!(late, 0, "parts after No Claude");
    });
}
