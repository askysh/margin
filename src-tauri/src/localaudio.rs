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
/// its full length on disk.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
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

/// Every local audio file of the meeting (the recording and its stems), for the Trash.
pub fn linked_files(meeting: &Path) -> Vec<PathBuf> {
    let Some(audio) = linked(meeting) else { return vec![] };
    let mut files = vec![audio.clone()];
    if let Some(stems) = minutes_core::capture::stem_paths_for(&audio) {
        files.extend([stems.voice, stems.system].into_iter().filter(|p| p.is_file()));
    }
    files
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
        for file in &files {
            let to = target(output, local, file).ok_or("the audio is not inside the meetings folder")?;
            move_file(file, &to).map_err(|e| format!("could not move {}: {e}", file.display()))?;
        }
        crate::fsutil::write_atomic(meeting, linked.as_bytes(), None).map_err(|e| e.to_string())?;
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

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn pinned(meeting: &Path) -> bool {
    let Ok(content) = std::fs::read_to_string(meeting) else { return false };
    let (fm, _) = minutes_core::markdown::split_frontmatter(&content);
    serde_yaml::from_str::<serde_yaml::Value>(fm).ok().and_then(|v| v.get("audio_retention")?.as_str().map(|s| s == "pinned")).unwrap_or(false)
}

/// *Keep audio* for the moved files: deletes those older than `successful_audio_days`,
/// with the same switch as core's cleanup of the meetings folder (`auto_cleanup`).
pub fn cleanup(cfg: &minutes_core::config::Config) -> usize {
    if !cfg.retention.auto_cleanup {
        return 0;
    }
    let (output, local) = (cfg.output_dir.clone(), local_dir());
    let mut files = Vec::new();
    walk(&local, &mut files);
    let listed: Vec<(PathBuf, SystemTime, bool)> = files
        .into_iter()
        .filter_map(|p| {
            let modified = std::fs::metadata(&p).ok()?.modified().ok()?;
            let pin = meeting_for(&output, &local, &p).is_some_and(|m| pinned(&m));
            Some((p, modified, pin))
        })
        .collect();
    let mut removed = 0;
    for path in expired(&listed, SystemTime::now(), cfg.retention.successful_audio_days) {
        match std::fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) => tracing::warn!(path = %path.display(), %error, "local audio cleanup"),
        }
    }
    if removed > 0 {
        tracing::info!(count = removed, "deleted old meeting audio on this Mac");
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
