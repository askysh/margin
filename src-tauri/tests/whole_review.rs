//! What went wrong between the parts of a release, found in the review of the whole. Each test
//! was an attack that succeeded. The real binary runs in a sandbox, with a stand-in for `claude`.

mod attack;
use attack::*;
use serde_json::json;
use std::path::Path;

/// Put the record of a job in the archive as core does: a new file, then a rename.
fn record(s: &Sandbox, id: &str, state: &str, output: &str, audio: &Path) {
    let archive = s.base.join("margin/state/jobs/archive");
    std::fs::create_dir_all(&archive).unwrap();
    let time = chrono::Local::now().to_rfc3339();
    let job = json!({
        "id": id, "mode": "meeting", "content_type": "meeting", "title": null, "state": state,
        "created_at": time, "finished_at": time, "output_path": output, "audio_path": audio,
    });
    let new = archive.join(format!("{id}.new"));
    std::fs::write(&new, job.to_string()).unwrap();
    std::fs::rename(new, archive.join(format!("{id}.json"))).unwrap();
}

/// The person typed `text` while the job `id` ran.
fn typed(s: &Sandbox, id: &str, text: &str) {
    let drafts = s.base.join("margin/drafts");
    std::fs::create_dir_all(&drafts).unwrap();
    std::fs::write(drafts.join(format!("{id}.md")), text).unwrap();
}

/// The text of every file below `dir`.
fn all_text(dir: &Path) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        text += &if path.is_dir() { all_text(&path) } else { String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()).into_owned() };
    }
    text
}

/// `count` jobs end together. Give back how many meetings got the words that the person typed.
fn jobs_that_get_their_notes(s: &Sandbox, count: usize) -> usize {
    let audio = s.base.join("none.wav");
    let mut files = Vec::new();
    for n in 0..count {
        let id = format!("job-{n:02}");
        typed(s, &id, &format!("- typed words {n}"));
        let path = s.put(&format!("2026-11-10-call-{n:02}.md"), &meeting(&format!("Call {n}"), "plain", "", false));
        files.push((id, path));
    }
    for (id, path) in &files {
        record(s, id, "complete", path, &audio);
    }
    // The watcher looks every second or two. Stop when nothing changed for eight seconds.
    // On Windows a file cannot be read while Margin writes it. The next look reads it.
    let done = || files.iter().filter(|(_, path)| std::fs::read_to_string(path).is_ok_and(|t| t.contains("typed words"))).count();
    let (mut best, mut quiet) = (done(), 0);
    while best < count && quiet < 80 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let now = done();
        quiet = if now > best { 0 } else { quiet + 1 };
        best = best.max(now);
    }
    best
}

#[test]
fn ten_jobs_that_end_together_all_get_their_notes() {
    let s = Sandbox::new("whole-ten", "claude_attack.rs");
    assert_eq!(jobs_that_get_their_notes(&s, 10), 10);
}

#[test]
fn forty_jobs_that_end_together_all_get_their_notes() {
    let s = Sandbox::new("whole-forty", "claude_attack.rs");
    assert_eq!(jobs_that_get_their_notes(&s, 40), 40);
}

#[test]
fn reset_that_keeps_the_meetings_keeps_the_notes_of_a_failed_job() {
    let s = Sandbox::new("whole-reset", "claude_attack.rs");
    let audio = s.base.join("margin/state/jobs/job-failed.wav");
    std::fs::create_dir_all(audio.parent().unwrap()).unwrap();
    std::fs::write(&audio, "audio of the call").unwrap();
    record(&s, "job-failed", "failed", "", &audio);
    typed(&s, "job-failed", "- words that only the person has");
    let drafts = s.base.join("margin/drafts");
    std::fs::write(drafts.join("job-failed.title"), "A title of the person").unwrap();
    std::fs::write(drafts.join("job-failed.live.json"), json!([{ "line": 1, "offset_ms": 65000, "text": "a line that was heard", "speaker": "you" }]).to_string()).unwrap();
    typed(&s, "current", "- typed before a crash");

    s.margin.call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } }));

    let kept = all_text(&s.root());
    assert!(kept.contains("audio of the call"), "the audio is gone");
    assert!(kept.contains("words that only the person has"), "the audio is kept and the typed notes are gone");
    let beside = std::fs::read_to_string(s.root().join("failed-captures/job-failed.md")).unwrap();
    assert!(beside.starts_with("# A title of the person\n") && beside.contains("[you 1:05] a line that was heard"), "{beside}");
    assert!(kept.contains("typed before a crash"));
    assert!(s.margin.call("list_meetings", json!({})).as_array().unwrap().is_empty(), "the notes are no meeting");
}

/// A slow add holds the list of added recordings. Move to Trash waits for it, and no other
/// move may wait with it.
#[test]
fn a_move_does_not_wait_for_a_trash_that_waits_for_an_add() {
    let s = Sandbox::new("whole-gate", "claude_attack.rs");
    let state = s.base.join("margin/state");
    let (added, other) = (s.put("a.md", &meeting("From a file", "plain", "", false)), s.put("b.md", &meeting("Other", "plain", "", false)));
    record(&s, "added-1", "complete", &added, &s.base.join("none.wav"));
    std::fs::create_dir_all(state.join("added")).unwrap();
    std::fs::write(state.join("added/added.json"), json!({ "entries": [{
        "sha256": "ab", "stamps": [], "name": "a.m4a", "title": null, "audio": "/jobs/added-1.wav", "recorded_at": "2026-12-15T10:05:00+00:00", "note": false, "job_id": "added-1",
    }] }).to_string()).unwrap();
    s.margin.folder("Work");
    let held = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(state.join("added.lock")).unwrap();
    held.lock().unwrap();
    std::thread::scope(|scope| {
        let trash = scope.spawn(|| s.margin.try_call("trash_meeting", json!({ "path": added })));
        wait_for("the file in the Trash", || (!Path::new(&added).exists()).then_some(()));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!trash.is_finished(), "the list of added recordings held up nothing, so this test shows nothing");
        let start = std::time::Instant::now();
        let moved = s.margin.move_to(&other, "hidden");
        let took = start.elapsed();
        held.unlock().unwrap();
        trash.join().unwrap().unwrap();
        assert!(moved.is_ok() && took.as_secs() < 5, "{moved:?} after {took:?}");
    });
}

/// End Margin, change what is on the disk, and start it again.
fn restart(s: &mut Sandbox, meanwhile: impl FnOnce(&Sandbox)) {
    let _ = s.margin.server.kill();
    let _ = s.margin.server.wait();
    meanwhile(s);
    s.margin = Margin::start(&s.base);
}

fn old_record(s: &Sandbox, id: &str, output: &str, hours: i64) {
    record(s, id, "complete", output, Path::new("/none.wav"));
    let file = s.base.join("margin/state/jobs/archive").join(format!("{id}.json"));
    let mut job: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    job["finished_at"] = json!((chrono::Local::now() - chrono::Duration::hours(hours)).to_rfc3339());
    std::fs::write(&file, job.to_string()).unwrap();
}

/// The worker outlives Margin. What it finishes meanwhile gets its summary at the next start,
/// and a meeting from long before an update does not.
#[test]
fn a_meeting_that_ends_while_margin_is_closed_gets_its_summary() {
    let mut s = Sandbox::new("whole-closed", "claude_attack.rs");
    let put = |s: &Sandbox, name: &str, word: &str| s.put(&format!("{name}.md"), &meeting(name, word, "", false));
    let (marked, fresh, old, done) = (put(&s, "marked", "zebramarked"), put(&s, "fresh", "zebrafresh"), put(&s, "old", "zebraold"), put(&s, "done", "zebradone"));
    let mut with_summary = std::fs::read_to_string(&done).unwrap();
    with_summary = with_summary.replace("## Notes", "## Summary\n\nMine.\n\n## Notes");
    std::fs::write(&done, with_summary).unwrap();
    restart(&mut s, |s| {
        // This version queued it, and Margin was closed for two days.
        old_record(s, "job-marked", &marked, 48);
        std::fs::create_dir_all(s.base.join("margin/drafts")).unwrap();
        std::fs::write(s.base.join("margin/drafts/job-marked.new"), "").unwrap();
        for (id, path, hours) in [("job-fresh", &fresh, 1), ("job-old", &old, 48), ("job-done", &done, 1)] {
            old_record(s, id, path, hours);
            typed(s, id, "- typed words");
        }
    });
    // On Windows a file cannot be read while the summary writes it.
    let text = |path: &str| wait_for("a read", || std::fs::read_to_string(path).ok());
    wait_for("the summaries", || [&marked, &fresh].iter().all(|p| text(p).contains("## Summary")).then_some(()));
    wait_for("the notes", || [&fresh, &old, &done].iter().all(|p| text(p).contains("typed words")).then_some(()));
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(!text(&old).contains("## Summary") && text(&done).contains("Mine."));
    for account in [DEFAULT, WORK, HOME] {
        s.never_saw(account, "zebraold");
        s.never_saw(account, "zebradone");
    }
    assert_eq!(std::fs::read_dir(s.base.join("margin/drafts")).unwrap().count(), 0, "something is left behind");
    // The next start does nothing again.
    let calls = s.calls().len();
    restart(&mut s, |_| ());
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(s.calls().len(), calls);
}

/// A private call: the summary runs, and the person hides the meeting. It is the first hidden
/// meeting, so it also starts the wall.
#[test]
fn the_first_hide_stops_the_summary_at_once() {
    let s = Sandbox::new("whole-hide", "claude_attack.rs");
    let path = s.put("private.md", &meeting("Private", LOOSE_WORD, "", true));
    s.mark("hold", Some(""));
    std::thread::scope(|t| {
        let summary = t.spawn(|| s.margin.try_call("summarize_meeting", json!({ "path": path })));
        wait_for("the first part", || (!s.calls().is_empty()).then_some(()));
        let start = std::time::Instant::now();
        let hidden = s.margin.move_to(&path, "hidden").unwrap();
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
        let at = now();
        s.mark("hold", None);
        let error = summary.join().unwrap().unwrap_err();
        assert!(error.contains("hidden") || error.contains("in no folder"), "{error}");
        assert!(s.calls().iter().all(|c| c.got() <= at), "Claude got a part after the click");
        let text = std::fs::read_to_string(&hidden).unwrap();
        assert!(hidden.contains("Hidden") && !text.contains("## Summary"));
    });
}

/// What core's worker starts as `claude` while there is no folder. It sends the start of the
/// transcript, to find the names of the speakers.
fn relay(s: &Sandbox, prompt: &str) -> std::process::Child {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let claude = s.margin.call("summary_backends", json!({}))["claude_path"].as_str().unwrap().to_string();
    let mut command = Command::new(env!("CARGO_BIN_EXE_margin"));
    environment(&mut command, &s.base);
    command.env("MARGIN_RELAY_ORDER", json!({ "claude": claude, "account": null, "go": null }).to_string()).env("MARGIN_RELAY_EXE", "x");
    let mut child = command.current_dir(s.base.join("home/.claude")).args(["--claude-relay", "-p", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(prompt.as_bytes()).unwrap();
    child
}

#[test]
fn the_worker_asks_claude_for_names_only_until_the_first_folder() {
    let s = Sandbox::new("whole-names", "claude_attack.rs");
    let out = relay(&s, "one zebraone").wait_with_output().unwrap();
    assert!(out.status.success() && !out.stdout.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(s.calls()[0].seen().contains("zebraone") && s.calls()[0].get("args").contains("-p"));
    // One that runs when the wall starts ends then.
    s.mark("hold", Some(""));
    let running = relay(&s, "two zebratwo");
    wait_for("the second run", || (s.calls().len() == 2).then_some(()));
    s.margin.folder("Work");
    let out = running.wait_with_output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    s.mark("hold", None);
    let out = relay(&s, "three zebrathree").wait_with_output().unwrap();
    assert!(!out.status.success(), "it ran after the first folder");
    assert_eq!(s.calls().len(), 2);
}

fn home(s: &Sandbox) -> serde_json::Value {
    s.margin.call("home_notes", json!({}))
}

/// The meetings folder is on a disk that is not connected, or another program moved it.
#[test]
fn a_meetings_folder_that_is_gone_is_not_made_again_without_a_click() {
    let s = Sandbox::new("whole-gone", "claude_attack.rs");
    s.two_folders();
    let settings = || s.margin.call("boot", json!({}))["settings"].clone();
    // The sandbox did no setup, and before the end of setup each save makes the folder.
    s.margin.call("complete_onboarding", json!({}));
    assert_eq!((home(&s)["folder_gone"].clone(), home(&s)["accounts"].clone()), (json!(null), json!([])));
    std::fs::rename(s.root(), s.base.join("moved")).unwrap();
    assert_eq!(home(&s)["folder_gone"], json!(s.root()));
    let _ = s.margin.call("list_meetings", json!({}));
    let mut changed = settings();
    changed["user_name"] = json!("Maya");
    s.margin.call("save_settings", json!({ "settings": changed }));
    let refused = s.margin.try_call("create_folder", json!({ "name": "New", "color": "clay" })).unwrap_err();
    assert!(refused.contains("is not there"), "{refused}");
    assert!(!s.root().exists(), "Margin made an empty folder in place of the one that is gone");
    // "Choose the folder": the same folders in another place. No account reads them until the
    // person chooses it again.
    let mut chosen = settings();
    chosen["output_dir"] = json!(s.base.join("moved"));
    s.margin.call("save_settings", json!({ "settings": chosen }));
    let now = home(&s);
    assert_eq!(now["folder_gone"], json!(null));
    let names: Vec<&str> = now["accounts"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Work", "Personal"]);
}

/// Audio that a crash or a full disk left, and no meeting from it.
#[test]
fn the_start_page_names_audio_that_is_no_meeting() {
    let s = Sandbox::new("whole-audio", "claude_attack.rs");
    let wav = s.base.join("margin").join("state").join("current.wav");
    std::fs::write(&wav, [0u8; 40]).unwrap();
    assert_eq!(home(&s)["audio"], json!([]), "a header with no sound");
    std::fs::write(&wav, [1u8; 4000]).unwrap();
    assert_eq!(home(&s)["audio"], json!([{ "path": wav, "dismiss": false }]));
    // The folder cannot be made, as on a full disk: the audio stays, and so does its message.
    std::fs::write(s.root().join("failed-captures"), "in the way").unwrap();
    let error = s.margin.try_call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } })).unwrap_err();
    assert!(error.contains("margin/state") || error.contains("margin\\state"), "{error}");
    assert_eq!(std::fs::read(&wav).unwrap().len(), 4000);
    assert_eq!(home(&s)["audio"].as_array().unwrap().len(), 1);
}
