//! What the start page says at its top until the person did something about it (D134).
//!
//! - The meetings folder is gone. Margin makes no new, empty one in its place, because then the
//!   app looks as if all meetings are lost. Only a recording needs a folder at once.
//! - There is audio that no meeting was made from: a crash, or a full disk at Stop.
//! - The Claude account of a folder counts for one place on the disk (wall.rs). After a change
//!   of the meetings folder, the person must choose it again.
//!
//! Most of it is looked up each time. `state/home-notes.json` keeps what the disk does not show.

use crate::appname::APP_NAME;
use crate::{corecfg, folders, library, paths, recorder, records};
use minutes_core::pid;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Serialize)]
pub struct HomeNotes {
    /// The meetings folder that is not there.
    folder_gone: Option<String>,
    /// The meetings folder that Margin made again for a recording.
    folder_made: Option<String>,
    audio: Vec<KeptAudio>,
    /// The folders whose Claude account must be chosen again.
    accounts: Vec<Again>,
    /// The notes of a recording that a crash ended.
    draft: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct KeptAudio {
    path: String,
    /// False for audio that is still where the recorder writes. The next start moves it.
    dismiss: bool,
}

#[derive(Debug, Serialize)]
pub struct Again {
    id: String,
    name: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    folder_made: Option<String>,
    audio: Vec<String>,
}

fn file() -> PathBuf {
    paths::state_dir().join("home-notes.json")
}

fn load() -> Kept {
    std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn change(edit: impl FnOnce(&mut Kept)) {
    let mut kept = load();
    edit(&mut kept);
    let saved = serde_json::to_vec(&kept).map_err(|e| e.to_string()).and_then(|json| crate::fsutil::write_atomic(&file(), &json, Some(0o600)).map_err(|e| e.to_string()));
    if let Err(error) = saved {
        tracing::warn!(%error, "could not keep a note for the start page");
    }
}

/// The folder was there, and it is not now. The standard folder is made with the first
/// recording, so it counts as gone only when a meeting was in it.
pub fn is_gone(dir: &Path) -> bool {
    let had_a_meeting = || records::finished().jobs.iter().any(|j| j.output_path.as_deref().is_some_and(|out| Path::new(out).starts_with(dir)));
    !dir.is_dir() && (dir != paths::default_output_dir() || had_a_meeting())
}

pub fn made_again(dir: &Path) {
    change(|kept| kept.folder_made = Some(dir.display().to_string()));
}

/// No meeting was made from this audio.
pub fn keep_audio(path: &Path) {
    let path = path.display().to_string();
    change(|kept| {
        if !kept.audio.contains(&path) {
            kept.audio.push(path);
        }
    });
}

pub fn view() -> HomeNotes {
    let (kept, dir) = (load(), library::output_dir());
    let gone = is_gone(&dir);
    let recording = recorder::recorder().is_recording() || matches!(pid::check_recording(), Ok(Some(_)));
    let waiting = Some(pid::current_wav_path()).filter(|wav| !recording && recorder::has_sound(wav));
    let mut audio: Vec<KeptAudio> = waiting.into_iter().map(|p| KeptAudio { path: p.display().to_string(), dismiss: false }).collect();
    audio.extend(kept.audio.into_iter().rev().filter(|p| Path::new(p).is_file()).map(|path| KeptAudio { path, dismiss: true }));
    let shown = dir.display().to_string();
    HomeNotes {
        folder_made: kept.folder_made.filter(|made| !gone && *made == shown),
        folder_gone: gone.then_some(shown),
        audio,
        accounts: if gone { vec![] } else { folders::moved_accounts(&dir).into_iter().map(|(id, name)| Again { id, name }).collect() },
        draft: if recording { None } else { recorder::orphaned_draft() },
    }
}

/// `path` is an audio file, or None for the message about the folder.
pub fn dismiss(path: Option<&str>) {
    change(|kept| match path {
        Some(path) => kept.audio.retain(|p| p != path),
        None => kept.folder_made = None,
    });
}

/// Make a meeting from audio that the start page shows. The audio file stays where it is.
pub fn make_meeting(path: &str) -> Result<crate::added::First, String> {
    use crate::added::{First, Outcome};
    if recorder::recorder().is_recording() {
        return Err("Stop the recording first.".into());
    }
    if !view().audio.iter().any(|a| a.path == path) {
        return Err("This audio is not there any more.".into());
    }
    let mut from = PathBuf::from(path);
    if from == pid::current_wav_path() {
        from = match recorder::recover_leftover_capture(&corecfg::load()) {
            Ok(moved) => moved.ok_or("This audio is not there any more.")?,
            Err(still) => return Err(format!("{APP_NAME} can't move the audio out of {}. Make some space on the disk, then try again.", still.parent().unwrap_or(&still).display())),
        };
    }
    let made = match crate::added::add_all(std::slice::from_ref(&from)).pop() {
        Some(Outcome::Added { job_id, .. }) => First { title: None, path: None, job_id },
        Some(Outcome::Duplicate { first: Some(first), .. }) => first,
        Some(Outcome::Refused { name, reason } | Outcome::NotNow { name, reason }) => return Err(format!("“{name}” {reason}")),
        _ => return Err(concat!(app_name!(), " could not make a meeting from this audio.").into()),
    };
    crate::capturelog::give_to_job(&from, &made.job_id);
    dismiss(from.to_str());
    Ok(made)
}
