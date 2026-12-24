//! Core's records of the finished jobs, read once and kept in memory (DECISIONS.md D131).
//!
//! Core keeps one small file for each job that ended, and never deletes one. After some years
//! there are thousands. Many questions about one meeting start with "which job wrote this
//! file?", and each answer read all records, or asked the disk for the real path of each one.
//! So opening one meeting took a second, and moving many took minutes.
//!
//! - A look at the time of the folder says if something changed. Core and Margin write each
//!   record by rename, and that changes the time. Then only the records that changed are read.
//! - A record is found by the file name of its meeting. Only for those with the same name is
//!   the disk asked for the real path.

use crate::{forget, processing};
use minutes_core::jobs::{self, ProcessingJob};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// The state of one file: when it changed, and its size.
type Stamp = (Option<SystemTime>, u64);

/// A disk can write the same time for two changes that follow each other at once. So a time
/// that is this new proves nothing at the next look.
const TOO_NEW: Duration = Duration::from_millis(50);

fn settled(time: Option<SystemTime>) -> Option<SystemTime> {
    time.filter(|t| t.elapsed().is_ok_and(|age| age > TOO_NEW))
}

struct Record {
    stamp: Stamp,
    /// None for a file that is not a record this Margin can read.
    job: Option<Arc<ProcessingJob>>,
}

/// The finished jobs at one moment.
#[derive(Default)]
pub struct Finished {
    pub jobs: Vec<Arc<ProcessingJob>>,
    /// The ids of the files that this Margin cannot read as a record.
    pub unreadable: Vec<String>,
    by_name: HashMap<String, Vec<usize>>,
}

/// The name under which a record is found. A disk can ignore the case of a name, and can spell
/// a letter with an accent in two ways. So all names that are not plain are one group.
fn group(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if name.is_ascii() { name.to_ascii_lowercase() } else { String::new() }
}

impl Finished {
    fn of(jobs: Vec<Arc<ProcessingJob>>, unreadable: Vec<String>) -> Self {
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (n, job) in jobs.iter().enumerate() {
            if let Some(out) = &job.output_path {
                by_name.entry(group(out)).or_default().push(n);
            }
        }
        Finished { jobs, unreadable, by_name }
    }

    /// The jobs that wrote the meeting file at `path`. A file that came back from the Trash is
    /// found by its mark (forget.rs).
    pub fn of_file(&self, path: &Path) -> Vec<&Arc<ProcessingJob>> {
        let given = path.to_string_lossy();
        let key = processing::path_key(&given);
        let mark = forget::mark(&key);
        let mut names = vec![group(&given), group(&key), group(&mark)];
        names.sort();
        names.dedup();
        let same_name = names.iter().filter_map(|n| self.by_name.get(n)).flatten().map(|&n| &self.jobs[n]);
        same_name.filter(|j| j.output_path.as_deref().is_some_and(|out| out == mark || processing::path_key(out) == key)).collect()
    }
}

struct Cache {
    folder: Option<SystemTime>,
    records: HashMap<String, Record>,
    finished: Arc<Finished>,
}

/// The finished jobs now.
pub fn finished() -> Arc<Finished> {
    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    refresh(&mut cache, &jobs::archive_dir())
}

/// The same for another folder of records, with nothing kept.
pub fn finished_in(archive: &Path) -> Arc<Finished> {
    refresh(&mut None, archive)
}

fn refresh(cache: &mut Option<Cache>, archive: &Path) -> Arc<Finished> {
    // Before the listing: a record that is written meanwhile changes the time once more.
    let folder = std::fs::metadata(archive).and_then(|m| m.modified()).ok();
    if let Some(known) = cache.as_ref().filter(|c| folder.is_some() && c.folder == folder) {
        return known.finished.clone();
    }
    let mut old = cache.take().map(|c| c.records).unwrap_or_default();
    let mut records = HashMap::with_capacity(old.len());
    for entry in std::fs::read_dir(archive).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".json") else { continue };
        let Ok(stamp) = entry.metadata().map(|m| (m.modified().ok(), m.len())) else { continue };
        let record = match old.remove(id) {
            Some(record) if record.stamp.0.is_some() && record.stamp == stamp => record,
            _ => Record { stamp: (settled(stamp.0), stamp.1), job: read(&entry.path()) },
        };
        records.insert(id.to_string(), record);
    }
    let mut finished: Vec<_> = records.values().filter_map(|r| r.job.clone()).collect();
    finished.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.id.cmp(&b.id)));
    let unreadable = records.iter().filter(|(_, r)| r.job.is_none()).map(|(id, _)| id.clone()).collect();
    let finished = Arc::new(Finished::of(finished, unreadable));
    *cache = Some(Cache { folder: settled(folder), records, finished: finished.clone() });
    finished
}

fn read(file: &Path) -> Option<Arc<ProcessingJob>> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok().map(Arc::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig(std::path::PathBuf);

    impl Rig {
        fn new(name: &str) -> Rig {
            let dir = std::env::temp_dir().join(format!("margin-records-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("archive")).unwrap();
            Rig(dir)
        }

        fn archive(&self) -> std::path::PathBuf {
            self.0.join("archive")
        }

        /// As core does it: a new file, then a rename.
        fn write(&self, id: &str, out: &str) {
            let job = serde_json::json!({
                "id": id, "mode": "meeting", "content_type": "meeting", "title": null, "state": "complete",
                "created_at": "2026-12-15T10:35:00+00:00", "output_path": out, "audio_path": "",
            });
            std::fs::write(self.archive().join("new"), job.to_string()).unwrap();
            std::fs::rename(self.archive().join("new"), self.archive().join(format!("{id}.json"))).unwrap();
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ids(found: Vec<&Arc<ProcessingJob>>) -> Vec<String> {
        let mut ids: Vec<_> = found.into_iter().map(|j| j.id.clone()).collect();
        ids.sort();
        ids
    }

    #[test]
    fn a_change_of_one_record_is_seen_and_the_others_are_not_read_again() {
        let rig = Rig::new("change");
        let at = |name: &str| rig.0.join(name).display().to_string();
        let mut cache = None;
        rig.write("a", &at("one.md"));
        rig.write("b", &at("two.md"));
        std::thread::sleep(TOO_NEW * 2);
        let first = refresh(&mut cache, &rig.archive());
        assert_eq!(ids(first.of_file(Path::new(&at("one.md")))), ["a"]);
        assert!(Arc::ptr_eq(&first, &refresh(&mut cache, &rig.archive())), "nothing changed");
        rig.write("a", &at("two.md"));
        let second = refresh(&mut cache, &rig.archive());
        assert_eq!(ids(second.of_file(Path::new(&at("two.md")))), ["a", "b"]);
        assert!(second.of_file(Path::new(&at("one.md"))).is_empty());
        let b = |f: &Finished| f.jobs.iter().find(|j| j.id == "b").unwrap().clone();
        assert!(Arc::ptr_eq(&b(&first), &b(&second)), "the record that did not change stays in memory");
        std::fs::remove_file(rig.archive().join("b.json")).unwrap();
        assert_eq!(ids(refresh(&mut cache, &rig.archive()).of_file(Path::new(&at("two.md")))), ["a"]);
    }

    #[test]
    fn a_meeting_is_found_under_each_spelling_and_by_its_mark() {
        let rig = Rig::new("spelling");
        std::fs::create_dir_all(rig.0.join("m")).unwrap();
        for name in ["plain.md", "नमस्ते.md"] {
            std::fs::write(rig.0.join("m").join(name), "x").unwrap();
        }
        let file = |name: &str| rig.0.join("m").join(name);
        rig.write("dots", &rig.0.join("m/../m/plain.md").display().to_string());
        rig.write("mark", &forget::mark(&processing::path_key(&file("plain.md").to_string_lossy())));
        rig.write("other", &rig.0.join("n/plain.md").display().to_string());
        rig.write("hindi", &file("नमस्ते.md").display().to_string());
        std::fs::write(rig.archive().join("odd.json"), "{}").unwrap();
        let found = finished_in(&rig.archive());
        assert_eq!(ids(found.of_file(&file("plain.md"))), ["dots", "mark"]);
        assert_eq!(ids(found.of_file(&file("नमस्ते.md"))), ["hindi"]);
        assert_eq!(found.unreadable, ["odd"]);
    }
}
