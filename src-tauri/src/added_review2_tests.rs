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

/// What core does with the file and the job at the end of a run (jobs.rs, pipeline.rs).
fn core_writes(id: &str, md: &Path, end: JobState) {
    let now = std::fs::read_to_string(md).unwrap();
    let (fm, _) = minutes_core::markdown::split_frontmatter(&now);
    let mut fm: minutes_core::markdown::Frontmatter = serde_yaml::from_str(fm).unwrap();
    fm.r#type = minutes_core::markdown::ContentType::Meeting;
    let notes = jobs::load_job(id).unwrap().user_notes;
    minutes_core::markdown::rewrite_with_retry_path(md, &fm, "[SPEAKER_0 0:00] Call Maya about the seeds", None, notes.as_deref(), None).unwrap();
    jobs::update_job_state(id, |j| {
        j.state = end;
        j.finished_at = Some(Local::now());
        j.owner_pid = None;
    })
    .unwrap();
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

fn wait_for(what: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(8);
    while Instant::now() < end {
        if what() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

// --- Turn into a meeting ---

/// The watcher ends the change of a Note: it puts the text of the user back.
fn turned_with_newer_jobs(newer: usize) -> bool {
    let home = Home::new();
    let md = note(&home, "old-note", 60);
    for i in 0..newer {
        note(&home, &format!("later-{i}"), 1);
    }
    append(&md, OWN);
    processing::spawn_watcher();
    std::thread::sleep(Duration::from_millis(1500));
    voicenote::to_meeting(&md).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    core_writes("old-note", &md, JobState::Complete);
    wait_for(|| std::fs::read_to_string(&md).unwrap().contains(OWN))
}

#[test]
fn a_recent_note_gets_its_text_back_from_the_watcher() {
    sandboxed("few_jobs");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn few_jobs() {
    assert!(turned_with_newer_jobs(5));
}

#[test]
fn an_old_note_gets_its_text_back_from_the_watcher() {
    sandboxed("many_jobs");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn many_jobs() {
    assert!(turned_with_newer_jobs(35), "the text of the user is not in the meeting, only in {:?}", files_with("Written by hand"));
}

#[test]
fn text_that_the_user_adds_while_the_job_runs_stays() {
    sandboxed("text_during_the_run");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn text_during_the_run() {
    let home = Home::new();
    let md = note(&home, "a", 1);
    voicenote::to_meeting(&md).unwrap();
    append(&md, OWN);
    core_writes("a", &md, JobState::Complete);
    voicenote::after("a", &md);
    assert!(!files_with("Written by hand").is_empty(), "the text is in no file, and not in the Trash");
}

#[test]
fn text_that_the_user_adds_between_a_failure_and_its_retry_stays() {
    sandboxed("text_before_the_retry");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn text_before_the_retry() {
    let home = Home::new();
    let md = note(&home, "a", 1);
    voicenote::to_meeting(&md).unwrap();
    core_writes("a", &md, JobState::Failed);
    voicenote::after_failure("a", &md);
    // Perhaps days later.
    append(&md, OWN);
    crate::commands::ops::retry_job("a".into()).unwrap();
    assert_eq!(jobs::load_job("a").unwrap().state, JobState::Queued);
    core_writes("a", &md, JobState::Complete);
    voicenote::after("a", &md);
    assert!(!files_with("Written by hand").is_empty(), "the text is in no file, and not in the Trash");
}

#[test]
fn two_clicks_queue_one_job() {
    sandboxed("two_clicks");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn two_clicks() {
    let home = Home::new();
    let md = note(&home, "a", 1);
    // "Keep audio" looks through the meetings. Both clicks wait for it.
    let cleanup = crate::keepaudio::gate();
    let clicks: Vec<_> = (0..2).map(|_| md.clone()).map(|md| std::thread::spawn(move || voicenote::to_meeting(&md))).collect();
    std::thread::sleep(Duration::from_millis(500));
    drop(cleanup);
    let good = clicks.into_iter().map(|c| c.join().unwrap()).filter(Result::is_ok).count();
    assert_eq!(good, 1, "the second click queues a job again that the worker can have by now");
}

#[test]
fn notes_typed_while_the_change_waits_stay() {
    sandboxed("notes_while_waiting");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn notes_while_waiting() {
    let home = Home::new();
    let md = note(&home, "a", 1);
    processing::save_notes(&md, "old").unwrap();
    let cleanup = crate::keepaudio::gate();
    let click = {
        let md = md.clone();
        std::thread::spawn(move || voicenote::to_meeting(&md))
    };
    std::thread::sleep(Duration::from_millis(500));
    processing::save_notes(&md, "typed a moment later").unwrap();
    drop(cleanup);
    click.join().unwrap().unwrap();
    assert_eq!(processing::notes_draft_for(&md).as_deref(), Some("typed a moment later"));
}

/// The Note is open in the app, and the user types while the job runs.
#[test]
fn notes_typed_in_margin_while_the_job_runs_stay() {
    sandboxed("notes_during_the_run");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn notes_during_the_run() {
    let home = Home::new();
    let md = note(&home, "a", 1);
    processing::spawn_watcher();
    voicenote::to_meeting(&md).unwrap();
    processing::save_notes(&md, "typed in the open Note").unwrap();
    assert!(crate::commands::ops::set_meeting_title(md.display().to_string(), "New".into()).is_err(), "the title waits");
    assert!(crate::commands::ops::trash_meeting(md.display().to_string()).is_err(), "so does the Trash");
    core_writes("a", &md, JobState::Complete);
    assert!(wait_for(|| std::fs::read_to_string(&md).unwrap().contains("## Notes\n\ntyped in the open Note")));
}

/// Core writes the notes in its own form. Margin must know that form again, or it drops the
/// draft with the exact text.
#[test]
fn notes_in_any_form_come_back_as_they_were() {
    sandboxed("forms_of_notes");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn forms_of_notes() {
    let home = Home::new();
    let forms = [
        "- [ ] call Maya\n- [x] seeds",
        "- a\n  - nested\n    - deeper\n\n\ntext",
        "**bold** at the start\n*emphasis* too",
        "--- \n-\n- \n* * *",
        "### Big\n\n> quote\n1. one\n2. two",
        "```\ncode  with   spaces\n```",
        "बजट की बात\n• एक\n• दो",
        "| a | b |\n|---|---|\n| 1 | 2 |",
        "tab\there \\n [[link]] <b>x</b> #tag",
    ];
    let notes: Vec<_> = forms.iter().enumerate().map(|(i, text)| {
        let (id, md) = (format!("n{i}"), note(&home, &format!("n{i}"), 1));
        processing::save_notes(&md, text).unwrap();
        let before = std::fs::read_to_string(&md).unwrap();
        (id, md, before)
    }).collect();
    processing::spawn_watcher();
    for (id, md, _) in &notes {
        voicenote::to_meeting(md).unwrap();
        core_writes(id, md, JobState::Complete);
    }
    let section = |text: &str| text.split("## Notes\n").nth(1).map(|t| t.split("## Transcript").next().unwrap().trim().to_string());
    let wrong = || notes.iter().filter(|(_, md, before)| section(&std::fs::read_to_string(md).unwrap()) != section(before)).map(|(id, md, _)| (id.clone(), std::fs::read_to_string(md).unwrap())).collect::<Vec<_>>();
    assert!(wait_for(|| wrong().is_empty()), "{:#?}", wrong());
}

#[test]
fn a_note_in_a_subfolder_is_refused_or_keeps_its_text() {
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
    let before = std::fs::read(&moved).unwrap();
    // Core would write to the old place. Margin says that it cannot, and changes nothing.
    assert!(voicenote::to_meeting(&moved).is_err());
    assert_eq!(std::fs::read(&moved).unwrap(), before);
    assert!(jobs::active_jobs().is_empty() && !md.exists());
}

#[test]
fn a_line_that_the_transcript_has_too_goes_back() {
    let old = "---\ntitle: T\n---\n\nCall Maya\n\n## Transcript\n\n[0:00] x\n";
    let new = "---\ntitle: T\n---\n\n## Transcript\n\n[SPEAKER_0 0:00] Call Maya about the seeds\n";
    let out = crate::library::with_own_sections(old, new);
    assert!(out.contains("\nCall Maya\n"), "the user's line is gone:\n{out}");
}

#[test]
fn a_crash_while_the_old_note_goes_to_the_trash_and_a_reset_keep_it() {
    sandboxed("crash_and_reset");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn crash_and_reset() {
    let _home = Home::new();
    // `put_away` gave it this name, and the program ended before the next step.
    std::fs::write(paths::drafts_dir().join("a (the Note before it became a meeting).md"), OWN).unwrap();
    voicenote::put_copies_away().unwrap();
    std::fs::remove_dir_all(paths::drafts_dir()).unwrap();
    assert!(!files_with("Written by hand").is_empty(), "Reset deletes it for good");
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
    let source = PathBuf::from(std::env::var_os("REVIEW_SPEECH").unwrap());
    // The recording that is there already: Obsidian deleted its note and left the sound.
    let entry = |title: &str| {
        let audio = jobs::jobs_dir().join(format!("added-{}.wav", unique()));
        std::fs::create_dir_all(jobs::jobs_dir()).unwrap();
        std::fs::copy(&source, &audio).unwrap();
        Entry { sha256: "x".into(), stamps: vec![], name: "a.wav".into(), audio, title: Some(title.into()), recorded_at: Local::now(), note: true, job_id: None, missing: None }
    };
    let id = queue(&entry("Garden")).unwrap();
    jobs::process_pending_jobs(&cfg, |_| {}).unwrap();
    let job = jobs::load_job(&id).unwrap();
    println!("{:?} {:?} {:?}", job.state, job.output_path, job.error);
    let md = PathBuf::from(job.output_path.unwrap());
    let wav = md.with_extension("wav");
    assert!(wav.is_file());
    // 1. A real run of a Note that becomes a meeting, with text that comes during the run.
    voicenote::to_meeting(&md).unwrap();
    append(&md, OWN);
    jobs::process_pending_jobs(&cfg, |_| {}).unwrap();
    println!("{:?}", jobs::load_job(&id).map(|j| (j.state, j.error, j.mode == CaptureMode::Meeting)));
    voicenote::after(&id, &md);
    println!("text of the user in {:?}", files_with("Written by hand"));
    // 2. The sound of a deleted note.
    std::fs::remove_file(&md).unwrap();
    std::fs::write(&wav, b"the only copy of another recording").unwrap();
    let id = queue(&entry("Garden")).unwrap();
    jobs::process_pending_jobs(&cfg, |_| {}).unwrap();
    println!("{:?}", jobs::load_job(&id).map(|j| (j.state, j.output_path)));
    println!("the sound that was there: {:?}", files_with("the only copy of another recording"));
    assert!(!files_with("the only copy of another recording").is_empty(), "core wrote over it");
    let _ = home;
}
