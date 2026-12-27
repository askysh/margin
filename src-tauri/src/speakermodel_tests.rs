use super::*;
use std::cell::{Cell, RefCell};

/// A models folder and a state folder, with hands that do nothing real.
struct Lab {
    dir: PathBuf,
    fetched: RefCell<Vec<String>>,
    online: Cell<bool>,
    works: Cell<bool>,
    quiet: Cell<bool>,
    checks: Cell<u32>,
    recording_starts_in_the_check: Cell<bool>,
}

impl Lab {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("margin-speakermodel-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("models")).unwrap();
        Lab { dir, fetched: RefCell::default(), online: Cell::new(true), works: Cell::new(true), quiet: Cell::new(true), checks: Cell::new(0), recording_starts_in_the_check: Cell::new(false) }
    }

    fn models(&self) -> PathBuf {
        self.dir.join("models")
    }

    fn put(&self, model: &str) {
        for name in names_of(model) {
            std::fs::write(self.models().join(name), b"model").unwrap();
        }
    }

    fn here(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.models()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    /// The real list of downloads, with the destinations of this folder and the checksum of the
    /// five letters that `put` writes.
    fn files(&self) -> Vec<ModelFile> {
        const MODEL: &str = "9372c470eeadd5ecd9c3c74c2b3cb633f8e2f2fad799250a0f70d652b6b825e4";
        files().into_iter().map(|f| ModelFile { dest: self.models().join(f.dest.file_name().unwrap()), sha256: Some(MODEL), ..f }).collect()
    }

    fn step(&self) -> Next {
        let mut fetch = |f: &ModelFile| {
            if !self.online.get() {
                return Err("no internet".into());
            }
            self.fetched.borrow_mut().push(f.id.clone());
            std::fs::write(&f.dest, b"model").map_err(|e| e.to_string())
        };
        let mut works = || {
            self.checks.set(self.checks.get() + 1);
            if self.recording_starts_in_the_check.get() {
                self.quiet.set(false);
            }
            self.works.get()
        };
        step(&self.models(), &self.dir, &self.files(), &mut Hands { fetch: &mut fetch, works: &mut works, quiet: &|| self.quiet.get() })
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn sorted(model: &str) -> Vec<String> {
    let mut names = names_of(model).map(String::from).to_vec();
    names.sort();
    names
}

#[test]
fn an_update_with_internet_brings_the_new_model_and_removes_the_old_one() {
    let lab = Lab::new("update");
    lab.put(OLD);
    assert_eq!((chosen(&lab.models()), state_in(&lab.models())), (OLD, State::Old));
    assert_eq!(lab.step(), Next::Done);
    assert_eq!(*lab.fetched.borrow(), ["diarize-segmentation", "diarize-embedding"]);
    assert_eq!(lab.here(), sorted(NEW));
    assert_eq!((chosen(&lab.models()), state_in(&lab.models())), (NEW, State::Ready));
    assert_eq!((lab.step(), lab.checks.get(), lab.fetched.borrow().len()), (Next::Done, 1, 2), "a second start does nothing");
}

#[test]
fn an_update_without_internet_goes_on_with_the_old_model_until_the_new_one_comes() {
    let lab = Lab::new("offline");
    lab.put(OLD);
    lab.online.set(false);
    assert_eq!(lab.step(), Next::Retry);
    assert_eq!((chosen(&lab.models()), lab.here(), lab.checks.get()), (OLD, sorted(OLD), 0));
    assert!(!in_use_in(&lab.models()), "no voice is saved now");
    lab.online.set(true);
    assert_eq!(lab.step(), Next::Done);
    assert!(in_use_in(&lab.models()));
}

#[test]
fn without_any_model_margin_waits_for_the_new_one_and_never_for_the_old_one() {
    let lab = Lab::new("none");
    lab.online.set(false);
    assert_eq!(lab.step(), Next::Retry);
    assert_eq!((chosen(&lab.models()), state_in(&lab.models()), in_use_in(&lab.models())), (NEW, State::Missing, false));
    lab.online.set(true);
    assert_eq!((lab.step(), lab.here(), lab.checks.get()), (Next::Done, sorted(NEW), 0));
}

#[test]
fn half_a_model_is_no_model() {
    let lab = Lab::new("half");
    lab.put(OLD);
    std::fs::write(lab.models().join(names_of(NEW)[0]), b"model").unwrap();
    assert_eq!(chosen(&lab.models()), OLD);
    std::fs::write(lab.models().join(names_of(OLD)[1]), b"").unwrap();
    assert_eq!((chosen(&lab.models()), state_in(&lab.models())), (NEW, State::Missing));
    assert_eq!((lab.step(), lab.here()), (Next::Done, sorted(NEW)), "the rest of the old one goes too");
}

#[test]
fn a_new_model_that_does_not_work_leaves_the_old_one() {
    let lab = Lab::new("broken");
    lab.put(OLD);
    lab.works.set(false);
    assert_eq!(lab.step(), Next::Done);
    assert_eq!(chosen(&lab.models()), OLD);
    // The disk broke one file after the download: it comes again, and only this one.
    std::fs::write(lab.models().join(names_of(NEW)[1]), b"mode?").unwrap();
    lab.fetched.borrow_mut().clear();
    assert_eq!((lab.step(), chosen(&lab.models())), (Next::Retry, OLD));
    lab.works.set(true);
    assert_eq!((lab.step(), chosen(&lab.models())), (Next::Done, NEW));
    assert_eq!(*lab.fetched.borrow(), ["diarize-embedding"]);
}

#[test]
fn a_recording_and_a_worker_keep_their_model() {
    let lab = Lab::new("busy");
    lab.put(OLD);
    lab.quiet.set(false);
    assert_eq!((lab.step(), chosen(&lab.models()), lab.checks.get()), (Next::Wait, OLD, 0));
    lab.quiet.set(true);
    // Two workers can hold it. The change waits for the last one.
    let (one, two) = (hold(&lab.dir).unwrap(), hold(&lab.dir).unwrap());
    assert_eq!((lab.step(), chosen(&lab.models())), (Next::Wait, OLD));
    drop(one);
    assert_eq!((lab.step(), chosen(&lab.models())), (Next::Wait, OLD));
    drop(two);
    assert_eq!((lab.step(), chosen(&lab.models())), (Next::Done, NEW));
}

#[test]
fn a_recording_that_starts_during_the_check_keeps_the_old_model() {
    let lab = Lab::new("starts");
    lab.put(OLD);
    lab.recording_starts_in_the_check.set(true);
    assert_eq!((lab.step(), chosen(&lab.models())), (Next::Wait, OLD));
    lab.recording_starts_in_the_check.set(false);
    lab.quiet.set(true);
    assert_eq!((lab.step(), chosen(&lab.models())), (Next::Done, NEW));
}

/// The test copy of a person can link the models of the real Margin.
#[test]
fn a_linked_folder_is_never_changed() {
    let lab = Lab::new("linked");
    lab.put(OLD);
    let link = lab.dir.join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(lab.models(), &link).unwrap();
    // Windows needs a right for this, which a user can lack.
    #[cfg(windows)]
    if std::os::windows::fs::symlink_dir(lab.models(), &link).is_err() {
        eprintln!("skipped: no right to make a link");
        return;
    }
    let mut no_fetch = |_: &ModelFile| -> Result<(), String> { panic!("a download into the folder of another Margin") };
    assert_eq!(step(&link, &lab.dir, &lab.files(), &mut Hands { fetch: &mut no_fetch, works: &mut || true, quiet: &|| true }), Next::Done);
    assert_eq!(lab.here(), sorted(OLD));
}

#[test]
fn a_failed_download_of_the_new_model_blocks_nothing() {
    let with_the_rest = |installed: bool| -> bool {
        let mut list = models::required(&Config::default());
        list.iter_mut().for_each(|f| f.installed = installed || !f.id.starts_with("diarize-"));
        models::ready(&list)
    };
    assert!(with_the_rest(true) && with_the_rest(false));
    let mut list = models::required(&Config::default());
    list.iter_mut().for_each(|f| f.installed = f.id.starts_with("diarize-"));
    assert!(!models::ready(&list), "the transcription model is still needed");
}

#[test]
fn the_downloads_are_one_fixed_version_with_checksums() {
    let list = files();
    assert_eq!(list.len(), 2);
    for f in &list {
        let commit = f.url.split("/resolve/").nth(1).unwrap().split('/').next().unwrap();
        assert!(commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit()), "{}", f.url);
        assert_eq!(f.sha256.unwrap().len(), 64);
        assert!(f.optional && names_of(NEW).contains(&f.dest.file_name().unwrap().to_str().unwrap()));
    }
    let all = models::required(&Config::default());
    assert!(all.iter().all(|f| !names_of(OLD).iter().any(|old| f.dest.ends_with(old))), "a new user gets only the new files");
}

#[test]
fn each_model_has_its_own_threshold_and_voices_are_always_of_the_new_one() {
    let mut cfg = Config::default();
    cfg.diarization.threshold = 0.9;
    put(&mut cfg, OLD);
    assert_eq!((cfg.diarization.model.as_str(), cfg.diarization.threshold), ("legacy", 0.4));
    let old = minutes_core::voice::model_version(&cfg);
    let cfg = for_voices(cfg);
    assert_eq!((cfg.diarization.model.as_str(), cfg.diarization.threshold), ("community-1", 0.55));
    assert_ne!(minutes_core::voice::model_version(&cfg), old);
    assert_eq!(crate::voicesagain::voice_model(), minutes_core::voice::model_version(&cfg));
}

/// Needs the real files: `MARGIN_SPEAKER_MODELS=<folder> cargo test the_real_model -- --ignored`.
#[test]
#[ignore = "needs the model files"]
fn the_real_model_works_on_a_made_up_sound() {
    let dir = PathBuf::from(std::env::var_os("MARGIN_SPEAKER_MODELS").expect("MARGIN_SPEAKER_MODELS"));
    let lab = Lab::new("real");
    let started = std::time::Instant::now();
    assert!(works_in(&dir, &lab.dir));
    println!("the check took {:?}", started.elapsed());
    for (real, broken) in [(0, 1), (1, 0)] {
        std::fs::copy(dir.join(names_of(NEW)[real]), lab.models().join(names_of(NEW)[real])).unwrap();
        std::fs::write(lab.models().join(names_of(NEW)[broken]), b"not a model").unwrap();
        assert!(!works_in(&lab.models(), &lab.dir));
    }
}
