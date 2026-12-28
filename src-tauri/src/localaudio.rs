//! Keep meeting audio on this Mac when the meetings folder syncs (D213).
//!
//! Core writes the audio beside the meeting file: `<meeting>.wav` (or `.mov`) and its voice
//! and system stems. When the meetings folder is a Google Drive or iCloud folder, every
//! recording goes to the cloud too, at about 100 MB an hour. With *Keep audio on this Mac*
//! on, Margin moves those files to its own folder (`paths::local_audio_dir`) once the meeting is ready, and writes their new place into the meeting's
//! frontmatter as `local_audio`, so the transcript still leads to its recording. The
//! transcript stays in the meetings folder. *Keep audio* (`keep_audio_days`) applies to the
//! moved files too, and what it removes goes to the Trash. A recording stays when no meeting
//! that Margin can read links it: the meetings folder can be another one now, or on a disk that
//! is not connected, and then nothing says whether the user pinned it.
//!
//! A move writes a journal first (`.moving-<hash>.json` in Margin's audio folder). After a quit in the middle,
//! the next start puts the files back beside the meeting and moves them again (`recover`).
//!
//! The voice embeddings sidecar stays beside the meeting: "Remember this voice" reads it
//! there (speakers.rs), and it is a few KB.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The frontmatter key that points at the moved recording.
pub const KEY: &str = "local_audio";

pub fn local_dir() -> PathBuf {
    crate::paths::local_audio_dir()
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
/// counts from the recording, not from the move. The copy gets its name only when it is
/// complete on the disk, and the source goes after that. A file already at `to` is never replaced: `rename` would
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
    copy_whole(from, to)?;
    std::fs::remove_file(from)
}

fn copy_whole(from: &Path, to: &Path) -> std::io::Result<()> {
    let part = part_of(to);
    let copied = (|| {
        let modified = std::fs::metadata(from)?.modified().ok();
        let copied = std::fs::copy(from, &part)?;
        let file = std::fs::File::options().write(true).open(&part)?;
        file.sync_all()?;
        if let Some(time) = modified {
            let _ = file.set_modified(time);
        }
        drop(file);
        if copied != std::fs::metadata(from)?.len() {
            return Err(std::io::Error::other("the copy is shorter than the recording"));
        }
        std::fs::rename(&part, to)
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    copied
}

/// The name of a copy that is not complete.
fn part_of(to: &Path) -> PathBuf {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    to.with_file_name(format!(".{name}.margin-part"))
}

/// Both files are there after a quit between the copy and the delete of its source. Then they
/// have one length and one change time. Some disks keep that time in steps of 2 s.
fn is_copy_of(a: &Path, b: &Path) -> bool {
    let (Ok(a), Ok(b)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
    let (Ok(at), Ok(bt)) = (a.modified(), b.modified()) else { return false };
    let apart = at.duration_since(bt).unwrap_or_else(|e| e.duration());
    a.len() == b.len() && apart <= Duration::from_secs(2)
}

/// `content` with `local_audio: "<path>"` as the last frontmatter key, replacing an older
/// value. The path is written as a JSON string, which YAML reads as a double-quoted
/// scalar. None when the file has no frontmatter.
pub fn with_link(content: &str, audio: &Path) -> Option<String> {
    with_key(content, KEY, &audio.display().to_string())
}

pub fn with_key(content: &str, key: &str, value: &str) -> Option<String> {
    let eol = if content.starts_with("---\r\n") { "\r\n" } else { "\n" };
    let rest = content.strip_prefix(&format!("---{eol}"))?;
    let close = rest.find(&format!("{eol}---")).map(|i| i + eol.len()).or_else(|| rest.starts_with("---").then_some(0))?;
    let (fm, after) = rest.split_at(close);
    let prefix = format!("{key}:");
    let kept: String = fm.split_inclusive(eol).filter(|l| !l.starts_with(&prefix)).collect();
    let value = serde_json::to_string(value).ok()?;
    Some(format!("---{eol}{kept}{key}: {value}{eol}{after}"))
}

/// The moved recording that the meeting's frontmatter points at, when it is a file inside
/// Margin's audio folder. A path anywhere else is ignored: a synced file must not lead
/// Margin to play or delete files outside its own folders.
pub fn linked(meeting: &Path) -> Option<PathBuf> {
    let content = std::fs::read_to_string(meeting).ok()?;
    linked_in(&content, &local_dir())
}

fn linked_in(content: &str, local: &Path) -> Option<PathBuf> {
    linked_under(content, &crate::paths::audio_roots(local))
}

fn linked_under(content: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let (fm, _) = minutes_core::markdown::split_frontmatter(content);
    let value: serde_yaml::Value = serde_yaml::from_str(fm).ok()?;
    let real = PathBuf::from(value.get(KEY)?.as_str()?).canonicalize().ok()?;
    let inside = |root: &PathBuf| real.starts_with(root.canonicalize().as_ref().unwrap_or(root));
    (roots.iter().any(inside) && real.is_file()).then_some(real)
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
    if beside_another(meeting, &|c| linked_in(c, local).is_some_and(|a| a == audio)) {
        vec![]
    } else {
        files_of(&audio)
    }
}

/// Another meeting file in the folder of `meeting` has a content for which `same` is true.
pub fn beside_another(meeting: &Path, same: &dyn Fn(&str) -> bool) -> bool {
    let me = meeting.canonicalize().unwrap_or_else(|_| meeting.to_path_buf());
    let siblings = meeting.parent().and_then(|dir| std::fs::read_dir(dir).ok()).into_iter().flatten().flatten().map(|e| e.path());
    siblings
        .filter(|p| p.extension().is_some_and(|e| e == "md") && p.is_file())
        .filter(|p| p.canonicalize().map_or(true, |real| real != me))
        .any(|p| std::fs::read_to_string(&p).is_ok_and(|c| same(&c)))
}

/// A move that is not finished, as its journal on the disk.
#[derive(Serialize, Deserialize)]
struct Moving {
    meeting: PathBuf,
    /// The new place of the recording. A meeting that links it ends the move.
    main: PathBuf,
    /// `(from, to)` for each file.
    files: Vec<(PathBuf, PathBuf)>,
}

const JOURNAL: &str = ".moving-";

fn journal_of(meeting: &Path, local: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    meeting.hash(&mut h);
    local.join(format!("{JOURNAL}{:016x}.json", h.finish()))
}

/// Puts each file of a cut-off move back beside its meeting. False when one of them cannot go
/// back now, for example because the disk is not connected.
fn put_back(files: &[(PathBuf, PathBuf)]) -> bool {
    let mut all = true;
    for (from, to) in files.iter().rev() {
        let _ = std::fs::remove_file(part_of(to));
        let back = match (from.exists(), to.exists()) {
            (_, false) => Ok(()),
            (true, true) if is_copy_of(from, to) => std::fs::remove_file(to),
            (true, true) => Err(std::io::Error::other("two different recordings have this name")),
            (false, true) if from.parent().is_some_and(Path::is_dir) => move_file(to, from),
            (false, true) => Err(std::io::Error::other("the folder of the meeting is not there")),
        };
        if let Err(error) = back {
            tracing::warn!(%error, file = %to.display(), "could not put the audio back beside the meeting; the next start tries again");
            all = false;
        }
    }
    all
}

/// A meeting below `dir` links the recording `main`. An error when none is found and something
/// there cannot be read: then nobody knows.
fn is_linked(dir: &Path, local: &Path, main: &Path) -> std::io::Result<bool> {
    let look = |entry: std::io::Result<std::fs::DirEntry>| {
        let (path, kind) = entry.and_then(|e| Ok((e.path(), e.file_type()?)))?;
        if kind.is_dir() {
            return is_linked(&path, local, main);
        }
        let meeting = kind.is_file() && path.extension().is_some_and(|e| e == "md");
        Ok(meeting && linked_in(&String::from_utf8_lossy(&std::fs::read(&path)?), local).is_some_and(|audio| audio == main))
    };
    let mut answer = Ok(false);
    for entry in std::fs::read_dir(dir)? {
        match look(entry) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            unknown => answer = unknown,
        }
    }
    answer
}

/// Ends the move of `journal`: it was complete, or its files go back. The caller holds the
/// meeting's file lock.
fn settle(journal: &Path, moving: &Moving, output: &Path, local: &Path) -> bool {
    // The user can have renamed the meeting since, or moved it to another folder.
    let folder = moving.meeting.parent().filter(|dir| dir.is_dir());
    let places = folder.into_iter().chain(Some(output).filter(|_| !moving.meeting.exists()));
    let linked = match moving.main.canonicalize() {
        Ok(main) => {
            let found = places.map(|dir| is_linked(dir, local, &main)).find(|found| !matches!(found, Ok(false))).unwrap_or(Ok(false));
            // The meeting in its place says it alone, so another file that cannot be read does
            // not hold the audio back.
            found.or_else(|error| match std::fs::read(&moving.meeting) {
                Ok(bytes) => Ok(linked_in(&String::from_utf8_lossy(&bytes), local).as_ref() == Some(&main)),
                Err(_) => Err(error),
            })
        }
        Err(_) => Ok(false),
    };
    if let Err(error) = &linked {
        tracing::warn!(%error, "the meeting of a cut-off audio move is not found; the next start looks again");
    }
    let settled = linked.is_ok_and(|linked| linked || put_back(&moving.files));
    if settled {
        let _ = std::fs::remove_file(journal);
    }
    settled
}

fn read_journal(journal: &Path) -> Option<Moving> {
    serde_json::from_slice(&std::fs::read(journal).ok()?).ok()
}

fn unfinished(local: &Path) -> Vec<(PathBuf, Moving)> {
    let journals = std::fs::read_dir(local).into_iter().flatten().flatten().map(|e| e.path());
    journals
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(JOURNAL) && n.ends_with(".json")))
        .filter_map(|journal| read_journal(&journal).map(|moving| (journal, moving)))
        .collect()
}

/// Settles every move that a quit cut off. Returns the meetings whose audio can move again.
fn recover_in(output: &Path, local: &Path) -> Vec<PathBuf> {
    unfinished(local)
        .into_iter()
        .filter_map(|(journal, moving)| crate::fsutil::with_file_lock(&moving.meeting, || settle(&journal, &moving, output, local)).then_some(moving.meeting))
        .collect()
}

/// Before the Trash: a cut-off move of this meeting's audio ends. The answer has the journals of
/// the moves that cannot end, each with the audio that is in Margin's folder only. Both go with
/// the meeting. The caller holds the meeting's file lock.
pub fn settle_for_trash(meeting: &Path) -> Vec<(PathBuf, Vec<PathBuf>)> {
    crate::paths::audio_roots(&local_dir()).iter().flat_map(|local| settle_for_trash_in(meeting, &crate::library::output_dir(), local)).collect()
}

fn settle_for_trash_in(meeting: &Path, output: &Path, local: &Path) -> Vec<(PathBuf, Vec<PathBuf>)> {
    unfinished(local)
        .into_iter()
        .filter(|(journal, moving)| crate::processing::same_file(&moving.meeting, meeting) && !settle(journal, moving, output, local))
        .map(|(journal, moving)| (journal, moving.files.into_iter().filter(|(from, to)| !from.exists() && to.exists()).map(|(_, to)| to).collect()))
        .collect()
}

/// At launch, after `moves::recover`. The new try can copy to another disk, so it does not hold
/// up the start.
pub fn recover() {
    let output = crate::library::output_dir();
    let again: Vec<PathBuf> = crate::paths::audio_roots(&local_dir()).iter().flat_map(|local| recover_in(&output, local)).collect();
    if !again.is_empty() {
        tracing::warn!(meetings = again.len(), "settled audio moves that did not finish");
        std::thread::spawn(move || again.iter().for_each(|meeting| after_ready(meeting)));
    }
}

/// Moves the meeting's audio into `local` and links it. Returns the moved recording, or
/// None when there was nothing to move. Runs under the meeting's file lock, so a summary
/// or an edit does not write the file at the same time.
pub fn move_to(meeting: &Path, output: &Path, local: &Path) -> Result<Option<PathBuf>, String> {
    crate::fsutil::with_file_lock(meeting, || {
        let journal = journal_of(meeting, local);
        if read_journal(&journal).is_some_and(|earlier| !settle(&journal, &earlier, output, local)) {
            return Err("an earlier move of this audio is not finished".into());
        }
        let files: Vec<PathBuf> = movable(meeting).into_iter().filter(|p| p.is_file()).collect();
        let Some(main) = files.iter().find(|p| p.extension().is_some_and(|e| e == "wav" || e == "mov")).cloned() else {
            return Ok(None);
        };
        let content = std::fs::read_to_string(meeting).map_err(|e| e.to_string())?;
        let place = |file: &Path| target(output, local, file).ok_or("the audio is not inside the meetings folder");
        let main_target = place(&main)?;
        let linked = with_link(&content, &main_target).ok_or("the meeting file has no frontmatter")?;
        let files = files.into_iter().map(|from| place(&from).map(|to| (from, to))).collect::<Result<Vec<_>, _>>()?;
        // Before the journal: `put_back` takes a file at a new place for one of this move.
        if let Some((_, taken)) = files.iter().find(|(_, to)| to.exists()) {
            return Err(format!("{} is already there", taken.display()));
        }
        let moving = Moving { meeting: meeting.to_path_buf(), main: main_target.clone(), files };
        std::fs::create_dir_all(local).map_err(|e| e.to_string())?;
        let json = serde_json::to_vec(&moving).map_err(|e| e.to_string())?;
        crate::fsutil::write_atomic(&journal, &json, Some(0o600)).map_err(|e| format!("could not start the move: {e}"))?;
        let finished = moving
            .files
            .iter()
            .try_for_each(|(from, to)| move_file(from, to).map_err(|e| format!("could not move {}: {e}", from.display())))
            // A long copy leaves time for another program to change the meeting, or to delete it.
            .and_then(|()| match crate::fsutil::write_if_same(meeting, Some(content.as_bytes()), linked.as_bytes()) {
                Ok(true) => Ok(()),
                Ok(false) => Err("the meeting changed during the move".into()),
                Err(error) => Err(error.to_string()),
            });
        if finished.is_ok() || put_back(&moving.files) {
            let _ = std::fs::remove_file(&journal);
        }
        finished.map(|()| Some(main_target))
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
/// file stays.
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

/// Every moved recording that a meeting links, with its last change, and whether one of those
/// meetings is pinned. A recording that no meeting links is not in the list, so it stays. This
/// goes by the links, not by the names: a meeting renamed in Obsidian keeps its link but no
/// longer matches the name of its audio.
fn listed_for_cleanup(linked: &[(PathBuf, PathBuf)]) -> Vec<(PathBuf, SystemTime, bool)> {
    let mut pinned: std::collections::BTreeMap<&PathBuf, bool> = std::collections::BTreeMap::new();
    for (meeting, audio) in linked {
        *pinned.entry(audio).or_default() |= crate::keepaudio::is_pinned(meeting);
    }
    pinned
        .into_iter()
        .filter_map(|(audio, pinned)| Some((audio.clone(), std::fs::metadata(audio).ok()?.modified().ok()?, pinned)))
        .collect()
}

/// *Keep audio* for the moved files: moves those older than `successful_audio_days` to the
/// Trash, with the same switch as core's cleanup of the meetings folder (`auto_cleanup`).
pub fn cleanup(cfg: &minutes_core::config::Config) -> usize {
    if !cfg.retention.auto_cleanup {
        return 0;
    }
    let removed = cleanup_in(&cfg.output_dir, &local_dir(), cfg.retention.successful_audio_days, SystemTime::now(), &crate::trashcan::put);
    if removed > 0 {
        tracing::info!(count = removed, "moved old meeting audio on this computer to the Trash");
    }
    removed
}

/// The screen snapshots of a meeting go with its recording (D207). Core's cleanup finds
/// them beside the audio it removed, and a moved recording is not beside its meeting, so
/// the meeting is found through its link.
fn cleanup_in(output: &Path, local: &Path, days: u32, now: SystemTime, to_trash: &dyn Fn(&[PathBuf]) -> Result<(), String>) -> usize {
    let linked = links(output, local);
    let old = expired(&listed_for_cleanup(&linked), now, days);
    // The stems go with their recording: with no link of their own, nothing finds them later.
    let mut items: Vec<PathBuf> = old.iter().flat_map(|audio| files_of(audio)).collect();
    let removed = items.len();
    let screens = linked.iter().filter(|(_, audio)| old.contains(audio)).flat_map(|(meeting, _)| crate::capturelog::folders_of(meeting, local));
    items.extend(screens);
    // A conflict copy names the same snapshot folder as its original.
    items.sort();
    items.dedup();
    if items.is_empty() {
        return 0;
    }
    if let Err(error) = to_trash(&items) {
        tracing::warn!(%error, "local audio cleanup");
        return 0;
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

    /// `cleanup_in` 90 days from now, with a folder in place of the Trash.
    fn clean(out: &Path, local: &Path, bin: &Path) -> usize {
        std::fs::create_dir_all(bin).unwrap();
        let to_trash = |items: &[PathBuf]| items.iter().try_for_each(|p| std::fs::rename(p, bin.join(p.file_name().unwrap())).map_err(|e| e.to_string()));
        cleanup_in(out, local, 30, SystemTime::now() + Duration::from_secs(90 * 86_400), &to_trash)
    }

    #[test]
    fn cleanup_keeps_what_is_pinned_or_has_no_meeting_that_can_be_read() {
        let root = folder("keep");
        let (out, local, bin) = (root.join("Meetings"), root.join("audio"), root.join("trash"));
        std::fs::create_dir_all(&out).unwrap();
        for (name, fm) in [("pinned", "audio_retention: Pinned"), ("kept", "keep_audio: true"), ("broken", "title: T"), ("plain", "keep_audio: false")] {
            let meeting = recorded(&out, name, &format!("---\n{fm}\n---\n"));
            move_to(&meeting, &out, &local).unwrap().unwrap();
        }
        let broken = out.join("broken.md");
        let text = std::fs::read_to_string(&broken).unwrap();
        std::fs::write(&broken, text.replace("title: T", "title: T: [")).unwrap();

        assert_eq!(clean(&root.join("Another folder"), &local, &bin), 0, "the meetings folder changed");
        assert_eq!(clean(&out, &local, &bin), 2, "the recording and the stem of the plain one");
        for name in ["pinned", "kept", "broken"] {
            assert!(local.join(format!("{name}.wav")).is_file() && local.join(format!("{name}.voice.wav")).is_file(), "{name}");
        }
        assert!(!local.join("plain.wav").exists());
        assert_eq!(std::fs::read(bin.join("plain.wav")).unwrap(), b"RIFFdata", "in the Trash, not deleted");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_quit_at_any_step_of_a_move_loses_no_audio_and_the_move_works_again() {
        // The steps for each file: a part of a copy, the whole copy, the source gone.
        for quit in 0..=7 {
            let root = folder(&format!("quit-{quit}"));
            let (out, local) = (root.join("Meetings"), root.join("audio"));
            std::fs::create_dir_all(&out).unwrap();
            std::fs::create_dir_all(&local).unwrap();
            let meeting = recorded(&out, "Standup", FM);
            let files: Vec<(PathBuf, PathBuf)> = ["Standup.wav", "Standup.voice.wav"].map(|n| (out.join(n), local.join(n))).into();
            let journal = journal_of(&meeting, &local);
            let moving = Moving { meeting: meeting.clone(), main: files[0].1.clone(), files: files.clone() };
            std::fs::write(&journal, serde_json::to_vec(&moving).unwrap()).unwrap();
            for step in 0..quit.min(6) {
                let (from, to) = &files[step / 3];
                match step % 3 {
                    0 => std::fs::write(part_of(to), b"RI").unwrap(),
                    1 => copy_whole(from, to).unwrap(),
                    _ => std::fs::remove_file(from).unwrap(),
                }
            }
            if quit == 7 {
                std::fs::write(&meeting, with_link(FM, &files[0].1).unwrap()).unwrap();
            }

            assert_eq!(recover_in(&out, &local), vec![meeting.clone()], "quit after step {quit}");
            assert!(!journal.exists());
            if quit < 7 {
                assert_eq!(std::fs::read(&files[0].0).unwrap(), b"RIFFdata", "back beside the meeting, step {quit}");
                assert_eq!(std::fs::read_dir(&local).unwrap().count(), 0, "nothing is left behind, step {quit}");
                move_to(&meeting, &out, &local).unwrap().unwrap();
            }
            assert_eq!(linked_in(&std::fs::read_to_string(&meeting).unwrap(), &local), Some(files[0].1.clone()));
            assert_eq!((std::fs::read(&files[0].1).unwrap(), std::fs::read(&files[1].1).unwrap()), (b"RIFFdata".to_vec(), b"stem".to_vec()));
            assert_eq!(std::fs::read_dir(&local).unwrap().count(), 2);
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_cut_off_move_finds_a_meeting_that_went_to_another_folder() {
        let root = folder("elsewhere");
        let (out, local) = (root.join("Meetings"), root.join("audio"));
        std::fs::create_dir_all(out.join("Work/2026")).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        let (meeting, now) = (out.join("Standup.md"), out.join("Work/2026/Standup.md"));
        let to = local.join("Standup.wav");
        std::fs::write(&to, b"RIFFdata").unwrap();
        std::fs::write(&now, with_link(FM, &to).unwrap()).unwrap();
        let journal = journal_of(&meeting, &local);
        let moving = Moving { meeting: meeting.clone(), main: to.clone(), files: vec![(out.join("Standup.wav"), to.clone())] };
        std::fs::write(&journal, serde_json::to_vec(&moving).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let readable = |mode| std::fs::set_permissions(&now, std::fs::Permissions::from_mode(mode)).unwrap();
            readable(0o000);
            assert!(recover_in(&out, &local).is_empty(), "it can be the one that links the audio");
            assert!(to.is_file() && journal.is_file());
            readable(0o600);
        }
        recover_in(&out, &local);
        assert!(to.is_file() && !out.join("Standup.wav").exists() && !journal.exists());
        assert_eq!(linked_in(&std::fs::read_to_string(&now).unwrap(), &local), Some(to));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_does_not_keep_the_audio_from_its_meeting() {
        use std::os::unix::fs::PermissionsExt;
        let root = folder("unreadable");
        let (out, local) = (root.join("Meetings"), root.join("audio"));
        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let (meeting, other) = (recorded(&out, "Standup", FM), out.join("Other.md"));
        let (from, to) = (out.join("Standup.wav"), local.join("Standup.wav"));
        std::fs::rename(&from, &to).unwrap();
        let journal = journal_of(&meeting, &local);
        std::fs::write(&journal, serde_json::to_vec(&Moving { meeting: meeting.clone(), main: to.clone(), files: vec![(from.clone(), to.clone())] }).unwrap()).unwrap();
        std::fs::write(&other, FM).unwrap();
        let readable = |file: &Path, mode| std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode)).unwrap();
        readable(&other, 0o000);

        readable(&meeting, 0o000);
        assert!(recover_in(&out, &local).is_empty() && to.is_file(), "the meeting itself can link it");
        readable(&meeting, 0o600);
        assert_eq!(recover_in(&out, &local), [meeting.clone()]);
        assert_eq!(std::fs::read(&from).unwrap(), b"RIFFdata");
        assert!(!to.exists() && !journal.exists());

        // The move was complete, and nobody can list the folder of the meeting.
        std::fs::rename(&from, &to).unwrap();
        std::fs::write(&meeting, with_link(FM, &to).unwrap()).unwrap();
        std::fs::write(&journal, serde_json::to_vec(&Moving { meeting: meeting.clone(), main: to.clone(), files: vec![(from.clone(), to.clone())] }).unwrap()).unwrap();
        readable(&out, 0o300);
        recover_in(&out, &local);
        readable(&out, 0o700);
        assert!(to.is_file() && !from.exists() && !journal.exists(), "the audio stays where the link leads");
        readable(&other, 0o600);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The first test builds on Windows kept the audio in another folder.
    #[test]
    fn audio_in_the_place_of_an_earlier_build_still_counts() {
        let root = folder("roots");
        let (new, old) = (root.join("new"), root.join("old"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("a.wav"), b"RIFF").unwrap();
        std::fs::write(root.join("b.wav"), b"RIFF").unwrap();
        let link = |file: &Path| linked_under(&with_link(FM, file).unwrap(), &[new.clone(), old.clone()]);
        assert_eq!(link(&old.join("a.wav")), Some(old.join("a.wav")));
        assert_eq!(link(&root.join("b.wav")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The disk is full or read-only, so the audio cannot go back beside the meeting.
    #[cfg(unix)]
    #[test]
    fn a_delete_gets_the_audio_that_cannot_go_back() {
        use std::os::unix::fs::PermissionsExt;
        let root = folder("no-way-back");
        let (out, local) = (root.join("Meetings"), root.join("audio"));
        for dir in [&out, &local] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let meeting = recorded(&out, "Standup", FM);
        let files: Vec<(PathBuf, PathBuf)> = ["Standup.wav", "Standup.voice.wav"].map(|n| (out.join(n), local.join(n))).into();
        std::fs::rename(&files[0].0, &files[0].1).unwrap();
        let journal = journal_of(&meeting, &local);
        let moving = Moving { meeting: meeting.clone(), main: files[0].1.clone(), files: files.clone() };
        std::fs::write(&journal, serde_json::to_vec(&moving).unwrap()).unwrap();
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o500)).unwrap();
        let left = settle_for_trash_in(&meeting, &out, &local);
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(left, [(journal.clone(), vec![files[0].1.clone()])]);
        assert!(settle_for_trash_in(&out.join("Other.md"), &out, &local).is_empty(), "the move of another meeting");
        assert!(settle_for_trash_in(&meeting, &out, &local).is_empty());
        assert!(files[0].0.is_file() && !journal.exists(), "beside the meeting, where a delete finds it");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unfinished_move_waits_for_a_disk_that_is_not_connected() {
        let root = folder("unplugged");
        let (out, local) = (root.join("Disk/Meetings"), root.join("audio"));
        std::fs::create_dir_all(&local).unwrap();
        let to = local.join("Standup.wav");
        std::fs::write(&to, b"RIFFdata").unwrap();
        let meeting = out.join("Standup.md");
        let journal = journal_of(&meeting, &local);
        let moving = Moving { meeting: meeting.clone(), main: to.clone(), files: vec![(out.join("Standup.wav"), to.clone())] };
        std::fs::write(&journal, serde_json::to_vec(&moving).unwrap()).unwrap();

        assert!(recover_in(&out, &local).is_empty());
        assert!(to.is_file() && journal.is_file() && !out.exists(), "no new folder in the place of the disk");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(&meeting, FM).unwrap();
        assert_eq!(recover_in(&out, &local), vec![meeting]);
        assert!(out.join("Standup.wav").is_file() && !journal.exists());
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

        let listed = listed_for_cleanup(&links(&out, &local));
        let pin_of = |name: &str| listed.iter().find(|(p, _, _)| p.file_name().unwrap() == name).map(|(_, _, pin)| *pin);
        assert_eq!(pin_of("Standup.wav"), Some(true));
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
        // A newer meeting has them in the audio folder.
        let content = std::fs::read_to_string(&meeting).unwrap();
        std::fs::write(&meeting, with_key(&content, crate::capturelog::KEY, "job-7").unwrap()).unwrap();
        let kept = local.join("screens/job-7");
        std::fs::create_dir_all(&kept).unwrap();

        let bin = root.join("trash");
        assert_eq!(cleanup_in(&out, &local, 30, SystemTime::now(), &|_| panic!("nothing is old yet")), 0);
        assert!(screens.is_dir());
        assert_eq!(clean(&out, &local, &bin), 2, "the recording and its stem");
        assert!(bin.join("Retro.screens/103215.png").is_file());
        assert!(!screens.exists() && !kept.exists(), "the snapshots went with the audio");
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
