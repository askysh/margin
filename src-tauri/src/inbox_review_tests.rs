//! Attacks on the phone folder from the independent review of D108.

use super::*;

fn at(path: &Path, time: std::time::SystemTime) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}

/// A recorder that cuts its files at a fixed length, and a sync or an unzip that gives them
/// one time: two recordings with the same size and time.
#[test]
#[ignore = "fails today: finding 6 of the review"]
fn two_recordings_with_one_size_and_time_are_both_added() {
    let mut phone = Phone::new("review-same-stamp");
    let time = std::time::SystemTime::now() - Duration::from_secs(3600);
    for (name, seed) in [("part 1.wav", 1), ("part 2.wav", 2)] {
        write_wav(&phone.file(name), 5.0, seed);
        at(&phone.file(name), time);
    }
    assert_ne!(std::fs::read(phone.file("part 1.wav")).unwrap(), std::fs::read(phone.file("part 2.wav")).unwrap());
    phone.turn_on(None);
    phone.turn_on(Some(true));
    phone.look();
    let mut added = phone.look().0;
    let (more, waiting) = phone.look();
    added.extend(more);
    // The next one comes a day later, with the same size and time.
    write_wav(&phone.file("part 3.wav"), 5.0, 3);
    at(&phone.file("part 3.wav"), time);
    phone.look();
    added.extend(phone.look().0);
    assert_eq!(added.len(), 3, "added {added:?}, waiting {waiting}, problems {:?}", phone.saved.refused);
}

/// A copy tool can make the file at its full size first and fill it later.
#[test]
#[ignore = "fails today: finding 6 of the review"]
fn a_file_that_was_refused_while_it_was_empty_inside_is_tried_again() {
    let mut phone = Phone::new("review-full-size-first");
    phone.turn_on(Some(true));
    write_wav(&phone.root.join("real.wav"), 5.0, 1);
    let good = std::fs::read(phone.root.join("real.wav")).unwrap();
    let path = phone.file("a.wav");
    std::fs::write(&path, vec![0u8; good.len()]).unwrap();
    at(&path, std::time::SystemTime::now() - Duration::from_secs(60));
    phone.look();
    phone.look();
    let refused = phone.saved.refused.len();
    std::fs::write(&path, &good).unwrap();
    phone.look();
    let added = phone.look().0;
    assert_eq!(added, ["a.wav"], "{refused} refusal before");
}

/// The same name and size, and other sound, in place of a file that the user did not want.
#[test]
#[ignore = "fails today: finding 6 of the review"]
fn a_new_recording_under_the_name_of_a_skipped_one_is_added() {
    let mut phone = Phone::new("review-skipped-name");
    write_wav(&phone.file("REC001.wav"), 5.0, 1);
    at(&phone.file("REC001.wav"), std::time::SystemTime::now() - Duration::from_secs(86_400));
    phone.turn_on(None);
    phone.turn_on(Some(false));
    write_wav(&phone.file("REC001.wav"), 5.0, 2);
    phone.look();
    assert_eq!(phone.look().0, ["REC001.wav"]);
}

/// Whatever is in the folder, a look only reads.
#[test]
fn looks_change_nothing_in_the_folder() {
    let mut phone = Phone::new("review-read-only");
    for (i, name) in ["a.wav", "b \"q\".wav", "-c.wav", "हिंदी.wav"].iter().enumerate() {
        write_wav(&phone.file(name), 5.0, i as u32);
    }
    std::fs::write(phone.file("bad.m4a"), b"no").unwrap();
    std::fs::write(phone.file(".late.m4a.icloud"), b"placeholder").unwrap();
    std::fs::write(phone.file("empty.m4a"), b"").unwrap();
    std::fs::create_dir(phone.file("folder.m4a")).unwrap();
    let state = |p: &Phone| {
        let mut all: Vec<_> = std::fs::read_dir(p.root.join("phone")).unwrap().flatten().map(|e| (e.file_name(), e.metadata().unwrap().modified().unwrap(), std::fs::read(e.path()).ok())).collect();
        all.sort();
        all
    };
    let before = state(&phone);
    phone.turn_on(Some(true));
    let added: usize = (0..4).map(|_| phone.look().0.len()).sum();
    assert_eq!((added, phone.saved.refused.len()), (4, 1));
    assert!(before == state(&phone));
}
