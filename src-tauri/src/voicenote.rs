//! Turn a Note into a meeting with speakers (DECISIONS.md D108). A Note is core's memo type,
//! which has no speaker separation. The length of the recording made it a Note, so a short
//! talk between two people can be one by mistake.
//!
//! The Note is never touched. The meeting is a new job, with its own copy of the audio and its
//! own file, and it can fail or be deleted like any other meeting. The id of that job comes
//! from the id of the Note's job. So the record that core keeps is the link between the two,
//! and a second click finds the first job.

use crate::added::{self, First};
use crate::{library, processing};
use minutes_core::jobs::{self, JobState};
use minutes_core::pid::CaptureMode;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const KIND: &str = "memo";

const PREFIX: &str = "from-";

/// The meeting of the Note whose job is `note_job`: one that waits, runs, failed or is there.
/// None when nobody asked for one, when the user deleted it, or when it failed and has no
/// audio for a retry.
fn meeting_of(note_job: &str) -> Option<First> {
    let job = jobs::load_job(&format!("{PREFIX}{note_job}"))?;
    let hopeless = job.state == JobState::Failed && !Path::new(&job.audio_path).is_file();
    added::first(&job.id).filter(|_| !hopeless)
}

/// For the page of a Note.
pub fn meeting_from(note: &Path) -> Option<First> {
    meeting_of(&processing::job_for(note)?.id)
}

/// For the page of a meeting: the Note that it was made from, while that one is there.
pub fn note_of(meeting: &Path) -> Option<First> {
    let job = processing::job_for(meeting)?;
    added::first(job.id.strip_prefix(PREFIX)?).filter(|note| note.path.is_some())
}

/// Queue a new meeting from the audio of the Note at `path`, or find the one that is there.
pub fn to_meeting(path: &Path) -> Result<First, String> {
    // Two clicks are one job.
    static CLICK: Mutex<()> = Mutex::new(());
    let _one_at_a_time = CLICK.lock().unwrap_or_else(|e| e.into_inner());
    let note = library::read(path)?;
    if note.summary.kind != KIND {
        return Err("This is a meeting already.".into());
    }
    processing::ensure_not_processing(path)?;
    let of_note = processing::job_for(path).ok_or("Margin did not make this note on this computer, so it cannot make a meeting from it.")?;
    if let Some(first) = meeting_of(&of_note.id) {
        return Ok(first);
    }
    let audio = library::audio_path(path).map_err(|_| "The recording of this note is not there any more, so Margin cannot tell the speakers apart.")?;
    let id = format!("{PREFIX}{}", of_note.id);
    let failed = |e: std::io::Error| format!("Margin could not copy the recording of this note: {e}");
    let copy = copy_audio(&audio, &id).map_err(failed)?;
    let recorded_at = of_note.recording_started_at.unwrap_or(of_note.created_at);
    let new = added::job(&id, CaptureMode::Meeting, Some(&note.summary.title), &copy, recorded_at).map_err(|e| failed(e.into()))?;
    // A record that is there is of a meeting that the user deleted.
    let queued = match jobs::update_job_state(&id, |j| *j = new.clone()) {
        Ok(None) => jobs::write_job(&new),
        other => other.map(drop),
    };
    queued.map_err(failed)?;
    processing::spawn_worker();
    Ok(First { title: Some(note.summary.title), path: None, job_id: id })
}

/// A real copy, and not a link: core sets the mode of the file, and "Keep audio" counts from
/// its time, which is now.
fn copy_audio(audio: &Path, id: &str) -> std::io::Result<PathBuf> {
    let to = jobs::jobs_dir().join(id).with_extension(audio.extension().unwrap_or_default());
    let half = added::desk().dir.join(format!("{id}.copy"));
    std::fs::create_dir_all(jobs::jobs_dir())?;
    std::fs::create_dir_all(added::desk().dir)?;
    let copied = std::fs::copy(audio, &half)
        .and_then(|_| std::fs::File::options().write(true).open(&half)?.set_modified(std::time::SystemTime::now()))
        .and_then(|()| std::fs::rename(&half, &to));
    if copied.is_err() {
        let _ = std::fs::remove_file(&half);
    }
    copied.map(|()| to)
}
