//! Reset: wipe Margin's settings and state, optionally its meetings, models and saved
//! voices, then run onboarding again. It never touches the upstream Minutes app's
//! `~/.config/minutes` or `~/.minutes` (apart from the shared voices.db, and only when
//! asked).
//!
//! Meetings are moved to the Trash, never unlinked. Only files Margin recognises as meetings
//! are moved, so a meetings folder that is also an Obsidian vault keeps its other notes.

use crate::{library, paths, processing, recorder::Recorder, speakers};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Debug, Clone, Deserialize)]
pub struct ResetOptions {
    pub delete_meetings: bool,
    pub delete_models: bool,
    pub forget_voices: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResetPreview {
    pub output_dir: String,
    pub meeting_count: usize,
    pub models_bytes: u64,
    pub voice_count: usize,
    /// The folders, which lose their Claude accounts and rules.
    pub folder_count: usize,
    pub upstream_app_installed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResetReport {
    pub meetings_trashed: usize,
    pub models_deleted: bool,
    pub voices_forgotten: usize,
    /// What the user must do, when the Keychain kept a calendar link.
    pub calendars_left: Option<&'static str>,
}

pub fn preview() -> ResetPreview {
    ResetPreview {
        output_dir: library::output_dir().display().to_string(),
        meeting_count: library::list().len(),
        models_bytes: dir_size(&paths::models_dir()),
        voice_count: speakers::list_voices().len(),
        folder_count: crate::folders::load().folders.len(),
        upstream_app_installed: PathBuf::from("/Applications/Minutes.app").exists(),
    }
}

pub fn run(recorder: &Recorder, opts: &ResetOptions) -> Result<ResetReport, String> {
    if recorder.is_recording() {
        return Err("Stop the recording before resetting.".into());
    }
    // No recording can be added while the state goes away.
    let _no_adding = crate::added::hold_all();
    if minutes_core::jobs::worker_active() || !minutes_core::jobs::active_jobs().is_empty() {
        return Err("A meeting is still being processed. Try again when it finishes.".into());
    }
    let mut report = ResetReport { meetings_trashed: 0, models_deleted: false, voices_forgotten: 0, calendars_left: None };
    let cfg = crate::corecfg::load();
    let root = cfg.output_dir.clone();

    // Audio of failed jobs, or a capture left by a crash, lives in state/. It is meeting
    // audio, so it follows the "keep my meetings" choice instead of being wiped with state.
    let interrupted = match crate::recorder::recover_leftover_capture(&cfg) {
        Ok(moved) => moved,
        Err(_) if opts.delete_meetings => None,
        Err(still) => return Err(format!("Couldn't save the audio of an interrupted recording. It is in {}. Make some space on the disk, then try again.", still.parent().unwrap_or(&still).display())),
    };
    let orphaned_audio = job_audio();
    if !opts.delete_meetings {
        // Notes typed while a summary ran go into their meetings.
        crate::summaries::recover_notes_drafts();
        let dir = root.join("failed-captures");
        let failed = |e: std::io::Error| format!("Couldn't save unprocessed audio and its notes: {e}");
        let mut saved = Vec::new();
        for src in &orphaned_audio {
            std::fs::create_dir_all(&dir).map_err(failed)?;
            let dest = free_name(&dir, &src.file_name().unwrap_or_default().to_string_lossy());
            if std::fs::rename(src, &dest).is_err() {
                std::fs::copy(src, &dest).map_err(failed)?;
            }
            saved.push((src.clone(), dest));
        }
        save_typed(&dir, &saved, interrupted.as_deref()).map_err(failed)?;
        keep_pictures(&paths::drafts_dir(), &dir).map_err(failed)?;
    }

    if opts.delete_meetings {
        let mut items: Vec<PathBuf> = Vec::new();
        let add_meeting = |md: PathBuf, items: &mut Vec<PathBuf>| items.extend(library::files_to_trash(&md));
        for meeting in library::list() {
            add_meeting(PathBuf::from(&meeting.path), &mut items);
            report.meetings_trashed += 1;
        }
        // archive/ may be the user's own folder (a vault root): only take meeting files.
        for md in library::meeting_files_in(&root.join("archive")) {
            add_meeting(md, &mut items);
        }
        for ext in crate::audiofile::STORED {
            items.extend(files_with_ext(&root.join("failed-captures"), ext));
        }
        items.extend(saved_by_a_reset(&root.join("failed-captures")));
        items.extend(orphaned_audio.iter().cloned());
        items.sort();
        items.dedup();
        if !items.is_empty() {
            crate::trashcan::put(&items).map_err(|e| format!("Couldn't move meetings to the Trash: {e}"))?;
        }
    }

    if opts.forget_voices {
        for v in speakers::list_voices() {
            if speakers::forget_voice(&v.slug).is_ok() {
                report.voices_forgotten += 1;
            }
        }
    }

    // Chats live in state/chat. Stop any answer in progress so it isn't saved afterwards.
    crate::chat::forget_all();

    // The folders come before state/. Their file and the marker in state/ say that the wall is
    // on, and one of them can be missing. The marker stays in place while meetings can be left,
    // so a crash in a Reset opens nothing (D107).
    crate::folders::reset(!opts.delete_meetings);

    // The calendar links in the Keychain, the events and the settings of the calendars (D118).
    report.calendars_left = crate::calendar::settings::reset();

    // State: everything under state/, except models unless asked. Lock files stay: a
    // process can hold one now, and a new file with that name would be another lock.
    let state = paths::state_dir();
    if let Ok(entries) = std::fs::read_dir(&state) {
        for entry in entries.flatten() {
            if entry.file_name() == "models" && !opts.delete_models {
                continue;
            }
            // `folders::reset` decided about it.
            if entry.path() == crate::folders::marker_path() {
                continue;
            }
            if crate::addedlist::LOCK == entry.file_name() || crate::modellock::FILES.iter().any(|f| *f == entry.file_name()) {
                continue;
            }
            let p = entry.path();
            let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        }
    }
    report.models_deleted = opts.delete_models;

    // "Open at login" is a setting too.
    let _ = crate::extras::set_open_at_login(false);
    for file in [paths::config_path(), paths::prefs_path()] {
        let _ = std::fs::remove_file(file);
    }
    let _ = std::fs::remove_dir_all(paths::drafts_dir());
    paths::ensure_dirs();
    crate::events::refresh_tray();
    // With no config, the windows go back to core's default: hidden from screen sharing.
    crate::events::emit(crate::events::SCREEN_SHARE_REFRESH, true);
    // The text size of the window is a preference too (D126).
    crate::events::emit("app-prefs", crate::prefs::load().app());
    Ok(report)
}

/// A Reset before this one can have left a file with the same name.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    (1..).map(|n| dir.join(if n == 1 { name.to_string() } else { format!("{n} {name}") })).find(|p| !p.exists()).unwrap_or_else(|| dir.join(name))
}

/// The drafts of the jobs that made no meeting, as one Markdown file beside the audio of each:
/// the title, the typed notes and the live transcript. `saved` is where the audio was and where
/// it is now, and `interrupted` the audio of a recording that a crash ended.
fn save_typed(dir: &Path, saved: &[(PathBuf, PathBuf)], interrupted: Option<&Path>) -> std::io::Result<()> {
    let mut texts: Vec<(String, String)> = Vec::new();
    for id in processing::jobs_with_drafts() {
        let Some(text) = processing::draft_as_text(&id) else { continue };
        let own = |src: &Path| src.file_stem().is_some_and(|stem| stem.to_string_lossy() == id);
        let stem = saved.iter().find(|(src, _)| own(src)).and_then(|(_, dest)| dest.file_stem()).map(|s| s.to_string_lossy().into_owned());
        texts.push((stem.unwrap_or(id), text));
    }
    if let Some(notes) = crate::recorder::orphaned_draft() {
        let stem = interrupted.and_then(Path::file_stem).map(|s| s.to_string_lossy().into_owned());
        texts.push((stem.unwrap_or_else(|| "interrupted recording".into()), format!("# Interrupted recording\n\n## Notes\n\n{}\n", notes.trim())));
    }
    for (stem, text) in texts {
        std::fs::create_dir_all(dir)?;
        crate::fsutil::write_atomic(&free_name(dir, &format!("{stem}.md")), text.as_bytes(), Some(0o600))?;
    }
    Ok(())
}

/// The pictures of a recording that made no meeting go beside its audio: state/ is wiped next.
fn keep_pictures(drafts: &Path, dir: &Path) -> std::io::Result<()> {
    let Ok(entries) = std::fs::read_dir(drafts) else { return Ok(()) };
    for folder in entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !name.starts_with(crate::capturelog::WAITING) || std::fs::read_dir(&folder)?.next().is_none() {
            continue;
        }
        std::fs::create_dir_all(dir)?;
        let dest = free_name(dir, &name);
        if std::fs::rename(&folder, &dest).is_err() {
            std::fs::create_dir_all(&dest)?;
            for file in std::fs::read_dir(&folder)? {
                let file = file?;
                std::fs::copy(file.path(), dest.join(file.file_name()))?;
            }
        }
    }
    Ok(())
}

/// What an earlier Reset that kept the meetings put beside the audio: the pictures and the
/// typed notes. Only names that Margin makes count, because another file there is the user's own.
fn saved_by_a_reset(dir: &Path) -> Vec<PathBuf> {
    // The start of the recording (recorder.rs).
    static PICTURES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:\d+ )*screens-\d{8}-\d{6}$").unwrap());
    // The id of a job in core, the audio of a recording that a crash ended, or that recording
    // with no audio (`save_typed`). `free_name` puts the numbers before them.
    static NOTES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:\d+ )*(?:job-\d+-\d+-\d+|\d{4}-\d{2}-\d{2}-\d{6}-interrupted(?:\.voice|\.system)?|interrupted recording)\.md$").unwrap());
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let own = |entry: &std::fs::DirEntry| {
        let (path, name) = (entry.path(), entry.file_name());
        let name = name.to_string_lossy();
        (PICTURES.is_match(&name) && path.is_dir()) || (NOTES.is_match(&name) && std::fs::read_to_string(&path).is_ok_and(|text| text.starts_with("# ")))
    };
    entries.flatten().filter(own).map(|e| e.path()).collect()
}

/// Audio files under state/jobs (recursively): captures whose processing failed.
fn job_audio() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![minutes_core::jobs::jobs_dir()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| crate::audiofile::STORED.iter().any(|ext| x == *ext)) {
                out.push(p);
            }
        }
    }
    out
}

fn files_with_ext(dir: &std::path::Path, ext: &str) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|it| it.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x == ext)).collect())
        .unwrap_or_default()
}

fn dir_size(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_that_wait_for_a_meeting_outlive_a_reset_that_keeps_meetings() {
        let base = std::env::temp_dir().join(format!("margin-reset-pictures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (drafts, kept) = (base.join("drafts"), base.join("kept"));
        let folder = drafts.join(format!("{}1", crate::capturelog::WAITING));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("103215.png"), b"image").unwrap();
        keep_pictures(&drafts, &kept).unwrap();
        assert!(kept.join(folder.file_name().unwrap()).join("103215.png").is_file());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_reset_knows_what_an_earlier_one_kept_from_a_note_of_the_user() {
        let dir = std::env::temp_dir().join(format!("margin-reset-saved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["screens-20261228-101500", "2 screens-20261228-101500", "screens-for-the-deck", "screens-1"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        let saved = "# Plan\n\n## Notes\n\n- typed\n";
        let job = "job-20261228101500123-4711-0";
        let mine = [format!("{job}.md"), format!("2 {job}.md"), "2026-12-28-101500-interrupted.md".into(), "2026-12-28-101500-interrupted.voice.md".into(), "interrupted recording.md".into()];
        let of_the_user = ["ideas.md", "call.md", "job-search.md", "why I was interrupted.md", "job-20261228101500123-4711-0 copy.md"];
        for file in mine.iter().map(String::as_str).chain(of_the_user) {
            std::fs::write(dir.join(file), saved).unwrap();
        }
        std::fs::write(dir.join("call.wav"), "audio").unwrap();
        std::fs::write(dir.join("job-20261228101500123-4711-1.md"), "my own text").unwrap();
        let mut found: Vec<_> = saved_by_a_reset(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        found.sort();
        let mut expected = [&mine[..], &["screens-20261228-101500".into(), "2 screens-20261228-101500".into()]].concat();
        expected.sort();
        assert_eq!(found, expected);
        let _ = std::fs::remove_dir_all(dir);
    }
}
