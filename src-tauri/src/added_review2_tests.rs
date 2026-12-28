//! Attacks from the second independent review of D108. Each test says what Margin promises.
//! The report of the review says which ones failed on 2026-12-24.

use super::review::{in_sandbox_of, Home};
use super::*;
use crate::{processing, voicenote};
use minutes_core::pid::CaptureMode;
use std::time::{Duration, Instant};

const OWN: &str = "\n## My thoughts\n\nWritten by hand in Obsidian.\n";

fn sandboxed(name: &str) {
    in_sandbox_of("review2", name);
}

/// A Note that Margin made `days` ago, with its job in the archive.
fn note(home: &Home, id: &str, days: i64) -> PathBuf {
    let (md, _) = home.meeting(id, days as u32, days as u32);
    home.job(id, &md, "queued");
    jobs::update_job_state(id, |j| {
        j.state = JobState::Complete;
        j.created_at = Local::now() - chrono::Duration::days(days);
    })
    .unwrap();
    // This process counts as the worker, so Margin starts no other.
    std::fs::write(jobs::worker_pid_path(), std::process::id().to_string()).unwrap();
    md
}

/// What core does at the end of a run that wrote a file (jobs.rs, pipeline.rs).
fn core_writes(id: &str, end: JobState) -> PathBuf {
    let job = jobs::load_job(id).unwrap();
    let md = job.output_path.map_or_else(|| crate::library::output_dir().join(format!("{id}.md")), PathBuf::from);
    let status = if end == JobState::NeedsReview { "no-speech" } else { "complete" };
    let title = job.title.unwrap();
    std::fs::write(&md, format!("---\ntitle: {title}\ntype: meeting\ndate: {}\nduration: 1m\nstatus: {status}\n---\n\n## Transcript\n\n[SPEAKER_0 0:00] Call Maya\n", Local::now().to_rfc3339())).unwrap();
    let audio = md.with_extension("wav");
    if end == JobState::Complete {
        std::fs::rename(&job.audio_path, &audio).unwrap();
    }
    jobs::update_job_state(id, |j| {
        j.state = end;
        j.output_path = Some(md.display().to_string());
        j.finished_at = Some(Local::now());
        if end == JobState::Complete {
            j.audio_path = audio.display().to_string();
        }
    })
    .unwrap();
    md
}

/// The two files of a Note, byte for byte.
fn both(md: &Path) -> (Vec<u8>, Vec<u8>) {
    (std::fs::read(md).unwrap(), std::fs::read(md.with_extension("wav")).unwrap())
}

/// Every file of the sandbox that has `text` in it.
fn files_with(text: &str) -> Vec<PathBuf> {
    let (mut dirs, mut found) = (vec![paths::home()], Vec::new());
    while let Some(dir) = dirs.pop() {
        for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if path.is_dir() {
                dirs.push(path);
            } else if std::fs::read(&path).is_ok_and(|b| String::from_utf8_lossy(&b).contains(text)) {
                found.push(path);
            }
        }
    }
    found
}

fn append(md: &Path, text: &str) {
    let now = std::fs::read_to_string(md).unwrap();
    std::fs::write(md, now + text).unwrap();
}

// --- Turn into a meeting ---

/// A run to the end, a failed one with its retry, and one with no speech, for an old Note too.
/// The text that the user writes in between is in the Note, and nobody else writes there.
#[test]
fn a_note_is_the_same_after_each_kind_of_run() {
    sandboxed("each_kind_of_run");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn each_kind_of_run() {
    let home = Home::new();
    // The Notes are 60 days old. "Keep audio" would delete their audio, as the user asked.
    let mut cfg = crate::corecfg::load();
    cfg.retention.auto_cleanup = false;
    crate::corecfg::save(&mut cfg).unwrap();
    let notes = ["good", "failed", "silent"].map(|id| note(&home, id, 60));
    for i in 0..35 {
        note(&home, &format!("later-{i}"), 1);
    }
    processing::spawn_watcher();
    for (md, end) in notes.iter().zip([JobState::Complete, JobState::Failed, JobState::NeedsReview]) {
        append(md, OWN);
        let new = voicenote::to_meeting(md).unwrap();
        assert_eq!((new.path.as_deref(), new.title.as_deref()), (None, Some("T")));
        let job = jobs::load_job(&new.job_id).unwrap();
        assert_eq!((job.mode, job.title.as_deref(), job.output_path.as_deref()), (CaptureMode::Meeting, Some("T"), None));
        // In Obsidian, and in Margin, while the job runs.
        append(md, "\nA line from Obsidian.\n");
        processing::save_notes(md, "- [ ] typed\n  * in Margin", crate::summaries::How::Save, None).unwrap();
        assert!(crate::commands::ops::set_meeting_title(md.display().to_string(), "New".into()).is_ok(), "the Note does not wait");
        let before = both(md);
        let meeting = core_writes(&new.job_id, end);
        if end == JobState::Failed {
            append(md, "\nBefore the retry.\n");
            let before = both(md);
            crate::commands::ops::retry_job(new.job_id.clone()).unwrap();
            assert_eq!(core_writes(&new.job_id, JobState::Complete), meeting);
            std::thread::sleep(Duration::from_millis(1500));
            assert_eq!(both(md), before);
        } else {
            std::thread::sleep(Duration::from_millis(1500));
            assert_eq!(both(md), before);
        }
        assert_ne!(&meeting, md);
        // The two pages lead to each other.
        let (into, from) = (voicenote::meeting_from(md).unwrap(), voicenote::note_of(&meeting).unwrap());
        assert_eq!((into.path.map(PathBuf::from), from.path.map(PathBuf::from)), (Some(meeting.clone()), Some(md.clone())));
        assert!(voicenote::note_of(md).is_none() && voicenote::meeting_from(&meeting).is_none());
        // The Trash of the Note, and then of the meeting, takes its own two files only.
        crate::commands::ops::trash_meeting(md.display().to_string()).unwrap();
        assert!(!md.exists() && meeting.exists() && meeting.with_extension("wav").exists() == (end != JobState::NeedsReview));
        assert!(voicenote::note_of(&meeting).is_none(), "no link to a Note in the Trash");
    }
}

/// The audio that Margin keeps on this computer stays there when its meeting moves, still plays,
/// and goes to the Trash with the meeting.
#[test]
fn audio_kept_on_this_computer_does_not_move_with_its_meeting() {
    sandboxed("local_audio_and_a_move");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn local_audio_and_a_move() {
    use crate::{commands::ops, library, localaudio};
    let home = Home::new();
    let (md, _) = home.meeting("Standup", 1, 1);
    let audio = localaudio::move_to(&md, &home.meetings, &localaudio::local_dir()).unwrap().unwrap();
    assert!(!library::meeting_files(&md).contains(&audio.canonicalize().unwrap()));

    let report = ops::move_meetings(vec![md.display().to_string()], "hidden".into()).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let moved = PathBuf::from(&report.moved[0].path);
    assert!(moved.is_file() && !md.exists());
    assert!(audio.is_file(), "the audio stays on this computer");
    let wavs = crate::folders::files_below(&home.meetings).into_iter().filter(|p| p.extension().is_some_and(|e| e == "wav")).count();
    assert_eq!(wavs, 0, "no audio in the synced folder");
    assert_eq!(library::audio_path(&moved).unwrap(), audio.canonicalize().unwrap(), "the meeting still plays it");

    ops::trash_meeting(moved.display().to_string()).unwrap();
    assert!(!audio.exists() && !moved.exists());
    let bin = paths::app_root().join("trash");
    assert!(bin.join("Standup.md").is_file() && bin.join("Standup.wav").is_file(), "a delete takes both");
}

#[test]
fn old_pictures_still_show_when_a_move_gives_the_meeting_another_name() {
    sandboxed("a_move_to_a_name_in_use");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn a_move_to_a_name_in_use() {
    let home = Home::new();
    let (md, _) = home.meeting("Standup", 1, 1);
    let text = std::fs::read_to_string(&md).unwrap();
    std::fs::write(&md, format!("{text}\n![Screen at 10:32](Standup.screens/1.png)\n")).unwrap();
    std::fs::create_dir(home.meetings.join("Standup.screens")).unwrap();
    std::fs::write(home.meetings.join("Standup.screens/1.png"), b"png").unwrap();
    std::fs::create_dir_all(home.meetings.join("Hidden")).unwrap();
    std::fs::write(home.meetings.join("Hidden/Standup.md"), &text).unwrap();
    crate::commands::ops::move_meetings(vec![md.display().to_string()], "hidden".into()).unwrap();
    let moved = home.meetings.join("Hidden/Standup-2.md");
    assert_eq!(std::fs::read_to_string(&moved).unwrap(), format!("{text}\n![Screen at 10:32](Standup-2.screens/1.png)\n"));
    assert!(home.meetings.join("Hidden/Standup-2.screens/1.png").is_file());
}

#[test]
fn a_delete_takes_audio_and_pictures_that_were_on_their_way() {
    sandboxed("a_delete_in_the_middle");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn a_delete_in_the_middle() {
    use crate::{capturelog, commands::ops, fsutil, localaudio};
    let home = Home::new();
    let local = localaudio::local_dir();
    let bin = paths::app_root().join("trash");
    std::fs::create_dir_all(&local).unwrap();

    // The background move has the meeting when the user deletes it.
    let (md, wav) = home.meeting("Standup", 1, 1);
    let moved = local.join("Standup.wav");
    let (tell, begun) = std::sync::mpsc::channel();
    let mover = std::thread::spawn({
        let (md, wav, moved) = (md.clone(), wav, moved.clone());
        move || fsutil::with_file_lock(&md, || {
            tell.send(()).unwrap();
            std::fs::rename(&wav, &moved).unwrap();
            std::thread::sleep(Duration::from_millis(400));
            let linked = localaudio::with_link(&std::fs::read_to_string(&md).unwrap(), &moved).unwrap();
            std::fs::write(&md, linked).unwrap();
        })
    });
    begun.recv().unwrap();
    ops::trash_meeting(md.display().to_string()).unwrap();
    mover.join().unwrap();
    assert!(!md.exists() && !moved.exists());
    assert!(bin.join("Standup.wav").is_file(), "a delete waits for the move, and takes the audio");

    // A quit cut the move off before the meeting had its link.
    let (md, wav) = home.meeting("Retro", 1, 1);
    let moved = local.join("Retro.wav");
    std::fs::rename(&wav, &moved).unwrap();
    let journal = local.join(".moving-0123456789abcdef.json");
    std::fs::write(&journal, serde_json::json!({ "meeting": md, "main": moved, "files": [[wav, moved]] }).to_string()).unwrap();
    // The pictures of its job still wait in the drafts folder.
    home.job("j1", &md, "queued");
    jobs::update_job_state("j1", |j| {
        j.state = JobState::Complete;
        j.output_path = Some(md.display().to_string());
    })
    .unwrap();
    let pictures = paths::drafts_dir().join("screens-20261228-100000");
    std::fs::create_dir_all(&pictures).unwrap();
    std::fs::write(pictures.join("100001.png"), b"png").unwrap();
    let snap = capturelog::Snap { at: Local::now(), at_secs: 1, file: "100001.png".into(), app: String::new(), title: String::new(), text: String::new() };
    capturelog::save("j1", &capturelog::CaptureLog { holds: vec![], screens_dir: Some(pictures.clone()), snaps: vec![snap] });
    ops::trash_meeting(md.display().to_string()).unwrap();
    assert!(!wav.exists() && !moved.exists() && !journal.exists());
    assert!(bin.join("Retro.wav").is_file());
    assert!(!pictures.exists() && !paths::drafts_dir().join("j1.capture.json").exists());
}

#[test]
fn typed_notes_stay_when_the_meetings_folder_is_not_there() {
    sandboxed("typed_notes_and_a_missing_folder");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn typed_notes_and_a_missing_folder() {
    use crate::{commands::ops, summaries};
    let home = Home::new();
    let (md, _) = home.meeting("Standup", 1, 1);
    let path = md.display().to_string();
    let hold = |notes: &str| ops::save_notes(path.clone(), notes.into(), Some(summaries::How::Hold), None);
    hold("- typed before the disk went").unwrap();
    let away = home.meetings.with_extension("away");
    std::fs::rename(&home.meetings, &away).unwrap();
    summaries::recover_notes_drafts();
    assert_eq!(summaries::notes_draft(&path).as_deref(), Some("- typed before the disk went"));
    std::fs::rename(&away, &home.meetings).unwrap();
    summaries::recover_notes_drafts();
    assert_eq!(crate::library::notes_section(&md).unwrap(), "- typed before the disk went");

    // A delete in Margin during a summary, when the notes cannot go into the file.
    let running = summaries::start(&path).unwrap();
    hold("- typed during the summary").unwrap();
    ops::trash_meeting(path.clone()).unwrap();
    assert!(hold("- a late save").is_err());
    drop(running);
    assert_eq!(summaries::notes_draft(&path), None);
}

#[test]
fn typed_notes_wait_in_a_draft_while_the_view_asks() {
    sandboxed("typed_notes_and_another_app");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn typed_notes_and_another_app() {
    use crate::library::{Loaded, Saved};
    use crate::{commands::ops, summaries};
    let home = Home::new();
    let (md, _) = home.meeting("Standup", 1, 1);
    let text = std::fs::read_to_string(&md).unwrap();
    std::fs::write(&md, format!("{}\n\n## Notes\n\n- a\n", text.trim_end())).unwrap();
    let path = md.display().to_string();
    let drafts = || std::fs::read_dir(paths::drafts_dir()).map_or(0, |d| d.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("summary-")).count());
    let open = |path: &str| {
        let d = ops::read_meeting(path.into()).unwrap();
        Loaded { notes: d.notes, revision: d.revision }
    };
    let save = |path: &str, notes: &str, how, view: &Loaded| ops::save_notes(path.into(), notes.into(), Some(how), Some(view.clone())).unwrap();
    let on_disk = |md: &Path| crate::library::notes_section(md).unwrap();
    let in_obsidian = |md: &Path, from: &str, to: &str| std::fs::write(md, std::fs::read_to_string(md).unwrap().replace(from, to)).unwrap();
    use summaries::How::{Hold, Merge, Replace, Save};

    let view = open(&path);
    in_obsidian(&md, "- a\n", "- a\n- theirs\n");
    assert_eq!(save(&path, "- a\n- mine", Save, &view), Saved::Ask);
    assert_eq!(on_disk(&md), "- a\n- theirs", "the question comes before a write");
    assert_eq!(save(&path, "- a\n- mine, more", Hold, &view), Saved::Saved);
    assert_eq!((on_disk(&md).as_str(), summaries::notes_draft(&path).as_deref()), ("- a\n- theirs", Some("- a\n- mine, more")));

    // A page that loads again asks again, and leaving it still keeps both texts.
    let again = ops::read_meeting(path.clone()).unwrap();
    assert_eq!((again.notes.as_str(), again.typed_on.map(|l| l.notes).as_deref()), ("- a\n- mine, more", Some("- a")));

    // The draft goes with its meeting, and the next start keeps both texts.
    let report = ops::move_meetings(vec![path], "hidden".into()).unwrap();
    let (path, md) = (report.moved[0].path.clone(), PathBuf::from(&report.moved[0].path));
    assert_eq!(summaries::notes_draft(&path).as_deref(), Some("- a\n- mine, more"));
    summaries::recover_notes_drafts();
    assert_eq!((on_disk(&md).as_str(), drafts()), ("- a\n- theirs\n- mine, more", 0));

    // Reload drops the typed notes.
    let view = open(&path);
    assert!(ops::read_meeting(path.clone()).unwrap().typed_on.is_none(), "nothing waits");
    save(&path, "- typed", Hold, &view);
    ops::drop_typed_notes(path.clone()).unwrap();
    assert_eq!((open(&path).notes.as_str(), drafts()), ("- a\n- theirs\n- mine, more", 0));

    // Keep mine replaces the notes, and leaving the view keeps both.
    in_obsidian(&md, "- theirs", "- theirs again");
    save(&path, "- typed", Save, &view);
    assert_eq!(save(&path, "- typed", Replace, &view), Saved::Reload);
    assert_eq!((on_disk(&md).as_str(), drafts()), ("- typed", 0));
    let view = open(&path);
    in_obsidian(&md, "- typed", "- typed there");
    save(&path, "- typed here", Merge, &view);
    assert_eq!((on_disk(&md).as_str(), drafts()), ("- typed there\n- typed here", 0));

    // Another app changes the notes while a summary is written.
    let view = open(&path);
    let run = summaries::start(&path).unwrap();
    save(&path, "- during the run", Save, &view);
    in_obsidian(&md, "- typed there", "- Obsidian");
    drop(run);
    assert_eq!((on_disk(&md).as_str(), drafts()), ("- Obsidian\n- typed here\n- during the run", 0));
}

#[test]
fn a_move_and_the_saves_of_its_notes_do_not_wait_for_each_other() {
    sandboxed("saves_during_moves");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn saves_during_moves() {
    use crate::{commands::ops, summaries::How};
    let home = Home::new();
    let (md, _) = home.meeting("Standup", 1, 1);
    let first = md.display().to_string();
    let (done, ended) = std::sync::mpsc::channel();
    let moves_done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (path, stop, saves_done) = (first.clone(), moves_done.clone(), done.clone());
    std::thread::spawn(move || {
        let mut n = 0;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            n += 1;
            let _ = ops::save_notes(path.clone(), format!("- {n}"), Some(How::Save), None);
        }
        saves_done.send(()).unwrap();
    });
    std::thread::spawn(move || {
        let mut at = first;
        for to in ["hidden", ""].repeat(15) {
            let report = ops::move_meetings(vec![at], to.into()).unwrap();
            assert!(report.failed.is_empty(), "{:?}", report.failed);
            at = report.moved[0].path.clone();
        }
        moves_done.store(true, std::sync::atomic::Ordering::Relaxed);
        done.send(()).unwrap();
    });
    for _ in 0..2 {
        ended.recv_timeout(Duration::from_secs(60)).expect("a save and a move wait for each other");
    }
}

#[test]
fn a_click_opens_the_meeting_that_is_there() {
    sandboxed("clicks");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn clicks() {
    let home = Home::new();
    let md = note(&home, "a", 1);
    let clicks: Vec<_> = (0..4).map(|_| md.clone()).map(|md| std::thread::spawn(move || voicenote::to_meeting(&md).unwrap().job_id)).collect();
    let ids: std::collections::HashSet<_> = clicks.into_iter().map(|c| c.join().unwrap()).collect();
    assert_eq!((ids.len(), jobs::active_jobs().len()), (1, 1));
    let id = ids.into_iter().next().unwrap();
    // It failed: the click opens it, and Retry is there.
    core_writes(&id, JobState::Failed);
    assert_eq!((voicenote::to_meeting(&md).unwrap().job_id, jobs::active_jobs().len()), (id.clone(), 0));
    crate::commands::ops::retry_job(id.clone()).unwrap();
    let meeting = core_writes(&id, JobState::Complete);
    let again = voicenote::to_meeting(&md).unwrap();
    assert_eq!((again.path, jobs::active_jobs().len()), (Some(meeting.display().to_string()), 0));
    // The user deleted that meeting, so it is wanted again.
    crate::commands::ops::trash_meeting(meeting.display().to_string()).unwrap();
    assert!(voicenote::meeting_from(&md).is_none());
    let new = voicenote::to_meeting(&md).unwrap();
    assert_eq!((new.path, jobs::active_jobs().len()), (None, 1));
    assert!(core_writes(&id, JobState::Complete).exists());
}

/// Each point at which the program can end. The next click ends in one job.
#[test]
fn a_crash_at_each_step_leaves_the_note() {
    sandboxed("crash_at_each_step");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn crash_at_each_step() {
    let home = Home::new();
    let md = note(&home, "a", 1);
    append(&md, OWN);
    let before = both(&md);
    let (half, audio) = (desk().dir.join("from-a.copy"), jobs::jobs_dir().join("from-a.wav"));
    std::fs::create_dir_all(desk().dir).unwrap();
    // 1. In the copy. 2. Before the record. 3. The record is damaged. 4. After it.
    let steps: [&dyn Fn(); 4] = [
        &|| std::fs::write(&half, b"ha").unwrap(),
        &|| std::fs::write(&audio, b"ha").unwrap(),
        &|| std::fs::write(jobs::job_path("from-a"), b"").unwrap(),
        &|| (),
    ];
    for (i, crash) in steps.iter().enumerate() {
        crash();
        recover();
        assert!(!half.exists());
        assert_eq!(voicenote::to_meeting(&md).unwrap().job_id, "from-a", "step {i}");
        assert_eq!((both(&md), std::fs::read(&audio).unwrap()), (before.clone(), before.1.clone()), "step {i}");
        assert_eq!(jobs::active_jobs().len(), 1);
        if i < 2 {
            std::fs::remove_file(jobs::job_path("from-a")).unwrap();
        }
    }
}

#[test]
fn a_reset_that_keeps_the_meetings_keeps_the_note() {
    sandboxed("reset_keeps");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn reset_keeps() {
    let home = Home::new();
    let md = note(&home, "a", 1);
    append(&md, OWN);
    let before = both(&md);
    let id = voicenote::to_meeting(&md).unwrap().job_id;
    let meeting = core_writes(&id, JobState::Failed);
    std::fs::remove_file(jobs::worker_pid_path()).unwrap();
    let kept = home.meetings.join("failed-captures");
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(kept.join("from-a.wav"), b"of an earlier Reset").unwrap();
    crate::reset::run(&crate::recorder::Recorder::default(), &crate::reset::ResetOptions { delete_meetings: false, delete_models: false, forget_voices: false }).unwrap();
    assert_eq!(both(&md), before);
    assert!(meeting.exists());
    assert_eq!(std::fs::read(kept.join("from-a.wav")).unwrap(), b"of an earlier Reset");
    assert_eq!(std::fs::read(kept.join("2 from-a.wav")).unwrap(), before.1);
}

#[test]
fn a_note_that_the_user_moved_is_refused_and_stays() {
    sandboxed("moved_note");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn moved_note() {
    let home = Home::new();
    let md = note(&home, "a", 1);
    append(&md, OWN);
    let sub = home.meetings.join("memos/Garden");
    std::fs::create_dir_all(&sub).unwrap();
    let moved = sub.join("a.md");
    std::fs::rename(&md, &moved).unwrap();
    std::fs::rename(md.with_extension("wav"), moved.with_extension("wav")).unwrap();
    let before = both(&moved);
    // No record names it, so a second click could not find the first meeting.
    assert!(voicenote::to_meeting(&moved).is_err());
    assert_eq!(both(&moved), before);
    assert!(jobs::active_jobs().is_empty() && !md.exists());
}

// --- Keep audio ---

#[test]
fn keep_audio_leaves_a_video_that_another_tool_put_beside_a_meeting() {
    sandboxed("foreign_video");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn foreign_video() {
    let home = Home::new();
    let (md, own) = home.meeting("made", 40, 40);
    home.job_that_stopped("made", &md, "complete", Some("2026-11-14T10:00:00Z"));
    // A screen recording of the call, saved today under the name of the meeting.
    let video = home.file(&md.with_extension("mov"), 0);
    home.clean();
    assert!(!own.exists(), "Margin's own recording goes");
    assert!(video.exists(), "Margin makes no .mov, so this is not its file");
}

/// Ways in which the meetings folder comes back or gets new times.
#[test]
fn keep_audio_after_a_sync_and_a_restore() {
    sandboxed("sync_and_restore");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn sync_and_restore() {
    let home = Home::new();
    // A conflict copy of a sync service: another name, and the time of today.
    let (_, conflict) = home.meeting("weekly 2", 40, 0);
    // A backup of the meetings only, on a new computer: no records, and new times.
    let (_, restored) = home.meeting("restored", 40, 0);
    // The records are back, but the list of added recordings is not.
    let (md, added) = home.meeting("added", 40, 0);
    home.job("a", &md, "complete");
    // A record of 0.0.12 of a run that needs review, and one that failed.
    let (review_md, review) = home.meeting("review", 40, 40);
    home.job_that_stopped("r", &review_md, "needs-review", Some("2026-11-14T10:00:00Z"));
    // Pinned by hand, in a folder of a link.
    home.clean();
    for (path, what) in [(&conflict, "conflict copy"), (&restored, "restored"), (&added, "added, list lost"), (&review, "needs review")] {
        assert!(path.exists(), "{what}");
    }
}

// --- The job record ---

#[test]
fn a_recording_whose_job_record_is_damaged_is_not_lost_silently() {
    sandboxed("damaged_record");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn damaged_record() {
    let _home = Home::new();
    std::fs::write(jobs::worker_pid_path(), std::process::id().to_string()).unwrap();
    let phone = paths::home().join("phone");
    std::fs::create_dir_all(&phone).unwrap();
    let source = phone.join("Garden plan.wav");
    write_wav(&source, 5.0, 1);
    let desk = Desk { once_only: true, ..desk() };
    let Outcome::Added { job_id, .. } = desk.add(&source) else { panic!("not added") };
    // Core writes the record with no sync, so a power cut can leave an empty file.
    std::fs::write(jobs::job_path(&job_id), b"").unwrap();
    assert!(jobs::load_job(&job_id).is_none());
    recover();
    let again = desk.add(&source);
    assert!(jobs::load_job(&job_id).is_some() || matches!(again, Outcome::Added { .. }), "no job, and the phone folder says {again:?}");
}

#[test]
fn a_record_of_margin_is_one_job_also_with_two_adds_at_once() {
    sandboxed("two_at_once");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn two_at_once() {
    let _home = Home::new();
    std::fs::write(jobs::worker_pid_path(), std::process::id().to_string()).unwrap();
    let source = paths::home().join("a.wav");
    write_wav(&source, 5.0, 1);
    // No `hold()`: as two processes, which have only the file lock.
    let adds: Vec<_> = (0..6).map(|_| source.clone()).map(|s| std::thread::spawn(move || desk().add(&s))).collect();
    let added = adds.into_iter().map(|a| a.join().unwrap()).filter(|o| matches!(o, Outcome::Added { .. })).count();
    assert_eq!((added, jobs::active_jobs().len(), desk().ledger().entries.len()), (1, 1, 1));
    let id = desk().ledger().entries[0].id().to_string();
    // Each point at which the add can stop after the entry is written.
    let set = |job_id: Option<String>| {
        let mut list = desk().ledger();
        list.entries[0].job_id = job_id;
        desk().save(&list).unwrap();
    };
    set(None);
    recover();
    assert_eq!((jobs::active_jobs().len(), desk().ledger().entries[0].job_id.clone()), (1, Some(id.clone())), "queued, not noted");
    std::fs::remove_file(jobs::job_path(&id)).unwrap();
    set(None);
    recover();
    assert_eq!(jobs::active_jobs().len(), 1, "the audio in place, and no job");
    jobs::update_job_state(&id, |j| j.state = JobState::Complete).unwrap();
    set(None);
    recover();
    assert!(jobs::active_jobs().is_empty(), "the job ended, so it does not run again");
}

// --- The list ---

#[test]
fn the_list_after_each_kind_of_damage() {
    let room = Room::new("review2-list");
    write_wav(&room.source("a.wav"), 5.0, 1);
    write_wav(&room.source("b.wav"), 6.0, 1);
    room.add("a.wav");
    let (list, copy) = (room.root.join("added/added.json"), room.root.join("added-copy.json"));
    let good = std::fs::read(&list).unwrap();
    // The list is written, and the copy is not yet: the copy has no file at all, or an old one.
    std::fs::remove_file(&copy).unwrap();
    assert!(matches!(room.add("a.wav"), Outcome::Duplicate { .. }));
    for damage in [b"".as_slice(), &good[..good.len() / 2], &[0; 400], b"null", b"{\"entries\":[{}]}"] {
        std::fs::write(&list, damage).unwrap();
        std::fs::write(&copy, &good).unwrap();
        let outcome = room.with(true, |d| d.add(&room.source("a.wav")));
        assert!(matches!(outcome, Outcome::Duplicate { .. }), "{damage:?}: {outcome:?}");
    }
    // The whole folder is gone.
    std::fs::remove_dir_all(room.root.join("added")).unwrap();
    assert!(matches!(room.add("a.wav"), Outcome::Duplicate { .. }));
    // Both are damaged: the phone folder adds nothing, and nothing is deleted.
    std::fs::write(&list, b"{").unwrap();
    std::fs::write(&copy, b"{").unwrap();
    assert!(matches!(room.with(true, |d| d.add(&room.source("b.wav"))), Outcome::NotNow { .. }));
    assert!(matches!(room.with(false, |d| d.add(&room.source("b.wav"))), Outcome::Added { .. }));
    assert!(std::fs::read_dir(&room.root).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("added-damaged-")));
}

/// A disk of 6 MB that fills at another place in each round.
#[test]
fn a_full_disk_loses_nothing() {
    let room = Room::new("review2-full");
    let image = room.root.join("small.dmg");
    let mount = room.root.join("disk");
    let run = |args: &[&str]| assert!(std::process::Command::new("/usr/bin/hdiutil").args(args).stdout(std::process::Stdio::null()).status().unwrap().success());
    run(&["create", "-size", "6m", "-fs", "HFS+", "-volname", "review2", image.to_str().unwrap()]);
    run(&["attach", "-nobrowse", "-mountpoint", mount.to_str().unwrap(), image.to_str().unwrap()]);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        write_wav(&room.source("a.wav"), 20.0, 1);
        let bytes = std::fs::read(room.source("a.wav")).unwrap();
        for free in [0u64, 1000, 5000, 9000, 20_000, 300_000, 640_000, 645_000, 650_000, 660_000, 700_000] {
            for dir in ["added", "jobs"] {
                let _ = std::fs::remove_dir_all(mount.join(dir));
            }
            let _ = std::fs::remove_file(mount.join("added-copy.json"));
            let _ = std::fs::remove_file(mount.join("fill"));
            // Fill the disk, then give back `free` bytes.
            let mut fill = std::fs::File::create(mount.join("fill")).unwrap();
            for size in [64 * 1024, 4096, 512] {
                while fill.write_all(&vec![1u8; size]).is_ok() {}
            }
            let full = fill.metadata().unwrap().len();
            fill.set_len(full - free.min(full)).unwrap();
            let queue = |e: &Entry| std::fs::write(e.audio.with_extension("json"), b"job").map(|()| e.id().to_string());
            let owner = |audio: &Path| audio.with_extension("json").is_file().then(|| audio.file_stem().unwrap().to_string_lossy().to_string());
            let first = |id: &str| std::fs::read(mount.join("jobs").join(format!("{id}.json"))).ok().filter(|b| !b.is_empty()).map(|_| First { title: None, path: None, job_id: id.into() });
            let desk = Desk { dir: mount.join("added"), jobs_dir: mount.join("jobs"), has_ffmpeg: &|| false, queue: &queue, job_with_audio: &owner, first: &first, once_only: true };
            let one = desk.add(&room.source("a.wav"));
            assert!(matches!(one, Outcome::Added { .. } | Outcome::NotNow { .. }), "{free}: {one:?}");
            // The next launch, with space again.
            drop(fill);
            std::fs::remove_file(mount.join("fill")).unwrap();
            desk.recover();
            let two = desk.add(&room.source("a.wav"));
            assert!(matches!(two, Outcome::Added { .. } | Outcome::Duplicate { first: Some(_), .. }), "{free}: {one:?}, then {two:?}");
            let audio: Vec<_> = std::fs::read_dir(mount.join("jobs")).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "wav")).collect();
            assert_eq!(audio.len(), 1, "{free}: {audio:?}");
            assert_eq!(std::fs::read(&audio[0]).unwrap(), bytes, "{free}");
            assert_eq!(std::fs::read(room.source("a.wav")).unwrap(), bytes);
        }
    }));
    run(&["detach", "-force", mount.to_str().unwrap()]);
    result.unwrap();
}

// --- Damaged and strange files ---

/// 300 KB of a CBR file with no table of contents are 18 s of sound.
#[test]
fn an_mp3_that_lost_18_seconds_says_so() {
    let room = Room::new("review2-mp3-lost");
    let mut damaged = mp3(3000);
    let at = damaged.len() / 3;
    damaged[at..at + 300_000].fill(0);
    std::fs::write(room.source("a.mp3"), damaged).unwrap();
    let outcome = room.add("a.mp3");
    assert!(matches!(outcome, Outcome::Added { missing: Some(_), .. } | Outcome::Refused { .. }), "{outcome:?}");
}

/// Every outcome is honest: added in full, added with a sentence, or refused with one.
fn is_honest(outcome: &Outcome, whole: f64, room: &Room) -> bool {
    match outcome {
        Outcome::Added { missing: None, .. } => {
            let audio = room.queued.borrow().last().unwrap().audio.clone();
            let reader = hound::WavReader::open(audio).unwrap();
            let secs = f64::from(reader.duration()) / f64::from(reader.spec().sample_rate);
            !crate::audiofile::is_short(secs, whole)
        }
        Outcome::Added { .. } | Outcome::Refused { .. } | Outcome::NotNow { .. } => true,
        Outcome::Duplicate { .. } => false,
    }
}

/// A recorder that writes the length now and then, and stops hard, leaves a header that says
/// less than the file has. A WAV over 4 GB has the same, because its length does not fit.
#[test]
fn a_wav_whose_header_says_too_little_is_whole_or_says_so() {
    let room = Room::new("review2-short-header");
    write_wav(&room.source("a.wav"), 60.0, 1);
    let mut bytes = std::fs::read(room.source("a.wav")).unwrap();
    let there = bytes.len() as u32 - 44;
    for part in [there / 10, there / 2] {
        bytes[40..44].copy_from_slice(&part.to_le_bytes());
        bytes[4..8].copy_from_slice(&(part + 36).to_le_bytes());
        std::fs::write(room.source("a.wav"), &bytes).unwrap();
        let outcome = room.add("a.wav");
        assert!(is_honest(&outcome, 60.0, &room), "{part} of {there} bytes: {outcome:?}");
    }
}

/// MPEG-1 layer 3, 128 kbit/s, 44.1 kHz, one channel. Silence, with a fixed bit rate and no
/// table of contents, as many recorders write.
fn mp3(frames: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..frames {
        // The padding bit keeps the rate: 417.96 bytes for each frame.
        let pad = (i + 1) * 41796 / 100 - i * 41796 / 100 == 418;
        let mut frame = vec![0u8; if pad { 418 } else { 417 }];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, if pad { 0x92 } else { 0x90 }, 0xC0]);
        out.extend(frame);
    }
    out
}

#[test]
fn an_mp3_with_a_damaged_spot_is_whole_or_says_so() {
    let room = Room::new("review2-mp3");
    let secs = 3000.0 * 1152.0 / 44_100.0;
    std::fs::write(room.source("good.mp3"), mp3(3000)).unwrap();
    let outcome = room.add("good.mp3");
    assert!(matches!(outcome, Outcome::Added { missing: None, .. }) && is_honest(&outcome, secs, &room), "{outcome:?}");
    for (name, fill, bytes) in [("zeros", 0u8, 600), ("ones", 0xFF, 600), ("page", 0, 4096), ("sector", 0x55, 70_000), ("large", 0, 300_000)] {
        let mut damaged = mp3(3000);
        let at = damaged.len() / 3;
        damaged[at..at + bytes].fill(fill);
        std::fs::write(room.source(&format!("{name}.mp3")), damaged).unwrap();
        let outcome = room.add(&format!("{name}.mp3"));
        let last = room.queued.borrow().last().unwrap().audio.clone();
        let got = hound::WavReader::open(last).map(|r| r.duration() as f64 / r.spec().sample_rate as f64);
        println!("{name}: {got:?} of {secs}: {outcome:?}");
        assert!(is_honest(&outcome, secs - bytes as f64 / 16_000.0, &room), "{name}: {got:?} s of {secs} s: {outcome:?}");
    }
}

/// Random damage to each type, through the whole add. No panic, no end of the program, no
/// long wait, and nothing left behind by a refusal.
#[test]
fn random_damage_to_each_type_ends_with_an_answer() {
    let room = Room::new("review2-fuzz");
    let (dir, tone) = (&room.root, room.root.join("tone.m4a"));
    std::fs::write(&tone, include_bytes!("../testdata/tone.m4a")).unwrap();
    let make = |args: &[&str], name: &str| {
        let to = dir.join(name);
        assert!(std::process::Command::new("/usr/bin/afconvert").args(args).arg(&tone).arg(&to).status().unwrap().success());
        std::fs::read(to).unwrap()
    };
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("m4a", std::fs::read(&tone).unwrap()),
        ("m4a", make(&["-f", "m4af", "-d", "alac"], "alac.m4a")),
        ("aac", make(&["-f", "adts", "-d", "aac"], "raw.aac")),
        ("wav", make(&["-f", "WAVE", "-d", "LEI16"], "a.wav")),
        ("wav", make(&["-f", "WAVE", "-d", "LEF32"], "f.wav")),
        ("opus", OPUS.to_vec()),
        ("ogg", OPUS.to_vec()),
        ("mp3", mp3(80)),
    ];
    let mut seed = 0xDEAD_BEEF_CAFE_F00Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut slowest = Duration::ZERO;
    for round in 0..240 {
        let (ext, good) = &seeds[round % seeds.len()];
        let mut bytes = good.clone();
        match next() % 4 {
            0 => bytes.truncate(next() % good.len()),
            1 => {
                let at = next() % good.len();
                let end = (at + next() % 2000).min(good.len());
                bytes.drain(at..end);
            }
            _ => {
                for _ in 0..1 + next() % 8 {
                    let at = if next() % 2 == 0 { next() % 200.min(bytes.len()) } else { next() % bytes.len() };
                    bytes[at] = [0, 0xFF, 0x7F, 0x80, next() as u8][next() % 5];
                }
            }
        }
        let name = format!("{round}.{ext}");
        std::fs::write(room.source(&name), &bytes).unwrap();
        let (queued, files) = (room.queued.borrow().len(), room.leftovers());
        let start = Instant::now();
        let outcome = room.add(&name);
        slowest = slowest.max(start.elapsed());
        assert_eq!(std::fs::read(room.source(&name)).unwrap(), bytes, "the source of {name}");
        if room.queued.borrow().len() == queued {
            assert!(matches!(outcome, Outcome::Duplicate { .. }) || !reason(&outcome).is_empty());
            assert_eq!(room.leftovers(), files, "{name}: {outcome:?}");
        } else {
            let audio = room.queued.borrow().last().unwrap().audio.clone();
            assert!(hound::WavReader::open(&audio).is_ok_and(|r| r.duration() > 0), "{name}: {outcome:?}, {:?}", hound::WavReader::open(&audio).err());
        }
    }
    assert!(slowest < Duration::from_secs(20), "{slowest:?}");
}

#[test]
fn files_that_are_no_recording_get_a_reason_at_once() {
    let room = Room::new("review2-strange");
    std::process::Command::new("/usr/bin/mkfifo").arg(room.source("pipe.wav")).status().unwrap();
    std::os::unix::fs::symlink("/dev/zero", room.source("zero.mp3")).unwrap();
    std::os::unix::fs::symlink(room.source("loop.wav"), room.source("loop.wav")).unwrap();
    std::fs::create_dir(room.source("folder.wav")).unwrap();
    std::fs::write(room.source("empty.m4a"), b"").unwrap();
    std::fs::write(room.source("text.wav"), "<html>Sign in to download</html>".repeat(100)).unwrap();
    std::fs::write(room.source("rf64.wav"), [b"RF64\xFF\xFF\xFF\xFFWAVE".as_slice(), &[0; 5000]].concat()).unwrap();
    // The size of a sparse file says more than the disk has.
    std::fs::File::create(room.source("sparse.wav")).unwrap().set_len(9 << 30).unwrap();
    for name in ["pipe.wav", "zero.mp3", "loop.wav", "folder.wav", "empty.m4a", "text.wav", "rf64.wav", "sparse.wav", "not-there.wav"] {
        let start = Instant::now();
        let outcome = room.add(name);
        assert!(reason(&outcome).len() > 8 && start.elapsed() < Duration::from_secs(2), "{name}: {outcome:?}");
        println!("{name} {}", reason(&outcome));
    }
    assert_eq!(room.leftovers(), 0);
}

/// Core takes the audio to the meeting, and must not write over a file that is there.
/// It needs a speech model: REVIEW_MODELS is a folder with `ggml-tiny.bin`.
#[test]
#[ignore = "needs a speech model, see REVIEW_MODELS"]
fn the_real_worker() {
    let home = Home::new();
    std::fs::create_dir_all(paths::models_dir()).unwrap();
    let models = PathBuf::from(std::env::var_os("REVIEW_MODELS").unwrap());
    for file in std::fs::read_dir(models).unwrap().flatten() {
        std::fs::copy(file.path(), paths::models_dir().join(file.file_name())).unwrap();
    }
    let mut cfg = crate::corecfg::load();
    cfg.transcription.model = "tiny".into();
    cfg.diarization.engine = "none".into();
    cfg.summarization.engine = "none".into();
    crate::corecfg::save(&mut cfg).unwrap();
    let cfg = || crate::processing::worker_config(crate::corecfg::load());
    let source = PathBuf::from(std::env::var_os("REVIEW_SPEECH").unwrap());
    // The recording that is there already: Obsidian deleted its note and left the sound.
    let entry = |title: &str| {
        let audio = jobs::jobs_dir().join(format!("added-{}.wav", unique()));
        std::fs::create_dir_all(jobs::jobs_dir()).unwrap();
        std::fs::copy(&source, &audio).unwrap();
        Entry { sha256: "x".into(), stamps: vec![], name: "a.wav".into(), audio, title: Some(title.into()), recorded_at: Local::now(), note: true, job_id: None, missing: None }
    };
    let id = queue(&entry("Garden")).unwrap();
    jobs::process_pending_jobs(&cfg(), |_| {}).unwrap();
    let job = jobs::load_job(&id).unwrap();
    println!("{:?} {:?} {:?}", job.state, job.output_path, job.error);
    let md = PathBuf::from(job.output_path.unwrap());
    let wav = md.with_extension("wav");
    assert!(wav.is_file());
    // 1. A real run of a Note that becomes a meeting.
    append(&md, OWN);
    let before = both(&md);
    let new = voicenote::to_meeting(&md).unwrap().job_id;
    jobs::process_pending_jobs(&cfg(), |j| crate::nooverwrite::guard(j).unwrap()).unwrap();
    let job = jobs::load_job(&new).unwrap();
    println!("{:?} {:?} {:?}", job.state, job.output_path, job.audio_path);
    assert_eq!((both(&md), job.state, job.mode), (before, JobState::Complete, CaptureMode::Meeting));
    assert!(PathBuf::from(&job.audio_path).is_file() && job.output_path.as_deref() != md.to_str());
    // 2. The sound of a deleted note.
    std::fs::remove_file(&md).unwrap();
    std::fs::write(&wav, b"the only copy of another recording").unwrap();
    let id = queue(&entry("Garden")).unwrap();
    jobs::process_pending_jobs(&cfg(), |j| crate::nooverwrite::guard(j).unwrap()).unwrap();
    println!("{:?}", jobs::load_job(&id).map(|j| (j.state, j.output_path)));
    println!("the sound that was there: {:?}", files_with("the only copy of another recording"));
    assert!(!files_with("the only copy of another recording").is_empty(), "core wrote over it");
    let _ = home;
}
