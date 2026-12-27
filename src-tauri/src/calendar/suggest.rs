//! "Is this Weekly review?": the question after a start by hand (D118).
//!
//! A recording that the user starts by hand takes nothing from a calendar. A guess can put a
//! private call into a folder that a Claude account reads. So Margin asks, and the click of the
//! user gives the title, the people and the folder. With no click, nothing happens.
//!
//! - During the recording, the recorder holds the question (`recorder.rs`).
//! - From Stop until the meeting is ready, `drafts/<job>.event` holds what is known.
//! - After that, `state/meeting-questions.json` holds the open questions, for a week at most. An
//!   answer, a dismissal, a move into a folder, and the removal of the calendar end one.

use super::merge::Seen;
use super::{refresh, sources, Event};
use crate::folders::{self, Place};
use crate::{events, library, moves, paths, processing};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

const WEEK: i64 = 7 * 24 * 60 * 60;

/// The question, as the window gets it. It has no address and no link.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Question {
    pub meetings: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    pub id: String,
    pub title: String,
    /// "YYYY-MM-DD HH:MM", local.
    pub start: String,
    /// Where the meeting goes with a yes. None is Not sorted.
    pub folder: Option<ChoiceFolder>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChoiceFolder {
    pub id: String,
    pub name: String,
}

/// The same for the same event, and it says nothing.
pub fn id_of(e: &Event) -> String {
    minutes_core::policy_fs::content_sha256_hex(format!("{}|{}|{}|{}", e.start, e.end, e.uid, e.title).as_bytes())[..16].to_string()
}

/// The question about a recording that started at `at`. None when there is nothing to ask.
pub fn question(events: &[Event], at: i64) -> Option<Question> {
    let (sources, folders) = (sources::load(), folders::load());
    let choice = |e: &Event| {
        let folder = folder_for(e, at, &sources, &folders).and_then(|id| Some(ChoiceFolder { name: folders.folder(&id).ok()?.name.clone(), id }));
        Choice { id: id_of(e), title: e.title.clone(), start: e.local_start(), folder }
    };
    let meetings: Vec<Choice> = events.iter().map(choice).collect();
    (!meetings.is_empty()).then_some(Question { meetings })
}

fn folder_for(e: &Event, at: i64, sources: &sources::Sources, folders: &folders::Store) -> Option<String> {
    folders.started.then(|| Seen::new(Some(e), true, true, at).folder(sources, folders)).flatten()
}

pub fn pick<'a>(events: &'a [Event], id: &str) -> Option<&'a Event> {
    events.iter().find(|e| id_of(e) == id)
}

// ---------------------------------------------------------------- from Stop to the meeting

/// What Margin knows about the event of a recording that core still works on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pending {
    pub seen: Seen,
    /// The user said during the recording that it is this event. Its people go into the file.
    pub picked: Option<Event>,
    /// The question is still open.
    pub choices: Vec<Event>,
    /// The user typed a title. A yes must not write over it.
    pub named: bool,
    /// The start of the recording.
    pub at: i64,
}

fn pending_file(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.event"))
}

pub fn remember(job_id: &str, pending: &Pending) {
    if !sources::load().on {
        return;
    }
    let saved = serde_json::to_vec(pending).map_err(|e| e.to_string()).and_then(|json| crate::fsutil::write_atomic(&pending_file(job_id), &json, Some(0o600)).map_err(|e| e.to_string()));
    if let Err(error) = saved {
        tracing::warn!(%error, "could not keep the calendar event of a recording");
    }
}

/// What `remember` kept, without removing it.
pub fn peek(job_id: &str) -> Option<Pending> {
    serde_json::from_slice(&std::fs::read(pending_file(job_id)).ok()?).ok()
}

/// Read and remove it. A file that is broken is a doubt, and an empty one gives no folder.
pub fn take(job_id: &str) -> Pending {
    let bytes = std::fs::read(pending_file(job_id)).ok();
    forget(job_id);
    bytes.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The user dismissed a job that failed. The file has the names and addresses of an event.
pub fn forget(job_id: &str) {
    let _ = std::fs::remove_file(pending_file(job_id));
}

// ---------------------------------------------------------------- a finished meeting

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Open {
    path: String,
    at: i64,
    named: bool,
    choices: Vec<Event>,
}

fn file() -> PathBuf {
    paths::state_dir().join("meeting-questions.json")
}

fn editing() -> MutexGuard<'static, ()> {
    static EDIT: Mutex<()> = Mutex::new(());
    EDIT.lock().unwrap_or_else(|e| e.into_inner())
}

fn load() -> Vec<Open> {
    std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Save what is still a question: not older than a week, and about a file that is there.
fn save(all: Vec<Open>) {
    write(all);
    events::emit("meeting-questions", ());
}

fn write(mut all: Vec<Open>) {
    let now = refresh::now();
    all.retain(|o| !o.choices.is_empty() && now - o.at < WEEK && moves::follow(Path::new(&o.path)).exists());
    if all.is_empty() {
        let _ = std::fs::remove_file(file());
        return;
    }
    let saved = serde_json::to_vec(&all).map_err(|e| e.to_string()).and_then(|json| crate::fsutil::write_atomic(&file(), &json, Some(0o600)).map_err(|e| e.to_string()));
    if let Err(error) = saved {
        tracing::warn!(%error, "could not keep a question about a meeting");
    }
}

fn is(open: &Open, path: &Path) -> bool {
    processing::same_file(&moves::follow(Path::new(&open.path)), path)
}

/// Ask about a meeting that is ready and that no click sorted. A calendar that the user removed
/// while core worked must not come back with its events.
pub fn ask(path: &Path, mut pending: Pending) {
    if pending.choices.is_empty() {
        return;
    }
    let _one = editing();
    let sources = sources::load();
    for e in &mut pending.choices {
        e.calendars.retain(|c| sources.shows(c));
    }
    pending.choices.retain(|e| !e.calendars.is_empty());
    let mut all = load();
    all.retain(|o| !is(o, path));
    all.push(Open { path: path.display().to_string(), at: pending.at, named: pending.named, choices: pending.choices });
    save(all);
}

/// The open question about a meeting. A meeting that is in a folder has its answer.
fn open_for(path: &Path) -> Option<Open> {
    let folders = folders::load();
    let sorted = folders.started && folders.real_place(&library::output_dir(), path) != Place::NotSorted;
    let fresh = |o: &Open| refresh::now() - o.at < WEEK;
    load().into_iter().find(|o| is(o, path)).filter(|o| !sorted && fresh(o))
}

pub fn about(path: &Path) -> Option<Question> {
    let open = open_for(&moves::follow(path))?;
    question(&open.choices, open.at)
}

pub fn dismiss(path: &Path) {
    let _one = editing();
    let mut all = load();
    all.retain(|o| !is(o, &moves::follow(path)));
    save(all);
}

/// The user changed the title of a finished meeting.
pub fn named(path: &Path) {
    let _one = editing();
    let mut all = load();
    if let Some(open) = all.iter_mut().find(|o| is(o, path)) {
        open.named = true;
        save(all);
    }
}

/// Yes: the title, the people and the folder of this event. `folder` is what the window showed.
/// When it is not that any more, nothing happens, because the user agreed to another folder.
pub fn answer(path: &Path, id: &str, folder: Option<&str>) -> Result<(), String> {
    let path = &moves::follow(path);
    processing::ensure_not_processing(path)?;
    let open = open_for(path).ok_or("This question is not open any more.")?;
    let event = pick(&open.choices, id).ok_or("This question is not open any more.")?;
    let to = folder_for(event, open.at, &sources::load(), &folders::load());
    if to.as_deref() != folder {
        return Err("The folder of this calendar changed. Look at the question again.".into());
    }
    library::set_event(path, (!open.named).then_some(event.title.as_str()), &event.names(), &event.title)?;
    // The title and the people are in the file now, so the question ends also when the move fails.
    dismiss(path);
    if let Some(id) = to {
        let report = moves::move_meetings(&[path.display().to_string()], &moves::Target::To(Place::Folder(id)))?;
        if let Some(failed) = report.failed.first() {
            return Err(format!("The meeting stays in Not sorted. {}", failed.error));
        }
    }
    Ok(())
}

/// The user removed a calendar: its events go from the questions too.
pub fn forget_source(id: &str) {
    let _one = editing();
    let mut all = load();
    for open in &mut all {
        for e in &mut open.choices {
            e.calendars.retain(|c| c.source != id);
        }
        open.choices.retain(|e| !e.calendars.is_empty());
    }
    if file().exists() {
        save(all);
    }
}

/// A meeting goes to the Trash. `file` is the list of questions.
pub fn forget_meeting(file: &Path, is_meeting: &dyn Fn(&str) -> bool) -> std::io::Result<()> {
    let _one = editing();
    let Ok(bytes) = std::fs::read(file) else { return Ok(()) };
    let mut all: Vec<Open> = serde_json::from_slice(&bytes)?;
    let before = all.len();
    all.retain(|o| !is_meeting(&o.path) && !is_meeting(&moves::follow(Path::new(&o.path)).to_string_lossy()));
    match all.len() {
        n if n == before => Ok(()),
        0 => std::fs::remove_file(file),
        _ => crate::fsutil::write_atomic(file, &serde_json::to_vec(&all)?, Some(0o600)),
    }
}

pub fn forget_all() {
    let _one = editing();
    let _ = std::fs::remove_file(file());
}

#[cfg(test)]
#[path = "suggest_tests.rs"]
mod tests;
