//! Turn a Note into a meeting with speakers (DECISIONS.md D108). A Note is core's memo type,
//! which has no speaker separation. The length of the recording made it a Note, so a short
//! talk between two people can be one by mistake.
//!
//! The job that made the Note runs again as a meeting. Core writes the same file again, so
//! links to it stay. Core's rewrite drops what it did not write itself. So the title and the
//! notes wait in the drafts that a normal job has, and a copy of the old file waits in
//! `drafts/<job>.before.md` until the meeting is ready. `after` takes the properties and the
//! sections that core does not know from that copy. The copy then goes to the Trash, because
//! the user can also have changed the text of a section that core writes again.
//!
//! When the new run finds no speech, the Note was the better file. It comes back as it was.

use crate::{added, keepaudio, library, paths, processing, summaries, trashcan};
use minutes_core::jobs::{self, JobState};
use minutes_core::markdown::ContentType;
use minutes_core::pid::CaptureMode;
use std::path::{Path, PathBuf};

pub const KIND: &str = "memo";

fn before_path(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.before.md"))
}

/// The end of the last failed run whose file got the user's text back.
fn done_path(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.before.done"))
}

/// Queue the recording of the Note at `path` again, as a meeting. Returns the job id.
pub fn to_meeting(path: &Path) -> Result<String, String> {
    let note = library::read(path)?;
    if note.summary.kind != KIND {
        return Err("This is a meeting already.".into());
    }
    processing::ensure_not_processing(path)?;
    if summaries::is_running(&path.display().to_string()) {
        return Err("Margin is writing the summary of this note. Try again when it is done.".into());
    }
    let job = processing::job_for(path).ok_or("Margin did not make this note on this computer, so it cannot make it again.")?;
    let audio = library::audio_path(path).map_err(|_| "The recording of this note is not there any more, so Margin cannot tell the speakers apart.")?;
    // Held until the job is in the queue, so that "Keep audio" sees that the audio is needed.
    let _no_cleanup = keepaudio::gate();
    let original = std::fs::read(path).map_err(|e| e.to_string())?;
    crate::fsutil::write_atomic(&before_path(&job.id), &original, Some(0o600)).map_err(|e| e.to_string())?;
    // The job first, then the drafts. While the job is complete, the job watcher takes a new
    // draft for an old one: it finds the notes in the file already, and drops the draft. The
    // job has the notes too, so a crash between the two steps does not lose them.
    let queued = jobs::update_job_state(&job.id, |j| as_meeting(j, &audio, &note.notes)).map_err(|e| e.to_string())?;
    if queued.is_none() {
        return Err("Margin cannot find the job of this note.".into());
    }
    processing::save_draft(&job.id, &note.notes);
    processing::save_title(&job.id, &note.summary.title);
    processing::spawn_worker();
    Ok(job.id)
}

fn as_meeting(job: &mut jobs::ProcessingJob, audio: &Path, notes: &str) {
    // One line for each note, as Stop sends them. Core writes a bullet for each, and
    // `processing::restore_notes` then puts the exact text back.
    let lines: Vec<&str> = notes.lines().map(|l| l.trim().trim_start_matches(['-', '*', '•']).trim()).filter(|l| !l.is_empty()).collect();
    job.user_notes = (!lines.is_empty()).then(|| lines.join("\n"));
    job.mode = CaptureMode::Meeting;
    job.content_type = ContentType::Meeting;
    job.audio_path = audio.display().to_string();
    job.state = JobState::Queued;
    job.stage = JobState::Queued.default_stage();
    (job.started_at, job.finished_at, job.notice_dismissed_at) = (None, None, None);
    (job.error, job.owner_pid, job.retry_count) = (None, None, 0);
}

/// The job ended, and `output` is what core wrote. True when the Note came back in place of a
/// meeting with no speech. Then there is no new meeting to show.
pub fn after(job_id: &str, output: &Path) -> bool {
    let copy = before_path(job_id);
    let Ok(before) = std::fs::read_to_string(&copy) else { return false };
    let no_speech = library::read(output).is_ok_and(|m| m.summary.status.as_deref() == Some("no-speech"));
    let done = if no_speech { bring_back(job_id, output, &before) } else { put_back(output, &before).and_then(|()| put_away(&copy, output)) };
    if let Err(error) = done {
        // The copy stays, and the next launch tries again.
        tracing::warn!(%error, job = %job_id, "the text of the note was not put back");
        return false;
    }
    let _ = std::fs::remove_file(done_path(job_id));
    if no_speech {
        let _ = std::fs::remove_file(copy);
        added::tell("The Note stays a Note", "Margin found no speech when it made this Note again as a meeting, so the Note is as it was.");
    }
    no_speech
}

/// The job failed, perhaps after core wrote the file. The user's text goes back now, and the
/// copy stays for a retry, which writes the file again. Once for each run: the job watcher
/// calls this at each launch, and a section that the user deletes later must stay deleted.
pub fn after_failure(job_id: &str, output: &Path) {
    let Ok(before) = std::fs::read_to_string(before_path(job_id)) else { return };
    let run = jobs::load_job(job_id).and_then(|j| j.finished_at).map(|t| t.to_rfc3339()).unwrap_or_default();
    let done = done_path(job_id);
    if std::fs::read_to_string(&done).is_ok_and(|last| last == run) {
        return;
    }
    let put = put_back(output, &before).and_then(|()| crate::fsutil::write_atomic(&done, run.as_bytes(), Some(0o600)).map_err(|e| e.to_string()));
    if let Err(error) = put {
        tracing::warn!(%error, job = %job_id, "the text of the note was not put back");
    }
}

/// The properties and the sections that core does not know.
fn put_back(output: &Path, before: &str) -> Result<(), String> {
    crate::fsutil::with_file_lock(output, || {
        crate::frontmatter::restore_unknown_keys(output, before)?;
        let written = std::fs::read_to_string(output).map_err(|e| e.to_string())?;
        let whole = library::with_own_sections(before, &written);
        if whole == written {
            return Ok(());
        }
        crate::fsutil::write_atomic(output, whole.as_bytes(), None).map_err(|e| e.to_string())
    })
}

/// The Note as it was, with the notes that the user typed in the meantime.
fn bring_back(job_id: &str, output: &Path, before: &str) -> Result<(), String> {
    let notes = library::notes_section(output).unwrap_or_default();
    crate::fsutil::with_file_lock(output, || crate::fsutil::write_atomic(output, before.as_bytes(), None)).map_err(|e| e.to_string())?;
    if !notes.trim().is_empty() && library::notes_section(output).unwrap_or_default().trim() != notes.trim() {
        library::replace_notes(output, &notes)?;
    }
    let title = library::read(output).ok().map(|m| m.summary.title);
    jobs::update_job_state(job_id, |j| {
        (j.mode, j.content_type) = (CaptureMode::QuickThought, ContentType::Memo);
        (j.state, j.stage, j.error) = (JobState::Complete, None, None);
        j.title = title.or(j.title.take());
    })
    .map(drop)
    .map_err(|e| e.to_string())
}

/// Move the old file to the Trash, under a name that says what it is.
fn put_away(copy: &Path, output: &Path) -> Result<(), String> {
    let stem = output.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let named = copy.with_file_name(format!("{stem} (the Note before it became a meeting).md"));
    std::fs::rename(copy, &named).map_err(|e| e.to_string())?;
    trashcan::put_quietly(&named).inspect_err(|_| drop(std::fs::rename(&named, copy)))
}

/// Reset deletes the drafts. Each old file goes to the Trash first.
pub fn put_copies_away() -> Result<(), String> {
    for entry in std::fs::read_dir(paths::drafts_dir()).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().ends_with(".before.md") {
            trashcan::put_quietly(&entry.path()).map_err(|e| format!("Couldn't move the old file of a Note to the Trash: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_job_runs_again_as_a_meeting() {
        let mut job: jobs::ProcessingJob = serde_json::from_value(serde_json::json!({
            "id": "j", "mode": "quick-thought", "content_type": "memo", "title": "Garden", "audio_path": "/old.m4a", "output_path": "/m/memos/garden.md",
            "state": "complete", "created_at": "2026-12-24T10:00:00Z", "started_at": "2026-12-24T10:00:00Z", "finished_at": "2026-12-24T10:01:00Z",
            "recording_started_at": "2026-12-20T09:00:00Z", "retry_count": 2, "error": "x"
        }))
        .unwrap();
        as_meeting(&mut job, Path::new("/m/memos/garden.m4a"), "- Ask Maya\n\n  about the seeds\n");
        // Core writes these as "- Ask Maya" and "- about the seeds", which restore_notes knows.
        assert_eq!(job.user_notes.as_deref(), Some("Ask Maya\nabout the seeds"));
        assert_eq!((job.mode, job.content_type, job.state), (CaptureMode::Meeting, ContentType::Meeting, JobState::Queued));
        assert_eq!(job.output_path.as_deref(), Some("/m/memos/garden.md"), "core writes the same file");
        assert_eq!(job.audio_path, "/m/memos/garden.m4a");
        assert!(job.recording_started_at.is_some() && job.finished_at.is_none() && job.error.is_none());
    }
}
