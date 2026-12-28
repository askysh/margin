//! Conflict copies that a sync client leaves in the meetings folder (D212).
//!
//! When the same meeting changes on two computers, Google Drive keeps both: the file, and
//! `<name> (1).md` beside it, then ` (2)` and so on. Margin lists both as meetings, with
//! the same title. This finds such copies, shows both files side by side, and keeps the
//! one you pick. The other goes to the Trash. Nothing is deleted for good.

use serde::Serialize;
use std::path::{Path, PathBuf};

/// Drive numbers copies from 1. A larger number is almost surely part of a real name.
const MAX_COPY: u32 = 99;

/// The file that `path` is a conflict copy of: `<name> (N).md` with `<name>.md` beside it, both
/// of one recording. None for any other file, for a numbered name whose original is not there (a
/// meeting that is really called "Plan (2)"), and for two meetings that have the same name.
pub fn original_of(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_suffix(".md")?;
    let open = stem.rfind(" (")?;
    let number = stem[open + 2..].strip_suffix(')')?;
    if number.is_empty() || number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if number.parse::<u32>().ok().filter(|n| (1..=MAX_COPY).contains(n)).is_none() || open == 0 {
        return None;
    }
    let original = path.with_file_name(format!("{}.md", &stem[..open]));
    (original.is_file() && same_recording(path, &original)).then_some(original)
}

/// The same start, and nothing that says it is another recording. *Keep* moves one of the two
/// files to the Trash, so a file with no date is not taken for a copy (D227).
fn same_recording(a: &Path, b: &Path) -> bool {
    let front = |path: &Path| -> Option<serde_yaml::Value> {
        let content = crate::fsutil::read_meeting(path).ok()?;
        serde_yaml::from_str(minutes_core::markdown::split_frontmatter(&content).0).ok()
    };
    let (Some(a), Some(b)) = (front(a), front(b)) else { return false };
    let text = |front: &serde_yaml::Value, key: &str| front.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let same = |key: &str| text(&a, key).is_some() && text(&a, key) == text(&b, key);
    let differs = |key: &str| matches!((text(&a, key), text(&b, key)), (Some(x), Some(y)) if x != y);
    // A day alone can have two meetings of one name, so then the length must be there too.
    let has_time = text(&a, "date").is_some_and(|date| date.contains(':'));
    same("date") && (has_time || same("duration")) && !differs("duration") && !differs(crate::localaudio::KEY)
}

#[derive(Debug, Clone, Serialize)]
pub struct Side {
    pub path: String,
    pub name: String,
    pub text: String,
    /// Last change, RFC 3339, local time.
    pub modified: Option<String>,
    pub bytes: u64,
    /// This file's text of each part that differs (`Pair::differs`), in that order, so the
    /// compare view shows only what changed. None when the file has no such section.
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Part {
    pub heading: String,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pair {
    pub original: Side,
    pub copy: Side,
    /// Section headings whose text differs, in the original's order, then the copy's.
    /// "Frontmatter" when the frontmatter differs. Empty when the files are the same.
    pub differs: Vec<String>,
}

fn side(path: &Path) -> Result<Side, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let meta = std::fs::metadata(path).ok();
    Ok(Side {
        path: path.display().to_string(),
        name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        modified: meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .map(|t| chrono::DateTime::<chrono::Local>::from(t).to_rfc3339()),
        bytes: meta.map_or(text.len() as u64, |m| m.len()),
        parts: Vec::new(),
        text,
    })
}

/// The text of each part named in `differs`, cut with the same section reader as the view.
fn parts_of(text: &str, differs: &[String]) -> Vec<Part> {
    let (fm, body) = minutes_core::markdown::split_frontmatter(text);
    let sections = crate::library::sections(body);
    differs
        .iter()
        .map(|heading| Part {
            heading: heading.clone(),
            text: if heading == "Frontmatter" {
                Some(fm.trim_matches(['\n', '\r']).to_string())
            } else {
                sections.iter().find(|s| &s.heading == heading).map(|s| s.body.clone())
            },
        })
        .collect()
}

/// Which parts of two meeting files differ.
pub fn differing_parts(a: &str, b: &str) -> Vec<String> {
    let (fm_a, body_a) = minutes_core::markdown::split_frontmatter(a);
    let (fm_b, body_b) = minutes_core::markdown::split_frontmatter(b);
    let mut out = Vec::new();
    if fm_a != fm_b {
        out.push("Frontmatter".to_string());
    }
    let (sa, sb) = (crate::library::sections(body_a), crate::library::sections(body_b));
    let body_of = |list: &[crate::library::Section], heading: &str| list.iter().find(|s| s.heading == heading).map(|s| s.body.trim_end().to_string());
    for heading in sa.iter().chain(sb.iter()).map(|s| s.heading.clone()) {
        if !out.contains(&heading) && body_of(&sa, &heading) != body_of(&sb, &heading) {
            out.push(heading);
        }
    }
    out
}

/// Both files of a conflict copy, for the compare view.
pub fn pair(copy: &Path) -> Result<Pair, String> {
    crate::library::ensure_inside_output(copy)?;
    let original = original_of(copy).ok_or("This file is not a conflict copy, or its original is gone.")?;
    let (mut original, mut copy) = (side(&original)?, side(copy)?);
    let differs = differing_parts(&original.text, &copy.text);
    original.parts = parts_of(&original.text, &differs);
    copy.parts = parts_of(&copy.text, &differs);
    Ok(Pair { original, copy, differs })
}

/// Keeps one file of a conflict pair and moves the other to the Trash. Keeping the copy
/// gives it the original's name, so links and the job record still find the meeting. The
/// audio and other files beside the original belong to the meeting and stay.
///
/// The Trash step comes first. If the rename after it fails, both texts still exist: the
/// original in the Trash and the copy under its numbered name.
pub fn keep(copy: &Path, keep_copy: bool) -> Result<String, String> {
    crate::library::ensure_inside_output(copy)?;
    keep_with(copy, keep_copy, &|p| crate::trashcan::put(&[p.to_path_buf()]))
}

/// `keep`, with the move to the Trash given, so a test can stand in for the real Trash.
fn keep_with(copy: &Path, keep_copy: bool, to_trash: &dyn Fn(&Path) -> Result<(), String>) -> Result<String, String> {
    let original = original_of(copy).ok_or("This file is not a conflict copy, or its original is gone.")?;
    crate::fsutil::with_file_lock(&original, || {
        let read = |path: &Path| crate::fsutil::read_meeting(path).map_err(|e| format!("Could not read {}: {e}", path.display()));
        let (kept, gone) = if keep_copy { (read(copy)?, read(&original)?) } else { (read(&original)?, read(copy)?) };
        if keep_copy {
            to_trash(&original).map_err(|e| format!("Could not move the original to the Trash: {e}"))?;
            std::fs::rename(copy, &original).map_err(|e| {
                format!("The original is in the Trash, and the copy kept its name {} because it could not be renamed: {e}", copy.display())
            })?;
        } else {
            to_trash(copy).map_err(|e| format!("Could not move the copy to the Trash: {e}"))?;
        }
        if let Some(updated) = with_links_of(&kept, &gone) {
            crate::fsutil::write_atomic(&original, updated.as_bytes(), None).map_err(|e| format!("The meeting is kept, but the link to its audio could not be saved: {e}"))?;
        }
        // The page reloads after this. The watcher must not ask about Margin's own change.
        crate::fswatch::note_written_file(&original);
        Ok(original.display().to_string())
    })
}

/// `kept` with the links to the audio and the pictures on this computer that only `gone` has. With
/// no link, nothing would play or delete those files again. None when there is nothing to add.
fn with_links_of(kept: &str, gone: &str) -> Option<String> {
    let front = |text: &str| serde_yaml::from_str::<serde_yaml::Value>(minutes_core::markdown::split_frontmatter(text).0).unwrap_or_default();
    let (has, had) = (front(kept), front(gone));
    let missing = [crate::localaudio::KEY, crate::capturelog::KEY].into_iter().filter(|key| has.get(key).is_none());
    missing.filter_map(|key| Some((key, had.get(key)?.as_str()?))).fold(None, |out, (key, value)| crate::localaudio::with_key(out.as_deref().unwrap_or(kept), key, value).or(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FM: &str = "---\ntitle: t\ndate: 2026-11-26T20:57:34+05:30\nduration: 5m\n---\n";

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-conflicts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_numbered_copy_is_found_only_beside_its_original() {
        let dir = folder("names");
        for f in ["Standup.md", "Standup (1).md", "Standup (2).md", "Plan (2).md", "Odd (0).md", "Odd.md", "Big (100).md", "Big.md", "x (1)", "x"] {
            std::fs::write(dir.join(f), FM).unwrap();
        }
        assert_eq!(original_of(&dir.join("Standup (1).md")), Some(dir.join("Standup.md")));
        assert_eq!(original_of(&dir.join("Standup (2).md")), Some(dir.join("Standup.md")));
        assert_eq!(original_of(&dir.join("Standup.md")), None);
        assert_eq!(original_of(&dir.join("Plan (2).md")), None, "a real name with a number and no original");
        assert_eq!(original_of(&dir.join("Odd (0).md")), None);
        assert_eq!(original_of(&dir.join("Big (100).md")), None);
        assert_eq!(original_of(&dir.join("x (1)")), None, "not Markdown");
        assert_eq!(original_of(&dir.join(" (1).md")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_differing_parts_are_named() {
        let a = "---\ntitle: A\n---\n\n## Summary\n\nS\n\n## Notes\n\n- one\n\n## Transcript\n\n[A 0:00] hi\n";
        let b = "---\ntitle: A\n---\n\n## Summary\n\nS\n\n## Notes\n\n- one\n- two\n\n## Transcript\n\n[A 0:00] hi\n";
        assert_eq!(differing_parts(a, b), vec!["Notes".to_string()]);
        assert!(differing_parts(a, a).is_empty());
        let c = a.replace("title: A", "title: B").replace("## Summary\n\nS\n\n", "");
        assert_eq!(differing_parts(a, &c), vec!["Frontmatter".to_string(), "Summary".to_string()]);
    }

    #[test]
    fn the_compare_view_gets_only_the_parts_that_differ() {
        let a = "---\ntitle: A\n---\n\n## Summary\n\nS\n\n## Notes\n\n- one\n\n## Transcript\n\n[A 0:00] hi\n";
        let c = a.replace("title: A", "title: B").replace("## Summary\n\nS\n\n", "");
        let differs = differing_parts(a, &c);
        let parts = |t: &str| parts_of(t, &differs).into_iter().map(|p| (p.heading, p.text)).collect::<Vec<_>>();
        assert_eq!(parts(a), vec![("Frontmatter".into(), Some("title: A".into())), ("Summary".into(), Some("S".into()))]);
        assert_eq!(parts(&c), vec![("Frontmatter".into(), Some("title: B".into())), ("Summary".into(), None)], "a missing section is None");
    }

    #[test]
    fn keeping_one_file_trashes_the_other_and_never_deletes() {
        let out = folder("keep");
        let bin = out.join(".test-trash");
        std::fs::create_dir_all(&bin).unwrap();
        // Stands in for the Trash: the file moves there, whole.
        let to_trash = |p: &Path| std::fs::rename(p, bin.join(p.file_name().unwrap())).map_err(|e| e.to_string());
        let tag = std::process::id();
        let original = out.join(format!("Sync {tag}.md"));
        let copy = out.join(format!("Sync {tag} (1).md"));
        let audio = original.with_extension("wav");
        std::fs::write(&original, format!("{FM}\n## Notes\n\nold\n")).unwrap();
        std::fs::write(&copy, format!("{FM}\n## Notes\n\nnew\n")).unwrap();
        std::fs::write(&audio, b"RIFF").unwrap();
        assert_eq!(keep_with(&copy, true, &to_trash).unwrap(), original.display().to_string());
        assert!(!copy.exists());
        assert!(std::fs::read_to_string(&original).unwrap().contains("new"), "the copy took the original's name");
        assert!(std::fs::read_to_string(bin.join(original.file_name().unwrap())).unwrap().contains("old"), "the original is in the Trash");
        assert!(audio.exists(), "the meeting's audio stays");

        std::fs::write(&copy, format!("{FM}\n## Notes\n\nnewer\n")).unwrap();
        keep_with(&copy, false, &to_trash).unwrap();
        assert!(!copy.exists());
        assert!(std::fs::read_to_string(bin.join(copy.file_name().unwrap())).unwrap().contains("newer"), "the copy is in the Trash");
        assert!(std::fs::read_to_string(&original).unwrap().contains("new"));
        assert!(keep_with(&copy, false, &to_trash).is_err(), "no copy left");

        // A Trash that refuses changes nothing.
        std::fs::write(&copy, FM).unwrap();
        assert!(keep_with(&copy, true, &|_| Err("no Trash".into())).is_err());
        assert!(copy.exists() && original.exists());
        for f in [&original, &copy, &audio] {
            let _ = std::fs::remove_file(f);
        }
    }

    /// The copy is from the other computer, or from before Margin moved the audio.
    #[test]
    fn the_kept_file_gets_the_links_that_only_the_other_one_has() {
        let dir = folder("links");
        let (original, copy) = (dir.join("Plan.md"), dir.join("Plan (1).md"));
        let gone = |p: &Path| std::fs::remove_file(p).map_err(|e| e.to_string());
        let links = "local_audio: \"/L/Plan.wav\"\nlocal_screens: \"job-1\"\n---\n";
        let linked = FM.replacen("---\n", "\u{0}", 1).replace("---\n", links).replace('\u{0}', "---\n");
        for keep_copy in [true, false] {
            let (mine, other) = if keep_copy { (&copy, &original) } else { (&original, &copy) };
            std::fs::write(mine, format!("{FM}\nkept\n")).unwrap();
            std::fs::write(other, format!("{linked}\ngone\n")).unwrap();
            keep_with(&copy, keep_copy, &gone).unwrap();
            assert_eq!(std::fs::read_to_string(&original).unwrap(), format!("{linked}\nkept\n"), "keep_copy: {keep_copy}");
        }
        let other = linked.replace("job-1", "job-2");
        assert_eq!(with_links_of(&linked, &other), None, "its own links stay");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_meetings_with_one_name_are_not_copies() {
        let dir = folder("two-meetings");
        let (first, second) = (dir.join("Plan.md"), dir.join("Plan (1).md"));
        let is_copy = |a: &str, b: &str| {
            std::fs::write(&first, a).unwrap();
            std::fs::write(&second, b).unwrap();
            original_of(&second).is_some()
        };
        assert!(is_copy(FM, &FM.replace("title: t", "title: Renamed")));
        assert!(is_copy(FM, &FM.replace("duration: 5m\n", "duration: 5m\nlocal_audio: /a/Plan.wav\n")), "a key that one side does not have");
        assert!(!is_copy(FM, &FM.replace("20:57", "21:57")), "another start");
        assert!(!is_copy(FM, &FM.replace("5m", "50m")), "another recording");
        let audio = |name: &str| FM.replace("duration", &format!("local_audio: /a/{name}\nduration"));
        assert!(!is_copy(&audio("Plan.wav"), &audio("Plan 2.wav")));
        let day = FM.replace("T20:57:34+05:30", "");
        assert!(is_copy(&day, &day));
        let day_only = day.replace("duration: 5m\n", "");
        assert!(!is_copy(&day_only, &day_only), "one day can have two meetings of one name");
        assert!(!is_copy("---\ntitle: t\n---\n", "---\ntitle: t\n---\n"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_choice_does_not_wait_for_a_running_summary() {
        let out = minutes_core::config::Config::load().output_dir;
        std::fs::create_dir_all(&out).unwrap();
        let (original, copy) = (out.join("conflict-running.md"), out.join("conflict-running (1).md"));
        for file in [&original, &copy] {
            std::fs::write(file, format!("{FM}text\n")).unwrap();
        }
        let _running = crate::summaries::start(&original.display().to_string()).unwrap();
        let refused = crate::commands::ops::keep_conflict(copy.display().to_string(), false).unwrap_err();
        assert!(refused.contains("writing the summary"), "{refused}");
        assert!(original.exists() && copy.exists());
        for file in [&original, &copy] {
            std::fs::remove_file(file).unwrap();
        }
    }
}
