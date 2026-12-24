//! What goes wrong between the parts of a release, found in the review of the whole. Each test
//! is an attack that succeeds today, so each one is ignored and says why. Remove the mark with
//! the fix. The real binary runs in a sandbox, with a stand-in for `claude`.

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
    let done = || files.iter().filter(|(_, path)| std::fs::read_to_string(path).unwrap().contains("typed words")).count();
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
#[ignore = "fails: the watcher sees only the 30 records of `job_views`, so the other meetings never get their notes, folder, summary or notice"]
fn forty_jobs_that_end_together_all_get_their_notes() {
    let s = Sandbox::new("whole-forty", "claude_attack.rs");
    assert_eq!(jobs_that_get_their_notes(&s, 40), 40);
}

#[test]
#[ignore = "fails: Reset saves the audio of a failed job in failed-captures and deletes the notes that the person typed"]
fn reset_that_keeps_the_meetings_keeps_the_notes_of_a_failed_job() {
    let s = Sandbox::new("whole-reset", "claude_attack.rs");
    let audio = s.base.join("margin/state/jobs/job-failed.wav");
    std::fs::create_dir_all(audio.parent().unwrap()).unwrap();
    std::fs::write(&audio, "audio of the call").unwrap();
    record(&s, "job-failed", "failed", "", &audio);
    typed(&s, "job-failed", "- words that only the person has");

    s.margin.call("reset_app", json!({ "options": { "delete_meetings": false, "delete_models": false, "forget_voices": false } }));

    let kept = all_text(&s.root());
    assert!(kept.contains("audio of the call"), "the audio is gone");
    assert!(kept.contains("words that only the person has"), "the audio is kept and the typed notes are gone");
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
