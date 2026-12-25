//! The files of the user that core would write over (UPSTREAM-PATCHES.md #34). The worker
//! calls `guard` at each stage of a job, before core goes on.
//!
//! - Core gives a meeting a file name that is free, but it looks at the `.md` only. When a note
//!   was deleted in Obsidian and its sound file stayed, the next meeting with that name takes
//!   its audio there and writes over the old sound. So the old file gets a free name first.
//! - A job that runs again writes its meeting file again, and the user can have written in it.
//!   So a copy stays beside it, hidden, as core does for Summarize again. It goes to the Trash
//!   with the meeting (`library::meeting_files`).

use crate::{audiofile, fsutil};
use minutes_core::jobs::{JobState, ProcessingJob};
use std::path::{Path, PathBuf};

/// The copy of a meeting file from before a run that writes it again.
pub const BEFORE: &str = "before-retry";

pub fn guard(job: &ProcessingJob) -> std::io::Result<()> {
    let Some(meeting) = job.output_path.as_deref().map(Path::new).filter(|_| !job.state.is_terminal()) else { return Ok(()) };
    if job.state == JobState::Transcribing {
        return keep_text(meeting);
    }
    // The audio of the job itself is in the jobs folder until the job is complete.
    if Path::new(&job.audio_path).parent() == meeting.parent() {
        return Ok(());
    }
    let mut places: Vec<PathBuf> = minutes_core::capture::meeting_audio_artifact_paths(meeting);
    places.extend(audiofile::STORED.iter().map(|ext| meeting.with_extension(ext)));
    // Core writes the voices of this meeting itself, after the first of these stages.
    let voices = minutes_core::voice::meeting_embeddings_sidecar_path(meeting);
    places.retain(|p| p.exists() && (*p != voices || job.state == JobState::TranscriptOnly));
    places.sort();
    places.dedup();
    move_aside(meeting, &places)
}

fn keep_text(meeting: &Path) -> std::io::Result<()> {
    if !meeting.is_file() {
        return Ok(());
    }
    let name = meeting.file_name().unwrap_or_default().to_string_lossy();
    let copy = meeting.with_file_name(format!(".{name}.{BEFORE}.{}.bak", chrono::Local::now().timestamp_millis()));
    fsutil::write_atomic(&copy, &std::fs::read(meeting)?, Some(0o600))
}

/// "garden.wav" and "garden.voice.wav" become "garden (kept 1).wav" and
/// "garden (kept 1).voice.wav", so that the files of one recording stay together.
fn move_aside(meeting: &Path, files: &[PathBuf]) -> std::io::Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let stem = meeting.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let kept = |file: &Path, n: u32| {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        file.with_file_name(name.replacen(&stem, &format!("{stem} (kept {n})"), 1))
    };
    let n = (1..).find(|n| files.iter().all(|f| !kept(f, *n).exists())).unwrap_or(1);
    for file in files {
        fsutil::rename_to_free(file, &kept(file, n))?;
        tracing::info!("a sound file with the name of a new meeting got another name");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(meeting: &Path, state: &str) -> ProcessingJob {
        serde_json::from_value(serde_json::json!({
            "id": "j", "mode": "meeting", "content_type": "meeting", "title": null, "audio_path": "/jobs/j.wav",
            "output_path": meeting, "state": state, "created_at": "2026-12-24T10:00:00Z"
        }))
        .unwrap()
    }

    #[test]
    fn a_sound_file_that_is_there_gets_a_free_name_with_its_stems() {
        let dir = audiofile::tests::temp_dir("no-overwrite");
        let write = |name: &str| std::fs::write(dir.join(name), name).unwrap();
        for name in ["garden.md", "garden.wav", "garden.voice.wav", "garden.mov", "garden.m4a", ".garden.embeddings", "garden (kept 1).wav", "garden-2.wav"] {
            write(name);
        }
        guard(&job(&dir.join("garden.md"), "transcript-only")).unwrap();
        for (now, was) in [("garden (kept 2).wav", "garden.wav"), ("garden (kept 2).voice.wav", "garden.voice.wav"), ("garden (kept 2).mov", "garden.mov"), ("garden (kept 2).m4a", "garden.m4a"),
            (".garden (kept 2).embeddings", ".garden.embeddings"), ("garden (kept 1).wav", "garden (kept 1).wav"), ("garden-2.wav", "garden-2.wav"), ("garden.md", "garden.md")] {
            assert_eq!(std::fs::read_to_string(dir.join(now)).unwrap(), was);
        }
        assert!(!dir.join("garden.wav").exists());
        // Core writes the voices of this meeting now. A later stage leaves them.
        write(".garden.embeddings");
        write("garden.wav");
        guard(&job(&dir.join("garden.md"), "saving")).unwrap();
        assert!(dir.join(".garden.embeddings").exists() && !dir.join("garden.wav").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_run_that_writes_a_meeting_again_leaves_a_copy_that_goes_with_it() {
        let dir = audiofile::tests::temp_dir("no-overwrite-text");
        let meeting = dir.join("garden.md");
        std::fs::write(&meeting, "by hand").unwrap();
        guard(&job(&meeting, "transcribing")).unwrap();
        std::fs::write(&meeting, "new").unwrap();
        let copy = crate::library::meeting_files(&meeting).into_iter().find(|p| *p != meeting).unwrap();
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "by hand");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
