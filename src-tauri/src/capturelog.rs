//! What a recording leaves for its meeting file beyond the audio: the spans on Hold (D205)
//! and the screen snapshots (D207).
//!
//! The log of the running recording is `current.capture.json` in the drafts folder. The recorder
//! writes it with each snapshot and at Stop, before the queue takes the audio, and then gives it
//! the name of the job. The meeting file does not exist before the worker writes it. When the job
//! is ready, `apply` writes the `## Held` section before `## Transcript`. A failed job keeps its
//! log for a retry, like the notes draft.
//!
//! A recording that made no job keeps its images. Its log gets the name of the audio that Margin
//! put away, so a meeting that the user makes from that audio has them (`settle`, D229).
//!
//! The snapshots stay on this computer (D222). The images and their text go into a folder of
//! the job in the local audio folder (`paths::local_audio_dir`), and the meeting file gets only
//! the name of that folder (`local_screens`). The meetings folder can sync, and Ask, the MCP
//! server and the summary read the meeting file, so nothing from the screen is in it.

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
    /// The job of the recording has the same time as its `recording_started_at`.
    #[serde(default)]
    pub started_at: Option<DateTime<Local>>,
}

impl CaptureLog {
    fn is_empty(&self) -> bool {
        self.holds.is_empty() && self.snaps.is_empty()
    }
}

/// How the file name of a log ends in the drafts folder.
pub const LOG: &str = ".capture.json";

/// In place of a job id in the name of the log, until the recording has a job.
pub const CURRENT: &str = "current";

fn log_path(dir: &Path, job_id: &str) -> PathBuf {
    dir.join(format!("{job_id}{LOG}"))
}

/// The frontmatter key with the name of the snapshot folder.
pub const KEY: &str = "local_screens";
/// The snapshots as text, in their folder with the images.
const TEXT_FILE: &str = "screens.md";

/// The first builds with snapshots kept them in `<name>.screens` beside the meeting file.
pub fn screens_dir_for(meeting: &Path) -> PathBuf {
    meeting.with_extension("screens")
}

fn screens_root(local: &Path) -> PathBuf {
    local.join("screens")
}

/// The snapshot folder that the meeting names. The file can come from another computer, so
/// only a plain name counts, and it leads nowhere but into Margin's own folder.
fn linked_in(content: &str, local: &Path) -> Option<PathBuf> {
    linked_under(content, &paths::audio_roots(local))
}

fn linked_under(content: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let value: serde_yaml::Value = serde_yaml::from_str(split_frontmatter(content).0).ok()?;
    let name = plain(value.get(KEY)?.as_str()?)?;
    roots.iter().map(|root| screens_root(root).join(name)).find(|dir| std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()))
}

fn plain(name: &str) -> Option<&str> {
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(name)
}

/// Every snapshot folder of the meeting: the one in `local`, and one beside the file.
pub fn folders_of(meeting: &Path, local: &Path) -> Vec<PathBuf> {
    let linked = std::fs::read_to_string(meeting).ok().and_then(|c| linked_in(&c, local));
    linked.into_iter().chain(Some(screens_dir_for(meeting)).filter(|d| d.is_dir())).collect()
}

/// The snapshot folder in `local` that goes to the Trash with the meeting. None when another
/// meeting beside it names the same folder, as a conflict copy does (`localaudio::owned_files`).
pub fn owned_folder(meeting: &Path, local: &Path) -> Option<PathBuf> {
    let dir = linked_in(&std::fs::read_to_string(meeting).ok()?, local)?;
    (!crate::localaudio::beside_another(meeting, &|c| linked_in(c, local).as_ref() == Some(&dir))).then_some(dir)
}

/// The snapshots of a meeting, for its page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Screens {
    pub folder: PathBuf,
    /// Markdown with the time, the window and the text of each snapshot, without the images.
    pub text: String,
}

pub fn screens_of(content: &str, local: &Path) -> Option<Screens> {
    let folder = linked_in(content, local)?;
    let text = std::fs::read_to_string(folder.join(TEXT_FILE)).ok()?;
    let text = text.lines().filter(|l| !l.starts_with(IMAGE)).collect::<Vec<_>>().join("\n");
    Some(Screens { folder, text })
}

/// `content` with the image links of the first builds on the new name of the meeting, whose
/// `.screens` folder has it too.
pub fn with_new_name(content: &str, old: &str, new: &str) -> String {
    let forms = [(format!("]({old}.screens/"), format!("]({new}.screens/")), (format!("]({}.screens/", encoded(old)), format!("]({}.screens/", encoded(new)))];
    let line = |line: &str| match forms.iter().find(|(from, _)| line.starts_with(IMAGE) && line.contains(from.as_str())) {
        Some((from, to)) => line.replacen(from.as_str(), to, 1),
        None => line.to_string(),
    };
    content.split_inclusive('\n').map(line).collect()
}

fn encoded(name: &str) -> String {
    name.replace(' ', "%20")
}

/// `content` without the `## Screens` section that the first builds with snapshots wrote. A
/// section with that name that the user wrote stays.
pub fn without_screens(content: String) -> String {
    let (_, body) = split_frontmatter(&content);
    let head = content.len() - body.len();
    match library::section_spans(body).iter().find(|s| s.heading == "Screens" && body[s.start..s.end].contains(IMAGE)) {
        Some(s) => format!("{}{}", &content[..head + s.start], &content[head + s.end..]),
        None => content,
    }
}

/// The snapshot folders to delete with audio that "Keep audio" removed: the folders of each
/// meeting whose recording (`<name>.wav` or `<name>.mov`) went. A stem
/// (`<name>.voice.wav`) names no folder of its own.
pub fn screens_of_removed_audio(removed: &[PathBuf], local: &Path) -> Vec<PathBuf> {
    removed
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "wav" || e == "mov"))
        .flat_map(|p| folders_of(&p.with_extension("md"), local))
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
    match apply_in(&paths::drafts_dir(), &paths::local_audio_dir(), job_id, out) {
        Ok(true) => {
            let _ = minutes_core::derived::refresh_derived_views(out, &corecfg::load(), &Default::default());
        }
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, job = job_id, "could not write the holds and snapshots into the meeting"),
    }
}

/// True when the file changed. The log goes only after the file has the section, so a
/// failure leaves everything for the next try.
fn apply_in(dir: &Path, local: &Path, job_id: &str, out: &Path) -> Result<bool, String> {
    let path = log_path(dir, job_id);
    let Ok(raw) = std::fs::read(&path) else { return Ok(false) };
    let log: CaptureLog = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    let dest = screens_root(local).join(plain(job_id).ok_or_else(|| format!("{job_id} cannot name a folder"))?);
    let snaps = there(&log, &dest);
    // The name of the folder goes into the file before the first image goes into the folder. So a
    // crash leaves no image that the meeting does not name, and a delete finds them all.
    let changed = crate::fsutil::with_file_lock(out, || -> Result<bool, String> {
        let content = std::fs::read_to_string(out).map_err(|e| e.to_string())?;
        let mut updated = content.clone();
        if !log.holds.is_empty() {
            updated = upsert_section(&updated, HELD_HEADING, &held_body(&log.holds));
        }
        if !snaps.is_empty() {
            updated = crate::localaudio::with_key(&updated, KEY, job_id).ok_or("the meeting file has no frontmatter")?;
        }
        if updated == content {
            return Ok(false);
        }
        crate::fsutil::write_atomic(out, updated.as_bytes(), None).map_err(|e| e.to_string())?;
        Ok(true)
    })?;
    keep_snaps(&log, &snaps, &dest)?;
    let _ = std::fs::remove_file(&path);
    if let Some(src) = &log.screens_dir {
        // Only an empty folder goes: an image that could not move stays where it is.
        let _ = std::fs::remove_dir(src);
    }
    Ok(changed)
}

fn waiting(log: &CaptureLog, snap: &Snap) -> Option<PathBuf> {
    log.screens_dir.as_ref().map(|dir| dir.join(&snap.file)).filter(|image| image.is_file())
}

/// The snapshots with an image, in its waiting place or in `dest`. An image that is gone (a crash
/// before it was written) is left out.
fn there(log: &CaptureLog, dest: &Path) -> Vec<Snap> {
    log.snaps.iter().filter(|snap| waiting(log, snap).is_some() || dest.join(&snap.file).exists()).cloned().collect()
}

/// Moves the images into `dest`, the folder of the job, with the text of all of them.
fn keep_snaps(log: &CaptureLog, snaps: &[Snap], dest: &Path) -> Result<(), String> {
    if snaps.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("could not make {}: {e}", dest.display()))?;
    for snap in snaps {
        let target = dest.join(&snap.file);
        let Some(src) = waiting(log, snap).filter(|_| !target.exists()) else { continue };
        if std::fs::rename(&src, &target).is_err() {
            std::fs::copy(&src, &target).map_err(|e| format!("could not copy {}: {e}", src.display()))?;
            let _ = std::fs::remove_file(&src);
        }
    }
    crate::fsutil::write_atomic(&dest.join(TEXT_FILE), screens_body(snaps).as_bytes(), Some(0o600)).map_err(|e| e.to_string())
}

/// How the folder in `drafts` starts where the images of a recording wait.
pub const WAITING: &str = "screens-";

fn log_in(path: &Path) -> Option<CaptureLog> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The meeting of `job_id` is in the Trash: its log goes, with the images that still wait.
pub fn forget(drafts: &Path, job_id: &str) -> std::io::Result<()> {
    let path = log_path(drafts, job_id);
    let waits = log_in(&path).and_then(|log| Some(drafts.join(log.screens_dir?.file_name()?))).filter(|dir| is_waiting(dir));
    waits.map_or(Ok(()), |dir| gone(std::fs::remove_dir_all(dir)))?;
    gone(std::fs::remove_file(path))
}

fn is_waiting(dir: &Path) -> bool {
    dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(WAITING))
}

fn gone(removed: std::io::Result<()>) -> std::io::Result<()> {
    removed.or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
}

/// The recording was too short to keep, so its images and its log go.
pub fn discard(log: &CaptureLog) {
    let gone = forget(&paths::drafts_dir(), CURRENT).and_then(|()| log.screens_dir.as_ref().map_or(Ok(()), |dir| gone(std::fs::remove_dir_all(dir))));
    if let Err(error) = gone {
        tracing::warn!(%error, "could not delete the snapshots of a recording that was too short");
    }
}

/// The recording is the job `job_id` now.
pub fn hand_over(job_id: &str, log: &CaptureLog) {
    let drafts = paths::drafts_dir();
    let done = save_in(&drafts, job_id, log).and_then(|()| gone(std::fs::remove_file(log_path(&drafts, CURRENT)))).or_else(|_| give_in(&drafts, CURRENT, job_id));
    if let Err(error) = done {
        tracing::warn!(%error, job = job_id, "could not give the holds and snapshots to the job");
    }
}

/// The job `job_id` makes a meeting from `audio`, which Margin put away.
pub fn give_to_job(audio: &Path, job_id: &str) {
    if let Some(Err(error)) = stem(audio).map(|from| give_in(&paths::drafts_dir(), &from, job_id)) {
        tracing::warn!(%error, job = job_id, "could not give the holds and snapshots to the job");
    }
}

/// The log of `from` is the log of `to` now. A log of another recording is never replaced.
fn give_in(drafts: &Path, from: &str, to: &str) -> std::io::Result<()> {
    let (from, to) = (log_path(drafts, from), log_path(drafts, to));
    if !to.exists() {
        return gone(std::fs::rename(from, to));
    }
    let same = log_in(&from).zip(log_in(&to)).is_some_and(|(a, b)| a.screens_dir == b.screens_dir);
    if same { gone(std::fs::remove_file(from)) } else { Ok(()) }
}

/// At launch, before a recording can start: a crash can leave the log of a recording that has a
/// job already. While its audio is in its first place, the log waits with it.
pub fn settle_at_launch() {
    if crate::recorder::leftover().is_empty() && matches!(minutes_core::pid::check_recording(), Ok(None)) {
        settle(None);
    }
}

/// The recording ended without `hand_over`, and `audio` is where its sound is now. The next
/// recording needs the name of the log, so the log goes to the job of the recording, or to
/// the audio, or stays under the name of its images.
pub fn settle(audio: Option<&Path>) {
    let drafts = paths::drafts_dir();
    if log_path(&drafts, CURRENT).exists() {
        let jobs = minutes_core::jobs::display_jobs(None, true);
        let started = jobs.iter().filter_map(|j| Some((j.id.as_str(), j.recording_started_at?))).collect::<Vec<_>>();
        settle_in(&drafts, &started, audio);
    }
}

fn settle_in(drafts: &Path, jobs: &[(&str, DateTime<Local>)], audio: Option<&Path>) {
    let log = log_in(&log_path(drafts, CURRENT)).unwrap_or_default();
    let job = jobs.iter().find(|(_, at)| Some(*at) == log.started_at).map(|(id, _)| id.to_string());
    for to in [job, audio.and_then(stem), log.screens_dir.as_deref().and_then(stem)].into_iter().flatten() {
        if let Err(error) = give_in(drafts, CURRENT, &to) {
            tracing::warn!(%error, to, "could not give the holds and snapshots to their recording");
        }
        if !log_path(drafts, CURRENT).exists() {
            return;
        }
    }
}

fn stem(path: &Path) -> Option<String> {
    Some(path.file_stem()?.to_str()?.to_string())
}

const HELD_HEADING: &str = "Held";
/// How the line with the image of a snapshot starts.
const IMAGE: &str = "![Screen at ";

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

fn screens_body(snaps: &[Snap]) -> String {
    snaps
        .iter()
        .map(|s| {
            let what = match (s.app.trim(), s.title.trim()) {
                ("", "") => String::new(),
                (app, "") | ("", app) => format!(" · {app}"),
                (app, title) => format!(" · {app}, {title}"),
            };
            let mut block = format!(
                "### {}{what}\n\nAt {} in the recording.\n\n{IMAGE}{}]({})",
                s.at.format("%H:%M:%S"),
                transcript_time(s.at_secs),
                s.at.format("%H:%M"),
                s.file
            );
            let text: Vec<&str> = s.text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
            if !text.is_empty() {
                // A quote keeps every line off column 0, so no text from the screen can
                // start a heading or a code fence.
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
        let snap = Snap { at: at(10, 32, 15), at_secs: 90, file: "103215.png".into(), app: "zoom.us".into(), title: "Weekly sync".into(), text: "Q4 plan\n\n## not a heading\n```\n".into() };
        let body = screens_body(&[snap]);
        assert_eq!(
            body,
            "### 10:32:15 · zoom.us, Weekly sync\n\nAt 1:30 in the recording.\n\n![Screen at 10:32](103215.png)\n\n> Q4 plan\n> ## not a heading\n> ```"
        );
        let no_text = Snap { at: at(9, 0, 0), at_secs: 0, file: "090000.png".into(), app: String::new(), title: String::new(), text: "  \n".into() };
        assert_eq!(screens_body(&[no_text]), "### 09:00:00\n\nAt 0:00 in the recording.\n\n![Screen at 09:00](090000.png)");
    }

    #[test]
    fn the_snapshots_stay_in_margins_folder_and_nothing_from_the_screen_is_in_the_meeting() {
        let root = std::env::temp_dir().join(format!("margin-capturelog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let tmp = TmpRoot(root);
        let drafts = tmp.path().join("drafts");
        let local = tmp.path().join("audio");
        let waiting = drafts.join("screens-1");
        std::fs::create_dir_all(&waiting).unwrap();
        std::fs::write(waiting.join("103215.png"), b"png").unwrap();
        let out = tmp.path().join("meeting.md");
        std::fs::write(&out, FILE).unwrap();
        let log = CaptureLog {
            holds: vec![Hold { from: at(10, 0, 0), to: at(10, 5, 0), at_secs: 60 }],
            screens_dir: Some(waiting.clone()),
            started_at: None,
            snaps: vec![
                Snap { at: at(10, 32, 15), at_secs: 90, file: "103215.png".into(), app: "zoom.us".into(), title: String::new(), text: "Hello".into() },
                // Its image was never written: it is left out, and nothing fails.
                Snap { at: at(10, 33, 0), at_secs: 95, file: "103300.png".into(), app: String::new(), title: String::new(), text: String::new() },
            ],
        };
        save_in(&drafts, "job-1", &log).unwrap();
        assert!(apply_in(&drafts, &local, "job-1", &out).unwrap());
        let folder = local.join("screens/job-1");
        assert_eq!(std::fs::read(folder.join("103215.png")).unwrap(), b"png");
        assert!(!screens_dir_for(&out).exists(), "no picture beside a meeting that can sync");
        assert!(!waiting.exists(), "the empty waiting folder goes");
        assert!(!log_path(&drafts, "job-1").exists());
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(text.contains("## Held\n\n- 10:00 to 10:05 (5 min). Not recorded. The transcript goes on at 1:00.\n\n## Transcript"), "{text}");
        assert!(text.contains("local_screens: \"job-1\"\n---\n"), "{text}");
        for of_the_screen in ["Hello", "zoom.us", "103215", "## Screens"] {
            assert!(!text.contains(of_the_screen), "{of_the_screen}: {text}");
        }
        assert_eq!(
            screens_of(&text, &local),
            Some(Screens { folder: folder.clone(), text: "### 10:32:15 · zoom.us\n\nAt 1:30 in the recording.\n\n\n> Hello".into() })
        );
        assert!(text.ends_with("## Transcript\n\n[SPEAKER_0 0:00] hi\n"));
        // A second run has no log and changes nothing.
        assert!(!apply_in(&drafts, &local, "job-1", &out).unwrap());
        // An empty log is never saved.
        save_in(&drafts, "job2", &CaptureLog::default()).unwrap();
        assert!(!log_path(&drafts, "job2").exists());
        // When "Keep audio" removes the recording, the snapshots go with it. A stem names
        // no folder, and a meeting without snapshots has none to delete.
        let removed = [tmp.path().join("meeting.wav"), tmp.path().join("meeting.voice.wav"), tmp.path().join("other.wav")];
        assert_eq!(screens_of_removed_audio(&removed, &local), vec![folder.clone()]);
        // The Trash takes them with the last meeting that names them.
        let copy = tmp.path().join("meeting (1).md");
        std::fs::copy(&out, &copy).unwrap();
        assert_eq!(owned_folder(&out, &local), None);
        std::fs::remove_file(&copy).unwrap();
        assert_eq!(owned_folder(&out, &local), Some(folder));
    }

    fn one_picture(drafts: &Path, name: &str) -> CaptureLog {
        let dir = drafts.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("103215.png"), b"png").unwrap();
        let snap = Snap { at: at(10, 32, 15), at_secs: 90, file: "103215.png".into(), app: String::new(), title: String::new(), text: String::new() };
        CaptureLog { screens_dir: Some(dir), snaps: vec![snap], ..Default::default() }
    }

    #[test]
    fn an_image_moves_only_after_the_meeting_names_its_folder() {
        let tmp = TmpRoot(std::env::temp_dir().join(format!("margin-capturelog-order-{}", std::process::id())));
        let (drafts, local) = (tmp.path().join("drafts"), tmp.path().join("audio"));
        let log = one_picture(&drafts, "screens-1");
        let image = log.screens_dir.as_ref().unwrap().join("103215.png");
        save_in(&drafts, "job-1", &log).unwrap();
        let out = tmp.path().join("meeting.md");
        std::fs::write(&out, "no frontmatter").unwrap();
        assert!(apply_in(&drafts, &local, "job-1", &out).is_err());
        assert!(image.is_file(), "nothing would lead from the meeting to it");

        // The folder cannot be made: the next try has all it needs.
        std::fs::write(&out, FILE).unwrap();
        std::fs::write(&local, "in the way").unwrap();
        assert!(apply_in(&drafts, &local, "job-1", &out).is_err());
        assert!(image.is_file() && std::fs::read_to_string(&out).unwrap().contains("local_screens: \"job-1\""));
        std::fs::remove_file(&local).unwrap();
        apply_in(&drafts, &local, "job-1", &out).unwrap();
        assert_eq!(owned_folder(&out, &local), Some(local.join("screens/job-1")));
        assert!(!image.exists() && !log_path(&drafts, "job-1").exists());

        save_in(&drafts, "job-2", &one_picture(&drafts, "screens-2")).unwrap();
        forget(&drafts, "job-2").unwrap();
        assert_eq!(std::fs::read_dir(&drafts).unwrap().count(), 0);
        assert!(forget(&drafts, "job-2").is_ok());
        // A log leads nowhere but into the drafts folder.
        let outside = one_picture(tmp.path(), "private");
        save_in(&drafts, "job-3", &outside).unwrap();
        forget(&drafts, "job-3").unwrap();
        assert!(outside.screens_dir.unwrap().is_dir());
    }

    #[test]
    fn the_log_of_a_recording_with_no_hand_over_goes_to_its_job_or_its_audio() {
        let tmp = TmpRoot(std::env::temp_dir().join(format!("margin-capturelog-settle-{}", std::process::id())));
        let drafts = tmp.path().join("drafts");
        let current = |folder: &str, second| save_in(&drafts, CURRENT, &CaptureLog { started_at: Some(at(10, 0, second)), ..one_picture(&drafts, folder) }).unwrap();
        let folder_of = |id: &str| log_in(&log_path(&drafts, id)).and_then(|log| log.screens_dir).and_then(|dir| Some(dir.file_name()?.to_str()?.to_string()));
        let audio = tmp.path().join("2026-12-28-101500-interrupted.wav");
        let jobs = [("job-1", at(10, 0, 1)), ("job-2", at(10, 0, 2))];

        // A crash after the queue took the audio.
        current("screens-2", 2);
        settle_in(&drafts, &jobs, None);
        assert_eq!(folder_of("job-2").as_deref(), Some("screens-2"));

        // A crash before that, or a queue that failed.
        current("screens-3", 3);
        settle_in(&drafts, &jobs, Some(&audio));
        assert_eq!(folder_of("2026-12-28-101500-interrupted").as_deref(), Some("screens-3"));

        // Its audio is gone, or its job has the log of other pictures.
        current("screens-4", 4);
        settle_in(&drafts, &jobs, None);
        assert_eq!(folder_of("screens-4").as_deref(), Some("screens-4"));
        current("screens-5", 1);
        save_in(&drafts, "job-1", &one_picture(&drafts, "screens-1")).unwrap();
        settle_in(&drafts, &jobs, None);
        assert_eq!(folder_of("job-1").as_deref(), Some("screens-1"));
        assert_eq!(folder_of("screens-5").as_deref(), Some("screens-5"));
        for n in 1..=5 {
            assert!(drafts.join(format!("screens-{n}/103215.png")).is_file(), "{n}");
        }

        // A crash between the log of the job and the end of `hand_over` leaves one log twice.
        std::fs::copy(log_path(&drafts, "job-2"), log_path(&drafts, CURRENT)).unwrap();
        give_in(&drafts, CURRENT, "job-2").unwrap();
        assert!(folder_of(CURRENT).is_none() && folder_of("job-2").is_some());
    }

    #[test]
    fn the_links_of_an_old_meeting_follow_its_new_name() {
        let old = "![Screen at 10:32](My plan.screens/1.png)\r\n![Screen at 10:33](My%20plan.screens/2.png)\n![mine](My plan.screens/3.png)\n";
        assert_eq!(
            with_new_name(old, "My plan", "My plan-2"),
            "![Screen at 10:32](My plan-2.screens/1.png)\r\n![Screen at 10:33](My%20plan-2.screens/2.png)\n![mine](My plan.screens/3.png)\n"
        );
    }

    #[test]
    fn pictures_in_the_place_of_an_earlier_build_still_count() {
        let tmp = TmpRoot(std::env::temp_dir().join(format!("margin-capturelog-roots-{}", std::process::id())));
        let roots = [tmp.path().join("new"), tmp.path().join("old")];
        std::fs::create_dir_all(roots[1].join("screens/job-1")).unwrap();
        let named = crate::localaudio::with_key(FILE, KEY, "job-1").unwrap();
        assert_eq!(linked_under(&named, &roots), Some(roots[1].join("screens/job-1")));
    }

    #[test]
    fn a_meeting_from_elsewhere_names_no_folder_outside_margins() {
        let root = std::env::temp_dir().join(format!("margin-capturelog-names-{}", std::process::id()));
        let tmp = TmpRoot(root);
        let local = tmp.path().join("audio");
        std::fs::create_dir_all(local.join("screens/job-1")).unwrap();
        std::fs::create_dir_all(tmp.path().join("private")).unwrap();
        let named = |name: &str| linked_in(&crate::localaudio::with_key(FILE, KEY, name).unwrap(), &local);
        assert!(named("job-1").is_some());
        for name in ["", ".", "..", "../../private", "job-1/..", "/", "job-2"] {
            assert_eq!(named(name), None, "{name}");
        }
        assert_eq!(linked_in(FILE, &local), None);
        assert!(plain("job-20261227221530123-4821-0").is_some(), "an id of core");
    }

    #[test]
    fn only_the_screens_section_of_margin_is_left_out() {
        let old = FILE.replace("## Transcript", "## Screens\n\n### 10:32:15 · zoom.us\n\n![Screen at 10:32](T.screens/103215.png)\n\n> secret\n\n## Transcript");
        assert_eq!(without_screens(old), FILE);
        let own = FILE.replace("## Transcript", "## Screens\n\nTwo screens in the room.\n\n## Transcript");
        assert_eq!(without_screens(own.clone()), own);
    }
}
