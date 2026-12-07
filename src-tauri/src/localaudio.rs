//! Keep meeting audio on this Mac when the meetings folder syncs (D113).
//!
//! Core writes the audio beside the meeting file: `<meeting>.wav` (or `.mov`) and its voice
//! and system stems. When the meetings folder is a Google Drive or iCloud folder, every
//! recording goes to the cloud too, at about 100 MB an hour. With *Keep audio on this Mac*
//! on, Margin moves those files to its own folder (`<Margin>/audio`, beside the state
//! folder) once the meeting is ready, and writes their new place into the meeting's
//! frontmatter as `local_audio`, so the transcript still leads to its recording. The
//! transcript stays in the meetings folder. *Keep audio* (`keep_audio_days`) applies to the
//! moved files too.
//!
//! The voice embeddings sidecar stays beside the meeting: "Remember this voice" reads it
//! there (speakers.rs), and it is a few KB.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The frontmatter key that points at the moved recording.
pub const KEY: &str = "local_audio";

pub fn local_dir() -> PathBuf {
    crate::paths::app_root().join("audio")
}

/// The audio files beside `meeting` that move: the recording and its stems, not the
/// embeddings sidecar.
fn movable(meeting: &Path) -> Vec<PathBuf> {
    let sidecar = minutes_core::voice::meeting_embeddings_sidecar_path(meeting);
    minutes_core::capture::meeting_audio_artifact_paths(meeting).into_iter().filter(|p| *p != sidecar).collect()
}

/// Where `file` (inside `output`) goes inside `local`: the same path relative to the folder,
/// so two meetings with the same name in different subfolders do not collide.
pub fn target(output: &Path, local: &Path, file: &Path) -> Option<PathBuf> {
    file.strip_prefix(output).ok().map(|rel| local.join(rel))
}

/// The meeting file that a local audio file belongs to. The inverse of `target`.
pub fn meeting_for(output: &Path, local: &Path, audio: &Path) -> Option<PathBuf> {
    let rel = audio.strip_prefix(local).ok()?;
    let stem = rel.file_name()?.to_str()?;
    // Stems are `<name>.voice.wav` and `<name>.system.wav` beside `<name>.wav`.
    let base = stem.split('.').next()?;
    Some(output.join(rel).with_file_name(format!("{base}.md")))
}

/// Moves a file, also across volumes. A copy keeps the change time, so *Keep audio*
/// counts from the recording, not from the move. The source goes only after the copy has
/// its full length on disk. A file already at `to` is never replaced: `rename` would
/// overwrite the recording of another meeting that had the same name before.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("{} is already there", to.display())));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let modified = std::fs::metadata(from)?.modified().ok();
    let copied = std::fs::copy(from, to)?;
    let file = std::fs::File::options().write(true).open(to)?;
    file.sync_all()?;
    if let Some(time) = modified {
        let _ = file.set_modified(time);
    }
    if copied != std::fs::metadata(from)?.len() {
        let _ = std::fs::remove_file(to);
        return Err(std::io::Error::other("the copy is shorter than the recording"));
    }
    std::fs::remove_file(from)
}

/// `content` with `local_audio: "<path>"` as the last frontmatter key, replacing an older
/// value. The path is written as a JSON string, which YAML reads as a double-quoted
/// scalar. None when the file has no frontmatter.
pub fn with_link(content: &str, audio: &Path) -> Option<String> {
    let eol = if content.starts_with("---\r\n") { "\r\n" } else { "\n" };
    let rest = content.strip_prefix(&format!("---{eol}"))?;
    let close = rest.find(&format!("{eol}---")).map(|i| i + eol.len()).or_else(|| rest.starts_with("---").then_some(0))?;
    let (fm, after) = rest.split_at(close);
    let prefix = format!("{KEY}:");
    let kept: String = fm.split_inclusive(eol).filter(|l| !l.starts_with(&prefix)).collect();
    let value = serde_json::to_string(&audio.display().to_string()).ok()?;
    Some(format!("---{eol}{kept}{KEY}: {value}{eol}{after}"))
}

/// The moved recording that the meeting's frontmatter points at, when it is a file inside
/// Margin's audio folder. A path anywhere else is ignored: a synced file must not lead
/// Margin to play or delete files outside its own folders.
pub fn linked(meeting: &Path) -> Option<PathBuf> {
    let content = std::fs::read_to_string(meeting).ok()?;
    linked_in(&content, &local_dir())
}

fn linked_in(content: &str, local: &Path) -> Option<PathBuf> {
    let (fm, _) = minutes_core::markdown::split_frontmatter(content);
    let value: serde_yaml::Value = serde_yaml::from_str(fm).ok()?;
    let path = PathBuf::from(value.get(KEY)?.as_str()?);
    let local = local.canonicalize().unwrap_or_else(|_| local.to_path_buf());
    let real = path.canonicalize().ok()?;
    (real.starts_with(&local) && real.is_file()).then_some(real)
}

/// The recording and its stems that exist.
fn files_of(audio: &Path) -> Vec<PathBuf> {
    let mut files = vec![audio.to_path_buf()];
    if let Some(stems) = minutes_core::capture::stem_paths_for(audio) {
        files.extend([stems.voice, stems.system].into_iter().filter(|p| p.is_file()));
    }
    files
}

/// Every meeting file under `output` that links a recording inside `local`, with that
/// recording.
fn links(output: &Path, local: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut files = Vec::new();
    walk(output, &mut files);
    files
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .filter_map(|meeting| {
            let audio = linked_in(&std::fs::read_to_string(&meeting).ok()?, local)?;
            Some((meeting, audio))
        })
        .collect()
}

/// The local audio files of the meeting, for the Trash. None when another meeting links
/// the same recording: a Drive conflict copy or a Finder duplicate carries the original's
/// link, and its delete must not take the original's recording.
pub fn owned_files(meeting: &Path) -> Vec<PathBuf> {
    owned_files_in(meeting, &local_dir())
}

/// Only the meeting's own folder is read: a conflict copy and a Finder duplicate sit beside
/// the original, and Reset asks this once for every meeting, where a walk of a synced
/// meetings folder each time would read every file once per meeting.
fn owned_files_in(meeting: &Path, local: &Path) -> Vec<PathBuf> {
    let Some(audio) = std::fs::read_to_string(meeting).ok().and_then(|c| linked_in(&c, local)) else { return vec![] };
    let me = meeting.canonicalize().unwrap_or_else(|_| meeting.to_path_buf());
    let siblings = meeting.parent().and_then(|dir| std::fs::read_dir(dir).ok()).into_iter().flatten().flatten().map(|e| e.path());
    let shared = siblings
        .filter(|p| p.extension().is_some_and(|e| e == "md") && p.is_file())
        .filter(|p| p.canonicalize().map_or(true, |real| real != me))
        .any(|p| std::fs::read_to_string(&p).ok().and_then(|c| linked_in(&c, local)).is_some_and(|a| a == audio));
    if shared {
        vec![]
    } else {
        files_of(&audio)
    }
}

/// Puts moved files back where they were, newest first, after a move that could not finish.
fn put_back(moved: &[(PathBuf, PathBuf)]) {
    for (from, to) in moved.iter().rev() {
        if let Err(error) = move_file(to, from) {
            tracing::warn!(%error, file = %to.display(), "could not put the audio back beside the meeting");
        }
    }
}

/// Moves the meeting's audio into `local` and links it. Returns the moved recording, or
/// None when there was nothing to move. Runs under the meeting's file lock, so a summary
/// or an edit does not write the file at the same time.
pub fn move_to(meeting: &Path, output: &Path, local: &Path) -> Result<Option<PathBuf>, String> {
    crate::fsutil::with_file_lock(meeting, || {
        let files: Vec<PathBuf> = movable(meeting).into_iter().filter(|p| p.is_file()).collect();
        let Some(main) = files.iter().find(|p| p.extension().is_some_and(|e| e == "wav" || e == "mov")).cloned() else {
            return Ok(None);
        };
        let content = std::fs::read_to_string(meeting).map_err(|e| e.to_string())?;
        let main_target = target(output, local, &main).ok_or("the audio is not inside the meetings folder")?;
        let linked = with_link(&content, &main_target).ok_or("the meeting file has no frontmatter")?;
        // A recording moved without its link is lost to the meeting, so a failure at any
        // step puts back every file that already moved.
        let mut moved = Vec::new();
        let finished = files
            .iter()
            .try_for_each(|file| {
                let to = target(output, local, file).ok_or_else(|| "the audio is not inside the meetings folder".to_string())?;
                move_file(file, &to).map_err(|e| format!("could not move {}: {e}", file.display()))?;
                moved.push((file.clone(), to));
                Ok::<(), String>(())
            })
            .and_then(|()| crate::fsutil::write_atomic(meeting, linked.as_bytes(), None).map_err(|e| e.to_string()));
        if let Err(error) = finished {
            put_back(&moved);
            return Err(error);
        }
        Ok(Some(main_target))
    })
}

/// After a meeting is ready: move its audio when *Keep audio on this Mac* is on.
pub fn after_ready(meeting: &Path) {
    if !crate::prefs::load().local_audio {
        return;
    }
    match move_to(meeting, &crate::library::output_dir(), &local_dir()) {
        Ok(Some(to)) => tracing::info!(to = %to.display(), "moved the meeting audio to this Mac"),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "the meeting audio stays in the meetings folder"),
    }
}

/// The files in `files` (path, last change, pinned) older than `days` at `now`. A pinned
/// file stays, as core keeps `audio_retention: pinned`.
pub fn expired(files: &[(PathBuf, SystemTime, bool)], now: SystemTime, days: u32) -> Vec<PathBuf> {
    let limit = Duration::from_secs(u64::from(days) * 86_400);
    files
        .iter()
        .filter(|(_, modified, pinned)| !pinned && now.duration_since(*modified).is_ok_and(|age| age > limit))
        .map(|(p, _, _)| p.clone())
        .collect()
}

/// Symbolic links are not followed: a meetings folder can be an Obsidian vault with a link
/// that loops back.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            walk(&entry.path(), out);
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
}

fn pinned(meeting: &Path) -> bool {
    let Ok(content) = std::fs::read_to_string(meeting) else { return false };
    let (fm, _) = minutes_core::markdown::split_frontmatter(&content);
    serde_yaml::from_str::<serde_yaml::Value>(fm).ok().and_then(|v| v.get("audio_retention")?.as_str().map(|s| s == "pinned")).unwrap_or(false)
}

/// Every file in `local` with its last change, and whether a pinned meeting links it. The
/// pin is read through the meetings' links, not from the file's name: a meeting renamed in
/// Obsidian keeps its link but no longer matches the name of its audio.
fn listed_for_cleanup(local: &Path, linked: &[(PathBuf, PathBuf)]) -> Vec<(PathBuf, SystemTime, bool)> {
    let keep: std::collections::HashSet<PathBuf> = linked
        .iter()
        .filter(|(meeting, _)| pinned(meeting))
        .flat_map(|(_, audio)| files_of(audio))
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    let mut files = Vec::new();
    walk(local, &mut files);
    files
        .into_iter()
        .filter_map(|p| {
            let modified = std::fs::metadata(&p).ok()?.modified().ok()?;
            let pin = p.canonicalize().is_ok_and(|real| keep.contains(&real));
            Some((p, modified, pin))
        })
        .collect()
}

/// *Keep audio* for the moved files: deletes those older than `successful_audio_days`,
/// with the same switch as core's cleanup of the meetings folder (`auto_cleanup`).
pub fn cleanup(cfg: &minutes_core::config::Config) -> usize {
    if !cfg.retention.auto_cleanup {
        return 0;
    }
    let removed = cleanup_in(&cfg.output_dir, &local_dir(), cfg.retention.successful_audio_days, SystemTime::now());
    if removed > 0 {
        tracing::info!(count = removed, "deleted old meeting audio on this Mac");
    }
    removed
}

/// The screen snapshots of a meeting go with its recording (D107). Core's cleanup finds
/// them beside the audio it removed, and a moved recording is not beside its meeting, so
/// the meeting is found through its link.
fn cleanup_in(output: &Path, local: &Path, days: u32, now: SystemTime) -> usize {
    let linked = links(output, local);
    let meeting_of: std::collections::HashMap<&PathBuf, &PathBuf> = linked.iter().map(|(meeting, audio)| (audio, meeting)).collect();
    let mut removed = 0;
    for path in expired(&listed_for_cleanup(local, &linked), now, days) {
        let real = path.canonicalize().ok();
        if let Err(error) = std::fs::remove_file(&path) {
            tracing::warn!(path = %path.display(), %error, "local audio cleanup");
            continue;
        }
        removed += 1;
        let Some(meeting) = real.as_ref().and_then(|r| meeting_of.get(r)) else { continue };
        let screens = crate::capturelog::screens_dir_for(meeting);
        if screens.is_dir() {
            if let Err(error) = std::fs::remove_dir_all(&screens) {
                tracing::warn!(path = %screens.display(), %error, "could not delete old screen snapshots");
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-localaudio-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    const FM: &str = "---\ntitle: Standup\naudio_retention: pinned\n---\n\n## Transcript\n\n[A 0:00] hi\n";

    #[test]
    fn the_link_goes_last_in_the_frontmatter_and_replaces_an_older_one() {
        let once = with_link(FM, Path::new("/L/audio/Standup.wav")).unwrap();
        assert_eq!(once, "---\ntitle: Standup\naudio_retention: pinned\nlocal_audio: \"/L/audio/Standup.wav\"\n---\n\n## Transcript\n\n[A 0:00] hi\n");
        let twice = with_link(&once, Path::new("/L/audio/b \"q\".wav")).unwrap();
        assert_eq!(twice.matches("local_audio:").count(), 1);
        let v: serde_yaml::Value = serde_yaml::from_str(minutes_core::markdown::split_frontmatter(&twice).0).unwrap();
        assert_eq!(v["local_audio"].as_str(), Some("/L/audio/b \"q\".wav"), "a quote in the name survives");
        assert!(with_link("no frontmatter", Path::new("/x")).is_none());
        let crlf = with_link("---\r\ntitle: T\r\n---\r\nbody", Path::new("/x.wav")).unwrap();
        assert_eq!(crlf, "---\r\ntitle: T\r\nlocal_audio: \"/x.wav\"\r\n---\r\nbody");
    }

    #[test]
    fn paths_map_both_ways() {
        let (out, local) = (Path::new("/M"), Path::new("/L"));
        assert_eq!(target(out, local, Path::new("/M/memos/a.wav")), Some(PathBuf::from("/L/memos/a.wav")));
        assert_eq!(target(out, local, Path::new("/elsewhere/a.wav")), None);
        assert_eq!(meeting_for(out, local, Path::new("/L/memos/a.wav")), Some(PathBuf::from("/M/memos/a.md")));
        assert_eq!(meeting_for(out, local, Path::new("/L/a.voice.wav")), Some(PathBuf::from("/M/a.md")), "a stem belongs to its meeting");
    }

    #[test]
    fn audio_moves_with_its_stems_and_the_meeting_links_to_it() {
        let root = folder("move");
        let (out, local) = (root.join("Meetings"), root.join("audio"));
        std::fs::create_dir_all(&out).unwrap();
        let meeting = out.join("Standup.md");
        std::fs::write(&meeting, FM).unwrap();
        let wav = out.join("Standup.wav");
        std::fs::write(&wav, b"RIFFdata").unwrap();
        let stems: Vec<PathBuf> = minutes_core::capture::stem_paths_for(&wav).map(|s| vec![s.voice, s.system]).unwrap_or_default();
        for s in &stems {
            std::fs::write(s, b"stem").unwrap();
        }
        let sidecar = minutes_core::voice::meeting_embeddings_sidecar_path(&meeting);
        std::fs::write(&sidecar, b"{}").unwrap();

        let moved = move_to(&meeting, &out, &local).unwrap().unwrap();
        assert_eq!(moved, local.join("Standup.wav"));
        assert_eq!(std::fs::read(&moved).unwrap(), b"RIFFdata");
        assert!(!wav.exists(), "nothing of the recording is left in the synced folder");
        for s in &stems {
            assert!(!s.exists());
            assert!(target(&out, &local, s).unwrap().is_file());
        }
        assert!(sidecar.exists(), "the embeddings stay for Remember this voice");
        assert_eq!(linked_in(&std::fs::read_to_string(&meeting).unwrap(), &local), Some(moved.clone()));
        assert!(std::fs::read_to_string(&meeting).unwrap().contains("audio_retention: pinned"), "other keys keep their bytes");
        assert_eq!(move_to(&meeting, &out, &local).unwrap(), None, "nothing left to move");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A meeting `<name>.md` with a recording and one stem in `out`.
    fn recorded(out: &Path, name: &str, fm: &str) -> PathBuf {
        let meeting = out.join(format!("{name}.md"));
        std::fs::write(&meeting, fm).unwrap();
        let wav = out.join(format!("{name}.wav"));
        std::fs::write(&wav, b"RIFFdata").unwrap();
        if let Some(stems) = minutes_core::capture::stem_paths_for(&wav) {
            std::fs::write(stems.voice, b"stem").unwrap();
        }
        meeting
    }

    #[test]
    fn a_file_already_in_place_is_never_replaced_and_the_move_is_undone() {
        let root = folder("collide");
        let (out, local) = (root.join("Meetings"), root.join("audio"));
        std::fs::create_dir_all(&out).unwrap();
        let meeting = recorded(&out, "Standup", FM);
        let older = minutes_core::capture::stem_paths_for(&local.join("Standup.wav")).unwrap().voice;
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(&older, b"older meeting").unwrap();

        assert!(move_to(&meeting, &out, &local).is_err());
        assert_eq!(std::fs::read(&older).unwrap(), b"older meeting", "the other recording stays");
        assert_eq!(std::fs::read(out.join("Standup.wav")).unwrap(), b"RIFFdata", "the moved file came back");
        assert!(!local.join("Standup.wav").exists());
        assert_eq!(std::fs::read_to_string(&meeting).unwrap(), FM, "no link to a file that is not there");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_conflict_copy_does_not_own_the_original_recording() {
        let root = folder("copy");
        let (out, local) = (root.join("Meetings"), root.join("audio"));
        std::fs::create_dir_all(&out).unwrap();
        let meeting = recorded(&out, "Plan", FM);
        move_to(&meeting, &out, &local).unwrap().unwrap();
        let copy = out.join("Plan (1).md");
        std::fs::copy(&meeting, &copy).unwrap();

        assert!(owned_files_in(&copy, &local).is_empty(), "the copy's delete leaves the audio");
        assert!(owned_files_in(&meeting, &local).is_empty(), "while the copy exists, neither owns it");
        std::fs::remove_file(&copy).unwrap();
        let owned = owned_files_in(&meeting, &local);
        assert!(owned.contains(&local.join("Plan.wav").canonicalize().unwrap()), "{owned:?}");
        assert_eq!(owned.len(), 2, "the recording and its stem");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_renamed_pinned_meeting_keeps_its_audio() {
        let root = folder("pin");
        let (out, local) = (root.join("Meetings"), root.join("audio"));
        std::fs::create_dir_all(&out).unwrap();
        let meeting = recorded(&out, "Standup", FM);
        move_to(&meeting, &out, &local).unwrap().unwrap();
        std::fs::rename(&meeting, out.join("Standup with Asha.md")).unwrap();
        let other = recorded(&out, "Retro", "---\ntitle: Retro\n---\n");
        move_to(&other, &out, &local).unwrap().unwrap();

        let listed = listed_for_cleanup(&local, &links(&out, &local));
        let pin_of = |name: &str| listed.iter().find(|(p, _, _)| p.file_name().unwrap() == name).map(|(_, _, pin)| *pin);
        assert_eq!(pin_of("Standup.wav"), Some(true));
        assert_eq!(listed.iter().filter(|(_, _, pin)| *pin).count(), 2, "the recording and its stem");
        assert_eq!(pin_of("Retro.wav"), Some(false));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn old_moved_audio_takes_its_meetings_snapshots_with_it() {
        let root = folder("expire");
        let (out, local) = (root.join("Meetings"), root.join("audio"));
        std::fs::create_dir_all(&out).unwrap();
        let meeting = recorded(&out, "Retro", "---\ntitle: Retro\n---\n");
        move_to(&meeting, &out, &local).unwrap().unwrap();
        let screens = crate::capturelog::screens_dir_for(&meeting);
        std::fs::create_dir_all(&screens).unwrap();
        std::fs::write(screens.join("103215.png"), b"png").unwrap();

        let later = SystemTime::now() + Duration::from_secs(40 * 86_400);
        assert_eq!(cleanup_in(&out, &local, 30, SystemTime::now()), 0, "nothing is old yet");
        assert!(screens.is_dir());
        assert_eq!(cleanup_in(&out, &local, 30, later), 2, "the recording and its stem");
        assert!(!screens.exists(), "the snapshots went with the audio");
        assert!(meeting.is_file(), "the transcript stays");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_link_outside_margins_folder_is_ignored() {
        let root = folder("outside");
        let outside = root.join("other.wav");
        std::fs::write(&outside, b"x").unwrap();
        let content = with_link(FM, &outside).unwrap();
        assert_eq!(linked_in(&content, &root.join("audio")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_old_unpinned_files_expire() {
        let now = SystemTime::now();
        let day = Duration::from_secs(86_400);
        let files = vec![
            (PathBuf::from("old.wav"), now - day * 31, false),
            (PathBuf::from("pinned.wav"), now - day * 90, true),
            (PathBuf::from("new.wav"), now - day * 2, false),
            (PathBuf::from("future.wav"), now + day, false),
        ];
        assert_eq!(expired(&files, now, 30), vec![PathBuf::from("old.wav")]);
        assert_eq!(expired(&files, now, 1), vec![PathBuf::from("old.wav"), PathBuf::from("new.wav")]);
    }
}
