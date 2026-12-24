//! Turn a Note into a meeting with speakers (DECISIONS.md D108). A Note is core's memo type,
//! which has no speaker separation. The length of the recording made it a Note, so a short
//! talk between two people can be one by mistake.
//!
//! The job that made the Note runs again as a meeting. Core writes the same file again, so
//! links to it stay. Core's rewrite drops what it did not write itself. So the title and the
//! notes wait in the drafts that a normal job has, and a copy of the old file waits in
//! `drafts/<job>.before.md` until the meeting is ready. `after` takes the properties that
//! core does not know from that copy.

use crate::{library, paths, processing, summaries};
use minutes_core::jobs::{self, JobState};
use minutes_core::markdown::ContentType;
use minutes_core::pid::CaptureMode;
use std::path::{Path, PathBuf};

pub const KIND: &str = "memo";

fn before_path(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.before.md"))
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

/// The job is ready. Put back the properties that core does not know, and drop the copy.
pub fn after(job_id: &str, output: &Path) {
    let copy = before_path(job_id);
    let Ok(before) = std::fs::read_to_string(&copy) else { return };
    let restored = crate::fsutil::with_file_lock(output, || crate::frontmatter::restore_unknown_keys(output, &before));
    match restored {
        Ok(()) => drop(std::fs::remove_file(copy)),
        Err(error) => tracing::warn!(%error, job = %job_id, "properties of the note were not put back"),
    }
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
