//! Moves a meeting from one folder to another (D107).
//!
//! A move takes every file of a meeting or none: the Markdown file, the audio and its stems,
//! the voice data and the hidden backups (`library::meeting_files`). The steps:
//!
//! 1. Stop what reads the meeting now: its summary and its Ask answer. Each one that starts
//!    again uses the folder of that moment (`gate`).
//! 2. Write a journal, reserve every name in the new folder, and rename file by file, the
//!    meeting file last. An error puts back what moved. A crash leaves the journal, and
//!    the next launch puts it back (`recover`).
//! 3. Tell the parts that know the meeting by its path: core's job records, the speaker
//!    confirmations, the Ask conversation, and the window.
//!
//! The old path keeps working for the parts that still hold it, such as a notification or
//! a save of notes that is on its way (`follow`).

use crate::appname::APP_NAME;
use crate::folders::{self, Place};
use crate::{chat, claude_job, events, fsutil, library, locks, paths, placement, processing};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Moved {
    /// Where the meeting file is now.
    pub path: String,
    pub from_path: String,
    /// The place it was in: a folder id, "hidden" or "". Undo sends it back there.
    pub from: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Failed {
    pub path: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub moved: Vec<Moved>,
    pub failed: Vec<Failed>,
    /// Meetings that core still finishes. They move when they are ready.
    pub waiting: usize,
}

/// Held for a whole move, and for the moment in which a Claude run looks up the folder of
/// its meeting and registers itself. So a run either sees the new folder, or the move sees
/// the run and stops it. It is one gate for all Margin processes with this data.
pub fn gate() -> Gate {
    static GATE: Mutex<()> = Mutex::new(());
    let inside = GATE.lock().unwrap_or_else(|e| e.into_inner());
    // The fields are dropped in this order: first the file lock, then the one in the process.
    Gate { _all: locks::wait("gate"), _inside: inside }
}

pub struct Gate {
    _all: Option<locks::Held>,
    _inside: MutexGuard<'static, ()>,
}

// ---------------------------------------------------------------- the files

/// `(from, to)` for every file, the meeting file last. All of them take the same new name
/// when one name is in use in `dest`.
fn plan(files: &[PathBuf], md: &Path, dest: &Path) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let stem = md.file_stem().and_then(|s| s.to_str()).ok_or(concat!("This file has a name that ", app_name!(), " can't move."))?;
    for n in 1..1000 {
        let new_stem = if n == 1 { stem.to_string() } else { format!("{stem}-{n}") };
        let mut pairs = Vec::with_capacity(files.len());
        for file in files {
            let name = file.file_name().and_then(|n| n.to_str()).ok_or(concat!("This meeting has a file name that ", app_name!(), " can't move."))?;
            // `name.wav`, `name.voice.wav`, `.name.embeddings`, `.name.md.pre-resummarize.1.bak`
            let (dot, rest) = name.strip_prefix('.').map_or(("", name), |r| (".", r));
            let rest = rest.strip_prefix(stem).ok_or_else(|| format!("“{name}” does not belong to this meeting."))?;
            pairs.push((file.clone(), dest.join(format!("{dot}{new_stem}{rest}"))));
        }
        if pairs.iter().all(|(_, to)| std::fs::symlink_metadata(to).is_err()) {
            pairs.sort_by_key(|(from, _)| from == md);
            return Ok(pairs);
        }
    }
    Err("There are too many meetings with this name in that folder.".into())
}

type Rename<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

/// Take the name `to`, or fail when it is in use. macOS renames a folder only onto a folder.
fn reserve(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir(to)
    } else {
        std::fs::OpenOptions::new().write(true).create_new(true).open(to).map(drop)
    }
}

/// Give a reserved name back. A folder with something in it is not Margin's any more, and stays.
fn release(to: &Path) {
    let _ = if to.is_dir() { std::fs::remove_dir(to) } else { std::fs::remove_file(to) };
}

/// Rename every pair, or leave every file where it was. `reserve` takes each name first, so
/// a file that another program writes there in the meantime is never replaced.
fn execute(journal: &Path, pairs: &[(PathBuf, PathBuf)], rename: Rename) -> Result<(), String> {
    let json = serde_json::to_vec(pairs).map_err(|e| e.to_string())?;
    fsutil::write_atomic(journal, &json, Some(0o600)).map_err(|e| format!("Couldn't start the move: {e}"))?;
    let mut reserved: Vec<&Path> = Vec::new();
    let mut done = 0;
    let result = (|| {
        for (from, to) in pairs {
            reserve(from, to).map_err(|e| (to.as_path(), e))?;
            reserved.push(to);
        }
        for (from, to) in pairs {
            // Windows does not rename a folder onto a folder, also not onto an empty one.
            if to.is_dir() {
                std::fs::remove_dir(to).map_err(|e| (to.as_path(), e))?;
            }
            rename(from, to).map_err(|e| (from.as_path(), e))?;
            done += 1;
        }
        Ok(())
    })();
    let Err((file, error)) = result else {
        let _ = std::fs::remove_file(journal);
        return Ok(());
    };
    let message = format!("“{}” couldn't be moved ({error}). Nothing was moved.", name_of(file));
    for to in reserved.iter().skip(done) {
        release(to);
    }
    let mut stuck = false;
    for (from, to) in pairs[..done].iter().rev() {
        if let Err(error) = rename(to, from) {
            tracing::error!(%error, "a file of a failed move could not be put back; the next launch tries again");
            stuck = true;
        }
    }
    if stuck {
        return Err(format!("“{}” couldn't be moved ({error}). A part of the meeting is still in the other folder. {APP_NAME} puts it back at the next start.", name_of(file)));
    }
    let _ = std::fs::remove_file(journal);
    Err(message)
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn journal_path() -> PathBuf {
    paths::state_dir().join("move.json")
}

/// At launch: a move that a crash cut off goes back. The gate keeps this away from a move
/// that another Margin does now.
pub fn recover() {
    let _gate = gate();
    recover_from(&journal_path());
}

fn recover_from(journal: &Path) {
    let Ok(bytes) = std::fs::read(journal) else { return };
    let pairs: Vec<(PathBuf, PathBuf)> = serde_json::from_slice(&bytes).unwrap_or_default();
    let mut stuck = false;
    for (from, to) in pairs.iter().rev() {
        // An empty folder has a length on macOS. `release` leaves one that is not empty.
        let empty = std::fs::metadata(to).map(|m| m.is_dir() || m.len() == 0);
        match (from.exists(), empty) {
            // Only the reserved name is there.
            (true, Ok(true)) => release(to),
            (false, Ok(_)) => stuck |= fsutil::rename_patient(to, from).is_err(),
            _ => {}
        }
    }
    tracing::warn!(files = pairs.len(), stuck, "put back a move that did not finish");
    if !stuck {
        let _ = std::fs::remove_file(journal);
    }
}

// ---------------------------------------------------------------- old paths

fn trail_path() -> PathBuf {
    paths::state_dir().join("moved.json")
}

type Trail = BTreeMap<String, String>;

/// One spelling for the two separators of Windows, and for `a//b`.
fn trail_key(path: &Path) -> String {
    path.components().collect::<PathBuf>().display().to_string()
}

/// Where the meeting at `path` is now. A file at `path` itself always wins.
pub fn follow(path: &Path) -> PathBuf {
    if path.exists() {
        return path.to_path_buf();
    }
    // Read each time: another Margin can have moved it.
    read_trail().get(&trail_key(path)).map(PathBuf::from).unwrap_or_else(|| path.to_path_buf())
}

fn read_trail() -> Trail {
    std::fs::read(trail_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// A path that moved twice points at the last place.
fn extend(map: &mut Trail, from: &str, to: &str) {
    for target in map.values_mut().filter(|t| *t == from) {
        *target = to.to_string();
    }
    map.remove(to);
    map.insert(from.to_string(), to.to_string());
    if map.len() > 2000 {
        map.retain(|_, target| Path::new(target).exists());
    }
}

/// The caller holds the gate.
fn record(steps: &[(PathBuf, PathBuf)]) {
    let mut map = read_trail();
    for (from, to) in steps {
        extend(&mut map, &trail_key(from), &trail_key(to));
    }
    if let Ok(json) = serde_json::to_vec(&map) {
        if let Err(error) = fsutil::write_atomic(&trail_path(), &json, Some(0o600)) {
            tracing::warn!(%error, "could not save where a meeting moved to");
        }
    }
}

/// Runs an edit on the meeting at `path`. When it fails because the meeting moved in the
/// meantime, it runs once more at the new place.
pub fn at_current<T>(path: &Path, edit: impl Fn(&Path) -> Result<T, String>) -> Result<T, String> {
    let first = follow(path);
    match edit(&first) {
        Err(error) => match follow(path) {
            now if now != first => edit(&now),
            _ => Err(error),
        },
        ok => ok,
    }
}

// ---------------------------------------------------------------- what knows a path

/// Core's job records, read once before the files move. Each move changes a record, so a
/// second look would read them all again for each meeting (D131).
pub struct Jobs {
    active: Vec<String>,
    finished: std::sync::Arc<crate::records::Finished>,
}

/// A job whose meeting moves.
struct Job {
    id: String,
    /// The audio that the record names, as the end of its name after the name of the meeting
    /// (".wav"). "Keep audio" deletes only the file that a record names (keepaudio.rs), so the
    /// record must follow the file. None when the audio is not beside the meeting.
    audio: Option<String>,
}

impl Jobs {
    pub fn read() -> Self {
        Jobs { active: minutes_core::jobs::active_jobs().into_iter().map(|j| j.id).collect(), finished: crate::records::finished() }
    }

    /// The ids and the audio of the jobs that wrote `file`. A job that was active names its
    /// file late, so its record is read again.
    fn records(&self, file: &Path) -> Vec<(String, PathBuf)> {
        let wrote = |j: &minutes_core::jobs::ProcessingJob| j.output_path.as_deref().is_some_and(|out| canonical(Path::new(out)) == *file);
        let active = self.active.iter().filter_map(|id| minutes_core::jobs::load_job(id)).filter(wrote);
        let mut all: Vec<_> = active.map(|j| (j.id, PathBuf::from(j.audio_path))).collect();
        all.extend(self.finished.of_file(file).into_iter().map(|j| (j.id.clone(), PathBuf::from(&j.audio_path))));
        all
    }

    fn of(&self, file: &Path) -> Vec<Job> {
        let file = canonical(file);
        self.records(&file).into_iter().map(|(id, audio)| Job { audio: audio_beside(&audio, &file), id }).collect()
    }

    /// The job that core still works on, as it is at this moment.
    pub fn in_work(&self, file: &Path) -> Option<minutes_core::jobs::ProcessingJob> {
        processing::job_in_work(file, || self.records(&canonical(file)).iter().filter_map(|(id, _)| minutes_core::jobs::load_job(id)).collect())
    }
}

fn audio_beside(audio: &Path, meeting: &Path) -> Option<String> {
    let beside = canonical(audio.parent()?) == meeting.parent()?;
    let rest = audio.file_name()?.to_str()?.strip_prefix(meeting.file_stem()?.to_str()?)?;
    (beside && rest.starts_with('.')).then(|| rest.to_string())
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// The confirmed speaker names of a meeting. Core ties them to the path and the bytes.
fn confirmations(path: &Path) -> Vec<minutes_core::overlays::SpeakerConfirmation> {
    let Ok(content) = std::fs::read(path) else { return vec![] };
    minutes_core::overlays::load_speaker_confirmations_for_source_at(&minutes_core::overlays::db_path(), path, &content).unwrap_or_default()
}

/// Everything that is looked up before a move and written after it. The files are the
/// truth, so a failure here is logged and does not undo the move.
struct Links {
    jobs: Vec<Job>,
    missing: PathBuf,
    names: Vec<minutes_core::overlays::SpeakerConfirmation>,
}

impl Links {
    fn read(jobs: &Jobs, path: &Path) -> Self {
        Links { jobs: jobs.of(path), missing: crate::missingaudio::kept_at(path), names: confirmations(path) }
    }

    fn write(self, from: &Path, to: &Path) {
        let stem = to.file_stem().unwrap_or_default().to_string_lossy();
        for Job { id, audio } in &self.jobs {
            let audio = audio.as_ref().map(|rest| to.with_file_name(format!("{stem}{rest}")).display().to_string());
            let update = |job: &mut minutes_core::jobs::ProcessingJob| {
                job.output_path = Some(to.display().to_string());
                job.audio_path = audio.clone().unwrap_or_else(|| job.audio_path.clone());
            };
            if let Err(error) = minutes_core::jobs::update_job_state(id, update) {
                tracing::warn!(%error, id, "a job record keeps the old place of its meeting");
            }
            crate::voicenote::note_moved(id, to);
        }
        crate::missingaudio::moved(&self.missing, to);
        crate::summary_queue::moved(from, to);
        for name in &self.names {
            if let Err(error) = minutes_core::overlays::write_speaker_confirmation(to, &name.speaker_label, &name.name, name.reversible_to.as_deref(), name.note.as_deref()) {
                tracing::warn!(%error, "a speaker confirmation did not follow its meeting");
            }
        }
        chat::moved(&from.display().to_string(), &to.display().to_string());
    }
}

// ---------------------------------------------------------------- moves

/// Where a meeting goes. `Back` is Unhide: to the folder that it was hidden from.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    To(Place),
    Back,
}

/// Move some meetings. Each one is a move of its own: one that fails does not stop the rest.
pub fn move_meetings(paths: &[String], target: &Target) -> Result<Report, String> {
    move_all(paths.iter().map(|path| (path.as_str(), target.clone())).collect())
}

fn move_all(steps: Vec<(&str, Target)>) -> Result<Report, String> {
    let store = folders::load();
    for (_, target) in &steps {
        if !store.started && *target != Target::To(Place::Hidden) {
            return Err("Make a folder first.".into());
        }
        if let Target::To(Place::Folder(id)) = target {
            store.folder(id)?;
        }
    }
    // Hiding a meeting starts the wall too.
    folders::start()?;
    let jobs = Jobs::read();
    let mut report = Report::default();
    let mut progress = events::Progress::new(steps.len());
    for (path, target) in &steps {
        let from = follow(Path::new(path));
        match move_one(&from, target, &jobs) {
            Ok(Some(moved)) => report.moved.push(moved),
            Ok(None) => report.waiting += 1,
            Err(error) => {
                tracing::warn!(%error, "a meeting was not moved");
                report.failed.push(Failed { path: from.display().to_string(), error });
            }
        }
        progress.step();
    }
    events::refresh_tray();
    Ok(report)
}

/// `None`: core still works on the meeting, so it moves when it is ready (placement.rs).
fn move_one(from: &Path, target: &Target, jobs: &Jobs) -> Result<Option<Moved>, String> {
    library::ensure_inside_output(from)?;
    if let Some(job) = jobs.in_work(from) {
        let place = match target {
            Target::To(place) => place.clone(),
            Target::Back => Place::NotSorted,
        };
        placement::wait(&job.id, &place)?;
        if jobs.in_work(from).is_some() || placement::take(&job.id).is_none() {
            return Ok(None);
        }
        // The job ended in between, and nobody read the marker: go on.
    }
    let _gate = gate();
    let root = library::output_dir();
    let store = folders::load();
    let old = store.real_place(&root, from);
    let place = match target {
        Target::To(place) => place.clone(),
        Target::Back => origin(&store, &root, from).map_or(Place::NotSorted, Place::Folder),
    };
    if place == old {
        return Ok(Some(Moved { path: from.display().to_string(), from_path: from.display().to_string(), from: old.id().into() }));
    }
    let dest = store.dir(&root, &place)?;
    std::fs::create_dir_all(&dest).map_err(|e| format!("Couldn't open the folder: {e}"))?;
    if place != Place::NotSorted {
        folders::real_dir(&dest)?;
    }
    let leaves = if let Place::Folder(id) = &old { Some(id.as_str()) } else { None };
    if let Some(id) = leaves {
        chat::stop_folder(id)?;
    }
    let to = relocate(from, &dest, jobs)?;
    if old == Place::Hidden || place == Place::Hidden {
        let forgotten = name_of(from);
        folders::edit(|s| {
            if old == Place::Hidden {
                s.hidden_from.remove(&forgotten);
            }
            if place == Place::Hidden {
                // An older meeting with this file name can have left an entry.
                s.hidden_from.remove(&name_of(&to));
                if let Place::Folder(id) = &old {
                    s.hidden_from.insert(name_of(&to), format!("{id}|{}", library::date_of(&to)));
                }
            }
            // A meeting that was deleted while it was hidden needs no way back.
            s.hidden_from.retain(|name, _| root.join(folders::HIDDEN_DIR).join(name).exists());
            Ok(())
        })?;
    }
    events::emit("meeting-moved", serde_json::json!({ "from": from.display().to_string(), "to": to.display().to_string(), "folder": place.id() }));
    Ok(Some(Moved { path: to.display().to_string(), from_path: from.display().to_string(), from: old.id().into() }))
}

/// The folder that this hidden meeting came from, when Margin knows it for sure: the entry is
/// for a file directly in `Hidden`, and for a meeting of this date.
fn origin(store: &folders::Store, root: &Path, from: &Path) -> Option<String> {
    let direct = from.parent().is_some_and(|dir| fsutil::same_dir(dir, &root.join(folders::HIDDEN_DIR)));
    let (id, date) = store.hidden_from.get(&name_of(from))?.split_once('|')?;
    // With no date, nothing tells this meeting from another one that had the same file name.
    (direct && !date.is_empty() && date == library::date_of(from) && store.folder(id).is_ok()).then(|| id.to_string())
}

/// The meeting has another name now, and so has the folder of its pictures.
fn rename_links(from: &Path, to: &Path) -> io::Result<()> {
    let [old, new] = [from, to].map(|p| p.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    if old == new {
        return Ok(());
    }
    let content = fsutil::read_meeting(to)?;
    let renamed = crate::capturelog::with_new_name(&content, &old, &new);
    if renamed == content { Ok(()) } else { fsutil::write_atomic(to, renamed.as_bytes(), None) }
}

/// The files, and all that knows them. The caller holds the gate.
fn relocate(from: &Path, dest: &Path, jobs: &Jobs) -> Result<PathBuf, String> {
    if fsutil::is_link(&std::fs::symlink_metadata(from).map_err(|e| e.to_string())?) {
        return Err(concat!("This meeting is a link to a file in another place, so ", app_name!(), " can't move it.").into());
    }
    claude_job::stop_for_move(from)?;
    chat::stop_and_wait(chat::About::Meeting(&from.display().to_string()))?;
    let root = library::output_dir();
    let left = folders::load().real_place(&root, from);
    // A save of notes takes this lock first and the file lock second, so a move does too.
    let notes = crate::summaries::lock_notes();
    let to = fsutil::with_file_lock(from, || {
        let links = Links::read(jobs, from);
        let pairs = plan(&library::meeting_files(from), from, dest)?;
        execute(&journal_path(), &pairs, &fsutil::rename_patient)?;
        let to = pairs.last().map(|(_, to)| to.clone()).ok_or("This meeting has no file.")?;
        if let Err(error) = rename_links(from, &to) {
            tracing::warn!(%error, "the pictures of a moved meeting do not show in its file");
        }
        record(&[(from.to_path_buf(), to.clone())]);
        if let Place::Folder(id) = &left {
            chat::end_sessions(id);
            sweep(from.parent().unwrap_or(&root), &root);
        }
        links.write(from, &to);
        crate::summaries::notes_draft_moved(&notes, from, &to);
        Ok::<_, String>(to)
    })?;
    Ok(to)
}

/// Core writes a new file under a random hidden name and then renames it. A crash in between
/// leaves a full copy of a meeting, and its name does not say of which one. So when a meeting
/// leaves a folder, such copies leave too. In the meetings folder itself no account can read
/// them. A file from the last minute can belong to a save that runs now.
fn sweep(dir: &Path, root: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > 60);
        if name.starts_with(".minutes-artifact-") && name.ends_with(".tmp") && old && !root.join(&name).exists() {
            if let Err(error) = fsutil::rename_patient(&entry.path(), &root.join(&name)) {
                tracing::warn!(%error, "a leftover copy stays in a folder that a meeting left");
            }
        }
    }
}

// ---------------------------------------------------------------- folders as a whole

/// The meeting files of a folder, at any depth.
fn meetings_in(dir: &Path) -> Vec<PathBuf> {
    folders::files_below(dir).into_iter().filter(|f| library::is_meeting_file(f)).collect()
}

/// Remove the directories below `dir`, and `dir`, that have nothing in them.
fn remove_empty(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            remove_empty(&entry.path());
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// Stop every summary and answer that uses this folder. Each summary starts again by itself
/// and looks up the folder and its account then.
fn quiet(id: &str, dir: &Path) -> Result<(), String> {
    chat::stop_folder(id)?;
    for file in meetings_in(dir) {
        claude_job::stop_for_move(&file)?;
    }
    Ok(())
}

pub fn rename_folder(id: &str, name: &str) -> Result<(), String> {
    let _gate = gate();
    let store = folders::load();
    if store.folder(id)?.name == name.trim() {
        return Ok(());
    }
    let dir = store.dir(&library::output_dir(), &Place::Folder(id.into()))?;
    quiet(id, &dir)?;
    let files = meetings_in(&dir);
    let jobs = Jobs::read();
    if files.iter().any(|f| jobs.in_work(f).is_some()) {
        return Err(concat!(app_name!(), " is still finishing a meeting in this folder. Try again when it's done.").into());
    }
    let links: Vec<Links> = files.iter().map(|f| Links::read(&jobs, f)).collect();
    let (from, to) = folders::rename_dir(id, name)?;
    let steps: Vec<(PathBuf, PathBuf)> = files.iter().map(|f| (f.clone(), to.join(f.strip_prefix(&from).unwrap_or(f)))).collect();
    record(&steps);
    for (links, (old, new)) in links.into_iter().zip(&steps) {
        links.write(old, new);
        crate::summaries::notes_draft_moved(&crate::summaries::lock_notes(), old, new);
        events::emit("meeting-moved", serde_json::json!({ "from": old.display().to_string(), "to": new.display().to_string(), "folder": id }));
    }
    events::refresh_tray();
    Ok(())
}

/// Delete a folder. Its meetings go to Not sorted, never to the Trash. One that cannot move
/// stays where it is: its directory is then one that Margin does not know, and that is Not
/// sorted too. A directory with anything left in it stays.
pub fn delete_folder(id: &str) -> Result<Report, String> {
    let store = folders::load();
    let dir = store.dir(&library::output_dir(), &Place::Folder(id.into()))?;
    let files: Vec<String> = meetings_in(&dir).iter().map(|f| f.display().to_string()).collect();
    let report = move_meetings(&files, &Target::To(Place::NotSorted))?;
    let _ = chat::clear(chat::About::Folder(id));
    folders::forget(id)?;
    remove_empty(&dir);
    Ok(report)
}

/// The account of a folder changed: nothing that started with the old one goes on.
pub fn set_claude(id: &str, choice: Option<folders::ClaudeChoice>) -> Result<(), String> {
    let _gate = gate();
    let dir = folders::load().dir(&library::output_dir(), &Place::Folder(id.into()))?;
    // No run with the old account goes on. One that cannot be stopped refuses the change.
    quiet(id, &dir)?;
    folders::set_claude(id, choice)
}

/// Undo: each meeting goes back to the place that the report names.
pub fn undo(moved: &[Moved]) -> Result<Report, String> {
    move_all(moved.iter().map(|m| (m.path.as_str(), Target::To(Place::from_id(&m.from)))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: [&str; 7] = [
        "2026-11-10-sync.md",
        "2026-11-10-sync.wav",
        "2026-11-10-sync.voice.wav",
        "2026-11-10-sync.system.wav",
        ".2026-11-10-sync.embeddings",
        ".2026-11-10-sync.md.pre-resummarize.1784000001.bak",
        ".2026-11-10-sync.md.margin-tmp-4242-7",
    ];

    const SCREENS: &str = "2026-11-10-sync.screens";
    /// The files and the folder with the pictures.
    const ITEMS: usize = FILES.len() + 1;

    struct Rig {
        base: PathBuf,
        root: PathBuf,
        dest: PathBuf,
        journal: PathBuf,
    }

    impl Rig {
        fn new(name: &str) -> Rig {
            let base = std::env::temp_dir().join(format!("margin-moves-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let (root, dest) = (base.join("m"), base.join("m/Work"));
            std::fs::create_dir_all(&dest).unwrap();
            for f in FILES {
                std::fs::write(root.join(f), format!("bytes of {f}")).unwrap();
            }
            std::fs::write(root.join("2026-11-10-sync-2.md"), "another meeting").unwrap();
            std::fs::create_dir(root.join(SCREENS)).unwrap();
            std::fs::write(root.join(SCREENS).join("103215.png"), "a picture").unwrap();
            Rig { journal: base.join("move.json"), base, root, dest }
        }

        fn md(&self) -> PathBuf {
            self.root.join(FILES[0])
        }

        fn plan(&self) -> Vec<(PathBuf, PathBuf)> {
            plan(&library::meeting_files(&self.md()), &self.md(), &self.dest).unwrap()
        }

        /// Every file under the meetings folder with its bytes, and every folder.
        fn state(&self) -> BTreeMap<String, String> {
            fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, String>) {
                for path in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
                    let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                    if path.is_dir() {
                        walk(&path, root, out);
                        out.insert(format!("{name}/"), String::new());
                    } else {
                        out.insert(name, std::fs::read_to_string(&path).unwrap());
                    }
                }
            }
            let mut out = BTreeMap::new();
            walk(&self.root, &self.root, &mut out);
            out
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn real(a: &Path, b: &Path) -> io::Result<()> {
        std::fs::rename(a, b)
    }

    #[test]
    fn a_move_takes_every_file_of_the_meeting_and_nothing_else() {
        let rig = Rig::new("all");
        let pairs = rig.plan();
        assert_eq!(pairs.len(), ITEMS);
        assert_eq!(pairs.last().unwrap().0, rig.md(), "the meeting file goes last");
        execute(&rig.journal, &pairs, &real).unwrap();
        let after = rig.state();
        for f in FILES {
            assert_eq!(after.get(&format!("Work/{f}")), Some(&format!("bytes of {f}")));
            assert!(!after.contains_key(f));
        }
        assert_eq!(after.get(&format!("Work/{SCREENS}/103215.png")).map(String::as_str), Some("a picture"));
        assert!(!after.contains_key(&format!("{SCREENS}/")));
        assert_eq!(after.get("2026-11-10-sync-2.md").map(String::as_str), Some("another meeting"));
        assert!(!rig.journal.exists());
    }

    #[test]
    fn a_failure_at_any_file_leaves_everything_in_place() {
        for at in 0..ITEMS {
            let rig = Rig::new(&format!("fail-{at}"));
            let before = rig.state();
            let n = std::cell::Cell::new(0);
            let failing = |a: &Path, b: &Path| {
                n.set(n.get() + 1);
                if n.get() == at + 1 { Err(io::Error::other("in use")) } else { std::fs::rename(a, b) }
            };
            let error = execute(&rig.journal, &rig.plan(), &failing).unwrap_err();
            assert!(error.contains("Nothing was moved"), "{error}");
            assert_eq!(rig.state(), before, "failure at file {at}");
            assert!(!rig.journal.exists());
        }
    }

    #[test]
    fn a_name_that_is_in_use_gives_all_files_the_same_new_name() {
        let rig = Rig::new("clash");
        // Only the audio of another meeting is in the way.
        std::fs::write(rig.dest.join("2026-11-10-sync.wav"), "theirs").unwrap();
        execute(&rig.journal, &rig.plan(), &real).unwrap();
        let after = rig.state();
        assert_eq!(after["Work/2026-11-10-sync.wav"], "theirs");
        assert_eq!(after["Work/2026-11-10-sync-2.md"], format!("bytes of {}", FILES[0]));
        assert_eq!(after["Work/2026-11-10-sync-2.voice.wav"], format!("bytes of {}", FILES[2]));
        assert_eq!(after["Work/.2026-11-10-sync-2.embeddings"], format!("bytes of {}", FILES[4]));
        assert_eq!(after["Work/.2026-11-10-sync-2.md.pre-resummarize.1784000001.bak"], format!("bytes of {}", FILES[5]));
        // The files are found again under the new name.
        assert_eq!(library::meeting_files(&rig.dest.join("2026-11-10-sync-2.md")).len(), ITEMS);
    }

    #[test]
    fn a_file_that_appears_after_the_plan_is_not_replaced() {
        let rig = Rig::new("race");
        let pairs = rig.plan();
        std::fs::write(rig.dest.join(FILES[1]), "new from sync").unwrap();
        let before = rig.state();
        assert!(execute(&rig.journal, &pairs, &real).is_err());
        assert_eq!(rig.state(), before);
    }

    #[test]
    fn a_crash_in_the_middle_is_put_back_at_the_next_launch() {
        for moved in 0..=ITEMS {
            let rig = Rig::new(&format!("crash-{moved}"));
            let before = rig.state();
            let pairs = rig.plan();
            std::fs::write(&rig.journal, serde_json::to_vec(&pairs).unwrap()).unwrap();
            for (from, to) in &pairs {
                reserve(from, to).unwrap();
            }
            for (from, to) in &pairs[..moved] {
                std::fs::rename(from, to).unwrap();
            }
            recover_from(&rig.journal);
            assert_eq!(rig.state(), before, "crash after {moved} files");
            assert!(!rig.journal.exists());
        }
    }

    #[test]
    fn a_leftover_copy_with_no_name_leaves_the_folder_when_it_is_old() {
        let rig = Rig::new("sweep");
        let (old, new) = (".minutes-artifact-00ff.tmp", ".minutes-artifact-11ee.tmp");
        for name in [old, new] {
            std::fs::write(rig.dest.join(name), "a full copy").unwrap();
        }
        let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(rig.dest.join(old)).unwrap().set_modified(hour_ago).unwrap();
        sweep(&rig.dest, &rig.root);
        assert!(rig.root.join(old).exists() && !rig.dest.join(old).exists());
        assert!(rig.dest.join(new).exists(), "a save can still use it");
    }

    #[test]
    fn an_old_path_leads_to_the_last_place() {
        let mut map = Trail::new();
        extend(&mut map, "/m/a.md", "/m/Work/a.md");
        extend(&mut map, "/m/Work/a.md", "/m/Hidden/a.md");
        assert_eq!(map["/m/a.md"], "/m/Hidden/a.md");
        assert_eq!(map["/m/Work/a.md"], "/m/Hidden/a.md");
        // Back at the start: the path is a real one again.
        extend(&mut map, "/m/Hidden/a.md", "/m/a.md");
        assert!(!map.contains_key("/m/a.md"));
        assert_eq!(map["/m/Work/a.md"], "/m/a.md");
    }
}
