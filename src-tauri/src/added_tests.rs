//! Tests of added.rs. The queue is a stand-in, so no worker runs and no model is needed.

use super::*;
use crate::audiofile::tests::{m4a, ogg_file, temp_dir, write_wav};

/// 2.5 s of a made-up signal.
const OPUS: &[u8] = include_bytes!("../testdata/tone16.opus");
use std::cell::RefCell;

/// 2026-12-24 10:00:00 UTC, in seconds since 1904.
const CREATED: u32 = 2_082_844_800 + 1_798_106_400;

struct Room {
    root: PathBuf,
    queued: RefCell<Vec<Entry>>,
    /// Set by a test that wants the queue step to fail.
    broken: RefCell<bool>,
    deleted: RefCell<bool>,
}

impl Room {
    fn new(name: &str) -> Self {
        let root = temp_dir(name);
        std::fs::create_dir_all(root.join("phone")).unwrap();
        Room { root, queued: RefCell::default(), broken: RefCell::default(), deleted: RefCell::default() }
    }

    fn source(&self, name: &str) -> PathBuf {
        self.root.join("phone").join(name)
    }

    /// Run `f` with a desk whose job ids are "job-0", "job-1" and so on.
    fn with<T>(&self, once_only: bool, f: impl FnOnce(&Desk) -> T) -> T {
        let queue = |e: &Entry| {
            if *self.broken.borrow() {
                return Err(std::io::Error::other("no queue"));
            }
            assert!(e.audio.is_file(), "the copy is in place before the job is queued");
            self.queued.borrow_mut().push(e.clone());
            Ok(format!("job-{}", self.queued.borrow().len() - 1))
        };
        let owner = |audio: &Path| self.queued.borrow().iter().position(|e| e.audio == audio).map(|i| format!("job-{i}"));
        let first = |id: &str| (!*self.deleted.borrow()).then(|| First { title: Some("First".into()), path: Some("/m/first.md".into()), job_id: id.into() });
        f(&Desk { dir: self.root.join("added"), jobs_dir: self.root.join("jobs"), has_ffmpeg: &|| false, queue: &queue, job_with_audio: &owner, first: &first, once_only })
    }

    fn add(&self, name: &str) -> Outcome {
        self.with(false, |d| d.add(&self.source(name)))
    }

    /// The files in the jobs folder and the `.part` files. Nothing may be left behind.
    fn leftovers(&self) -> usize {
        let count = |dir: &str| std::fs::read_dir(self.root.join(dir)).into_iter().flatten().flatten().filter(|e| e.file_name() != "added.json").count();
        count("jobs") + count("added")
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn reason(outcome: &Outcome) -> &str {
    match outcome {
        Outcome::Refused { reason, .. } | Outcome::NotNow { reason, .. } => reason,
        other => panic!("not a refusal: {other:?}"),
    }
}

#[test]
fn a_recording_is_copied_and_queued_with_its_own_date_and_title() {
    let room = Room::new("add-new");
    // Real audio, two seconds of a tone. A compressed file is decoded to a WAV.
    std::fs::write(room.source("Budget review.m4a"), include_bytes!("../testdata/tone.m4a")).unwrap();
    let outcome = room.add("Budget review.m4a");
    assert_eq!(outcome, Outcome::Added { name: "Budget review.m4a".into(), job_id: "job-0".into(), note: true, missing: None });
    let entry = &room.queued.borrow()[0];
    assert_eq!(entry.title.as_deref(), Some("Budget review"));
    assert_eq!(entry.recorded_at.timestamp(), 1_798_106_400, "the date of the recording, not of today");
    assert_eq!(entry.audio.extension().unwrap(), "wav");
    assert!(hound::WavReader::open(&entry.audio).unwrap().duration() > 0);
    assert_eq!(std::fs::read(room.source("Budget review.m4a")).unwrap(), include_bytes!("../testdata/tone.m4a"), "the source changed");
}

#[test]
fn a_file_with_no_date_inside_takes_the_file_time() {
    let room = Room::new("add-file-time");
    write_wav(&room.source("Recording 4.wav"), 200.0, 1);
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
    std::fs::File::options().write(true).open(room.source("Recording 4.wav")).unwrap().set_modified(then).unwrap();
    room.add("Recording 4.wav");
    let entry = &room.queued.borrow()[0];
    let age = Local::now() - entry.recorded_at;
    assert_eq!(age.num_days(), 40);
    assert_eq!(entry.title, None, "a recorder wrote that name");
}

/// Core cannot read Opus, so what goes to the queue is a WAV. The content of the source is
/// still what says whether Margin has the recording already.
#[test]
fn a_voice_note_is_queued_as_a_wav() {
    let room = Room::new("add-opus");
    std::fs::write(room.source("PTT-20261224-WA0001.opus"), OPUS).unwrap();
    assert!(matches!(room.add("PTT-20261224-WA0001.opus"), Outcome::Added { note: true, .. }));
    let audio = room.queued.borrow()[0].audio.clone();
    assert_eq!(audio.extension().unwrap(), "wav");
    assert_eq!(hound::WavReader::open(&audio).unwrap().duration(), 40_000);
    assert_eq!(room.leftovers(), 1, "the one queued copy");
    std::fs::write(room.source("again.ogg"), OPUS).unwrap();
    assert!(matches!(room.add("again.ogg"), Outcome::Duplicate { .. }));
    assert_eq!(room.queued.borrow().len(), 1);
}

#[test]
fn a_short_recording_is_a_note_and_a_long_one_is_a_meeting() {
    let room = Room::new("add-note");
    write_wav(&room.source("a.wav"), 179.0, 1);
    write_wav(&room.source("b.wav"), 180.0, 2);
    assert!(matches!(room.add("a.wav"), Outcome::Added { note: true, .. }));
    assert!(matches!(room.add("b.wav"), Outcome::Added { note: false, .. }));
}

/// Bytes, time and name stay as they were, for every kind of outcome.
#[test]
fn the_source_is_never_changed() {
    let room = Room::new("add-source");
    write_wav(&room.source("ok.wav"), 2.0, 1);
    write_wav(&room.source("same.wav"), 2.0, 1);
    std::fs::write(room.source("voice.opus"), OPUS).unwrap();
    std::fs::write(room.source("broken.m4a"), b"\0\0\0\x10ftypM4A ").unwrap();
    let mut read_only = std::fs::metadata(room.source("ok.wav")).unwrap().permissions();
    read_only.set_readonly(true);
    std::fs::set_permissions(room.source("ok.wav"), read_only).unwrap();
    let look = || {
        let mut all: Vec<_> = std::fs::read_dir(room.root.join("phone")).unwrap().flatten().map(|e| {
            let meta = e.metadata().unwrap();
            (e.file_name(), std::fs::read(e.path()).unwrap(), meta.modified().unwrap(), meta.permissions().readonly())
        }).collect();
        all.sort();
        all
    };
    let before = look();
    for name in ["ok.wav", "same.wav", "voice.opus", "broken.m4a"] {
        room.add(name);
    }
    room.with(false, |d| d.recover());
    assert!(before == look(), "a source file changed");
    // The copy can be written, moved and deleted, also when the source is read-only.
    assert!(!std::fs::metadata(&room.queued.borrow()[0].audio).unwrap().permissions().readonly());
    #[allow(clippy::permissions_set_readonly_false)]
    {
        let mut normal = std::fs::metadata(room.source("ok.wav")).unwrap().permissions();
        normal.set_readonly(false);
        std::fs::set_permissions(room.source("ok.wav"), normal).unwrap();
    }
}

#[test]
fn the_same_recording_twice_leads_to_the_first_one() {
    let room = Room::new("add-twice");
    write_wav(&room.source("a.wav"), 2.0, 1);
    room.add("a.wav");
    // The same content under another name, with another time.
    write_wav(&room.source("copy of a.wav"), 2.0, 1);
    let Outcome::Duplicate { first: Some(first), .. } = room.add("copy of a.wav") else { panic!("not a duplicate") };
    assert_eq!((first.job_id.as_str(), first.path.as_deref()), ("job-0", Some("/m/first.md")));
    assert_eq!(room.queued.borrow().len(), 1);
    assert_eq!(room.leftovers(), 1, "the one queued copy");
    // Both files are known now by size and time, so nothing has to read them again.
    let ledger = room.with(false, |d| d.ledger());
    for name in ["a.wav", "copy of a.wav"] {
        assert!(ledger.knows(name, Stamp::of(&std::fs::metadata(room.source(name)).unwrap())), "{name}");
    }
}

#[test]
fn a_deleted_meeting_comes_back_by_hand_and_not_from_the_phone_folder() {
    let room = Room::new("add-deleted");
    write_wav(&room.source("a.wav"), 2.0, 1);
    room.add("a.wav");
    *room.deleted.borrow_mut() = true;
    assert_eq!(room.with(true, |d| d.add(&room.source("a.wav"))), Outcome::Duplicate { name: "a.wav".into(), first: None });
    assert_eq!(room.queued.borrow().len(), 1);
    assert!(matches!(room.add("a.wav"), Outcome::Added { .. }));
    assert_eq!(room.queued.borrow().len(), 2);
}

#[test]
fn a_refused_file_leaves_nothing_behind_and_says_why() {
    let room = Room::new("add-refused");
    std::fs::write(room.source("amr.m4a"), m4a(CREATED, 5, b"samr", 0)).unwrap();
    // An Opus header with no sound after it.
    std::fs::write(room.source("voice.opus"), ogg_file(b"OpusHead\x01\x01\0\0\0\0\0\0\0\0\0", 48_000)).unwrap();
    std::fs::write(room.source("empty.m4a"), b"").unwrap();
    std::fs::create_dir(room.source("folder.m4a")).unwrap();
    assert!(reason(&room.add("amr.m4a")).contains("Install ffmpeg"));
    assert!(reason(&room.add("voice.opus")).contains("damaged"));
    assert!(reason(&room.add("empty.m4a")).contains("is empty"));
    assert!(reason(&room.add("folder.m4a")).contains("folder"));
    assert!(reason(&room.add("gone.m4a")).contains("not there"));
    assert_eq!((room.queued.borrow().len(), room.leftovers()), (0, 0));
    assert!(room.with(false, |d| d.ledger()).entries.is_empty());
}

/// A sync service or a copy still writes the file while Margin reads it.
#[test]
fn a_growing_file_is_not_added() {
    let room = Room::new("add-growing");
    let path = room.source("a.wav");
    write_wav(&path, 2.0, 1);
    // `has_ffmpeg` runs between the first look at the file and the copy, only for a type
    // such as AMR. So the file here is one, and it grows at that moment.
    let amr = room.source("b.m4a");
    std::fs::write(&amr, m4a(CREATED, 5, b"samr", 0)).unwrap();
    let grow = || {
        std::io::Write::write_all(&mut std::fs::File::options().append(true).open(&amr).unwrap(), b"more").unwrap();
        true
    };
    let outcome = room.with(false, |d| Desk { has_ffmpeg: &grow, dir: d.dir.clone(), jobs_dir: d.jobs_dir.clone(), ..*d }.add(&amr));
    assert!(matches!(&outcome, Outcome::NotNow { reason, .. } if reason.contains("still being written")), "{outcome:?}");
    assert_eq!((room.queued.borrow().len(), room.leftovers()), (0, 0));
    // When it is complete, the same file is added.
    let ready = room.with(false, |d| Desk { has_ffmpeg: &|| true, dir: d.dir.clone(), jobs_dir: d.jobs_dir.clone(), ..*d }.add(&amr));
    assert!(matches!(ready, Outcome::Added { .. }), "{ready:?}");
}

#[test]
fn a_queue_that_fails_leaves_nothing_behind() {
    let room = Room::new("add-queue-fails");
    write_wav(&room.source("a.wav"), 2.0, 1);
    *room.broken.borrow_mut() = true;
    assert!(matches!(room.add("a.wav"), Outcome::NotNow { .. }));
    assert_eq!(room.leftovers(), 0);
    *room.broken.borrow_mut() = false;
    assert!(matches!(room.add("a.wav"), Outcome::Added { .. }), "the next try works");
}

/// Put the ledger back to the moment before the job id was written, as a crash leaves it.
fn forget_job_id(room: &Room) -> PathBuf {
    room.with(false, |d| {
        let mut ledger = d.ledger();
        ledger.entries[0].job_id = None;
        d.save(&ledger).unwrap();
        ledger.entries[0].audio.clone()
    })
}

#[test]
fn a_quit_in_the_middle_ends_in_one_job_or_in_none() {
    let room = Room::new("add-quit");
    write_wav(&room.source("a.wav"), 2.0, 1);
    room.add("a.wav");
    // 1. The job was queued, and its id was not written: the job is found, not made again.
    forget_job_id(&room);
    assert!(!room.with(false, |d| d.recover()));
    assert_eq!(room.queued.borrow().len(), 1);
    assert_eq!(room.with(false, |d| d.ledger()).entries[0].job_id.as_deref(), Some("job-0"));
    // 2. The copy is in place, and no job was queued: it is queued now, once.
    forget_job_id(&room);
    room.queued.borrow_mut().clear();
    assert!(room.with(false, |d| d.recover()));
    assert!(!room.with(false, |d| d.recover()));
    assert_eq!(room.queued.borrow().len(), 1);
    // 3. The entry was written, and the copy was not moved: forgotten, and the `.part` goes.
    let audio = forget_job_id(&room);
    room.queued.borrow_mut().clear();
    std::fs::remove_file(audio).unwrap();
    std::fs::write(room.root.join("added").join("x.part"), b"half").unwrap();
    assert!(!room.with(false, |d| d.recover()));
    assert!(room.with(false, |d| d.ledger()).entries.is_empty());
    assert_eq!(room.leftovers(), 0);
    // The user gives it again, and it works.
    assert!(matches!(room.add("a.wav"), Outcome::Added { .. }));
}

#[test]
fn the_outcomes_have_the_shape_that_the_page_reads() {
    let json = serde_json::to_value(Outcome::NotNow { name: "a.m4a".into(), reason: "x".into() }).unwrap();
    assert_eq!(json, serde_json::json!({ "result": "not-now", "name": "a.m4a", "reason": "x" }));
    let json = serde_json::to_value(Outcome::Added { name: "a.m4a".into(), job_id: "j".into(), note: true, missing: None }).unwrap();
    assert_eq!(json, serde_json::json!({ "result": "added", "name": "a.m4a", "job_id": "j", "note": true }));
    let json = serde_json::to_value(Outcome::Added { name: "a.m4a".into(), job_id: "j".into(), note: true, missing: Some("is damaged".into()) }).unwrap();
    assert_eq!(json["missing"], "is damaged");
}

/// The attacks of the independent review of D108. They use `afconvert`, `hdiutil` and links.
#[cfg(target_os = "macos")]
#[path = "added_review_tests.rs"]
mod review;

/// The attacks of the second review.
#[cfg(target_os = "macos")]
#[path = "added_review2_tests.rs"]
mod review2;
