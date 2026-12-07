//! What a recording leaves for its meeting file beyond the audio: the spans on Hold (D105)
//! and the screen snapshots (D107).
//!
//! The recorder saves one log per job in the drafts folder at Stop, as it does with the
//! notes draft. The meeting file does not exist before the worker writes it. When the job is
//! ready, `apply` moves the images into a folder beside the meeting file and writes the
//! `## Held` and `## Screens` sections before `## Transcript`. Search and the brain read the
//! meeting text, so the OCR text of each snapshot goes into the file, not only the image.
//! A failed job keeps its log for a retry, like the notes draft.

use crate::{corecfg, library, paths};
use chrono::{DateTime, Local};
use minutes_core::markdown::split_frontmatter;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One span on Hold. `at_secs` is the recorded time where the span sits: the transcript
/// goes on from there, as the held audio was never written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    pub from: DateTime<Local>,
    pub to: DateTime<Local>,
    pub at_secs: u64,
}

/// One screen snapshot. `file` is the image name inside the snapshot folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snap {
    pub at: DateTime<Local>,
    pub at_secs: u64,
    pub file: String,
    pub app: String,
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CaptureLog {
    pub holds: Vec<Hold>,
    /// Where the images wait until the meeting file exists.
    pub screens_dir: Option<PathBuf>,
    pub snaps: Vec<Snap>,
}

impl CaptureLog {
    fn is_empty(&self) -> bool {
        self.holds.is_empty() && self.snaps.is_empty()
    }
}

fn log_path(dir: &Path, job_id: &str) -> PathBuf {
    dir.join(format!("{job_id}.capture.json"))
}

/// The folder for the snapshots of a meeting file: `<name>.screens` beside it, the way
/// core names the other files of a meeting (`<name>.wav`, `<name>.voice.wav`).
pub fn screens_dir_for(meeting: &Path) -> PathBuf {
    meeting.with_extension("screens")
}

/// The snapshot folders to delete with audio that "Keep audio" removed: the folder of each
/// meeting whose recording (`<name>.wav` or `<name>.mov`) went. A stem
/// (`<name>.voice.wav`) names no folder of its own.
pub fn screens_of_removed_audio(removed: &[PathBuf]) -> Vec<PathBuf> {
    removed
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "wav" || e == "mov"))
        .map(|p| screens_dir_for(&p.with_extension("md")))
        .filter(|d| d.is_dir())
        .collect()
}

pub fn save(job_id: &str, log: &CaptureLog) {
    if let Err(error) = save_in(&paths::drafts_dir(), job_id, log) {
        tracing::warn!(%error, job = job_id, "could not keep the holds and snapshots of the recording");
    }
}

fn save_in(dir: &Path, job_id: &str, log: &CaptureLog) -> std::io::Result<()> {
    if log.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let json = serde_json::to_vec_pretty(log).map_err(std::io::Error::other)?;
    crate::fsutil::write_atomic(&log_path(dir, job_id), &json, Some(0o600))
}

/// Put the holds and the snapshots of `job_id` into its finished meeting file `out`.
pub fn apply(job_id: &str, out: &Path) {
    match apply_in(&paths::drafts_dir(), job_id, out) {
        Ok(true) => {
            let _ = minutes_core::derived::refresh_derived_views(out, &corecfg::load(), &Default::default());
        }
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, job = job_id, "could not write the holds and snapshots into the meeting"),
    }
}

/// True when the file changed. The log goes only after the file has the sections, so a
/// failure leaves everything for the next try.
fn apply_in(dir: &Path, job_id: &str, out: &Path) -> Result<bool, String> {
    let path = log_path(dir, job_id);
    let Ok(raw) = std::fs::read(&path) else { return Ok(false) };
    let log: CaptureLog = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    let snaps = move_images(&log, out)?;
    let changed = crate::fsutil::with_file_lock(out, || -> Result<bool, String> {
        let content = std::fs::read_to_string(out).map_err(|e| e.to_string())?;
        let mut updated = content.clone();
        if !log.holds.is_empty() {
            updated = upsert_section(&updated, HELD_HEADING, &held_body(&log.holds));
        }
        if !snaps.is_empty() {
            updated = upsert_section(&updated, SCREENS_HEADING, &screens_body(&snaps, out));
        }
        if updated == content {
            return Ok(false);
        }
        crate::fsutil::write_atomic(out, updated.as_bytes(), None).map_err(|e| e.to_string())?;
        Ok(true)
    })?;
    let _ = std::fs::remove_file(&path);
    if let Some(src) = &log.screens_dir {
        // Only an empty folder goes: an image that could not move stays where it is.
        let _ = std::fs::remove_dir(src);
    }
    Ok(changed)
}

/// Moves each image into the meeting's snapshot folder. Returns the snapshots whose image
/// is there now. An image that is gone (a crash before it was written) is left out.
fn move_images(log: &CaptureLog, out: &Path) -> Result<Vec<Snap>, String> {
    if log.snaps.is_empty() {
        return Ok(Vec::new());
    }
    let dest = screens_dir_for(out);
    std::fs::create_dir_all(&dest).map_err(|e| format!("could not make {}: {e}", dest.display()))?;
    let mut kept = Vec::new();
    for snap in &log.snaps {
        let target = dest.join(&snap.file);
        if !target.exists() {
            let Some(src) = log.screens_dir.as_ref().map(|d| d.join(&snap.file)).filter(|p| p.is_file()) else {
                continue;
            };
            if std::fs::rename(&src, &target).is_err() {
                std::fs::copy(&src, &target).map_err(|e| format!("could not copy {}: {e}", src.display()))?;
                let _ = std::fs::remove_file(&src);
            }
        }
        kept.push(snap.clone());
    }
    Ok(kept)
}

pub const HELD_HEADING: &str = "Held";
pub const SCREENS_HEADING: &str = "Screens";

/// Recorded time as core writes it in the transcript: `m:ss`, the minutes not capped.
fn transcript_time(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn span_length(from: DateTime<Local>, to: DateTime<Local>) -> String {
    let minutes = ((to - from).num_seconds().max(0) + 30) / 60;
    match minutes {
        0 => "under a minute".into(),
        1 => "1 min".into(),
        m => format!("{m} min"),
    }
}

fn held_body(holds: &[Hold]) -> String {
    holds
        .iter()
        .map(|h| {
            format!(
                "- {} to {} ({}). Not recorded. The transcript goes on at {}.",
                h.from.format("%H:%M"),
                h.to.format("%H:%M"),
                span_length(h.from, h.to),
                transcript_time(h.at_secs)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A link that Markdown and Obsidian both read: the path relative to the meeting file, with
/// the characters that end a link destination escaped.
fn relative_link(meeting: &Path, file: &str) -> String {
    let folder = screens_dir_for(meeting).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    format!("{folder}/{file}").replace('%', "%25").replace(' ', "%20").replace('(', "%28").replace(')', "%29")
}

fn screens_body(snaps: &[Snap], meeting: &Path) -> String {
    snaps
        .iter()
        .map(|s| {
            let what = match (s.app.trim(), s.title.trim()) {
                ("", "") => String::new(),
                (app, "") | ("", app) => format!(" · {app}"),
                (app, title) => format!(" · {app}, {title}"),
            };
            let mut block = format!(
                "### {}{what}\n\nAt {} in the recording.\n\n![Screen at {}]({})",
                s.at.format("%H:%M:%S"),
                transcript_time(s.at_secs),
                s.at.format("%H:%M"),
                relative_link(meeting, &s.file)
            );
            let text: Vec<&str> = s.text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
            if !text.is_empty() {
                // A quote keeps every line off column 0, so no text from the screen can
                // start a heading or a code fence in the meeting file.
                block.push_str("\n\n");
                block.push_str(&text.iter().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n"));
            }
            block
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Replace the section `heading`, or insert it before `## Transcript` (at the end when the
/// file has none). Every other byte stays.
fn upsert_section(content: &str, heading: &str, body: &str) -> String {
    let (_, file_body) = split_frontmatter(content);
    let head_len = content.len() - file_body.len();
    let spans = library::section_spans(file_body);
    let block = format!("## {heading}\n\n{}\n\n", body.trim_end());
    let (start, end) = match spans.iter().find(|s| s.heading == heading) {
        Some(s) => (s.start, s.end),
        None => {
            let at = spans.iter().find(|s| s.heading == "Transcript").map_or(file_body.len(), |s| s.start);
            (at, at)
        }
    };
    let mut out = String::with_capacity(content.len() + block.len() + 2);
    out.push_str(&content[..head_len + start]);
    if start == file_body.len() && !out.ends_with("\n\n") {
        out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
    }
    out.push_str(&block);
    out.push_str(&content[head_len + end..]);
    if end == file_body.len() {
        while out.ends_with("\n\n") {
            out.pop();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// A test folder that goes when the test ends.
    pub(crate) struct TmpRoot(pub PathBuf);
    impl TmpRoot {
        pub fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TmpRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const FILE: &str = "---\ntitle: T\ntype: meeting\n---\n\n## Summary\n\nS\n\n## Notes\n\n- a\n\n## Transcript\n\n[SPEAKER_0 0:00] hi\n";

    fn at(h: u32, m: u32, s: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 7, h, m, s).unwrap()
    }

    #[test]
    fn a_section_goes_before_the_transcript_and_replaces_itself() {
        let once = upsert_section(FILE, "Held", "- one");
        assert_eq!(once, "---\ntitle: T\ntype: meeting\n---\n\n## Summary\n\nS\n\n## Notes\n\n- a\n\n## Held\n\n- one\n\n## Transcript\n\n[SPEAKER_0 0:00] hi\n");
        let twice = upsert_section(&once, "Held", "- two");
        assert_eq!(twice, once.replace("- one", "- two"));
        // No transcript: at the end, with one blank line before it.
        let short = "---\ntitle: T\n---\n\n## Notes\n\n- a\n";
        assert_eq!(upsert_section(short, "Held", "- one"), "---\ntitle: T\n---\n\n## Notes\n\n- a\n\n## Held\n\n- one\n");
        // The library still reads every section.
        let headings: Vec<String> = library::sections(split_frontmatter(&twice).1).into_iter().map(|s| s.heading).collect();
        assert_eq!(headings, ["Summary", "Notes", "Held", "Transcript"]);
    }

    #[test]
    fn a_hold_says_when_and_where_the_transcript_goes_on() {
        let holds = [
            Hold { from: at(10, 32, 0), to: at(10, 47, 10), at_secs: 750 },
            Hold { from: at(11, 0, 0), to: at(11, 0, 20), at_secs: 3725 },
        ];
        assert_eq!(
            held_body(&holds),
            "- 10:32 to 10:47 (15 min). Not recorded. The transcript goes on at 12:30.\n- 11:00 to 11:00 (under a minute). Not recorded. The transcript goes on at 62:05."
        );
    }

    #[test]
    fn a_snapshot_has_its_time_its_image_and_its_text_in_a_quote() {
        let meeting = Path::new("/m/2026-12-07 weekly (sync).md");
        let snap = Snap { at: at(10, 32, 15), at_secs: 90, file: "103215.png".into(), app: "zoom.us".into(), title: "Weekly sync".into(), text: "Q4 plan\n\n## not a heading\n```\n".into() };
        let body = screens_body(&[snap], meeting);
        assert_eq!(
            body,
            "### 10:32:15 · zoom.us, Weekly sync\n\nAt 1:30 in the recording.\n\n![Screen at 10:32](2026-12-07%20weekly%20%28sync%29.screens/103215.png)\n\n> Q4 plan\n> ## not a heading\n> ```"
        );
        // Written into a file, the text cannot start a section.
        let file = upsert_section(FILE, SCREENS_HEADING, &body);
        let headings: Vec<String> = library::sections(split_frontmatter(&file).1).into_iter().map(|s| s.heading).collect();
        assert_eq!(headings, ["Summary", "Notes", "Screens", "Transcript"]);
        let no_text = Snap { at: at(9, 0, 0), at_secs: 0, file: "090000.png".into(), app: String::new(), title: String::new(), text: "  \n".into() };
        assert_eq!(screens_body(&[no_text], Path::new("/m/a.md")), "### 09:00:00\n\nAt 0:00 in the recording.\n\n![Screen at 09:00](a.screens/090000.png)");
    }

    #[test]
    fn apply_moves_the_images_writes_the_sections_and_drops_the_log() {
        let root = std::env::temp_dir().join(format!("margin-capturelog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let tmp = TmpRoot(root);
        let drafts = tmp.path().join("drafts");
        let waiting = drafts.join("screens-1");
        std::fs::create_dir_all(&waiting).unwrap();
        std::fs::write(waiting.join("103215.png"), b"png").unwrap();
        let out = tmp.path().join("meeting.md");
        std::fs::write(&out, FILE).unwrap();
        let log = CaptureLog {
            holds: vec![Hold { from: at(10, 0, 0), to: at(10, 5, 0), at_secs: 60 }],
            screens_dir: Some(waiting.clone()),
            snaps: vec![
                Snap { at: at(10, 32, 15), at_secs: 90, file: "103215.png".into(), app: "zoom.us".into(), title: String::new(), text: "Hello".into() },
                // Its image was never written: it is left out, and nothing fails.
                Snap { at: at(10, 33, 0), at_secs: 95, file: "103300.png".into(), app: String::new(), title: String::new(), text: String::new() },
            ],
        };
        save_in(&drafts, "job1", &log).unwrap();
        assert!(apply_in(&drafts, "job1", &out).unwrap());
        assert_eq!(std::fs::read(tmp.path().join("meeting.screens/103215.png")).unwrap(), b"png");
        assert!(!waiting.exists(), "the empty waiting folder goes");
        assert!(!log_path(&drafts, "job1").exists());
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(text.contains("## Held\n\n- 10:00 to 10:05 (5 min). Not recorded. The transcript goes on at 1:00.\n\n## Screens\n\n### 10:32:15 · zoom.us\n"), "{text}");
        assert!(!text.contains("103300"));
        assert!(text.ends_with("## Transcript\n\n[SPEAKER_0 0:00] hi\n"));
        // A second run has no log and changes nothing.
        assert!(!apply_in(&drafts, "job1", &out).unwrap());
        // An empty log is never saved.
        save_in(&drafts, "job2", &CaptureLog::default()).unwrap();
        assert!(!log_path(&drafts, "job2").exists());
        // When "Keep audio" removes the recording, the snapshots go with it. A stem names
        // no folder, and a meeting without snapshots has none to delete.
        let removed = [tmp.path().join("meeting.wav"), tmp.path().join("meeting.voice.wav"), tmp.path().join("other.wav")];
        assert_eq!(screens_of_removed_audio(&removed), vec![tmp.path().join("meeting.screens")]);
    }
}
