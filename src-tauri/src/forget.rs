//! What Margin keeps about a meeting besides its file, taken out when the meeting goes to
//! the Trash (DECISIONS.md D122).
//!
//! Core never deletes its job records, and a record keeps the calendar event with its title
//! and people. Drafts, Ask history, core's event log, the logs, the live transcript and the
//! speaker corrections can name the meeting too. The meeting file and its audio are in the
//! Trash, so these copies must not say what was in them.
//!
//! A job record stays, with its times and its state. Only the parts that name the meeting go.
//! Its `output_path` becomes a mark that is made from the path and does not show it, so a
//! file that comes back from the Trash finds its times again. A failed job keeps everything,
//! because *Try again* needs it.
//!
//! A recording from a file (D108) also has an entry in the list of added files. The entry stays
//! with the hash of the content, so the phone folder does not add the file again. The name of the
//! file becomes a mark. A Note and the meeting that was made from it know each other by the ids
//! of their jobs, so the link is there again when the file comes back (`found`).
//!
//! The calendar (D118) keeps its own events, also the one of this meeting, until the day after.
//! They are what the calendar says, and not what Margin recorded.
//!
//! `Meeting::read` runs before the file moves, and `forget` after. Every step is on its own:
//! one that fails is reported and the rest still run.

use crate::{chat, library, processing};
use minutes_core::markdown::split_frontmatter;
use serde_json::Value;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The folders and files that can name a meeting. The app gives `Places::of_margin`, and a
/// test gives its own.
pub struct Places {
    /// Core's job records, with `archive/` below it.
    pub jobs: PathBuf,
    pub drafts: PathBuf,
    pub chat: PathBuf,
    /// Margin's state folder: the event log, the logs, the live transcript, the moves.
    pub state: PathBuf,
    /// Core's speaker corrections.
    pub overlays: PathBuf,
}

impl Places {
    pub fn of_margin() -> Places {
        Places {
            jobs: minutes_core::jobs::jobs_dir(),
            drafts: crate::paths::drafts_dir(),
            chat: crate::paths::state_dir().join("chat"),
            state: crate::paths::state_dir(),
            overlays: minutes_core::overlays::db_path(),
        }
    }
}

/// The text that stands for a meeting file in a job record. It shows nothing of the path.
pub fn mark(key: &str) -> String {
    format!("forgotten:{}", minutes_core::policy_fs::content_sha256_hex(key.as_bytes()))
}

pub fn is_mark(text: &str) -> bool {
    text.starts_with("forgotten:")
}

/// The meeting file that `mark` was made from, when it came back from the Trash.
pub fn found(mark_of: &str) -> Option<PathBuf> {
    if !is_mark(mark_of) {
        return None;
    }
    library::list().into_iter().map(|m| m.path).find(|p| mark(&processing::path_key(p)) == mark_of).map(PathBuf::from)
}

/// A job that wrote the meeting file.
struct Job {
    id: String,
    /// The record can lose the parts that name the meeting: the job is over, and it did not fail.
    over: bool,
    recorded: Option<(SystemTime, SystemTime)>,
}

/// What a meeting is called, read while its file is still there.
pub struct Meeting {
    path: PathBuf,
    /// The path as job records and core's corrections name it.
    key: String,
    /// The title of the file, of its jobs and of its calendar events.
    titles: Vec<String>,
    /// No other meeting has the file's title, so a text with it is about this meeting.
    own_title: Option<String>,
    people: Vec<String>,
    jobs: Vec<Job>,
}

impl Meeting {
    /// `others` are the titles of the other meetings. `me` is the user's own name.
    pub fn read(places: &Places, path: &Path, others: &[String], me: Option<&str>) -> Meeting {
        let key = processing::path_key(&path.to_string_lossy());
        let content = crate::fsutil::read_meeting(path).unwrap_or_default();
        let (front, _) = split_frontmatter(&content);
        let front: serde_yaml::Value = serde_yaml::from_str(front).unwrap_or(serde_yaml::Value::Null);
        let text = |v: &serde_yaml::Value| v.as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
        let title = front.get("title").and_then(text);
        let date = front.get("date").and_then(|v| v.as_str()).and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok());
        let mut people: Vec<String> = front.get("attendees").and_then(|v| v.as_sequence()).map(|s| s.iter().filter_map(text).collect()).unwrap_or_default();
        people.extend(library::speaker_map(&front).into_iter().map(|n| n.name));
        // The title as the list and Ask have it: core's cut, with whole words (titles.rs).
        let shown = |t: &str| crate::titles::shown(t.to_string()).trim_end_matches('…').to_string();
        let own_title = title.as_deref().map(shown).filter(|t| !others.iter().any(|o| shown(o).eq_ignore_ascii_case(t)));
        // The event can be in the file and in no record: the user named it after Stop (D118).
        let mut titles: Vec<String> = title.into_iter().chain(front.get("calendar_event").and_then(text)).collect();
        let mut jobs = Vec::new();
        for (file, record) in records(&places.jobs, &key, date.map(|d| d.timestamp())) {
            let out = record["output_path"].as_str();
            let time = |name: &str| record[name].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
            // A file that was renamed or moved by another program: the record names a path
            // that is gone, and the start of its recording is the date of this meeting.
            let renamed = || {
                out.is_some_and(|o| !is_mark(o) && !Path::new(o).exists())
                    && matches!((time("recording_started_at"), date), (Some(a), Some(b)) if a.timestamp() == b.timestamp())
            };
            if !out.is_some_and(|o| processing::path_key(o) == key) && !renamed() {
                continue;
            }
            let event = &record["calendar_event"];
            for t in [&record["title"], &event["title"], &record["decode_inputs"]["title"]] {
                titles.extend(t.as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from));
            }
            people.extend(event["attendees"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)));
            let recorded = time("recording_started_at").zip(time("recording_finished_at")).map(|(a, b)| (a.into(), b.into()));
            let over = matches!(record["state"].as_str(), Some("complete" | "needs-review"));
            jobs.push(Job { id: file, over, recorded });
        }
        titles.sort();
        titles.dedup();
        people.retain(|p| me.is_none_or(|me| !p.eq_ignore_ascii_case(me)));
        people.sort();
        people.dedup();
        Meeting { path: path.to_path_buf(), key, titles, own_title, people, jobs }
    }

    /// The jobs whose record and drafts give up the meeting.
    fn over(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter().filter(|j| j.over)
    }

    /// The name of the file without its extension, when it is one that no ordinary text has.
    fn stem(&self) -> Option<String> {
        let stem = self.path.file_stem()?.to_string_lossy().into_owned();
        (stem.len() >= 3).then_some(stem)
    }

    /// The texts that name the file: with a dot after the stem, so `notes.md` does not mask
    /// the word "notes". A name that starts with a date is one on its own.
    fn file_texts(&self) -> Vec<String> {
        let Some(stem) = self.stem() else { return vec![] };
        let dated = stem.len() > 11 && stem.as_bytes()[..4].iter().all(u8::is_ascii_digit) && stem.as_bytes()[4] == b'-';
        if dated { vec![stem] } else { vec![format!("{stem}.")] }
    }

    /// Does `text` name this meeting: its file, or a title that no other meeting has?
    fn names(&self, text: &str) -> bool {
        let lower = text.to_lowercase();
        self.file_texts().iter().any(|f| lower.contains(&f.to_lowercase()))
            || self.own_title.as_deref().filter(|t| t.split_whitespace().count() >= 2).is_some_and(|t| library::has_words(&lower, &t.to_lowercase()))
    }

    /// The texts to mask in a log: the file, full names and addresses, and titles.
    fn log_texts(&self) -> Vec<String> {
        let mut out = self.file_texts();
        out.extend(self.people.iter().filter(|p| p.len() >= 5 && p.contains([' ', '@'])).cloned());
        for title in &self.titles {
            if title.len() >= 8 && title.contains(' ') || title.len() >= 12 {
                out.push(title.clone());
            }
            // A short title, only where core's log says that it is one.
            out.extend([format!("event={title}"), format!("title={title}")]);
        }
        out
    }
}

/// Take what names the meeting out of everything that `places` holds. `recording` says that
/// Margin records now. `gate` is `moves::gate`. Only the step that changes the list of moves holds
/// it. The step with the added files can wait for an add of minutes, and no move may wait with it.
/// The answers are the steps that failed, with no name in them.
pub fn forget<G>(places: &Places, meeting: &Meeting, recording: bool, gate: impl FnOnce() -> G) -> Vec<String> {
    let mut failed = Vec::new();
    let mut note = |what: &str, result: std::io::Result<()>| {
        if let Err(error) = result {
            failed.push(format!("{what}: {}", error.kind()));
        }
    };
    for job in meeting.over() {
        note("job record", scrub_record(&places.jobs, &job.id, &meeting.key));
        note("rolling pieces", gone(&places.jobs.join(format!("{}.checkpoint.json", job.id))));
        // The notes draft is not here: processing.rs puts it into the file before the Trash.
        for suffix in ["live.json", "title", "untitled", "folder", "event", "new"] {
            note("draft", gone(&places.drafts.join(format!("{}.{suffix}", job.id))));
        }
        note("pictures of the screen", crate::capturelog::forget(&places.drafts, &job.id));
    }
    let added = places.state.join("added");
    for job in meeting.over() {
        match crate::added::forget(&added, &job.id) {
            Ok(names) if names.is_empty() => {}
            Ok(names) => {
                note("phone folder", crate::inbox::forget(&added, &names));
                note("damaged lists", scrub_damaged_lists(&places.state, &names));
            }
            Err(error) => note("added files", Err(error)),
        }
    }
    let path = meeting.path.display().to_string();
    let is_source = |p: &str| p == path || p == meeting.key || processing::path_key(p) == meeting.key;
    // The list of moves goes below, so its old paths are read first.
    let old_paths = old_paths(&places.state.join("moved.json"), meeting);
    let was_source = |p: &str| is_source(p) || old_paths.iter().any(|old| Path::new(old).components().eq(Path::new(p).components()));
    crate::summary_queue::forget(&places.state.join("summary-queue.json"), &was_source);
    note("knowledge review", drop_review_facts(&places.state, &was_source));
    note("Ask history", chat::forget_meeting(&places.chat, &is_source, &|text| meeting.names(text)));
    note("calendar question", crate::calendar::suggest::forget_meeting(&places.state.join("meeting-questions.json"), &is_source));
    note("event log", scrub_events(&places.state, meeting));
    note("logs", scrub_logs(&places.state.join("logs"), &meeting.log_texts()));
    if !recording {
        note("live transcript", drop_live(&places.state.join("live-transcript.jsonl"), meeting));
    }
    let held = gate();
    note("moves", drop_moves(&places.state.join("moved.json"), meeting));
    drop(held);
    // Core's status file has the title of the job in work. A worker that crashed leaves it.
    let status = places.state.join("processing-status.json");
    if std::fs::read_to_string(&status).is_ok_and(|text| meeting.over().any(|j| text.contains(&j.id))) {
        note("processing status", gone(&status));
    }
    if let Err(error) = drop_corrections(&places.overlays, &meeting.key) {
        failed.push(format!("speaker corrections: {error}"));
    }
    failed
}

fn gone(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The records that can be about the meeting file with this key and date, as (id, JSON): the
/// jobs in work, and those of the archive that name the file, that started at `date`, or that
/// this Margin cannot read.
fn records(jobs: &Path, key: &str, date: Option<i64>) -> Vec<(String, Value)> {
    let archive = jobs.join("archive");
    let finished = if jobs == minutes_core::jobs::jobs_dir() { crate::records::finished() } else { crate::records::finished_in(&archive) };
    let same_start = finished.jobs.iter().filter(|j| date.is_some() && j.recording_started_at.map(|t| t.timestamp()) == date);
    let mut ids: Vec<&str> = finished.of_file(Path::new(key)).into_iter().chain(same_start).map(|j| j.id.as_str()).collect();
    ids.extend(finished.unreadable.iter().map(String::as_str));
    ids.sort_unstable();
    ids.dedup();
    let mut files: Vec<PathBuf> = std::fs::read_dir(jobs).into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.extend(ids.into_iter().map(|id| archive.join(format!("{id}.json"))));
    let read = |file: PathBuf| {
        let name = file.file_name()?.to_string_lossy().into_owned();
        let id = name.strip_suffix(".json").filter(|id| !id.ends_with(".checkpoint"))?;
        Some((id.to_string(), serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?))
    };
    files.into_iter().filter_map(read).collect()
}

/// Take the parts that name the meeting out of a job record. Every other part stays as it is,
/// also one that this Margin does not know.
fn scrub_record(jobs: &Path, id: &str, key: &str) -> std::io::Result<()> {
    for file in [jobs.join(format!("{id}.json")), jobs.join("archive").join(format!("{id}.json"))] {
        let bytes = match std::fs::read(&file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let Ok(Value::Object(mut record)) = serde_json::from_slice::<Value>(&bytes) else { continue };
        for name in ["title", "calendar_event", "user_notes", "pre_context", "consent_notice", "decode_inputs", "error"] {
            record.remove(name);
        }
        record.insert("output_path".into(), mark(key).into());
        // Audio beside the meeting file has its name. Audio that waits in the jobs folder
        // has the job's id.
        let beside = record.get("audio_path").and_then(Value::as_str).is_some_and(|a| !Path::new(a).starts_with(jobs));
        if beside {
            record.insert("audio_path".into(), "".into());
        }
        crate::fsutil::write_atomic(&file, &serde_json::to_vec_pretty(&record)?, Some(0o600))?;
    }
    Ok(())
}

/// Where `text` is in `bytes`, from the start on.
fn find(bytes: &[u8], text: &[u8]) -> Option<usize> {
    bytes.windows(text.len()).position(|w| w == text)
}

/// Write `-` over every place of `texts` in `bytes`, and say where. The length stays, so a
/// program that appends to the file meanwhile is not disturbed.
fn mask(bytes: &mut [u8], texts: &[String]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    // The longest first, so a name inside a longer one does not leave the rest of it.
    let mut texts: Vec<&[u8]> = texts.iter().map(String::as_bytes).filter(|t| !t.is_empty()).collect();
    texts.sort_by_key(|t| std::cmp::Reverse(t.len()));
    for text in texts {
        let mut from = 0;
        while let Some(i) = find(&bytes[from..], text) {
            let at = from + i;
            bytes[at..at + text.len()].fill(b'-');
            found.push((at, text.len()));
            from = at + text.len();
        }
    }
    found
}

/// `mask` for whole JSON strings: each of `values` where it is a value of its own. The quotes
/// stay, so the line is still JSON.
fn mask_values(line: &mut [u8], values: &[String]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for value in values {
        let quoted = Value::from(value.as_str()).to_string();
        let mut from = 0;
        while let Some(i) = find(&line[from..], quoted.as_bytes()) {
            let (at, len) = (from + i + 1, quoted.len() - 2);
            line[at..at + len].fill(b'-');
            found.push((at, len));
            from = at + len + 1;
        }
    }
    found
}

/// Write the masked places of a file back, each in its own place.
fn write_masked(file: &Path, bytes: &[u8], places: &[(usize, usize)]) -> std::io::Result<()> {
    if places.is_empty() {
        return Ok(());
    }
    let mut out = std::fs::OpenOptions::new().write(true).open(file)?;
    for &(at, len) in places {
        out.seek(SeekFrom::Start(at as u64))?;
        out.write_all(&bytes[at..at + len])?;
    }
    out.sync_all()
}

fn scrub_logs(dir: &Path, texts: &[String]) -> std::io::Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    for entry in entries.flatten() {
        let file = entry.path();
        if !file.is_file() {
            continue;
        }
        let mut bytes = std::fs::read(&file)?;
        let places = mask(&mut bytes, texts);
        write_masked(&file, &bytes, &places)?;
    }
    Ok(())
}

/// A list of added files that was damaged stays beside the new one (addedlist.rs). Nobody can
/// read it as a list, so its names go as in a log.
fn scrub_damaged_lists(state: &Path, names: &[crate::addedlist::Seen]) -> std::io::Result<()> {
    let texts: Vec<String> = names.iter().map(|n| Value::from(n.name.as_str()).to_string().trim_matches('"').to_string()).collect();
    for entry in std::fs::read_dir(state)?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("added-damaged-")) {
        let mut bytes = std::fs::read(entry.path())?;
        let places = mask(&mut bytes, &texts);
        write_masked(&entry.path(), &bytes, &places)?;
    }
    Ok(())
}

/// Core's event log has a line for each new meeting, with its path and title. A line that
/// names this file loses the file's name, the titles and the people.
fn scrub_events(state: &Path, meeting: &Meeting) -> std::io::Result<()> {
    // As the file name is written inside a JSON string.
    let files: Vec<String> = meeting.file_texts().iter().map(|f| Value::from(f.as_str()).to_string().trim_matches('"').to_string()).collect();
    if files.is_empty() {
        return Ok(());
    }
    // Only whole values, so a title such as "meeting" leaves the other fields.
    let values: Vec<String> = meeting.titles.iter().chain(&meeting.people).cloned().collect();
    let Ok(entries) = std::fs::read_dir(state) else { return Ok(()) };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("events.") && name.ends_with(".jsonl")) {
            continue;
        }
        let mut bytes = std::fs::read(entry.path())?;
        let mut places = Vec::new();
        let mut start = 0;
        while start < bytes.len() {
            let end = bytes[start..].iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| start + i);
            let line = &mut bytes[start..end];
            if files.iter().any(|f| find(line, f.as_bytes()).is_some()) {
                let mut here = mask_values(line, &values);
                here.extend(mask(line, &files));
                places.extend(here.into_iter().map(|(at, len)| (start + at, len)));
            }
            start = end + 1;
        }
        write_masked(&entry.path(), &bytes, &places)?;
    }
    Ok(())
}

/// The live transcript holds the lines of the newest recording. Empty it when that was this
/// meeting: the file was last written between its start and a little after its stop.
fn drop_live(file: &Path, meeting: &Meeting) -> std::io::Result<()> {
    let Ok(written) = std::fs::metadata(file).and_then(|m| m.modified()) else { return Ok(()) };
    let ours = meeting.over().filter_map(|j| j.recorded).any(|(from, to)| written >= from && written <= to + Duration::from_secs(120));
    if ours {
        std::fs::write(file, b"")?;
    }
    Ok(())
}

fn is_path_of(meeting: &Meeting, path: &str) -> bool {
    let path = Path::new(path);
    path.components().eq(meeting.path.components()) || path.components().eq(Path::new(&meeting.key).components())
}

/// `moved.json`: an old path of a meeting, and the new one (moves.rs).
type Moves = std::collections::BTreeMap<String, String>;

fn read_moves(file: &Path) -> Moves {
    std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// The paths that the meeting had before its moves.
fn old_paths(file: &Path, meeting: &Meeting) -> Vec<String> {
    read_moves(file).into_iter().filter(|(_, to)| is_path_of(meeting, to)).map(|(from, _)| from).collect()
}

/// Core's list of facts to review (D214) has the path of the meeting, a person and a text in each
/// one. Core has no call to remove them. The worker writes the file too, under this lock.
/// The merges stay: a merge is about a person, and names no meeting.
fn drop_review_facts(state: &Path, is_source: &dyn Fn(&str) -> bool) -> std::io::Result<()> {
    let file = state.join("knowledge-review.json");
    if !file.is_file() {
        return Ok(());
    }
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(state.join("knowledge-review.lock"))?;
    lock.lock()?;
    let mut store: Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    let Some(items) = store["items"].as_object_mut() else { return Ok(()) };
    let before = items.len();
    items.retain(|_, item| !item["meeting_path"].as_str().is_some_and(is_source));
    if items.len() == before {
        return Ok(());
    }
    crate::fsutil::write_atomic(&file, &serde_json::to_vec_pretty(&store)?, Some(0o600))
}

/// Both paths of a move have the name of the meeting. The caller holds `moves::gate`.
fn drop_moves(file: &Path, meeting: &Meeting) -> std::io::Result<()> {
    let mut trail = read_moves(file);
    let before = trail.len();
    trail.retain(|from, to| !is_path_of(meeting, from) && !is_path_of(meeting, to));
    if trail.len() == before {
        return Ok(());
    }
    crate::fsutil::write_atomic(file, &serde_json::to_vec(&trail)?, Some(0o600))
}

/// Core's speaker corrections keep the path of the meeting and the name of each speaker.
/// `secure_delete` writes over the removed rows.
fn drop_corrections(db: &Path, key: &str) -> Result<(), rusqlite::Error> {
    if !db.is_file() {
        return Ok(());
    }
    let conn = rusqlite::Connection::open(db)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA secure_delete=ON;")?;
    conn.execute("DELETE FROM overlays WHERE substr(entity_key, 1, length(?1)) = ?1", [format!("meeting:{key}#")])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sandbox {
        root: PathBuf,
        places: Places,
        meeting: PathBuf,
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    const FILE: &str = "2026-12-15-zebra-launch-review.md";
    const TITLE: &str = "Zebra launch review";
    /// Every text that must be gone after the Trash. The people are invented.
    const SECRETS: [&str; 6] = ["zebra", "Zebra", "Quokka Vendor", "quokka@example.com", "Wombat Invite", "the pangolin clause"];

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    impl Sandbox {
        fn new(name: &str) -> Sandbox {
            let root = std::env::temp_dir().join(format!("margin-forget-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let state = root.join("state");
            let places = Places { jobs: state.join("jobs"), drafts: root.join("drafts"), chat: state.join("chat"), overlays: state.join("overlays.db"), state };
            let meeting = root.join("meetings").join(FILE);
            put(&meeting, &format!("---\ntitle: {TITLE}\ntype: meeting\ndate: 2026-12-15T10:00:00+00:00\nattendees:\n  - Quokka Vendor\nspeaker_map:\n  - speaker_label: SPEAKER_1\n    name: Quokka Vendor\n---\n\n## Transcript\n\n[SPEAKER_1 0:00] the pangolin clause\n"));
            Sandbox { root, places, meeting }
        }

        fn job(&self, id: &str, state: &str, out: &str) -> Value {
            serde_json::json!({
                "id": id, "mode": "meeting", "content_type": "meeting", "title": TITLE, "state": state,
                "audio_path": self.meeting.with_extension("wav").display().to_string(),
                "output_path": out,
                "created_at": "2026-12-15T10:30:00+00:00",
                "recording_started_at": "2026-12-15T10:00:00+00:00",
                "recording_finished_at": "2026-12-15T10:30:00+00:00",
                "finished_at": "2026-12-15T10:35:00+00:00",
                "user_notes": "the pangolin clause", "pre_context": "Wombat Invite", "consent_notice": "Wombat Invite",
                "decode_inputs": { "title": TITLE }, "error": "Wombat Invite",
                "calendar_event": { "title": "Wombat Invite", "start": "2026-12-15 10:00", "minutes_until": 0, "attendees": ["quokka@example.com"] },
                "a_field_from_a_newer_core": 7,
            })
        }

        fn write_job(&self, id: &str, state: &str) -> PathBuf {
            let dir = if matches!(state, "complete" | "needs-review" | "failed") { self.places.jobs.join("archive") } else { self.places.jobs.clone() };
            let file = dir.join(format!("{id}.json"));
            put(&file, &self.job(id, state, &self.meeting.display().to_string()).to_string());
            file
        }

        fn read_meeting(&self) -> Meeting {
            Meeting::read(&self.places, &self.meeting, &["Weekly sync".into()], Some("Maya Chen"))
        }

        /// The meeting goes away, as to the Trash, and Margin forgets it.
        fn trash(&self) -> Vec<String> {
            let meeting = self.read_meeting();
            std::fs::remove_file(&self.meeting).unwrap();
            forget(&self.places, &meeting, false, || ())
        }

        /// Every file below the sandbox that holds one of the texts that must be gone.
        fn leaks(&self) -> Vec<String> {
            fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
                for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    if entry.path().is_dir() {
                        walk(&entry.path(), out);
                    } else {
                        out.push(entry.path());
                    }
                }
            }
            let mut files = Vec::new();
            walk(&self.root, &mut files);
            files
                .into_iter()
                .filter_map(|f| {
                    let bytes = std::fs::read(&f).ok()?;
                    let found: Vec<&str> = SECRETS.into_iter().filter(|s| bytes.windows(s.len()).any(|w| w == s.as_bytes())).collect();
                    (!found.is_empty()).then(|| format!("{}: {found:?}", f.strip_prefix(&self.root).unwrap().display()))
                })
                .collect()
        }
    }

    #[test]
    fn a_finished_job_keeps_its_times_and_loses_every_name() {
        let s = Sandbox::new("job");
        let key = processing::path_key(&s.meeting.to_string_lossy());
        let done = s.write_job("j1", "complete");
        let review = s.write_job("j2", "needs-review");
        put(&s.places.state.join("processing-status.json"), &format!("{{\"job_id\":\"j1\",\"title\":\"{TITLE}\"}}"));
        put(&s.places.jobs.join("j2.checkpoint.json"), "{\"lines\":[\"the pangolin clause\"]}");
        for draft in ["j1.live.json", "j1.title", "j1.untitled", "j1.folder", "j1.event"] {
            put(&s.places.drafts.join(draft), "Zebra, the pangolin clause");
        }
        assert_eq!(s.trash(), Vec::<String>::new());
        assert_eq!(s.leaks(), Vec::<String>::new());
        for file in [done, review] {
            let record: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            assert_eq!(record["output_path"], mark(&key).as_str());
            assert_eq!(record["audio_path"], "");
            assert_eq!(record["finished_at"], "2026-12-15T10:35:00+00:00");
            assert_eq!(record["a_field_from_a_newer_core"], 7);
            // Core still reads the record.
            let job: minutes_core::jobs::ProcessingJob = serde_json::from_value(record).unwrap();
            assert_eq!((job.title, job.calendar_event.is_none(), job.user_notes), (None, true, None));
        }
    }

    /// A recording that came from a file, with an open question of the calendar (D108, D118).
    #[test]
    fn an_added_recording_stays_known_and_loses_its_name() {
        use crate::addedlist::{List, Stamp};
        let s = Sandbox::new("added");
        s.write_job("added-1", "complete");
        let dir = s.places.state.join("added");
        let stamp = Stamp { bytes: 7, modified_ms: 5 };
        let known = |name: &str| serde_json::json!({ "name": name, "bytes": 7, "modified_ms": 5 });
        let entry = |id: &str, name: &str, title: &str| serde_json::json!({
            "sha256": format!("sha of {id}"), "stamps": [known(name)], "name": name, "title": title, "audio": format!("/jobs/{id}.wav"),
            "recorded_at": "2026-12-15T10:00:00+00:00", "note": false, "job_id": id,
        });
        let list = serde_json::json!({ "entries": [entry("added-1", "zebra talk.m4a", "Zebra"), entry("added-2", "other.m4a", "Other")] }).to_string();
        put(&dir.join("added.json"), &list);
        put(&s.places.state.join("added-copy.json"), &list);
        put(&s.places.state.join("added-damaged-1.json"), &format!("{{ {}", &list[..200]));
        let skipped = |name: &str| serde_json::json!({ "name": name, "stamp": { "bytes": 7, "modified_ms": 5 } });
        put(&dir.join("inbox.json"), &serde_json::json!({ "skipped": [skipped("zebra talk.m4a"), skipped("quiet.m4a")], "refused": [] }).to_string());
        let event = serde_json::json!({ "title": "Wombat Invite", "calendars": [] });
        let question = |path: &Path| serde_json::json!({ "path": path, "at": 1, "named": false, "choices": [event] });
        let questions = s.places.state.join("meeting-questions.json");
        put(&questions, &serde_json::json!([question(&s.meeting)]).to_string());

        assert_eq!(s.trash(), Vec::<String>::new());
        assert_eq!(s.leaks(), Vec::<String>::new());
        assert!(!questions.exists());
        let ledger = List { dir: &dir }.read().unwrap();
        assert!(ledger.knows("zebra talk.m4a", stamp), "the phone folder must not add it again");
        assert!(!ledger.knows("another.m4a", stamp));
        assert_eq!(ledger.entries[0].sha256, "sha of added-1");
        assert_eq!(ledger.for_job("added-2").unwrap().name, "other.m4a");
        let inbox = std::fs::read_to_string(dir.join("inbox.json")).unwrap();
        assert!(inbox.contains("quiet.m4a") && inbox.contains(&mark("zebra talk.m4a")));
    }

    #[test]
    fn a_failed_job_keeps_what_try_again_needs() {
        let s = Sandbox::new("failed");
        let file = s.write_job("j1", "failed");
        put(&s.places.drafts.join("j1.title"), TITLE);
        let before = std::fs::read(&file).unwrap();
        s.trash();
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert!(s.places.drafts.join("j1.title").is_file());
    }

    #[test]
    fn the_record_of_another_meeting_stays() {
        let s = Sandbox::new("other");
        let other = s.root.join("meetings/other.md");
        put(&other, "x");
        let file = s.places.jobs.join("archive/j9.json");
        put(&file, &s.job("j9", "complete", &other.display().to_string()).to_string());
        let before = std::fs::read(&file).unwrap();
        s.trash();
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }

    #[test]
    fn a_meeting_that_another_program_renamed_is_found_by_the_start_of_its_recording() {
        let s = Sandbox::new("renamed");
        let file = s.places.jobs.join("archive/j1.json");
        put(&file, &s.job("j1", "complete", &s.root.join("meetings/the-old-zebra-name.md").display().to_string()).to_string());
        s.trash();
        assert_eq!(s.leaks(), Vec::<String>::new());
    }

    #[test]
    fn the_summary_queue_and_the_facts_to_review_lose_the_meeting() {
        let s = Sandbox::new("queue");
        s.write_job("j1", "complete");
        put(&s.places.drafts.join("j1.capture.json"), "{\"snaps\":[{\"title\":\"Zebra\",\"text\":\"the pangolin clause\"}]}");
        let old = s.root.join("meetings/Work").join(FILE);
        put(&s.places.state.join("moved.json"), &serde_json::json!({ old.display().to_string(): s.meeting.display().to_string() }).to_string());
        let queue = s.places.state.join("summary-queue.json");
        let tried = serde_json::json!({ "attempts": 1, "last_try": 5, "last_error": "Zebra timed out" });
        put(&queue, &serde_json::json!({ s.meeting.display().to_string(): tried, "/m/other.md": { "attempts": 2, "last_try": 6, "last_error": "" } }).to_string());
        let review = s.places.state.join("knowledge-review.json");
        let fact = |path: &Path, name: &str| serde_json::json!({ "id": "x", "meeting_path": path, "source": path.file_stem().unwrap().to_str(), "person_name": name, "text": "the clause", "decision": null });
        // The second fact was noted before the meeting moved.
        put(&review, &serde_json::json!({
            "items": { "a": fact(&s.meeting, "Quokka Vendor"), "b": fact(&old, "Quokka Vendor"), "c": fact(Path::new("/m/other.md"), "Maya Chen") },
            "merges": { "dan": { "into_slug": "daniel", "into_name": "Daniel" } },
        }).to_string());

        assert_eq!(s.trash(), Vec::<String>::new());
        assert_eq!(s.leaks(), Vec::<String>::new());
        let read = |file: &Path| serde_json::from_slice::<Value>(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(read(&queue)["/m/other.md"]["attempts"], 2);
        assert_eq!(read(&review)["items"].as_object().unwrap().keys().collect::<Vec<_>>(), ["c"]);
        assert_eq!(read(&review)["merges"]["dan"]["into_slug"], "daniel");
    }

    #[test]
    fn logs_and_the_event_log_lose_the_names_and_stay_readable() {
        let s = Sandbox::new("logs");
        s.write_job("j1", "complete");
        let log = s.places.state.join("logs/margin.log");
        let path = s.meeting.display().to_string();
        put(&log, &format!("INFO matched calendar event event=Wombat Invite attendees=1\nWARN audio cleanup path={path}\nINFO ready\n"));
        let events = s.places.state.join("events.jsonl");
        let ours = serde_json::json!({ "v": 1, "seq": 1, "event_type": "audio.processed", "path": path, "title": TITLE, "content_type": "meeting" });
        let other = serde_json::json!({ "v": 1, "seq": 2, "event_type": "audio.processed", "path": "/m/other.md", "title": "Weekly sync" });
        put(&events, &format!("{ours}\n{other}\n"));
        let size = std::fs::metadata(&log).unwrap().len();
        // The app has the log open and writes on.
        let mut open = crate::logs::open_private(&log).unwrap();
        s.trash();
        writeln!(open, "INFO after").unwrap();
        assert_eq!(s.leaks(), Vec::<String>::new());
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.ends_with("INFO ready\nINFO after\n"), "{text}");
        assert_eq!(std::fs::metadata(&log).unwrap().len(), size + "INFO after\n".len() as u64);
        let lines: Vec<Value> = std::fs::read_to_string(&events).unwrap().lines().map(|l| serde_json::from_str(l).expect("still JSON")).collect();
        assert_eq!((lines[0]["seq"].as_u64(), lines[0]["content_type"].as_str()), (Some(1), Some("meeting")));
        assert_eq!(lines[1], other);
    }

    #[test]
    fn the_live_transcript_of_this_recording_is_emptied() {
        let s = Sandbox::new("live");
        s.write_job("j1", "complete");
        let live = s.places.state.join("live-transcript.jsonl");
        put(&live, "{\"text\":\"the pangolin clause\"}\n");
        let at = |text: &str| SystemTime::from(chrono::DateTime::parse_from_rfc3339(text).unwrap());
        let set = |time| std::fs::File::options().write(true).open(&live).unwrap().set_modified(time).unwrap();
        // A later recording wrote it: it stays.
        set(at("2026-12-15T12:00:00+00:00"));
        let meeting = s.read_meeting();
        forget(&s.places, &meeting, false, || ());
        assert!(std::fs::metadata(&live).unwrap().len() > 0);
        set(at("2026-12-15T10:29:00+00:00"));
        forget(&s.places, &meeting, true, || ());
        assert!(std::fs::metadata(&live).unwrap().len() > 0, "not while a recording runs");
        forget(&s.places, &meeting, false, || ());
        assert_eq!(std::fs::metadata(&live).unwrap().len(), 0);
    }

    #[test]
    fn moves_and_speaker_corrections_of_the_meeting_go() {
        let s = Sandbox::new("corrections");
        let other = s.root.join("meetings/other.md");
        put(&other, "---\ntitle: T\ntype: meeting\n---\n");
        let trail = s.places.state.join("moved.json");
        let moved = std::collections::BTreeMap::from([
            (s.root.join("meetings/Work").join(FILE).display().to_string(), s.meeting.display().to_string()),
            ("/m/a.md".to_string(), "/m/b.md".to_string()),
        ]);
        put(&trail, &serde_json::to_string(&moved).unwrap());
        for meeting in [&s.meeting, &other] {
            minutes_core::overlays::write_speaker_confirmation_at(&s.places.overlays, meeting, "SPEAKER_1", "Quokka Vendor", None, None).unwrap();
        }
        let meeting = s.read_meeting();
        std::fs::remove_file(&s.meeting).unwrap();
        assert_eq!(forget(&s.places, &meeting, false, || ()), Vec::<String>::new());
        let kept = |m: &Path| minutes_core::overlays::load_speaker_confirmations_for_meeting_at(&s.places.overlays, m).unwrap().len();
        assert_eq!(kept(&other), 1);
        assert_eq!(std::fs::read_to_string(&trail).unwrap(), "{\"/m/a.md\":\"/m/b.md\"}");
        // The database file itself has no page with the removed row left.
        let db = std::fs::read(&s.places.overlays).unwrap();
        assert!(!db.windows(b"zebra".len()).any(|w| w == b"zebra"), "the path is still in the database file");
    }
}
