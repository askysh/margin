//! The meeting library: plain Markdown files with YAML frontmatter in the user's folder.
//! We read them directly (no index), and edit only the `## Notes` section in place. The
//! frontmatter bytes and every other section are kept exactly (docs/research.md §1.5).

use crate::corecfg;
use minutes_core::markdown::split_frontmatter;
use regex::Regex;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

pub(crate) const SKIP_DIRS: &[&str] = &["archive", "failed-captures", "processed", "failed", "daily", "dictations"];

#[derive(Debug, Clone, Serialize)]
pub struct MeetingSummary {
    pub path: String,
    pub title: String,
    pub date: Option<String>,
    pub duration: Option<String>,
    pub kind: String,
    pub status: Option<String>,
    pub snippet: String,
    /// Attendees from the frontmatter, for the library's people filter.
    pub people: Vec<String>,
    /// The file this one is a sync conflict copy of, such as `Plan.md` for `Plan (1).md`
    /// (conflicts.rs, D112). Worked out at each read, not cached: the original can go.
    pub conflict_of: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Section {
    pub heading: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Turn {
    pub speaker: Option<String>,
    pub ts: String,
    pub text: String,
    /// "MICROPHONE" | "SYSTEM" when core tagged a diarized line with its capture source.
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Speaker {
    pub label: String,
    /// Name from `speaker_map`, when the label is still a raw `SPEAKER_n`.
    pub name: Option<String>,
    pub turns: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MeetingDetail {
    #[serde(flatten)]
    pub summary: MeetingSummary,
    pub attendees: Vec<String>,
    pub sections: Vec<Section>,
    pub notes: String,
    pub transcript: Vec<Turn>,
    pub speakers: Vec<Speaker>,
    pub in_obsidian_vault: bool,
    pub has_audio: bool,
    pub action_items: Vec<ActionItem>,
    /// Margin is writing the summary now (set by the command, not read from the file).
    pub summarizing: bool,
    /// Start, Stop and ready times from core's job record (set by the command, D58).
    pub times: Option<crate::processing::JobTimes>,
    /// One or two sentences when the audio of the meeting was not recorded in full, made
    /// from the `recording_health` frontmatter (capturenotice.rs, D99).
    pub capture_notice: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ActionItem {
    pub task: String,
    pub assignee: Option<String>,
    pub due: Option<String>,
    pub done: bool,
}

pub fn output_dir() -> PathBuf {
    corecfg::load().output_dir
}

pub fn list() -> Vec<MeetingSummary> {
    let root = output_dir();
    let mut files = Vec::new();
    collect(&root, &root, &mut files);
    let mut out = cached_summaries(files);
    for m in &mut out {
        m.conflict_of = crate::conflicts::original_of(Path::new(&m.path)).map(|p| p.display().to_string());
    }
    // Dates carry different UTC offsets, so compare instants, not strings.
    let instant = |m: &MeetingSummary| {
        m.date
            .as_deref()
            .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
            .map(|d| d.timestamp_millis())
            .unwrap_or(0)
    };
    out.sort_by(|a, b| instant(b).cmp(&instant(a)).then_with(|| b.path.cmp(&a.path)));
    out
}

/// List entries by file, kept while the file's size and modification time stay the same.
/// Files without meeting frontmatter are cached too (as `None`), so they aren't re-read.
type SummaryCache = HashMap<PathBuf, (Option<SystemTime>, u64, Option<MeetingSummary>)>;

fn cached_summaries(files: Vec<PathBuf>) -> Vec<MeetingSummary> {
    static CACHE: OnceLock<Mutex<SummaryCache>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let mut fresh = SummaryCache::with_capacity(files.len());
    for path in files {
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        let (modified, len) = (meta.modified().ok(), meta.len());
        let summary = match cache.remove(&path) {
            Some((m, l, summary)) if m == modified && l == len && modified.is_some() => summary,
            _ => summarize_file(&path),
        };
        fresh.insert(path, (modified, len, summary));
    }
    let out = fresh.values().filter_map(|(_, _, s)| s.clone()).collect();
    // Files that are gone drop out here.
    *cache = fresh;
    out
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            // One level deep (memos/), never the archive or failure folders.
            if dir == root && !SKIP_DIRS.contains(&name.as_str()) {
                collect(root, &path, out);
            }
        } else if name.ends_with(".md") {
            out.push(path);
        }
    }
}

/// `.md` files directly in `dir` that carry meeting frontmatter (`type:` present).
pub fn meeting_files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .filter(|p| {
            std::fs::read_to_string(p)
                .map(|c| frontmatter(&c).0.get("type").is_some())
                .unwrap_or(false)
        })
        .collect()
}

fn frontmatter(content: &str) -> (serde_yaml::Value, &str) {
    let (fm, body) = split_frontmatter(content);
    let value = serde_yaml::from_str(fm).unwrap_or(serde_yaml::Value::Null);
    (value, body)
}

fn str_field(fm: &serde_yaml::Value, key: &str) -> Option<String> {
    match fm.get(key)? {
        serde_yaml::Value::String(s) => Some(s.clone()),
        serde_yaml::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Enough of a meeting file for the library list: frontmatter plus the start of the body.
/// Summary and notes come before the transcript, which is usually most of the file.
fn read_head(path: &Path) -> Option<String> {
    use std::io::Read;
    const HEAD: usize = 16 * 1024;
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; HEAD];
    let mut n = 0;
    while n < HEAD {
        match file.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    buf.truncate(n);
    let text = match String::from_utf8(buf) {
        Ok(t) => t,
        // Cut inside a multi-byte character: drop the partial tail.
        Err(e) => {
            let valid = e.utf8_error().valid_up_to();
            let mut b = e.into_bytes();
            b.truncate(valid);
            String::from_utf8(b).ok()?
        }
    };
    // Frontmatter longer than the head (unusual): read it all.
    if n == HEAD && text.starts_with("---") && !text[3..].contains("\n---") {
        return std::fs::read_to_string(path).ok();
    }
    Some(text)
}

fn summarize_file(path: &Path) -> Option<MeetingSummary> {
    let content = read_head(path)?;
    let (fm, body) = frontmatter(&content);
    if fm.is_null() {
        return None;
    }
    let sections = sections(body);
    let snippet = sections
        .iter()
        .find(|s| s.heading == "Summary")
        .or_else(|| sections.iter().find(|s| s.heading == "Notes"))
        .or_else(|| sections.iter().find(|s| s.heading == "Transcript"))
        .map(|s| plain_snippet(&s.body))
        .unwrap_or_default();
    Some(MeetingSummary {
        path: path.display().to_string(),
        title: str_field(&fm, "title").map_or_else(|| file_title(path), |t| if is_core_cut_title(&t) { tidy_title(&t) } else { t }),
        date: str_field(&fm, "date"),
        duration: str_field(&fm, "duration"),
        kind: str_field(&fm, "type").unwrap_or_else(|| "meeting".into()),
        status: str_field(&fm, "status"),
        snippet,
        people: string_list(&fm, "attendees"),
        conflict_of: None,
    })
}

fn file_title(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

fn plain_snippet(md: &str) -> String {
    let re = turn_re();
    let text: Vec<String> = md
        .lines()
        .map(|l| {
            let l = l.trim();
            match re.captures(l) {
                Some(c) => c.get(3).map_or("", |m| m.as_str()).to_string(),
                None => l.trim_start_matches(['-', '*', '#', '>', ' ']).to_string(),
            }
        })
        .filter(|l| !l.is_empty())
        .take(3)
        .collect();
    let joined = strip_inline_marks(&text.join(" "));
    match joined.char_indices().nth(160) {
        Some((i, _)) => format!("{}…", &joined[..i]),
        None => joined,
    }
}

/// The `## ` headings that core writes as the sections of a meeting file (`render_markdown`
/// and the summary sections of `resummarize`). A line that is exactly one of these always
/// starts a section, so an open code fence in an AI section cannot hide Notes or Transcript.
const CORE_HEADINGS: &[&str] = &["Summary", "Decisions", "Action Items", "Open Questions", "Commitments", "Notes", "Transcript"];

/// One `## ` section of a body, as byte offsets into that body. `start` is the heading
/// line, `content_start` the line after it, `end` the start of the next section.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionSpan {
    pub heading: String,
    pub start: usize,
    pub content_start: usize,
    pub end: usize,
}

/// A code fence that is open: its character and the length of its opening run.
type Fence = (char, usize);

/// An opening fence: up to 3 spaces of indent, then 3 or more backticks or tildes. A
/// backtick fence has no backtick in its info string. 4 spaces of indent is a code block.
fn fence_open(line: &str) -> Option<Fence> {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return None;
    }
    let marker = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = rest.chars().take_while(|c| *c == marker).count();
    if run < 3 || (marker == '`' && rest[run..].contains('`')) {
        return None;
    }
    Some((marker, run))
}

/// A closing fence: the same character, at least as long as the opening run, up to 3
/// spaces of indent, and nothing but spaces or tabs after the run.
fn fence_closes(line: &str, (marker, len): Fence) -> bool {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return false;
    }
    let run = rest.chars().take_while(|c| *c == marker).count();
    run >= len && rest[run..].chars().all(|c| c == ' ' || c == '\t')
}

/// The one section parser. Display (`sections`), the notes splice, the action-item list,
/// the notes guard and the speaker rename all use it, so they cannot disagree about where
/// a section ends. A mismatch would let a later save garble the file.
///
/// - Inside `## Notes` a fence is ignored: the section ends at the next line that starts
///   with `## `. `splice_notes` turns every `## ` line of the user's notes into `### `, so
///   notes that Margin wrote never hold one. Notes that were edited elsewhere can split
///   into one more section, and no byte is lost.
/// - In the other sections a proper fence hides `## ` lines.
/// - A line that is exactly a heading of core's own sections (`CORE_HEADINGS`) starts a
///   section in every case, and ends any open fence.
pub fn section_spans(body: &str) -> Vec<SectionSpan> {
    let mut spans: Vec<SectionSpan> = Vec::new();
    let mut fence: Option<Fence> = None;
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let text = line.trim_end_matches(['\n', '\r']);
        let known = text.strip_prefix("## ").is_some_and(|h| CORE_HEADINGS.contains(&h.trim_end()));
        let in_notes = spans.last().is_some_and(|s| s.heading == "Notes");
        let heading = if known {
            true
        } else if in_notes {
            text.starts_with("## ")
        } else if let Some(open) = fence {
            if fence_closes(text, open) {
                fence = None;
            }
            false
        } else if let Some(open) = fence_open(text) {
            fence = Some(open);
            false
        } else {
            text.starts_with("## ")
        };
        if heading {
            fence = None;
            spans.push(SectionSpan { heading: text[3..].trim().to_string(), start, content_start: offset, end: offset });
        } else if let Some(last) = spans.last_mut() {
            last.end = offset;
        }
    }
    spans
}

/// Split a body into `## ` sections (see `section_spans`). Text before the first heading
/// is dropped (core writes none).
/// Bodies come with LF line endings whatever the file uses: the view and its notes check
/// (`src/notes.ts sameNotes`) work in LF, and writes go through the spans, not these bodies.
pub fn sections(body: &str) -> Vec<Section> {
    section_spans(body)
        .into_iter()
        .map(|s| Section { heading: s.heading, body: body[s.content_start..s.end].trim_matches(['\n', '\r']).replace("\r\n", "\n") })
        .collect()
}

/// Core writes `[m:ss]` with no limit on the minutes, so a long meeting has `[100:00]`.
pub(crate) fn turn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\[(?:(.+?) )?(\d+:\d{2}(?::\d{2})?)\]\s?(.*)$").unwrap())
}

pub(crate) fn parse_transcript(body: &str) -> Vec<Turn> {
    let re = turn_re();
    let mut turns: Vec<Turn> = Vec::new();
    for line in body.lines() {
        if let Some(c) = re.captures(line.trim()) {
            // Call recordings: `[SPEAKER_0 0:22] [MICROPHONE] text` carries the source too.
            let (source, text) = match c[3].strip_prefix("[MICROPHONE] ") {
                Some(t) => (Some("MICROPHONE"), t),
                None => match c[3].strip_prefix("[SYSTEM] ") {
                    Some(t) => (Some("SYSTEM"), t),
                    None => (None, &c[3]),
                },
            };
            turns.push(Turn {
                speaker: c.get(1).map(|m| m.as_str().to_string()),
                ts: c[2].to_string(),
                text: text.to_string(),
                source: source.map(String::from),
            });
        } else if let Some(last) = turns.last_mut() {
            if !line.trim().is_empty() {
                last.text.push(' ');
                last.text.push_str(line.trim());
            }
        }
    }
    turns
}

pub fn speaker_map(fm: &serde_yaml::Value) -> Vec<(String, String)> {
    fm.get("speaker_map")
        .and_then(|v| v.as_sequence())
        .map(|seq| {
            seq.iter()
                .filter_map(|e| {
                    Some((
                        e.get("speaker_label")?.as_str()?.to_string(),
                        e.get("name")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn read(path: &Path) -> Result<MeetingDetail, String> {
    ensure_inside_output(path)?;
    let content = std::fs::read_to_string(path).map_err(|e| format!("Could not open meeting: {e}"))?;
    let mut summary = summarize_file(path).ok_or("This file has no meeting frontmatter.")?;
    summary.conflict_of = crate::conflicts::original_of(path).map(|p| p.display().to_string());
    let (fm, body) = frontmatter(&content);
    let all = sections(body);
    let notes = all.iter().find(|s| s.heading == "Notes").map(|s| s.body.clone()).unwrap_or_default();
    let transcript = all
        .iter()
        .find(|s| s.heading == "Transcript")
        .map(|s| parse_transcript(&s.body))
        .unwrap_or_default();
    let map = speaker_map(&fm);
    let mut speakers: Vec<Speaker> = Vec::new();
    for turn in &transcript {
        let Some(label) = &turn.speaker else { continue };
        match speakers.iter_mut().find(|s| &s.label == label) {
            Some(s) => s.turns += 1,
            None => speakers.push(Speaker {
                label: label.clone(),
                name: map.iter().find(|(l, n)| l == label && n != label).map(|(_, n)| n.clone()),
                turns: 1,
            }),
        }
    }
    let attendees = string_list(&fm, "attendees");
    let action_items = action_items(&fm, body);
    Ok(MeetingDetail {
        summary,
        attendees,
        sections: all
            .into_iter()
            .filter(|s| s.heading != "Notes" && s.heading != "Transcript")
            .collect(),
        notes,
        transcript,
        speakers,
        in_obsidian_vault: obsidian_vault_for(path).is_some(),
        has_audio: path.with_extension("wav").exists() || crate::localaudio::linked(path).is_some(),
        action_items,
        summarizing: false,
        times: None,
        capture_notice: crate::capturenotice::of(&fm),
    })
}

fn string_list(fm: &serde_yaml::Value, key: &str) -> Vec<String> {
    fm.get(key)
        .and_then(|v| v.as_sequence())
        .map(|s| s.iter().filter_map(|a| a.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// The meeting's action items. Core's structured `action_items` frontmatter wins; a
/// summary without it (some engines write only the body) falls back to the checklist
/// under `## Action Items`. The order is the one `set_action_item` uses.
pub fn action_items(fm: &serde_yaml::Value, body: &str) -> Vec<ActionItem> {
    let structured: Vec<ActionItem> = fm
        .get("action_items")
        .and_then(|v| v.as_sequence())
        .map(|seq| {
            seq.iter()
                .filter_map(|e| {
                    Some(ActionItem {
                        task: e.get("task")?.as_str()?.trim().to_string(),
                        assignee: e
                            .get("assignee")
                            .and_then(|a| a.as_str())
                            .map(|a| a.trim().to_string())
                            .filter(|a| !a.is_empty() && !a.eq_ignore_ascii_case("unassigned")),
                        due: e.get("due").and_then(|d| d.as_str()).map(String::from).filter(|d| !d.trim().is_empty()),
                        done: e.get("status").and_then(|s| s.as_str()) == Some("done"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if !structured.is_empty() {
        return structured;
    }
    checklist_lines(body).into_iter().map(|(_, line)| checklist_item(&line)).collect()
}

/// `(byte offset of the box character, line)` for each `- [ ]` / `- [x]` line under
/// `## Action Items`.
fn checklist_lines(body: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for span in section_spans(body).iter().filter(|s| s.heading == "Action Items") {
        let mut offset = span.content_start;
        for line in body[span.content_start..span.end].split_inclusive('\n') {
            let t = line.trim_end();
            if ["- [ ] ", "- [x] ", "- [X] "].iter().any(|p| t.starts_with(p)) {
                out.push((offset + 3, t.to_string()));
            }
            offset += line.len();
        }
    }
    out
}

/// `- [ ] @Priya: send the deck` → task "send the deck", assignee "Priya".
fn checklist_item(line: &str) -> ActionItem {
    let done = !line.starts_with("- [ ]");
    let rest = line[6..].trim();
    let (assignee, task) = match rest.strip_prefix('@').and_then(|r| r.split_once(':')) {
        Some((who, task)) => (Some(who.trim().to_string()), task.trim()),
        None => (None, rest),
    };
    ActionItem { task: task.to_string(), assignee, due: None, done }
}

/// Check or uncheck one action item, by its position in `action_items`. Structured
/// items go through core (frontmatter status plus the matching body line); body-only
/// items change their checklist box.
/// `task`, when given, is the text the user saw. If the item at `index` has another text
/// now, the list changed (a new summary) and the tick is refused, not put on another item.
pub fn set_action_item(path: &Path, index: usize, done: bool, task: Option<&str>) -> Result<(), String> {
    ensure_inside_output(path)?;
    crate::fsutil::with_file_lock(path, || {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let (fm, body) = frontmatter(&content);
        if task.is_some_and(|t| !task_at(&fm, body, index, t)) {
            return Err("The action items changed. Check the list and tick the item again.".to_string());
        }
        let structured = fm.get("action_items").and_then(|v| v.as_sequence()).is_some_and(|s| !s.is_empty());
        if structured {
            let updated = tick_structured(&content, index, done)?;
            return write_if_changed(path, &content, &updated);
        }
        let (at, _) = checklist_lines(body).into_iter().nth(index).ok_or("That action item is gone. Reopen the meeting.")?;
        let at = content.len() - body.len() + at;
        let mut updated = content.clone();
        updated.replace_range(at..at + 1, if done { "x" } else { " " });
        write_if_changed(path, &content, &updated)
    })
    .map_err(|e| format!("Couldn't update the action item: {e}"))?;
    let _ = minutes_core::derived::refresh_derived_views(path, &corecfg::load(), &Default::default());
    Ok(())
}

fn write_if_changed(path: &Path, old: &str, new: &str) -> Result<(), String> {
    if new == old {
        return Ok(());
    }
    crate::fsutil::write_atomic(path, new.as_bytes(), None).map_err(|e| e.to_string())
}

/// What core's `set_action_item_status` does, without its whole-frontmatter rewrite: the
/// status of item `index` in the frontmatter, and the box of the one checklist line under
/// `## Action Items` that holds the task text. No line, or more than one, leaves the body
/// as it is. Owners can differ between the two, so the match is by task.
fn tick_structured(content: &str, index: usize, done: bool) -> Result<String, String> {
    let (fm_text, body) = split_frontmatter(content);
    let fm: minutes_core::markdown::Frontmatter =
        serde_yaml::from_str(fm_text).map_err(|e| format!("frontmatter does not parse: {e}"))?;
    let task = fm.action_items.get(index).ok_or("That action item is gone. Reopen the meeting.")?.task.trim().to_string();
    let mut with_box = content.to_string();
    if !task.is_empty() {
        let hits: Vec<usize> = checklist_lines(body).into_iter().filter(|(_, line)| line.contains(&task)).map(|(at, _)| at).collect();
        if let [at] = hits[..] {
            let at = content.len() - body.len() + at;
            with_box.replace_range(at..at + 1, if done { "x" } else { " " });
        }
    }
    crate::frontmatter::edit(&with_box, |fm| {
        if let Some(item) = fm.action_items.get_mut(index) {
            item.status = if done { "done" } else { "open" }.into();
        }
    })
}

fn task_at(fm: &serde_yaml::Value, body: &str, index: usize, task: &str) -> bool {
    action_items(fm, body).get(index).is_some_and(|i| i.task == task.trim())
}

/// The recording next to a meeting file, if there is one.
pub fn audio_path(path: &Path) -> Result<PathBuf, String> {
    ensure_inside_output(path)?;
    let wav = path.with_extension("wav");
    if wav.is_file() {
        Ok(wav)
    } else if let Some(local) = crate::localaudio::linked(path) {
        // Moved to this Mac (D113).
        Ok(local)
    } else {
        Err("This meeting has no recording.".into())
    }
}

/// Only touch files under the configured output folder.
pub fn ensure_inside_output(path: &Path) -> Result<(), String> {
    let root = output_dir().canonicalize().map_err(|_| "Meetings folder not found.")?;
    let target = path.canonicalize().map_err(|_| "Meeting file not found.")?;
    if target.starts_with(&root) && target.extension().is_some_and(|e| e == "md") {
        Ok(())
    } else {
        Err("That file is outside your meetings folder.".into())
    }
}

/// Replace the body of `## Notes` (or insert the section before `## Transcript`). Every
/// other byte of the file is kept, including the frontmatter.
pub fn replace_notes(path: &Path, notes: &str) -> Result<(), String> {
    // The save keeps a change another app made a moment before it, and the watcher drops
    // that file's event because the file now holds Margin's write: say it here (D111).
    if crate::fsutil::with_file_lock(path, || replace_notes_locked(path, notes))? {
        crate::fswatch::announce_outside_change(path);
    }
    Ok(())
}

/// True when the file had changed since Margin last wrote it, so the save took in that change.
fn replace_notes_locked(path: &Path, notes: &str) -> Result<bool, String> {
    let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let updated = splice_notes(&content, notes);
    if updated == content {
        return Ok(false);
    }
    // The last defence: never write a file where a save changed more than the notes.
    if let Err(reason) = only_notes_changed(&content, &updated) {
        tracing::warn!(reason, old_bytes = content.len(), new_bytes = updated.len(), "notes save refused: it would change other parts of the meeting file");
        return Err("Margin did not save your notes, because the save would change other parts of the meeting file. Copy your notes, then reopen the meeting.".into());
    }
    let took_in_outside_change = !crate::fswatch::is_own_write(path, content.as_bytes());
    crate::fsutil::write_atomic(path, updated.as_bytes(), None).map_err(|e| e.to_string())?;
    let cfg = corecfg::load();
    let _ = minutes_core::derived::refresh_derived_views(path, &cfg, &Default::default());
    Ok(took_in_outside_change)
}

/// Compare the old and the new file. The frontmatter bytes must be the same, and so must
/// every section except the first Notes section: same heading, same bytes, same order.
/// Blank lines at the end of a section do not count, because adding Notes at the end of a
/// file adds one blank line after the section before it.
fn only_notes_changed(old: &str, new: &str) -> Result<(), &'static str> {
    only_section_changed(old, new, "Notes", "a section other than Notes would change")
}

/// The same check for the first section with the heading `heading`. `reason` is the answer
/// when another part differs. The summary clean-up (D94) uses it with "Summary".
pub(crate) fn only_section_changed(old: &str, new: &str, heading: &str, reason: &'static str) -> Result<(), &'static str> {
    let (_, old_body) = split_frontmatter(old);
    let (_, new_body) = split_frontmatter(new);
    if old[..old.len() - old_body.len()] != new[..new.len() - new_body.len()] {
        return Err("the frontmatter would change");
    }
    let kept = |body: &str| -> (String, Vec<(String, String)>) {
        let spans = section_spans(body);
        let first = spans.first().map_or(body.len(), |s| s.start);
        let target = spans.iter().position(|s| s.heading == heading);
        let rest = spans
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != target)
            .map(|(_, s)| (s.heading.clone(), body[s.start..s.end].trim_end_matches(['\n', '\r']).to_string()))
            .collect();
        (body[..first].trim_end_matches(['\n', '\r']).to_string(), rest)
    };
    if kept(old_body) == kept(new_body) {
        Ok(())
    } else {
        Err(reason)
    }
}

/// The body of the `## Notes` section as it is on disk now.
pub fn notes_section(path: &Path) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let (_, body) = split_frontmatter(&content);
    Some(sections(body).into_iter().find(|s| s.heading == "Notes").map(|s| s.body).unwrap_or_default())
}

pub fn splice_notes(content: &str, notes: &str) -> String {
    let (_, body) = split_frontmatter(content);
    let head = &content[..content.len() - body.len()];
    // A file saved with CRLF (Windows, some sync apps) keeps CRLF: the section is written in
    // the file's own line ending, so a notes save does not leave the file with mixed endings.
    let eol = if content.contains("\r\n") { "\r\n" } else { "\n" };
    // A level-2 heading typed into notes would split the section on the next read.
    // src/notes.ts `storedNotes` repeats these rules: keep the two in step.
    let notes: String = notes
        .trim()
        .lines()
        .map(|l| match l.strip_prefix("## ") {
            Some(rest) => format!("### {rest}"),
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join(eol);
    let new_section = if notes.is_empty() { String::new() } else { format!("## Notes{eol}{eol}{notes}{eol}{eol}") };

    let spans = section_spans(body);
    let mut out = String::from(head);
    match spans.iter().find(|s| s.heading == "Notes") {
        Some(notes_span) => {
            out.push_str(&body[..notes_span.start]);
            out.push_str(&new_section);
            out.push_str(&body[notes_span.end..]);
        }
        None => {
            let at = spans.iter().find(|s| s.heading == "Transcript").map_or(body.len(), |s| s.start);
            out.push_str(&body[..at]);
            if at == body.len() && !out.ends_with(&format!("{eol}{eol}")) && !new_section.is_empty() {
                out.push_str(eol);
            }
            out.push_str(&new_section);
            out.push_str(&body[at..]);
        }
    }
    out
}

/// Change the title in the frontmatter. The file name stays, so links from Obsidian notes
/// keep working.
pub fn set_title(path: &Path, title: &str) -> Result<(), String> {
    ensure_inside_output(path)?;
    let title = title.trim();
    if title.is_empty() {
        return Err("A meeting needs a title.".into());
    }
    crate::fsutil::with_file_lock(path, || {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let updated = crate::frontmatter::edit(&content, |fm| fm.title = title.to_string())?;
        write_if_changed(path, &content, &updated)
    })
    .map_err(|e| format!("Couldn't rename the meeting: {e}"))?;
    let cfg = corecfg::load();
    let _ = minutes_core::derived::refresh_derived_views(path, &cfg, &Default::default());
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct SearchHit {
    pub path: String,
    pub excerpt: String,
    /// Found by meaning, not by its words (D116). The excerpt is the related passage.
    pub by_meaning: bool,
}

/// What a search answers: the hits, and when the query found nothing and a near-miss
/// spelling did, the query that was used instead (D93). The window shows "Showing results
/// for ...". Serialized as `{ "hits": [...], "corrected": "warranty" | null }`.
#[derive(Debug, Serialize)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub corrected: Option<String>,
}

/// Case-insensitive search over whole files, with a typo fallback when nothing matches.
/// With search by meaning on, the meetings related by meaning join the word hits
/// (meaning.rs, D116).
pub fn search(query: &str) -> SearchResults {
    let meetings = list();
    let mut results = search_in(&meetings, query);
    if let Some(meaning) = crate::meaning::hits(query) {
        results.hits = fuse(std::mem::take(&mut results.hits), meaning, &meetings);
    }
    results
}

/// The word hits and the meaning hits in one list, best first, by reciprocal rank fusion
/// (`meaning::rrf`, k = 60). The word list keeps its order (the library's), so a meeting
/// high in both lists comes first. A word hit keeps its excerpt, the line with the words.
/// A meeting that the library does not list (in a skipped folder, say) is left out, as it
/// is from the word search.
fn fuse(words: Vec<SearchHit>, meaning: Vec<(String, String)>, listed: &[MeetingSummary]) -> Vec<SearchHit> {
    let real = |p: &str| Path::new(p).canonicalize().unwrap_or_else(|_| PathBuf::from(p));
    let by_real: HashMap<PathBuf, &str> = listed.iter().map(|m| (real(&m.path), m.path.as_str())).collect();
    let meaning: Vec<(String, String)> = meaning.into_iter().filter_map(|(p, excerpt)| by_real.get(&real(&p)).map(|listed| (listed.to_string(), excerpt))).collect();
    let order = crate::meaning::rrf(
        &[words.iter().map(|h| h.path.clone()).collect(), meaning.iter().map(|(p, _)| p.clone()).collect()],
        crate::meaning::RRF_K,
    );
    let mut by_path: HashMap<String, SearchHit> = words.into_iter().map(|h| (h.path.clone(), h)).collect();
    for (path, excerpt) in meaning {
        by_path.entry(path.clone()).or_insert(SearchHit { path, excerpt, by_meaning: true });
    }
    order.into_iter().filter_map(|p| by_path.remove(&p)).collect()
}

/// `search` over a given list of meetings. The extra pass for a typo reads every file once
/// more, and runs only when the first pass found nothing.
fn search_in(meetings: &[MeetingSummary], query: &str) -> SearchResults {
    let hits = search_exact(meetings, query);
    if !hits.is_empty() {
        return SearchResults { hits, corrected: None };
    }
    let corrected = corrected_query_in(query, &corpus_words(meetings));
    let hits = corrected.as_deref().map(|c| search_exact(meetings, c)).unwrap_or_default();
    // A correction that finds nothing is not shown: the person sees "no results" for the
    // query as typed.
    SearchResults { corrected: (!hits.is_empty()).then_some(corrected).flatten(), hits }
}

/// Runs `f` over the meetings on a few threads. Results keep the library's order.
fn par_filter_map<T: Send>(meetings: &[MeetingSummary], f: impl Fn(&MeetingSummary) -> Option<T> + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let chunk = meetings.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let parts: Vec<_> = meetings.chunks(chunk).map(|part| scope.spawn(|| part.iter().filter_map(&f).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// Substring search over whole files. Fine for thousands of meetings, and it takes no lock,
/// unlike core's per-query FTS index. Files are read on a few threads.
fn search_exact(meetings: &[MeetingSummary], query: &str) -> Vec<SearchHit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    par_filter_map(meetings, |m| search_file(m, &q))
}

/// Every word of 3 to 24 letters in the library with the number of times it occurs, in
/// titles and bodies.
fn corpus_words(meetings: &[MeetingSummary]) -> HashMap<String, usize> {
    let per_meeting = par_filter_map(meetings, |m| {
        let content = std::fs::read_to_string(&m.path).ok()?;
        let (_, body) = split_frontmatter(&content);
        let mut counts: HashMap<String, usize> = HashMap::new();
        for word in format!("{} {body}", m.title).to_lowercase().split(|c: char| !c.is_alphabetic()) {
            if (3..=24).contains(&word.chars().count()) {
                *counts.entry(word.to_string()).or_default() += 1;
            }
        }
        Some(counts)
    });
    per_meeting.into_iter().fold(HashMap::new(), |mut all, counts| {
        for (word, n) in counts {
            *all.entry(word).or_default() += n;
        }
        all
    })
}

/// The query with each unknown word swapped for the closest word in the library. `None`
/// when no word changed.
fn corrected_query_in(query: &str, corpus: &HashMap<String, usize>) -> Option<String> {
    let lowered = query.trim().to_lowercase();
    let mut changed = false;
    let fixed: Vec<String> = lowered
        .split_whitespace()
        .map(|w| match closest_word(w, corpus) {
            Some(c) => {
                changed = true;
                c.to_string()
            }
            None => w.to_string(),
        })
        .collect();
    changed.then(|| fixed.join(" "))
}

/// The corpus word nearest to an unknown `word`, within 2 edits (1 for a word of 3 or 4
/// letters). `None` for a known word, a word of fewer than 3 letters, or one with a digit
/// or a sign. Ties go to the word that occurs more, then to alphabetical order, so the
/// answer is the same on every run.
fn closest_word<'a>(word: &str, corpus: &'a HashMap<String, usize>) -> Option<&'a str> {
    let chars: Vec<char> = word.chars().collect();
    if chars.len() < 3 || !chars.iter().all(|c| c.is_alphabetic()) || corpus.contains_key(word) {
        return None;
    }
    let limit = if chars.len() <= 4 { 1 } else { 2 };
    corpus
        .iter()
        .filter(|(c, _)| c.chars().count().abs_diff(chars.len()) <= limit)
        .filter_map(|(c, n)| edit_distance(&chars, &c.chars().collect::<Vec<_>>(), limit).map(|d| (d, std::cmp::Reverse(*n), c.as_str())))
        .min()
        .map(|(_, _, c)| c)
}

/// Optimal string alignment distance: a swap of two neighbor letters is one edit, as in
/// "warrnty" and "warranty" (an insert) or "waranty" and "warrnaty". `None` above `limit`.
fn edit_distance(a: &[char], b: &[char], limit: usize) -> Option<usize> {
    let mut prev2: Vec<usize> = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cur[j] = cur[j].min(prev2[j - 2] + 1);
            }
        }
        if cur.iter().min().is_some_and(|m| *m > limit) {
            return None;
        }
        prev2 = prev;
        prev = cur;
    }
    Some(prev[b.len()]).filter(|d| *d <= limit)
}

fn search_file(m: &MeetingSummary, q: &str) -> Option<SearchHit> {
    let content = std::fs::read_to_string(&m.path).ok()?;
    let (_, body) = split_frontmatter(&content);
    let in_title = m.title.to_lowercase().contains(q);
    let line = find_line(body, q);
    if !in_title && line.is_none() {
        return None;
    }
    Some(SearchHit { path: m.path.clone(), excerpt: line.map(plain_line).unwrap_or_default(), by_meaning: false })
}

/// The first line of `body` that contains the lowercase `q`, ignoring case.
fn find_line<'a>(body: &'a str, q: &str) -> Option<&'a str> {
    if !q.is_ascii() {
        return body.lines().find(|l| l.to_lowercase().contains(q));
    }
    // ASCII lowercasing keeps every byte offset, so a match maps straight back to `body`.
    let at = body.to_ascii_lowercase().find(q)?;
    let start = body[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = body[at..].find('\n').map_or(body.len(), |i| at + i);
    Some(body[start..end].trim_end_matches('\r'))
}

/// Bold, italic and code marks read as noise in a one-line excerpt ("Price Target:** €25").
fn strip_inline_marks(text: &str) -> String {
    text.replace("**", "").replace("__", "").replace('`', "")
}

fn plain_line(line: &str) -> String {
    let l = line.trim();
    let text = strip_inline_marks(&match turn_re().captures(l) {
        Some(c) => c[3].to_string(),
        None => l.trim_start_matches(['-', '*', '#', '>', ' ']).to_string(),
    });
    match text.char_indices().nth(140) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text,
    }
}

pub fn obsidian_vault_for(path: &Path) -> Option<PathBuf> {
    path.ancestors().skip(1).find(|dir| dir.join(".obsidian").is_dir()).map(Path::to_path_buf)
}

/// Core cuts a title at 57 characters and adds "..." (60 in all), in the middle of a word.
const CORE_CUT_TITLE_CHARS: usize = 60;

const TITLE_TAIL_WORDS: &[&str] = &["a", "an", "and", "as", "at", "by", "for", "from", "in", "of", "on", "or", "the", "to", "with", "i", "you", "is", "am", "but", "so"];

pub fn is_core_cut_title(title: &str) -> bool {
    title.chars().count() == CORE_CUT_TITLE_CHARS && title.ends_with("...")
}

/// A machine title never ends with "..." (D92). Core's own cut (exactly 60 characters ending
/// in "...") leaves half a word, so that word goes, and then dangling "in", "a", "the", so
/// "...Giving You a Split in Ca..." reads "...Giving You a Split". Any other ellipsis is only
/// removed.
pub fn tidy_title(title: &str) -> String {
    let title = title.trim();
    let Some(body) = title.strip_suffix("...").or_else(|| title.strip_suffix('…')) else { return title.to_string() };
    if !is_core_cut_title(title) {
        return body.trim().trim_end_matches([',', ';', ':', '-', '.']).to_string();
    }
    let mut words: Vec<&str> = body.split_whitespace().collect();
    if !body.ends_with(char::is_whitespace) {
        words.pop();
    }
    let dangling = |w: &&str| {
        let bare = w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        bare.is_empty() || TITLE_TAIL_WORDS.contains(&bare.as_str())
    };
    while words.last().is_some_and(dangling) {
        words.pop();
    }
    let tidy = words.join(" ");
    match tidy.trim_end_matches([',', ';', ':', '-', ' ']) {
        "" => body.trim().to_string(),
        cut => cut.to_string(),
    }
}

/// The title of a new meeting, cut at a word when it ends with "..." (D92). Only the
/// frontmatter title changes. Returns true when the title changed.
pub fn tidy_title_in_file(path: &Path) -> Result<bool, String> {
    crate::fsutil::with_file_lock(path, || {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let title = str_field(&frontmatter(&content).0, "title").unwrap_or_default();
        let tidy = tidy_title(&title);
        if tidy == title || tidy.is_empty() {
            return Ok(false);
        }
        let updated = crate::frontmatter::edit(&content, |fm| fm.title = tidy)?;
        write_if_changed(path, &content, &updated)?;
        Ok(true)
    })
}

/// Move a meeting and its audio and sidecars to the Trash.
pub fn trash(path: &Path) -> Result<(), String> {
    ensure_inside_output(path)?;
    trash::delete_all(meeting_files(path)).map_err(|e| format!("Could not move to Trash: {e}"))
}

/// A meeting file and every file beside it that belongs to it and exists: the audio, the
/// stems, the voice embeddings, and the hidden backups that core's "summarize again" keeps
/// (`.<name>.md.pre-resummarize.<time>.bak`), and the lines the scrub removed
/// (`scrub::scrubbed_path`), and the folder of screen snapshots (D107). Each holds meeting
/// text, so a delete must take them too (D10).
pub fn meeting_files(path: &Path) -> Vec<PathBuf> {
    let mut items = vec![path.to_path_buf()];
    items.extend(minutes_core::capture::meeting_audio_artifact_paths(path).into_iter().filter(|p| p.exists()));
    items.extend(Some(crate::scrub::scrubbed_path(path)).filter(|p| p.exists()));
    items.extend(Some(crate::capturelog::screens_dir_for(path)).filter(|p| p.is_dir()));
    // Audio that Margin moved to this Mac goes with the meeting (D113).
    items.extend(crate::localaudio::owned_files(path));
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let prefix = format!(".{name}.pre-resummarize.");
    if let (Some(dir), false) = (path.parent(), name.is_empty()) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut backups: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| {
                    let file = e.file_name();
                    let file = file.to_string_lossy();
                    file.strip_prefix(&prefix)
                        .and_then(|rest| rest.strip_suffix(".bak"))
                        .is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
                })
                .map(|e| e.path())
                .collect();
            backups.sort();
            items.extend(backups);
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "---\ntitle: T\ntype: meeting\n---\n\n## Summary\n\nS\n\n## Notes\n\n- a\n\n## Transcript\n\n[SPEAKER_0 0:00] hi\n[Alice Smith 1:02] yo\n";

    #[test]
    fn splice_replaces_notes_only() {
        let out = splice_notes(FILE, "- new\n## Big");
        assert!(out.starts_with("---\ntitle: T\ntype: meeting\n---\n\n## Summary\n\nS\n\n## Notes\n\n- new\n### Big\n\n## Transcript"));
        assert!(out.ends_with("[Alice Smith 1:02] yo\n"));
    }

    /// QA-FLAKY: another app edits the file a moment before Margin's notes save. The save
    /// keeps the edit, and the watcher must not take the result for Margin's own write, or
    /// the open view never shows the edit.
    #[test]
    fn a_notes_save_that_takes_in_an_outside_edit_still_reports_the_file() {
        let dir = std::env::temp_dir().join(format!("margin-notes-race-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.md");
        crate::fsutil::write_atomic(&file, FILE.as_bytes(), None).unwrap();
        replace_notes_locked(&file, "- first").unwrap();
        assert!(crate::fswatch::classify(vec![file.clone()]).changed.is_empty(), "Margin's own save is not a change");

        let edited = std::fs::read_to_string(&file).unwrap().replace("] yo", "] yo, edited elsewhere");
        std::fs::write(&file, &edited).unwrap();
        replace_notes_locked(&file, "- second").unwrap();
        let disk = std::fs::read_to_string(&file).unwrap();
        assert!(disk.contains("edited elsewhere") && disk.contains("- second"), "both changes are on disk: {disk}");
        assert_eq!(crate::fswatch::classify(vec![file.clone()]).changed, vec![file.display().to_string()], "the view hears of it");

        replace_notes_locked(&file, "- third").unwrap();
        assert!(crate::fswatch::classify(vec![file.clone()]).changed.is_empty(), "the next plain save is Margin's own again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_crlf_file_keeps_crlf_after_a_notes_save() {
        let crlf = FILE.replace('\n', "\r\n");
        let out = splice_notes(&crlf, "- new\nsecond line");
        assert!(!out.replace("\r\n", "").contains('\n'), "a bare LF crept in: {out:?}");
        assert!(out.contains("## Notes\r\n\r\n- new\r\nsecond line\r\n\r\n## Transcript"), "{out:?}");
        assert!(only_notes_changed(&crlf, &out).is_ok());
        let added = splice_notes("---\r\ntitle: T\r\n---\r\n\r\n## Transcript\r\n\r\n[0:00] hi\r\n", "x");
        assert_eq!(added, "---\r\ntitle: T\r\n---\r\n\r\n## Notes\r\n\r\nx\r\n\r\n## Transcript\r\n\r\n[0:00] hi\r\n");
    }

    #[test]
    fn splice_inserts_before_transcript() {
        let file = "---\ntitle: T\n---\n\n## Transcript\n\n[0:00] hi\n";
        let out = splice_notes(file, "x");
        assert_eq!(out, "---\ntitle: T\n---\n\n## Notes\n\nx\n\n## Transcript\n\n[0:00] hi\n");
    }

    /// The old rule skipped a `## ` line inside a fence in Notes, so a save replaced the
    /// bytes after it. The new rule (DATA-1): Notes ends at the next `## ` line, fence or
    /// not, and every byte after that line stays in the file.
    #[test]
    fn splice_stops_at_a_heading_line_inside_a_code_block_in_the_notes() {
        let file = "---\ntitle: T\n---\n\n## Notes\n\n```\n## not a heading\n```\nold tail\n\n## Transcript\n\n[0:00] hi\n";
        let out = splice_notes(file, "new");
        assert_eq!(out, "---\ntitle: T\n---\n\n## Notes\n\nnew\n\n## not a heading\n```\nold tail\n\n## Transcript\n\n[0:00] hi\n");
        // Saving the same notes twice changes nothing.
        let (_, body) = split_frontmatter(file);
        let notes = sections(body).into_iter().find(|s| s.heading == "Notes").unwrap().body;
        let once = splice_notes(file, &notes);
        assert_eq!(splice_notes(&once, &notes), once);
        assert_eq!(once.matches("old tail").count(), 1);
    }

    /// In a section that core writes, a proper fence still hides a `## ` line.
    #[test]
    fn a_fence_in_an_ai_section_hides_a_heading_line() {
        let body = "## Summary\n\n```\n## Plan\n```\n\n~~~~\n## Other\n~~~\n## Still code\n~~~~\n\n## Notes\n\nn\n";
        let heads: Vec<String> = sections(body).into_iter().map(|s| s.heading).collect();
        assert_eq!(heads, ["Summary", "Notes"]);
        // A block with 4 spaces of indent is not a fence.
        let body = "## Summary\n\n    ```\n## Plan\n";
        assert_eq!(sections(body).len(), 2);
        // An info string means this is not a closing fence.
        let body = "## Summary\n\n```\n```rust\n## Plan\n```\n## Real\n";
        let heads: Vec<String> = sections(body).into_iter().map(|s| s.heading).collect();
        assert_eq!(heads, ["Summary", "Real"]);
    }

    /// Fixture for the table test below: an AI section, notes, a transcript, and a
    /// frontmatter key that core does not know.
    fn fixture(summary: &str, eol: &str) -> String {
        let lf = format!("---\ntitle: T\ntype: meeting\naliases:\n  - x\n---\n\n## Summary\n\n{summary}\n\n## Notes\n\n- a\n\n## Transcript\n\n[SPEAKER_0 0:00] hi\n[SPEAKER_1 0:05] there\n");
        if eol == "\n" { lf } else { lf.replace('\n', eol) }
    }

    /// What `sections` shows for the notes that Margin stored.
    fn stored(notes: &str) -> String {
        notes.trim().lines().map(|l| l.strip_prefix("## ").map_or(l.to_string(), |r| format!("### {r}"))).collect::<Vec<_>>().join("\n")
    }

    fn non_notes_sections(content: &str) -> Vec<(String, String)> {
        let (_, body) = split_frontmatter(content);
        let spans = section_spans(body);
        let first = spans.iter().position(|s| s.heading == "Notes");
        spans
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != first)
            .map(|(_, s)| (s.heading.clone(), body[s.start..s.end].trim_end_matches(['\n', '\r']).to_string()))
            .collect()
    }

    fn check_three_saves(name: &str, file: &str, first: &str, second: &str) {
        let head = |c: &str| c[..c.len() - split_frontmatter(c).1.len()].to_string();
        let mut content = file.to_string();
        for notes in [first, second] {
            let next = splice_notes(&content, notes);
            assert_eq!(only_notes_changed(&content, &next), Ok(()), "{name}: guard");
            assert_eq!(head(&next), head(file), "{name}: frontmatter");
            assert_eq!(non_notes_sections(&next), non_notes_sections(file), "{name}: other sections");
            let (_, body) = split_frontmatter(&next);
            let shown = sections(body);
            assert_eq!(shown.iter().filter(|s| s.heading == "Notes").count(), 1, "{name}: one Notes section");
            assert_eq!(shown.iter().find(|s| s.heading == "Notes").unwrap().body, stored(notes), "{name}: display");
            assert!(next.contains("[SPEAKER_1 0:05] there"), "{name}: transcript");
            content = next;
        }
        assert_eq!(splice_notes(&content, second), content, "{name}: third save");
        // What the view reads back is what a later save writes.
        let (_, body) = split_frontmatter(&content);
        let shown = sections(body).into_iter().find(|s| s.heading == "Notes").unwrap().body;
        assert_eq!(splice_notes(&content, &shown), content, "{name}: save of the displayed notes");
    }

    #[test]
    fn notes_with_fences_never_change_the_rest_of_the_file() {
        let cases: &[(&str, &str, &str)] = &[
            ("unclosed backtick fence", "- a\n```", "- a\n```\nlet x = 1"),
            ("closed fence", "```\ncode\n```", "```\ncode\n```\nmore"),
            ("tilde fence", "~~~\nx", "~~~\nx\n~~~\ny"),
            ("fence indented by 2", "  ```\n  x", "  ```\n  x\n- y"),
            ("4 spaces is not a fence", "    ```\n    code", "    ```\n    code\n- b"),
            ("fence with a heading line", "```\n## Plan\ntext", "```\n## Plan\ntext\nmore"),
            ("fence with the transcript heading", "```\n## Transcript\nfoo", "```\n## Transcript\nfoo\nbar"),
        ];
        for eol in ["\n", "\r\n"] {
            for (name, first, second) in cases {
                let label = format!("{name} {eol:?}");
                check_three_saves(&label, &fixture("S", eol), first, second);
            }
            // An unclosed fence in an AI section cannot hide Notes or Transcript.
            let label = format!("unclosed fence in Summary {eol:?}");
            check_three_saves(&label, &fixture("```\ncut off", eol), "- a typed", "- a typed more");
            check_three_saves(&label, &fixture("```\ncut off", eol), "- a\n```", "- a\n```\nx");
        }
    }

    /// The reported case: save once with an opening fence, then once more.
    #[test]
    fn an_unclosed_fence_in_summary_adds_no_notes_section() {
        let mut content = fixture("```\ncut off", "\n");
        for _ in 0..3 {
            content = splice_notes(&content, "- a typed");
        }
        assert_eq!(content.matches("## Notes").count(), 1);
        let (_, body) = split_frontmatter(&content);
        assert_eq!(sections(body).into_iter().find(|s| s.heading == "Notes").unwrap().body, "- a typed");
    }

    /// Notes edited in another program can hold a fenced heading. It splits the section on
    /// display. A save then loses no byte.
    #[test]
    fn notes_from_outside_with_a_fenced_transcript_heading_lose_nothing() {
        let file = "---\ntitle: T\n---\n\n## Notes\n\n```\n## Transcript\nfake line\n```\n\n## Transcript\n\n[0:00] real line\n";
        let out = splice_notes(file, "mine");
        assert!(out.contains("fake line") && out.contains("[0:00] real line"));
        assert_eq!(only_notes_changed(file, &out), Ok(()));
    }

    #[test]
    fn the_notes_guard_refuses_a_save_that_changes_anything_else() {
        let good = splice_notes(FILE, "- changed");
        assert_eq!(only_notes_changed(FILE, &good), Ok(()));
        // A splice result that drops the transcript.
        let dropped = &good[..good.find("## Transcript").unwrap()];
        assert!(only_notes_changed(FILE, dropped).is_err());
        // Bytes changed in another section.
        assert!(only_notes_changed(FILE, &good.replace("\nS\n", "\nX\n")).is_err());
        // The frontmatter changed.
        assert!(only_notes_changed(FILE, &good.replace("title: T", "title: U")).is_err());
        // The sections are in another order.
        let swapped = "---\ntitle: T\ntype: meeting\n---\n\n## Transcript\n\n[SPEAKER_0 0:00] hi\n[Alice Smith 1:02] yo\n\n## Summary\n\nS\n\n## Notes\n\n- a\n\n";
        assert!(only_notes_changed(FILE, swapped).is_err());
        // A section that is new.
        assert!(only_notes_changed(FILE, &format!("{good}\n## Extra\n\nx\n")).is_err());
    }

    fn corpus(words: &[(&str, usize)]) -> HashMap<String, usize> {
        words.iter().map(|(w, n)| (w.to_string(), *n)).collect()
    }

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn edit_distance_counts_a_swap_as_one_edit_and_stops_at_the_limit() {
        let d = |a: &str, b: &str, limit| edit_distance(&chars(a), &chars(b), limit);
        assert_eq!(d("warranty", "warranty", 2), Some(0));
        assert_eq!(d("warrnaty", "warranty", 2), Some(1), "swap");
        assert_eq!(d("warrnty", "warranty", 2), Some(1), "one letter missing");
        assert_eq!(d("waranty", "warranty", 2), Some(1));
        assert_eq!(d("pricnig", "pricing", 1), Some(1), "swap within the limit of 1");
        assert_eq!(d("warrxxty", "warranty", 2), Some(2));
        assert_eq!(d("warrxxty", "warranty", 1), None);
        assert_eq!(d("abc", "xyz", 2), None);
    }

    #[test]
    fn a_word_is_corrected_to_the_closest_library_word_within_the_limit() {
        let c = corpus(&[("warranty", 5), ("pricing", 9), ("the", 100), ("cat", 3)]);
        assert_eq!(corrected_query_in("warrnty", &c).as_deref(), Some("warranty"));
        assert_eq!(corrected_query_in("  WARRNTY  ", &c).as_deref(), Some("warranty"));
        assert_eq!(corrected_query_in("waranty pricing", &c).as_deref(), Some("warranty pricing"), "known words stay");
        // Two edits for a word of 5 letters or more.
        assert_eq!(corrected_query_in("prcng", &c).as_deref(), Some("pricing"));
        // Three edits are too many.
        assert_eq!(corrected_query_in("prcg", &c), None);
        assert_eq!(corrected_query_in("zebra", &c), None);
    }

    #[test]
    fn the_length_rules_hold() {
        let c = corpus(&[("the", 100), ("cats", 4), ("warranty", 5)]);
        // 3 and 4 letters: one edit.
        assert_eq!(corrected_query_in("tha", &c).as_deref(), Some("the"));
        assert_eq!(corrected_query_in("cts", &c).as_deref(), Some("cats"));
        assert_eq!(corrected_query_in("cxt", &c), None, "two edits from cats");
        assert_eq!(corrected_query_in("tqq", &c), None);
        // Fewer than 3 letters, and words with a digit or a sign, are left alone.
        assert_eq!(corrected_query_in("th", &c), None);
        assert_eq!(corrected_query_in("q3", &c), None);
        assert_eq!(corrected_query_in("tha3", &c), None);
        assert_eq!(corrected_query_in("tha?", &c), None);
    }

    #[test]
    fn a_word_in_the_library_is_not_replaced_and_ties_go_to_the_more_frequent_word() {
        // "tan" is a word of the library, and "can" is as close to it as "tan" is to "man".
        let c = corpus(&[("tan", 1), ("can", 50), ("man", 2), ("fan", 50)]);
        assert_eq!(corrected_query_in("tan", &c), None);
        // "wan" is one edit from all four. The tie goes to the more frequent word, then to the
        // alphabetical one.
        assert_eq!(corrected_query_in("wan", &c).as_deref(), Some("can"));
        let c = corpus(&[("tan", 1), ("man", 2)]);
        assert_eq!(corrected_query_in("wan", &c).as_deref(), Some("man"));
        // A nearer word beats a more frequent one.
        let c = corpus(&[("warranty", 1), ("warrants", 9)]);
        assert_eq!(corrected_query_in("warrnty", &c).as_deref(), Some("warranty"));
    }

    /// A library in a temp folder, as the list that `search_in` takes.
    fn library_of(name: &str, files: &[(&str, &str)]) -> (PathBuf, Vec<MeetingSummary>) {
        let dir = std::env::temp_dir().join(format!("margin-search-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = Vec::new();
        for (file, body) in files {
            let path = dir.join(file);
            std::fs::write(&path, format!("---\ntitle: {file}\ntype: meeting\n---\n\n## Transcript\n\n{body}\n")).unwrap();
            out.extend(summarize_file(&path));
        }
        (dir, out)
    }

    #[test]
    fn meaning_hits_join_word_hits_by_rank_fusion() {
        let (dir, meetings) = library_of("fuse", &[("a.md", "warranty"), ("b.md", "pricing"), ("c.md", "renewal terms")]);
        let path = |f: &str| dir.join(f).display().to_string();
        let words = search_exact(&meetings, "warranty");
        assert_eq!(words.len(), 1);
        // Core may report the real path (`/private/var/…`). It still maps to the listed one.
        let real_c = dir.join("c.md").canonicalize().unwrap().display().to_string();
        let meaning = vec![(real_c, "renewal terms".to_string()), (path("a.md"), "warranty".to_string()), ("/not/listed.md".to_string(), "x".to_string())];
        let fused = fuse(words, meaning, &meetings);
        let order: Vec<(&str, bool)> = fused.iter().map(|h| (h.path.as_str(), h.by_meaning)).collect();
        let (a, c) = (path("a.md"), path("c.md"));
        assert_eq!(order, vec![(a.as_str(), false), (c.as_str(), true)], "a is in both lists, c only by meaning, the unlisted file is left out");
        assert_eq!(fused[0].excerpt, "warranty", "a word hit keeps its excerpt");
        assert!(fuse(vec![], vec![], &meetings).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_answers_with_no_correction_when_the_query_has_hits() {
        let (dir, meetings) = library_of("hits", &[("a.md", "the warranty runs two years"), ("b.md", "pricing was agreed")]);
        let r = search_in(&meetings, "warranty");
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.corrected, None);
        // A word that has hits is not corrected even when a near word exists.
        let r = search_in(&meetings, "warrant");
        assert_eq!((r.hits.len(), r.corrected), (1, None), "a substring is a hit");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn titles_never_end_with_dots() {
        let cut = "I Have Kept People in Love, I Am Giving You a Split in Ca...";
        assert!(is_core_cut_title(cut));
        assert_eq!(tidy_title(cut), "I Have Kept People in Love, I Am Giving You a Split");
        assert_eq!(tidy_title("Wait for it..."), "Wait for it");
        assert_eq!(tidy_title("Warranty flow…"), "Warranty flow");
        assert_eq!(tidy_title("Q3 Pricing Review"), "Q3 Pricing Review");
        assert_eq!(tidy_title("..."), "");
        assert!(!tidy_title(cut).ends_with('.'));
    }

    #[test]
    fn a_core_cut_title_reads_whole_in_the_library_and_in_the_file() {
        let cut = "I Have Kept People in Love, I Am Giving You a Split in Ca...";
        let dir = std::env::temp_dir().join(format!("margin-cut-title-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.md");
        std::fs::write(&file, format!("---\ntitle: {cut}\ntype: meeting\ndate: 2026-11-26\nduration: 1m\naliases:\n- kept\n---\n\n## Transcript\n\n[A 0:00] hello there\n")).unwrap();
        assert_eq!(summarize_file(&file).unwrap().title, "I Have Kept People in Love, I Am Giving You a Split");
        assert!(tidy_title_in_file(&file).unwrap());
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.contains("Giving You a Split\n") && content.contains("aliases:\n- kept\n"), "{content}");
        assert!(!tidy_title_in_file(&file).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_excerpt_drops_bold_italic_and_code_marks() {
        assert_eq!(plain_line("- **Price Target:** €25 for `v2`"), "Price Target: €25 for v2");
        assert_eq!(plain_line("[Speaker 1 0:05] the __launch__ is on"), "the launch is on");
        assert_eq!(plain_snippet("## Summary\n- **Decided:** ship"), "Summary Decided: ship");
    }

    #[test]
    fn search_corrects_a_typo_only_when_nothing_matches() {
        let (dir, meetings) = library_of("typo", &[("a.md", "the warranty runs two years"), ("b.md", "pricing was agreed")]);
        let r = search_in(&meetings, "warrnty");
        assert_eq!(r.corrected.as_deref(), Some("warranty"));
        assert_eq!(r.hits.len(), 1);
        assert!(r.hits[0].excerpt.contains("warranty"));
        // No word is near: no correction, no hits.
        let r = search_in(&meetings, "zebrafish");
        assert_eq!((r.hits.len(), r.corrected), (0, None));
        // A word that is in the library but does not match as a phrase: no word changes.
        let r = search_in(&meetings, "pricing warranty");
        assert_eq!((r.hits.len(), r.corrected), (0, None));
        // The empty query finds nothing and corrects nothing.
        let r = search_in(&meetings, "  ");
        assert_eq!((r.hits.len(), r.corrected), (0, None));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_correction_that_finds_nothing_is_not_shown() {
        // "warrnty" becomes "warranty", but no file holds "warranty zzz".
        let (dir, meetings) = library_of("nohit", &[("a.md", "the warranty runs two years"), ("b.md", "zzz")]);
        let r = search_in(&meetings, "warrnty zzz");
        assert_eq!((r.hits.len(), r.corrected), (0, None));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn search_results_serialize_with_a_corrected_field() {
        let none = serde_json::to_value(SearchResults { hits: vec![], corrected: None }).unwrap();
        assert_eq!(none, serde_json::json!({ "hits": [], "corrected": null }));
        let some = SearchResults { hits: vec![SearchHit { path: "/a.md".into(), excerpt: "x".into(), by_meaning: false }], corrected: Some("warranty".into()) };
        let some = serde_json::to_value(some).unwrap();
        assert_eq!(some["corrected"], "warranty");
        assert_eq!(some["hits"][0]["path"], "/a.md");
    }

    /// Cost of D93 on a library of 300 files of 8 to 15 KB of generated text. Run with
    /// `cargo test search_cost -- --ignored --nocapture`. The numbers depend on the build.
    #[test]
    #[ignore]
    fn search_cost_on_300_files() {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let syl = ["ba", "ke", "lo", "mi", "ra", "su", "ti", "vo", "nu", "de", "fa", "gi", "ho", "ju", "ka", "ne", "pa", "qui", "ro", "sa"];
        // 20,000 words of 2 to 4 syllables, with a skewed pick so some words are common.
        let vocab: Vec<String> = (0..20_000).map(|_| (0..2 + next(3)).map(|_| syl[next(syl.len())]).collect::<String>()).collect();
        let dir = std::env::temp_dir().join(format!("margin-search-cost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut meetings = Vec::new();
        let mut bytes = 0;
        for i in 0..300 {
            let target = 8_000 + next(7_000);
            let mut body = String::new();
            let mut line = String::new();
            while body.len() < target {
                // Squaring a uniform pick favors the low indexes, so some words are common.
                let pick = next(vocab.len());
                line.push_str(&vocab[pick * pick / vocab.len()]);
                line.push(' ');
                if line.len() > 90 {
                    body.push_str(&format!("[SPEAKER_0 0:{:02}] {}\n", next(60), line.trim_end()));
                    line.clear();
                }
            }
            let path = dir.join(format!("m{i:03}.md"));
            std::fs::write(&path, format!("---\ntitle: Meeting {i}\ntype: meeting\n---\n\n## Transcript\n\n{body}")).unwrap();
            bytes += body.len();
            meetings.extend(summarize_file(&path));
        }
        // A word that is in the library, one with a letter dropped, and one that is far from all.
        let known = vocab.iter().skip(400).find(|w| w.len() >= 8).unwrap().clone();
        let typo = format!("{}{}", &known[..known.len() - 3], &known[known.len() - 2..]);
        let time = |query: &str| {
            let mut runs = Vec::new();
            let mut last = None;
            for _ in 0..5 {
                let t = std::time::Instant::now();
                last = Some(search_in(&meetings, query));
                runs.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            runs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let r = last.unwrap();
            println!("{query:>14}: median {:7.1} ms, min {:7.1} ms, hits {}, corrected {:?}", runs[2], runs[0], r.hits.len(), r.corrected);
        };
        println!("{} files, {} KB of text, {} distinct words in the files", meetings.len(), bytes / 1024, corpus_words(&meetings).len());
        time(&known);
        time(&typo);
        time("qqqqzzzzxxxx");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_summary_guard_refuses_a_change_outside_the_summary() {
        let old = "---\ntitle: T\n---\n\n## Summary\n\nHere is a summary:\n\nS\n\n## Notes\n\n- a\n\n## Transcript\n\nhi\n";
        let ok = old.replace("Here is a summary:\n\n", "");
        assert_eq!(only_section_changed(old, &ok, "Summary", "r"), Ok(()));
        assert!(only_section_changed(old, &ok.replace("- a", "- b"), "Summary", "r").is_err());
        assert!(only_section_changed(old, &ok.replace("hi\n", "ho\n"), "Summary", "r").is_err());
        assert!(only_section_changed(old, &ok.replace("title: T", "title: U"), "Summary", "r").is_err());
        assert!(only_section_changed(old, &ok.replace("## Notes", "## Other"), "Summary", "r").is_err());
    }

    #[test]
    fn a_structured_tick_changes_the_status_and_the_one_matching_box() {
        let file = "---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\naliases: [x]\naction_items:\n- assignee: unassigned\n  task: send the deck\n  status: open\n- assignee: a\n  task: book the room\n  status: open\n---\n\n## Action Items\n\n- [ ] @Ryan: send the deck\n- [ ] @Mat: book the room\n\n## Transcript\n\nhi\n";
        for eol in ["\n", "\r\n"] {
            let file = if eol == "\n" { file.to_string() } else { file.replace('\n', eol) };
            let out = tick_structured(&file, 1, true).unwrap();
            let want = file.replace(&format!("  task: book the room{eol}  status: open"), &format!("  task: book the room{eol}  status: done")).replace("- [ ] @Mat", "- [x] @Mat");
            assert_eq!(out, want);
            assert_eq!(tick_structured(&out, 1, false).unwrap(), file);
            assert!(tick_structured(&file, 5, true).is_err());
        }
    }

    #[test]
    fn an_open_fence_in_the_notes_keeps_the_transcript() {
        let file = "---\ntitle: T\ntype: meeting\n---\n\n## Summary\n\nS\n\n## Notes\n\n- a\n\n## Transcript\n\n[SPEAKER_0 0:00] hi\n";
        let once = splice_notes(file, "- a\n```");
        let twice = splice_notes(&once, "- a\n```\nlet x = 1");
        assert!(twice.contains("## Transcript\n\n[SPEAKER_0 0:00] hi\n"), "{twice:?}");
    }

    #[test]
    fn splice_empty_removes_section() {
        let out = splice_notes(FILE, "  ");
        assert!(!out.contains("## Notes"));
        assert!(out.contains("## Summary\n\nS\n\n## Transcript"));
    }

    #[test]
    fn action_items_fall_back_to_the_checklist() {
        let body = "## Summary\n\n- [ ] not an action\n\n## Action Items\n- [ ] @Priya: send the deck\n- [x] book the room\n\n## Notes\n\n- [ ] mine\n";
        let items = action_items(&serde_yaml::Value::Null, body);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], ActionItem { task: "send the deck".into(), assignee: Some("Priya".into()), due: None, done: false });
        assert!(items[1].done);
        assert_eq!(&body[checklist_lines(body)[1].0..][..1], "x");
    }

    #[test]
    fn action_item_tick_checks_the_task_under_the_lock() {
        let body = "## Action Items\n- [ ] send the deck\n- [ ] book the room\n";
        let none = serde_yaml::Value::Null;
        assert!(task_at(&none, body, 1, "book the room"));
        // A new summary put another item at index 1.
        let after = "## Action Items\n- [ ] book the room\n- [ ] call Priya\n";
        assert!(!task_at(&none, after, 1, "book the room"));
        assert!(!task_at(&none, after, 5, "book the room"));
    }

    #[test]
    fn structured_action_items_win() {
        let fm: serde_yaml::Value = serde_yaml::from_str("action_items:\n- assignee: unassigned\n  task: ship it\n  due: Friday\n  status: done\n").unwrap();
        let items = action_items(&fm, "## Action Items\n- [ ] other\n");
        assert_eq!(items, vec![ActionItem { task: "ship it".into(), assignee: None, due: Some("Friday".into()), done: true }]);
    }

    #[test]
    fn list_cache_follows_file_changes() {
        let dir = std::env::temp_dir().join(format!("margin-cache-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.md");
        let titles = |files: Vec<PathBuf>| cached_summaries(files).into_iter().map(|m| m.title).collect::<Vec<_>>();
        std::fs::write(&file, "---\ntitle: One\ntype: meeting\n---\n").unwrap();
        assert_eq!(titles(vec![file.clone()]), ["One"]);
        std::fs::write(&file, "---\ntitle: Second\ntype: meeting\n---\n").unwrap();
        assert_eq!(titles(vec![file.clone()]), ["Second"]);
        std::fs::remove_file(&file).unwrap();
        assert!(titles(vec![file]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_the_matching_line_ignoring_case() {
        let body = "## Notes\n\n- Legal Review on Friday\n\n## Transcript\n\n[0:01] héllo LEGAL\n";
        assert_eq!(find_line(body, "legal review"), Some("- Legal Review on Friday"));
        assert_eq!(find_line(body, "héllo"), Some("[0:01] héllo LEGAL"));
        assert_eq!(find_line(body, "zebra"), None);
        assert_eq!(find_line("one\r\ntwo LEGAL\r\n", "legal"), Some("two LEGAL"));
    }

    #[test]
    fn parses_turns() {
        let (_, body) = split_frontmatter(FILE);
        let t = sections(body).into_iter().find(|s| s.heading == "Transcript").unwrap();
        let turns = parse_transcript(&t.body);
        assert_eq!(turns[0].speaker.as_deref(), Some("SPEAKER_0"));
        assert_eq!(turns[1].speaker.as_deref(), Some("Alice Smith"));
        assert_eq!(turns[1].ts, "1:02");
        let call = parse_transcript("[MICROPHONE 0:00] hi\n[SPEAKER_0 0:22] [SYSTEM] yo");
        assert_eq!(call[0].speaker.as_deref(), Some("MICROPHONE"));
        assert_eq!(call[1].text, "yo");
        assert_eq!(call[1].source.as_deref(), Some("SYSTEM"));
        let bare = parse_transcript("[0:09] So let's add that.");
        assert_eq!(bare[0].speaker, None);
        assert_eq!(bare[0].text, "So let's add that.");
    }

    #[test]
    fn meeting_files_include_the_resummarize_backups() {
        let dir = std::env::temp_dir().join(format!("margin-meeting-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let md = dir.join("2026-11-10-call.md");
        let mine = [
            "2026-11-10-call.md",
            "2026-11-10-call.wav",
            ".2026-11-10-call.md.pre-resummarize.1784000001.bak",
            ".2026-11-10-call.md.pre-resummarize.1784000002000000000.bak",
        ];
        let others = [
            ".2026-11-10-call-2.md.pre-resummarize.1784000001.bak",
            ".2026-11-10-call.md.pre-resummarize.x.bak",
            "2026-11-10-call-2.md",
        ];
        for f in mine.iter().chain(&others) {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        // The snapshot folder of this meeting goes too (D107), and another meeting's stays.
        std::fs::create_dir_all(dir.join("2026-11-10-call.screens")).unwrap();
        std::fs::create_dir_all(dir.join("2026-11-10-call-2.screens")).unwrap();
        let mut got: Vec<String> =
            meeting_files(&md).iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
        got.sort();
        let mut want: Vec<String> = mine.iter().map(|s| s.to_string()).chain(["2026-11-10-call.screens".to_string()]).collect();
        want.sort();
        assert_eq!(got, want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_turns_after_99_minutes() {
        let turns = parse_transcript("[SPEAKER_0 99:59] one\n[SPEAKER_1 100:00] two\n[1000:05] three");
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[1].speaker.as_deref(), Some("SPEAKER_1"));
        assert_eq!(turns[1].ts, "100:00");
        assert_eq!(turns[1].text, "two");
        assert_eq!(turns[2].ts, "1000:05");
    }
}
