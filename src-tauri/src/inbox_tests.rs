//! Tests of inbox.rs: the looks, and what happens to files that were there before.

use super::*;
use crate::audiofile::tests::{temp_dir, write_wav};

struct Phone {
    root: PathBuf,
    memory: Memory,
    saved: Saved,
    queued: std::cell::RefCell<u32>,
}

impl Phone {
    fn new(name: &str) -> Self {
        let root = temp_dir(name);
        std::fs::create_dir_all(root.join("phone")).unwrap();
        Phone { root, memory: Memory::default(), saved: Saved::default(), queued: Default::default() }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.join("phone").join(name)
    }

    fn files(&self) -> Vec<(PathBuf, Known)> {
        listing(&self.root.join("phone")).unwrap()
    }

    fn desk<T>(&self, f: impl FnOnce(&added::Desk) -> T) -> T {
        let queue = |_: &added::Entry| {
            *self.queued.borrow_mut() += 1;
            Ok(format!("job-{}", self.queued.borrow()))
        };
        f(&added::Desk { dir: self.root.join("added"), jobs_dir: self.root.join("jobs"), has_ffmpeg: &|| false, queue: &queue, job_with_audio: &|_| None, first: &|_| None, once_only: true })
    }

    fn turn_on(&mut self, add_existing: Option<bool>) -> Option<usize> {
        let (question, saved) = before_the_switch(&self.files(), &self.desk(|d| d.ledger()), add_existing);
        if question.is_none() {
            (self.saved, self.memory) = (saved, Memory::default());
        }
        question
    }

    /// One look, and an add of what is ready. Returns the names that were added, and how
    /// many files wait.
    fn look(&mut self) -> (Vec<String>, usize) {
        let files = self.files();
        self.saved.forget_changed(&files);
        let ledger = self.desk(|d| d.ledger());
        let (ready, waiting) = self.memory.look(&files, &ledger, &self.saved);
        let mut names = Vec::new();
        for (path, file) in ready {
            match self.desk(|d| d.add(&path)) {
                Outcome::Added { name, .. } => names.push(name),
                Outcome::Refused { reason, .. } => self.saved.refused.push(Problem { file, reason }),
                Outcome::NotNow { reason, .. } => drop(self.memory.later.insert(path, (LATER_LOOKS, reason))),
                Outcome::Duplicate { .. } => {}
            }
        }
        (names, waiting)
    }

    fn looks(&mut self, n: usize) -> Vec<String> {
        (0..n).flat_map(|_| self.look().0).collect()
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A file in use, or one that is only in the cloud. Its time and size stay the same when it
/// can be read, so a refusal would leave it out for ever.
#[test]
fn a_file_that_cannot_be_read_now_is_added_later() {
    let mut phone = Phone::new("inbox-not-readable");
    let file = phone.file("a.wav");
    write_wav(&file, 5.0, 1);
    #[cfg(windows)]
    let held = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 0).open(&file).unwrap();
    #[cfg(unix)]
    let mode = |mode| std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    #[cfg(unix)]
    mode(0o000);
    assert!(phone.looks(3).is_empty());
    assert_eq!((phone.saved.refused.len(), phone.memory.later.len()), (0, 1));
    #[cfg(windows)]
    drop(held);
    #[cfg(unix)]
    mode(0o600);
    assert_eq!(phone.looks(LATER_LOOKS as usize + 1), ["a.wav"]);
}

#[test]
fn a_new_file_is_added_once_when_it_stops_growing() {
    let mut phone = Phone::new("inbox-grow");
    assert_eq!(phone.turn_on(None), None, "an empty folder needs no question");
    std::fs::write(phone.file("a.wav"), b"").unwrap();
    assert_eq!(phone.looks(3), Vec::<String>::new(), "an empty file waits");
    std::fs::write(phone.file("a.wav"), b"RIFF").unwrap();
    assert_eq!(phone.look(), (vec![], 1));
    write_wav(&phone.file("a.wav"), 2.0, 1);
    assert_eq!(phone.look(), (vec![], 1), "it changed since the last look");
    assert_eq!(phone.look(), (vec!["a.wav".to_string()], 0));
    assert_eq!(phone.looks(4), Vec::<String>::new());
    assert!(phone.file("a.wav").is_file(), "the source stays in the folder");
}

#[test]
fn files_from_before_the_switch_need_an_answer() {
    let mut phone = Phone::new("inbox-before");
    for (name, seed) in [("a.wav", 1), ("b.wav", 2), ("c.wav", 3)] {
        write_wav(&phone.file(name), 2.0, seed);
    }
    std::fs::write(phone.file("photo.jpg"), b"x").unwrap();
    std::fs::write(phone.file("old.3gp"), b"x").unwrap();
    assert_eq!(phone.turn_on(None), Some(3), "the number in the question");
    // "Only new ones"
    assert_eq!(phone.turn_on(Some(false)), None);
    assert_eq!(phone.looks(3), Vec::<String>::new());
    write_wav(&phone.file("new.wav"), 2.0, 4);
    assert_eq!(phone.looks(3), ["new.wav"]);
    // An old file with a new name, or with a new time from the sync service, stays out.
    std::fs::rename(phone.file("a.wav"), phone.file("renamed.wav")).unwrap();
    std::fs::File::options().write(true).open(phone.file("b.wav")).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
    assert_eq!(phone.looks(3), Vec::<String>::new());
    // Off and on again: the three old ones are asked about again, the added one is not.
    assert_eq!(phone.turn_on(None), Some(3));
    assert_eq!(phone.turn_on(Some(true)), None);
    assert_eq!(phone.looks(3).len(), 3);
    assert!(phone.saved.refused.iter().any(|p| p.file.name == "old.3gp"));
}

#[test]
fn a_file_is_added_once_after_a_restart_a_rename_and_a_new_folder() {
    let mut phone = Phone::new("inbox-once");
    phone.turn_on(None);
    write_wav(&phone.file("a.wav"), 2.0, 1);
    assert_eq!(phone.looks(2), ["a.wav"]);
    phone.memory = Memory::default();
    assert_eq!(phone.looks(3), Vec::<String>::new(), "after a restart");
    std::fs::rename(phone.file("a.wav"), phone.file("b.wav")).unwrap();
    assert_eq!(phone.looks(3), Vec::<String>::new(), "after a rename");
    // The same content with a new time: known by its content.
    write_wav(&phone.file("c.wav"), 2.0, 1);
    std::fs::File::options().write(true).open(phone.file("c.wav")).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
    assert_eq!(phone.looks(3), Vec::<String>::new());
    assert_eq!(phone.turn_on(None), None, "all of them were added, so there is nothing to ask");
    assert_eq!(phone.looks(3), Vec::<String>::new());
    assert_eq!(*phone.queued.borrow(), 1);
}

#[test]
fn a_file_that_margin_cannot_take_is_named_once_and_stays_named() {
    let mut phone = Phone::new("inbox-refused");
    phone.turn_on(None);
    std::fs::write(phone.file("note.3gp"), b"xxxx").unwrap();
    std::fs::write(phone.file("letter.txt"), b"xxxx").unwrap();
    assert_eq!(phone.looks(5), Vec::<String>::new());
    let named: Vec<_> = phone.saved.refused.iter().map(|p| p.file.name.as_str()).collect();
    assert_eq!(named, ["note.3gp"]);
    assert_eq!(phone.look().1, 0, "it does not wait");
}

#[test]
fn a_file_that_cannot_be_read_now_is_tried_again_later() {
    let mut phone = Phone::new("inbox-later");
    phone.turn_on(None);
    write_wav(&phone.file("a.wav"), 2.0, 1);
    phone.look();
    phone.memory.later.insert(phone.file("a.wav"), (3, "no network".into()));
    assert_eq!(phone.look(), (vec![], 1));
    assert_eq!(phone.look(), (vec![], 1));
    assert_eq!(phone.look().0, ["a.wav"]);
}

#[test]
fn placeholders_and_partial_downloads_are_not_files_yet() {
    let mut phone = Phone::new("inbox-cloud");
    phone.turn_on(None);
    for name in [".a.m4a.icloud", ".a.wav", "a.wav.crdownload", "a.wav.part", "a.wav.tmp"] {
        std::fs::write(phone.file(name), b"half").unwrap();
    }
    std::fs::create_dir(phone.file("folder.m4a")).unwrap();
    assert_eq!(phone.look(), (vec![], 0));
    assert_eq!(phone.look(), (vec![], 0));
    write_wav(&phone.file("a.wav"), 2.0, 1);
    assert_eq!(phone.looks(2), ["a.wav"]);
}

#[test]
fn the_cloud_is_named_by_the_place_of_the_folder() {
    for (path, want) in [
        ("/Users/t/Library/Mobile Documents/com~apple~CloudDocs/Margin", Some("iCloud Drive")),
        ("/Users/t/Library/CloudStorage/GoogleDrive-maya@example.com/My Drive/Margin", Some("Google Drive")),
        ("/Users/t/Library/CloudStorage/OneDrive-Personal/Margin", Some("OneDrive")),
        ("/Users/t/Dropbox/Margin", Some("Dropbox")),
        ("/Users/t/Desktop/Margin", None),
    ] {
        assert_eq!(cloud(Path::new(path)), want, "{path}");
    }
}

#[test]
fn a_folder_inside_the_meetings_folder_is_not_allowed() {
    let root = temp_dir("inbox-loop");
    let meetings = root.join("Meetings");
    std::fs::create_dir_all(meetings.join("memos")).unwrap();
    std::fs::create_dir_all(root.join("Phone")).unwrap();
    assert!(holds_meetings(&meetings, &meetings) && holds_meetings(&meetings.join("memos"), &meetings));
    assert!(!holds_meetings(&root.join("Phone"), &meetings));
    std::fs::remove_dir_all(root).unwrap();
}

/// A file that was only in the cloud at the switch has no print. Margin does not guess.
#[test]
fn a_file_that_cannot_be_compared_is_named_and_not_added() {
    let mut phone = Phone::new("inbox-unsure");
    write_wav(&phone.file("old.wav"), 2.0, 1);
    phone.turn_on(Some(false));
    phone.saved.skipped[0].print = None;
    assert_eq!(phone.looks(3), Vec::<String>::new());
    assert!(phone.memory.problems().is_empty(), "nothing changed");
    std::fs::File::options().write(true).open(phone.file("old.wav")).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
    assert_eq!(phone.looks(3), Vec::<String>::new());
    let problems = phone.memory.problems();
    assert_eq!((problems.len(), problems[0].name.as_str(), problems[0].reason.as_str()), (1, "old.wav", UNSURE));
    assert_eq!(phone.look().1, 0, "it does not wait");
    // Another size is another recording.
    write_wav(&phone.file("old.wav"), 3.0, 1);
    assert_eq!(phone.looks(3), ["old.wav"]);
    assert!(phone.memory.problems().is_empty());
}

/// The attacks of the independent review of D108.
#[path = "inbox_review_tests.rs"]
mod review;
