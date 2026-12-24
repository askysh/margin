//! Attacks on "Add a recording" from the independent review of D108 and D115. Each test says
//! what Margin promises. Each one that failed then passes now.

use super::*;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

const DAY: Duration = Duration::from_secs(86_400);
const TONE: &[u8] = include_bytes!("../testdata/tone.m4a");

fn afconvert(args: &[&str], from: &Path, to: &Path) {
    assert!(Command::new("/usr/bin/afconvert").args(args).arg(from).arg(to).status().unwrap().success());
}

/// Run the ignored test `name` of this file in its own process, with a sandbox as its home.
fn in_sandbox(name: &str) {
    in_sandbox_of("review", name);
}

/// The same for a test of the test module `module`.
pub fn in_sandbox_of(module: &str, name: &str) {
    let home = temp_dir(&format!("review-{name}"));
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "--nocapture", &format!("added::tests::{module}::{name}")])
        .env("HOME", &home)
        .env("MARGIN_HOME", home.join("margin"))
        .env("REVIEW_SANDBOX", "1")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&home);
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

/// A sandbox with "Keep audio" at 7 days.
pub struct Home {
    pub meetings: PathBuf,
}

impl Home {
    pub fn new() -> Self {
        assert!(std::env::var_os("REVIEW_SANDBOX").is_some(), "run it through its parent test");
        paths::install_env();
        let mut cfg = crate::corecfg::load();
        let meetings = paths::home().join("meetings");
        std::fs::create_dir_all(meetings.join("memos")).unwrap();
        cfg.output_dir = meetings.clone();
        cfg.retention.auto_cleanup = true;
        cfg.retention.successful_audio_days = 7;
        cfg.retention.failed_audio_days = 7;
        cfg.retention.restricted_audio_days = 7;
        crate::corecfg::save(&mut cfg).unwrap();
        assert_eq!(crate::corecfg::load().output_dir, meetings);
        Home { meetings }
    }

    /// A meeting that was recorded `recorded` days ago and whose audio is `audio` days old.
    pub fn meeting(&self, name: &str, recorded: u32, audio: u32) -> (PathBuf, PathBuf) {
        let md = self.meetings.join(format!("{name}.md"));
        let date = (Local::now() - chrono::Duration::days(recorded.into())).to_rfc3339();
        std::fs::write(&md, format!("---\ntitle: T\ntype: memo\ndate: {date}\nduration: 1m\n---\n\n## Transcript\n\n[0:00] x\n")).unwrap();
        (md.clone(), self.file(&md.with_extension("wav"), audio))
    }

    pub fn file(&self, path: &Path, days: u32) -> PathBuf {
        std::fs::write(path, b"x").unwrap();
        std::fs::File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - DAY * days - Duration::from_secs(60)).unwrap();
        path.to_path_buf()
    }

    pub fn job(&self, id: &str, md: &Path, state: &str) {
        self.job_that_stopped(id, md, state, None);
    }

    /// `stop` is the moment of Stop, which only a recording that Margin made has.
    pub fn job_that_stopped(&self, id: &str, md: &Path, state: &str, stop: Option<&str>) {
        let job: jobs::ProcessingJob = serde_json::from_value(serde_json::json!({
            "id": id, "mode": "quick-thought", "content_type": "memo", "title": "T", "audio_path": md.with_extension("wav"), "output_path": md,
            "state": state, "created_at": "2026-12-24T10:00:00Z", "started_at": null, "finished_at": null, "retry_count": 0,
            "recording_finished_at": stop
        }))
        .unwrap();
        std::fs::create_dir_all(jobs::archive_dir()).unwrap();
        jobs::write_job(&job).unwrap();
    }

    fn added(&self, ids: &[&str]) {
        let entry = |id: &&str| Entry { sha256: id.to_string(), stamps: vec![], name: "a.m4a".into(), audio: "/gone.wav".into(), title: None, recorded_at: Local::now(), note: true, job_id: Some(id.to_string()), missing: None };
        std::fs::create_dir_all(desk().dir).unwrap();
        desk().save(&Ledger { entries: ids.iter().map(entry).collect() }).unwrap();
    }

    pub fn clean(&self) -> usize {
        crate::corecfg::audio_cleanup(&crate::corecfg::load())
    }
}

// --- Promise 2: Keep audio ---

#[test]
fn keep_audio_follows_both_rules() {
    in_sandbox("both_rules");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn both_rules() {
    let home = Home::new();
    let ((md_old, old), new) = (home.meeting("made-by-0-0-12", 20, 0), home.meeting("made-this-week", 3, 3).1);
    // Core keeps each job of 0.0.12. Without it, nothing says that Margin made this file.
    home.job_that_stopped("made", &md_old, "complete", Some("2026-12-04T10:00:00Z"));
    let (_, unknown) = home.meeting("no-record", 40, 0);
    let (_, unknown_past) = home.meeting("no-record-long-ago", 40, 9);
    let (md, fresh) = home.meeting("added-today", 40, 0);
    let (md_past, past) = home.meeting("added-long-ago", 40, 9);
    let foreign = home.file(&home.meetings.join("made-this-week.m4a"), 90);
    let foreign_old = home.file(&home.meetings.join("made-by-0-0-12.mp3"), 90);
    home.job("a", &md, "complete");
    home.job("b", &md_past, "complete");
    home.added(&["a", "b"]);
    home.clean();
    assert!(!old.exists(), "a recording of 0.0.12 goes on its day, also after a sync gave it a new time");
    assert!(new.exists() && fresh.exists() && foreign.exists() && foreign_old.exists());
    assert!(!past.exists());
    assert!(unknown.exists() && !unknown_past.exists(), "with no record, the days count from the file");
}

/// After a Reset that keeps the meetings, after a move of the meetings folder, and for a
/// meeting in a folder of its own, no record names the meeting.
#[test]
fn keep_audio_spares_a_new_recording_after_a_reset_and_after_a_move() {
    in_sandbox("reset_and_move");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn reset_and_move() {
    let home = Home::new();
    let (md, wav) = home.meeting("added", 40, 0);
    home.job("a", &md, "complete");
    home.added(&["a"]);
    // A meeting in a folder inside the meetings folder.
    let sub = home.meetings.join("Garden");
    std::fs::create_dir(&sub).unwrap();
    let move_to = |dir: &Path| {
        for file in [&md, &wav] {
            std::fs::copy(file, dir.join(file.file_name().unwrap())).unwrap();
            let time = std::fs::metadata(file).unwrap().modified().unwrap();
            std::fs::File::options().write(true).open(dir.join(file.file_name().unwrap())).unwrap().set_modified(time).unwrap();
        }
    };
    move_to(&sub);
    home.clean();
    assert!(wav.exists() && sub.join("added.wav").exists(), "a subfolder");
    // Another meetings folder.
    let other = paths::home().join("other");
    std::fs::create_dir(&other).unwrap();
    move_to(&other);
    let mut cfg = crate::corecfg::load();
    cfg.output_dir = other.clone();
    crate::corecfg::save(&mut cfg).unwrap();
    home.clean();
    assert!(other.join("added.wav").exists(), "another meetings folder");
    // What a Reset leaves of the records.
    std::fs::remove_dir_all(paths::state_dir()).unwrap();
    home.clean();
    assert!(other.join("added.wav").exists(), "after a Reset");
}

#[test]
fn keep_audio_leaves_the_file_of_another_tool_beside_an_added_meeting() {
    in_sandbox("foreign_beside_added");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn foreign_beside_added() {
    let home = Home::new();
    let (md, _wav) = home.meeting("added", 40, 9);
    let foreign = home.file(&home.meetings.join("added.m4a"), 40);
    home.job("a", &md, "complete");
    home.added(&["a"]);
    home.clean();
    assert!(foreign.exists(), "Margin stored a WAV here. The m4a is not its file.");
}

#[test]
fn keep_audio_leaves_a_note_that_waits_to_become_a_meeting() {
    in_sandbox("waiting_note");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn waiting_note() {
    let home = Home::new();
    let states = ["queued", "transcribing", "failed"];
    let audio: Vec<_> = states.iter().map(|state| {
        let (md, wav) = home.meeting(state, 9, 9);
        home.job(state, &md, state);
        wav
    }).collect();
    home.added(&states);
    home.clean();
    let gone: Vec<_> = states.iter().zip(&audio).filter(|(_, wav)| !wav.exists()).map(|(s, _)| *s).collect();
    assert!(gone.is_empty(), "the audio of these jobs is gone: {gone:?}");
}

#[test]
fn keep_audio_spares_a_new_recording_when_its_list_cannot_be_read() {
    in_sandbox("damaged_list");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn damaged_list() {
    let home = Home::new();
    let (md, wav) = home.meeting("added", 40, 0);
    home.job("a", &md, "complete");
    home.added(&["a"]);
    std::fs::write(desk().ledger_path(), b"{ \"entries\": [").unwrap();
    home.clean();
    assert!(wav.exists(), "added today, and deleted today");
}

#[test]
fn keep_audio_spares_a_new_recording_that_the_user_renamed() {
    in_sandbox("renamed_meeting");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn renamed_meeting() {
    let home = Home::new();
    let (md, wav) = home.meeting("added", 40, 0);
    home.job("a", &md, "complete");
    home.added(&["a"]);
    // In Finder or Obsidian. A new meetings folder in Settings, and Reset, have the same effect.
    let (md2, wav2) = (md.with_file_name("Garden.md"), md.with_file_name("Garden.wav"));
    std::fs::rename(&md, md2).unwrap();
    std::fs::rename(&wav, &wav2).unwrap();
    home.clean();
    assert!(wav2.exists(), "added today, and deleted today");
}

// --- Turn into a meeting ---

#[test]
fn a_note_that_becomes_a_meeting_keeps_the_sections_of_the_user() {
    in_sandbox("own_section");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn own_section() {
    let home = Home::new();
    let (md, _) = home.meeting("added", 1, 1);
    let mut before = std::fs::read_to_string(&md).unwrap();
    before.push_str("\n## My thoughts\n\nWritten by hand in Obsidian.\n");
    std::fs::write(&md, &before).unwrap();
    let copy = paths::drafts_dir().join("a.before.md");
    std::fs::write(&copy, &before).unwrap();
    // What core does for a job that has an output path already.
    let (fm, _) = minutes_core::markdown::split_frontmatter(&before);
    let fm = serde_yaml::from_str(fm).unwrap();
    minutes_core::markdown::rewrite_with_retry_path(&md, &fm, "[0:00] x", None, None, None).unwrap();
    crate::voicenote::after("a", &md);
    let after = std::fs::read_to_string(&md).unwrap();
    assert!(after.contains("Written by hand") || copy.exists(), "the text is in no file:\n{after}");
    // The whole old file is in the Trash (the stand-in of a sandbox), and not deleted.
    let trash = paths::app_root().join("trash").join("added (the Note before it became a meeting).md");
    assert_eq!(std::fs::read_to_string(trash).unwrap(), before);
    assert!(after.contains("\n## My thoughts\n\nWritten by hand in Obsidian.\n") && !copy.exists());
}

#[test]
fn a_note_comes_back_when_the_meeting_has_no_speech_and_a_failed_run_keeps_its_text() {
    in_sandbox("no_speech");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn no_speech() {
    let home = Home::new();
    let copy = paths::drafts_dir().join("a.before.md");
    let (md, wav) = home.meeting("added", 1, 1);
    let mut before = std::fs::read_to_string(&md).unwrap();
    before.push_str("\n## My thoughts\n\nBy hand.\n");
    let new = |status: &str| before.split("## Transcript").next().unwrap().replace("type: memo", &format!("type: meeting\nstatus: {status}")) + "## Transcript\n\n";
    std::fs::write(&copy, &before).unwrap();
    // The run failed after it wrote the file: the text goes back, and the copy waits.
    std::fs::write(&md, new("complete")).unwrap();
    crate::voicenote::after_failure("a", &md);
    assert!(std::fs::read_to_string(&md).unwrap().contains("## My thoughts\n\nBy hand.\n") && copy.exists());
    // The next launch looks at the same failed run. What the user deleted stays deleted.
    std::fs::write(&md, new("complete")).unwrap();
    crate::voicenote::after_failure("a", &md);
    assert!(!std::fs::read_to_string(&md).unwrap().contains("By hand"));
    // The retry finds no speech.
    std::fs::write(&md, new("no-speech")).unwrap();
    home.job("a", &md, "needs-review");
    assert!(crate::voicenote::after("a", &md));
    assert_eq!(std::fs::read_to_string(&md).unwrap(), before);
    let job = jobs::load_job("a").unwrap();
    assert_eq!((job.state, job.content_type), (JobState::Complete, minutes_core::markdown::ContentType::Memo));
    assert!(wav.exists() && !copy.exists());
}

// --- Promise 1 and 4: names, types and damaged files ---

#[test]
fn hostile_names_work_and_the_source_stays() {
    let room = Room::new("review-names");
    let names = ["a \"b\" 'c'.m4a", "-f.m4a", "--mix.m4a", "two\nlines.m4a", "बजट की बात.m4a", "..m4a", "...m4a", "$(touch x);`id`.m4a", "a%n%s.m4a", "../phone/up.m4a"];
    for (i, name) in names.iter().enumerate() {
        // Other content for each, after the last box.
        let bytes = [TONE, &[0, 0, 0, 9, b'f', b'r', b'e', b'e', i as u8]].concat();
        std::fs::write(room.source(name), &bytes).unwrap();
        let then = SystemTime::now() - DAY * 30;
        std::fs::File::options().write(true).open(room.source(name)).unwrap().set_modified(then).unwrap();
        let outcome = room.add(name);
        assert!(matches!(outcome, Outcome::Added { .. }), "{name:?}: {outcome:?}");
        assert_eq!(std::fs::read(room.source(name)).unwrap(), bytes);
        assert_eq!(std::fs::metadata(room.source(name)).unwrap().modified().unwrap(), then);
    }
    for e in room.queued.borrow().iter() {
        assert!(e.audio.parent().unwrap().ends_with("jobs"), "{:?}", e.audio);
        assert!(e.title.as_deref().is_none_or(|t| !t.contains(['\n', '/'])), "{:?}", e.title);
    }
    assert_eq!(room.leftovers(), names.len());
}

#[test]
fn a_symlink_is_read_and_its_target_stays() {
    let room = Room::new("review-link");
    std::fs::write(room.root.join("real.m4a"), TONE).unwrap();
    std::os::unix::fs::symlink(room.root.join("real.m4a"), room.source("link.m4a")).unwrap();
    std::os::unix::fs::symlink("/nowhere.m4a", room.source("broken.m4a")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", room.source("zero.wav")).unwrap();
    std::os::unix::fs::symlink(&room.root, room.source("folder.m4a")).unwrap();
    assert!(matches!(room.add("link.m4a"), Outcome::Added { .. }));
    for name in ["broken.m4a", "zero.wav", "folder.m4a"] {
        println!("{name}: {}", reason(&room.add(name)));
    }
    assert!(room.source("link.m4a").is_symlink() && std::fs::read(room.root.join("real.m4a")).unwrap() == TONE);
}

#[test]
fn a_bad_file_gets_a_reason_and_leaves_nothing() {
    let room = Room::new("review-bad");
    let cut = &TONE[..TONE.len() / 2];
    let files: [(&str, &[u8]); 9] = [
        ("zero.m4a", b""),
        ("text.mp3", b"This is not sound at all, it is a text."),
        ("cut.m4a", cut),
        ("noise.wav", b"RIFF\xff\xff\xff\xffWAVEfmt "),
        ("head.ogg", b"OggS"),
        ("head.opus", b"OggS\0\x02\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\x13OpusHead"),
        ("one.aac", &[0xFF, 0xF1, 0x50, 0x80, 0, 0x1F, 0xFC]),
        ("page.m4a", b"<!DOCTYPE html><html>sign in to download</html>"),
        ("movie.mp4", TONE),
    ];
    for (name, bytes) in files {
        std::fs::write(room.source(name), bytes).unwrap();
        let outcome = room.add(name);
        println!("{name}: {}", reason(&outcome));
    }
    assert_eq!(room.leftovers(), 0);
}

/// Margin says what is wrong at once, and not some minutes later in a failed job.
#[test]
fn a_cut_wav_is_not_queued() {
    let room = Room::new("review-cut-wav");
    write_wav(&room.source("a.wav"), 200.0, 1);
    let bytes = std::fs::read(room.source("a.wav")).unwrap();
    std::fs::write(room.source("a.wav"), &bytes[..bytes.len() / 2]).unwrap();
    let outcome = room.add("a.wav");
    let queued = room.queued.borrow().first().cloned();
    assert!(matches!(&outcome, Outcome::Added { missing: Some(m), .. } if m.contains("added the 1 min 40 s") && m.contains("it has 3 min 20 s")), "{outcome:?}");
    if let Some(e) = queued {
        // The same reader as core, which fails the job at the first error.
        let broken = hound::WavReader::open(&e.audio).unwrap().into_samples::<i32>().any(|s| s.is_err());
        assert!(!broken, "queued ({outcome:?}), and core cannot read it to its end");
    }
}

/// Some recorders write the lengths of a WAV last, or never.
#[test]
fn a_wav_with_no_length_gets_a_true_reason() {
    let room = Room::new("review-open-wav");
    for (name, size) in [("max.wav", u32::MAX), ("zero.wav", 0)] {
        write_wav(&room.source(name), 200.0, 1);
        let mut bytes = std::fs::read(room.source(name)).unwrap();
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes[40..44].copy_from_slice(&size.to_le_bytes());
        std::fs::write(room.source(name), bytes).unwrap();
        let outcome = room.add(name);
        println!("{name}: {outcome:?}");
        if let Outcome::Refused { reason, .. } = &outcome {
            assert!(!reason.contains("longer than 4 hours") && !reason.contains("no sound"), "200 s of sound {reason}");
        }
    }
}

#[test]
fn a_pipe_does_not_hang_margin() {
    let room = Room::new("review-pipe");
    let pipe = room.source("pipe.m4a");
    assert!(Command::new("/usr/bin/mkfifo").arg(&pipe).status().unwrap().success());
    let (done, wait) = std::sync::mpsc::channel();
    let (source, dir) = (pipe.clone(), room.root.clone());
    std::thread::spawn(move || {
        let desk = Desk { dir: dir.join("added"), jobs_dir: dir.join("jobs"), has_ffmpeg: &|| false, queue: &|_| Ok("j".into()), job_with_audio: &|_| None, first: &|_| None, once_only: false };
        let _ = done.send(desk.add(&source));
    });
    let answer = wait.recv_timeout(Duration::from_secs(5));
    // Let the thread go.
    let _ = std::fs::File::options().read(true).write(true).open(&pipe);
    assert!(answer.is_ok(), "no answer in 5 s, and the add holds the lock of every other add");
}

/// The length in the header is what the file says. The limit must hold for what it has.
#[test]
fn the_length_limit_stops_the_decoder() {
    let room = Room::new("review-long");
    let (wav, aac, out) = (room.root.join("long.wav"), room.root.join("long.m4a"), room.root.join("out.wav"));
    write_wav(&wav, 1200.0, 1);
    afconvert(&["-f", "m4af", "-d", "aac", "-b", "16000"], &wav, &aac);
    let start = Instant::now();
    let result = crate::decode::to_wav(&aac, &out, 60.0);
    let written = std::fs::metadata(&out).map_or(0, |m| m.len()) as f64 / 32_000.0;
    println!("{result:?} after {:?}, {written:.0} s of sound written", start.elapsed());
    assert!(result.is_err());
    assert!(written < 120.0, "{written:.0} s on the disk with a limit of 60 s");
}

/// A compressed file with a hole in it. What Margin keeps must be the whole, or it must say so.
#[test]
fn a_damaged_middle_is_not_a_silent_cut() {
    let room = Room::new("review-hole");
    let (wav, aac) = (room.root.join("a.wav"), room.source("a.m4a"));
    write_wav(&wav, 400.0, 1);
    afconvert(&["-f", "m4af", "-d", "aac"], &wav, &aac);
    let mut bytes = std::fs::read(&aac).unwrap();
    let mid = bytes.len() / 2;
    for (i, b) in bytes[mid..mid + 4000].iter_mut().enumerate() {
        *b = (i * 7919 >> 3) as u8;
    }
    std::fs::write(&aac, bytes).unwrap();
    let outcome = room.add("a.m4a");
    let queued = room.queued.borrow().first().cloned();
    if let Some(e) = queued {
        let reader = hound::WavReader::open(&e.audio).unwrap();
        let secs = f64::from(reader.duration()) / f64::from(reader.spec().sample_rate);
        println!("{outcome:?}: {secs:.1} s of 400 s");
        assert!(secs > 390.0, "{secs:.1} s of 400 s, and {outcome:?}");
    } else {
        println!("{outcome:?}");
    }
}

/// Damage in every format, at random places. No panic, and an end.
#[test]
fn random_damage_in_a_compressed_file_never_panics() {
    let room = Room::new("review-fuzz");
    let wav = room.root.join("a.wav");
    write_wav(&wav, 3.0, 1);
    let adts = room.root.join("a.aac");
    afconvert(&["-f", "adts", "-d", "aac"], &wav, &adts);
    let seeds = [("m4a", TONE.to_vec()), ("aac", std::fs::read(adts).unwrap())];
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let (mut panics, mut slow) = (Vec::new(), Vec::new());
    std::panic::set_hook(Box::new(|_| {}));
    for round in 0..600 {
        let (ext, good) = &seeds[round % 2];
        let mut bytes = good.clone();
        // The header of the m4a is in its first part or its last. Hit it more often.
        for _ in 0..1 + next() % 6 {
            let n = bytes.len();
            let at = if next() % 2 == 0 { n - 1 - next() % 1200.min(n) } else { next() % n };
            bytes[at] = [0, 0xFF, 0x7F, 0x80, next() as u8][next() % 5];
        }
        let path = room.source(&format!("f{round}.{ext}"));
        std::fs::write(&path, &bytes).unwrap();
        let start = Instant::now();
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| room.add(path.file_name().unwrap().to_str().unwrap()))).is_err() {
            panics.push((round, bytes));
        }
        if start.elapsed() > Duration::from_secs(5) {
            slow.push((round, start.elapsed()));
        }
        let _ = std::fs::remove_file(path);
    }
    let _ = std::panic::take_hook();
    let queued = room.queued.borrow().len();
    println!("600 files, {queued} queued, {} panics, slow: {slow:?}", panics.len());
    assert!(panics.is_empty() && slow.is_empty(), "panics in rounds {:?}", panics.iter().map(|p| p.0).collect::<Vec<_>>());
}

/// The calls of `decode::symphonia` with no guard. Returns the length in seconds.
fn symphonia_secs(bytes: Vec<u8>) -> f64 {
    use symphonia::core::{audio::SampleBuffer, codecs::CODEC_TYPE_NULL, errors::Error, formats::FormatOptions, io::MediaSourceStream, probe::Hint};
    let stream = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let Ok(found) = symphonia::default::get_probe().format(&Hint::new(), stream, &FormatOptions { enable_gapless: true, ..Default::default() }, &Default::default()) else { return 0.0 };
    let mut format = found.format;
    let Some((id, params)) = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).map(|t| (t.id, t.codec_params.clone())) else { return 0.0 };
    let Ok(mut decoder) = symphonia::default::get_codecs().make(&params, &Default::default()) else { return 0.0 };
    let (mut frames, mut rate) = (0, 1);
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(audio) => {
                let spec = *audio.spec();
                let mut samples = SampleBuffer::<f32>::new(audio.capacity() as u64, spec);
                samples.copy_interleaved_ref(audio);
                frames += samples.len() / spec.channels.count().max(1);
                rate = spec.rate;
            }
            Err(Error::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }
    frames as f64 / f64::from(rate)
}

/// A file that makes Symphonia panic must cost that file only. The thread of the phone folder
/// has no guard, so a panic there ends it until the next launch.
#[test]
fn a_panic_in_the_decoder_costs_one_file() {
    let mut seed = 0xD1B5_4A32_D192_ED03u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    assert!(symphonia_secs(TONE.to_vec()) > 1.9);
    let last = std::sync::Arc::new(Mutex::new(std::collections::BTreeMap::<String, usize>::new()));
    let seen = last.clone();
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location().map(|l| format!("{}:{}", l.file().rsplit('/').next().unwrap_or(""), l.line())).unwrap_or_default();
        *seen.lock().unwrap().entry(at).or_default() += 1;
    }));
    let mut bad = Vec::new();
    for _ in 0..6000 {
        let mut bytes = TONE.to_vec();
        for _ in 0..1 + next() % 5 {
            let n = bytes.len();
            let at = if next() % 2 == 0 { n - 1 - next() % 1200 } else { next() % n };
            bytes[at] = [0, 0xFF, 0x7F, 0x80, next() as u8][next() % 5];
        }
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| symphonia_secs(bytes.clone()))).is_err() {
            bad.push(bytes);
        }
    }
    let direct = std::mem::take(&mut *last.lock().unwrap());
    let room = Room::new("review-panic");
    let mut through = 0;
    for (i, bytes) in bad.iter().enumerate() {
        let name = format!("{i}.m4a");
        std::fs::write(room.source(&name), bytes).unwrap();
        through += usize::from(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| room.add(&name))).is_err());
    }
    let _ = std::panic::take_hook();
    println!("6000 files: {} panics in Symphonia at {direct:?}. Through `add` on this system: {through}, at {:?}", bad.len(), last.lock().unwrap());
    assert_eq!(through, 0, "`add` panicked");
}

/// The length in seconds of what `decode::symphonia` makes, the decoder of Windows.
fn margin_secs(dir: &Path, bytes: &[u8]) -> f64 {
    let (source, wav) = (dir.join("in.part"), dir.join("in.wav"));
    std::fs::write(&source, bytes).unwrap();
    let said = crate::decode::symphonia(&source, &wav, audiofile::MAX_SECS).unwrap_or(0.0);
    let there = hound::WavReader::open(&wav).map_or(0.0, |r| f64::from(r.duration()) / f64::from(r.spec().sample_rate));
    let _ = std::fs::remove_file(wav);
    assert!((said - there).abs() < 0.01, "said {said} s, wrote {there} s");
    there
}

/// HE-AAC says two rates, and the wrong one doubles the speed. Raw AAC has two versions of its
/// header: MPEG-4 (FF F1) and MPEG-2 (FF F9), and macOS writes the second.
#[test]
fn symphonia_reads_each_kind_of_aac() {
    let dir = temp_dir("review-he");
    let wav = dir.join("a.wav");
    let spec = hound::WavSpec { channels: 2, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(&wav, spec).unwrap();
    for i in 0..44_100 * 20 * 2 {
        w.write_sample(((i / 2 * 40) % 8000) as i16).unwrap();
    }
    w.finalize().unwrap();
    let mut got = Vec::new();
    for (name, kind) in [("m4af", "aac"), ("m4af", "aach"), ("m4af", "aacp"), ("adts", "aac"), ("adts", "aach")] {
        let out = dir.join(format!("{name}-{kind}.{}", if name == "adts" { "aac" } else { "m4a" }));
        afconvert(&["-f", name, "-d", kind], &wav, &out);
        let probe = audiofile::check(&out, &|| false);
        let mut bytes = std::fs::read(&out).unwrap();
        got.push((name, kind, margin_secs(&dir, &bytes), probe.map(|p| p.secs)));
        if name == "adts" {
            // The same sound with the header of MPEG-4: one bit in each frame.
            let mut at = 0;
            while at + 7 < bytes.len() {
                bytes[at + 1] &= !8;
                at += usize::from(bytes[at + 3] & 3) << 11 | usize::from(bytes[at + 4]) << 3 | usize::from(bytes[at + 5] >> 5);
            }
            got.push(("adts MPEG-4", kind, margin_secs(&dir, &bytes), Ok(None)));
        }
    }
    println!("{got:?}");
    std::fs::remove_dir_all(dir).unwrap();
    assert!(got.iter().all(|(_, _, secs, _)| (secs - 20.0).abs() < 0.6), "20 s of sound: {got:?}");
}

/// Memory and time for a long recording, by hand: `/usr/bin/time -l` on this test alone.
#[test]
#[ignore = "takes a while: 3 hours of sound"]
fn three_hours() {
    let dir = temp_dir("review-3h");
    let (wav, aac) = (dir.join("a.wav"), dir.join("a.m4a"));
    write_wav(&wav, 3.0 * 3600.0, 1);
    afconvert(&["-f", "m4af", "-d", "aac", "-b", "16000"], &wav, &aac);
    let start = Instant::now();
    let secs = crate::decode::to_wav(&aac, &dir.join("out.wav"), audiofile::MAX_SECS).unwrap();
    println!("{secs} s of sound in {:?}, {} MB", start.elapsed(), std::fs::metadata(dir.join("out.wav")).unwrap().len() >> 20);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Every "OggS" in a damaged file can start a page of up to 65 KB, and its checksum is read.
#[test]
fn an_ogg_file_of_false_pages_ends_soon() {
    let dir = temp_dir("review-ogg-false");
    let head: Vec<u8> = OPUS[..200].to_vec();
    let mut times = Vec::new();
    for kb in [32usize, 64] {
        let body: Vec<u8> = b"OggS\0".iter().copied().cycle().take(kb << 10).collect();
        std::fs::write(dir.join("a.opus"), [head.clone(), body].concat()).unwrap();
        let start = Instant::now();
        let result = opusfile::to_wav(&dir.join("a.opus"), &dir.join(format!("{kb}.wav")), audiofile::MAX_SECS);
        times.push(start.elapsed().as_secs_f64());
        println!("{kb} KB: {:.1} s, {result:?}", times[times.len() - 1]);
    }
    std::fs::remove_dir_all(dir).unwrap();
    // A debug build needs about 50 s for each MB, and a release build 3.6 s.
    assert!(times[1] < 1.0, "{:.1} s for 64 KB", times[1]);
}

/// A chain of streams, each with a claim of a far position, stays under the limit.
#[test]
fn a_chain_of_ogg_streams_stays_under_the_limit() {
    let dir = temp_dir("review-ogg-chain");
    std::fs::write(dir.join("a.opus"), OPUS.repeat(400)).unwrap();
    let whole = opusfile::to_wav(&dir.join("a.opus"), &dir.join("a.wav"), audiofile::MAX_SECS).unwrap();
    assert!((whole - 1000.0).abs() < 1.0, "{whole} s of 400 times 2.5 s");
    let refused = opusfile::to_wav(&dir.join("a.opus"), &dir.join("b.wav"), 60.0);
    assert!(matches!(refused, Err(opusfile::Fault::Refused(_))));
    assert!(std::fs::metadata(dir.join("b.wav")).unwrap().len() < 4_000_000);
    std::fs::remove_dir_all(dir).unwrap();
}

// --- Promise 3: lost and twice ---

#[test]
fn a_damaged_list_does_not_make_every_recording_new() {
    let room = Room::new("review-list");
    write_wav(&room.source("a.wav"), 200.0, 1);
    room.with(true, |d| d.add(&room.source("a.wav")));
    let list = room.root.join("added").join("added.json");
    let bytes = std::fs::read(&list).unwrap();
    std::fs::write(&list, &bytes[..bytes.len() / 2]).unwrap();
    let again = room.with(true, |d| d.add(&room.source("a.wav")));
    assert!(!matches!(again, Outcome::Added { .. }), "the phone folder adds all of its files again");
}

/// The queue step worked and the second write of the list did not (a full disk). The worker
/// then finished the job, and core moved the audio beside the meeting.
#[test]
fn a_job_that_ended_before_its_id_was_noted_is_not_added_twice() {
    let room = Room::new("review-noted");
    write_wav(&room.source("a.wav"), 200.0, 1);
    room.with(true, |d| d.add(&room.source("a.wav")));
    let mut ledger = room.with(true, |d| d.ledger());
    ledger.entries[0].job_id = None;
    room.with(true, |d| d.save(&ledger)).unwrap();
    std::fs::rename(&room.queued.borrow()[0].audio, room.root.join("meeting.wav")).unwrap();
    // Core has the new path of the audio in the job now.
    room.with(true, |d| Desk { job_with_audio: &|_| None, dir: d.dir.clone(), jobs_dir: d.jobs_dir.clone(), ..*d }.recover());
    let again = room.with(true, |d| d.add(&room.source("a.wav")));
    assert!(matches!(again, Outcome::Duplicate { .. }), "{again:?}");
}

/// The app's own queue step: the job has the id that is in the list already, and the record is
/// the one that core makes.
#[test]
fn the_job_has_the_id_from_the_list() {
    in_sandbox("planned_id");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn planned_id() {
    let _home = Home::new();
    let audio = jobs::jobs_dir().join("added-1.wav");
    std::fs::create_dir_all(jobs::jobs_dir()).unwrap();
    std::fs::write(&audio, b"x").unwrap();
    let entry = Entry { sha256: "s".into(), stamps: vec![], name: "a.m4a".into(), audio: audio.clone(), title: Some("T".into()), recorded_at: Local::now(), note: true, job_id: None, missing: None };
    assert_eq!(queue(&entry).unwrap(), "added-1");
    assert_eq!((entry.id(), job_with_audio(&audio).as_deref()), ("added-1", Some("added-1")));
    let ours = jobs::load_job("added-1").unwrap();
    let core = jobs::enqueue_capture_job(CaptureMode::QuickThought, entry.title.clone(), audio, None, None, Some(entry.recorded_at), None, None, None, ours.template_slug.clone()).unwrap();
    let fields = |job: &jobs::ProcessingJob| {
        let mut json = serde_json::to_value(job).unwrap();
        for own in ["id", "created_at"] {
            json.as_object_mut().unwrap().remove(own);
        }
        json
    };
    assert_eq!(fields(&ours), fields(&core));
}

/// Both the list and its copy are damaged. The phone folder adds nothing, the user can add by
/// hand, and the damaged file is still there.
#[test]
fn a_lost_list_stops_the_phone_folder_and_says_so() {
    let room = Room::new("review-lost");
    write_wav(&room.source("a.wav"), 5.0, 1);
    write_wav(&room.source("b.wav"), 5.0, 2);
    room.add("a.wav");
    for name in ["added/added.json", "added-copy.json"] {
        std::fs::write(room.root.join(name), b"{ \"entries\": [").unwrap();
    }
    let phone = room.with(true, |d| d.add(&room.source("b.wav")));
    assert!(matches!(&phone, Outcome::NotNow { reason, .. } if reason.contains("damaged")), "{phone:?}");
    assert!(matches!(room.add("b.wav"), Outcome::Added { .. }));
    let aside = std::fs::read_dir(&room.root).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("added-damaged-")).count();
    assert_eq!((aside, room.with(false, |d| d.ledger()).entries.len()), (1, 1));
}

#[test]
fn the_app_turns_the_phone_folder_off_when_the_list_is_lost() {
    in_sandbox("lost_in_the_app");
}

#[test]
#[ignore = "runs in the sandbox of its parent"]
fn lost_in_the_app() {
    let home = Home::new();
    home.added(&["a"]);
    let phone = paths::home().join("phone");
    std::fs::create_dir(&phone).unwrap();
    crate::inbox::turn_on(&phone, None).unwrap();
    let list = desk().ledger_path();
    // The copy is good: the list comes back, and the folder stays on.
    std::fs::write(&list, b"").unwrap();
    mend_list();
    assert!(desk().ledger().for_job("a").is_some() && crate::inbox::status().on);
    for path in [list.clone(), paths::state_dir().join("added-copy.json")] {
        std::fs::write(path, b"?").unwrap();
    }
    mend_list();
    assert!(!crate::inbox::status().on && desk().list().read().unwrap().entries.is_empty());
}

/// The lock of an add is in one process. Two processes share the list.
#[test]
fn two_processes_do_not_add_one_file_twice() {
    let room = Room::new("review-two");
    for i in 0..40 {
        write_wav(&room.source(&format!("{i}.wav")), 5.0, i);
    }
    let root = room.root.clone();
    let run = move |root: PathBuf| {
        let count = std::sync::atomic::AtomicU32::new(0);
        let queue = |_: &Entry| Ok(format!("{:?}-{}", std::thread::current().id(), count.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let desk = Desk { dir: root.join("added"), jobs_dir: root.join("jobs"), has_ffmpeg: &|| false, queue: &queue, job_with_audio: &|_| None, first: &|_| None, once_only: true };
        (0..40).filter(|i| matches!(desk.add(&root.join("phone").join(format!("{i}.wav"))), Outcome::Added { .. })).count()
    };
    let (a, b) = (root.clone(), root);
    let (one, two) = (std::thread::spawn(move || run(a)), std::thread::spawn(move || run(b)));
    let jobs = one.join().unwrap() + two.join().unwrap();
    assert_eq!(jobs, 40, "jobs for 40 files");
}

#[test]
fn a_full_disk_loses_nothing_and_leaves_nothing() {
    let room = Room::new("review-full");
    let (image, disk) = (room.root.join("small.dmg"), room.root.join("disk"));
    let tool = |args: &[&str]| Command::new("/usr/bin/hdiutil").args(args).stdout(std::process::Stdio::null()).status().unwrap().success();
    assert!(tool(&["create", "-size", "8m", "-fs", "HFS+", "-volname", "review", image.to_str().unwrap()]));
    assert!(tool(&["attach", "-nobrowse", "-mountpoint", disk.to_str().unwrap(), image.to_str().unwrap()]));
    let long = room.root.join("long.wav");
    write_wav(&long, 600.0, 1);
    afconvert(&["-f", "m4af", "-d", "aac", "-b", "16000"], &long, &room.source("fits.m4a"));
    std::fs::copy(&long, room.source("big.wav")).unwrap();
    let queued = RefCell::new(0);
    let queue = |_: &Entry| { *queued.borrow_mut() += 1; Ok("j".to_string()) };
    let desk = Desk { dir: disk.join("added"), jobs_dir: disk.join("jobs"), has_ffmpeg: &|| false, queue: &queue, job_with_audio: &|_| None, first: &|_| None, once_only: true };
    // The copy does not fit. Then the copy fits and its WAV (19 MB) does not.
    let outcomes = [desk.add(&room.source("big.wav")), desk.add(&room.source("fits.m4a"))];
    let left = std::fs::read_dir(disk.join("added")).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>();
    assert!(tool(&["detach", "-force", disk.to_str().unwrap()]));
    println!("{outcomes:?}, left {left:?}");
    assert!(outcomes.iter().all(|o| matches!(o, Outcome::NotNow { reason, .. } if reason.contains("does not fit"))), "{outcomes:?}");
    assert!(left.is_empty() && *queued.borrow() == 0);
}

// --- Promise 5: the date ---

#[test]
fn the_date_is_right_in_every_time_zone() {
    let exe = std::env::current_exe().unwrap();
    for zone in ["Asia/Kolkata", "America/Los_Angeles", "Pacific/Kiritimati", "UTC"] {
        let out = Command::new(&exe).args(["--ignored", "--exact", "added::tests::review::dates"]).env("TZ", zone).output().unwrap();
        assert!(out.status.success(), "{zone}: {}", String::from_utf8_lossy(&out.stdout));
    }
}

#[test]
#[ignore = "runs in each zone from its parent"]
fn dates() {
    let room = Room::new("review-dates");
    std::fs::write(room.source("New Recording.m4a"), TONE).unwrap();
    room.add("New Recording.m4a");
    assert_eq!(room.queued.borrow()[0].recorded_at.timestamp(), 1_798_106_400);
    // A name in local time.
    let at = recordingname::recorded_at(None, "REC_20261201_103122", Local::now());
    assert_eq!(at.format("%Y-%m-%d %H:%M:%S").to_string(), "2026-12-01 10:31:22");
}

/// "Z" at the end of a time says UTC.
#[test]
fn a_utc_time_in_a_name_is_utc() {
    let exe = std::env::current_exe().unwrap();
    let out = Command::new(exe).args(["--ignored", "--exact", "added::tests::review::utc_name"]).env("TZ", "Asia/Kolkata").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
}

#[test]
#[ignore = "runs in one zone from its parent"]
fn utc_name() {
    let at = recordingname::recorded_at(None, "20261201T103122Z", Local::now());
    assert_eq!(at.to_utc().format("%H:%M").to_string(), "10:31");
}
