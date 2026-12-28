//! The meeting library: plain Markdown files with YAML frontmatter in the user's folder.
//! We read them directly (no index), and edit only the `## Notes` section in place. The
//! frontmatter bytes and every other section are kept exactly (docs/research.md §1.5).

use crate::corecfg;
use crate::people::{self, Named, Source, Speaker};
use minutes_core::markdown::split_frontmatter;
use regex::Regex;
use serde::{Deserialize, Serialize};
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
    /// (conflicts.rs, D212). Worked out at each read, not cached: the original can go.
    pub conflict_of: Option<String>,
    /// The folder's id, "hidden", or "" for Not sorted (folders.rs, D107).
    pub folder: String,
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
pub struct MeetingDetail {
    #[serde(flatten)]
    pub summary: MeetingSummary,
    pub attendees: Vec<String>,
    pub sections: Vec<Section>,
    /// The snapshots of the screen. They are not in the file (capturelog.rs), so they are not
    /// one of its sections, and *Copy* does not take them.
    pub screens: Option<crate::capturelog::Screens>,
    pub notes: String,
    /// What `notes` were typed on, while they wait in a draft for the answer to "Changed on
    /// disk. Reload?" (set by the command).
    pub typed_on: Option<Loaded>,
    /// Which content of the file this is (`Loaded`).
    pub revision: String,
    pub transcript: Vec<Turn>,
    /// The people of the transcript: a person can have more than one label (people.rs).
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
    /// The file name of a recording that the user added (set by the command, D108).
    pub added_from: Option<String>,
    /// The Note that this meeting was made from, and the meeting that was made from this Note
    /// (set by the command, voicenote.rs).
    pub made_from: Option<crate::added::First>,
    pub made_into: Option<crate::added::First>,
    /// The parts of the meeting that were not recorded, from its audio (missingaudio.rs,
    /// D117). The command sets it, and only for a recording that Margin made: silence in an
    /// added file is no fault of a microphone.
    pub missing: Vec<crate::missingaudio::Part>,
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
    let store = crate::folders::load();
    collect(&root, &root, &store, &mut files);
    let mut out = cached_summaries(files);
    for m in &mut out {
        m.conflict_of = crate::conflicts::original_of(Path::new(&m.path)).map(|p| p.display().to_string());
    }
    newest_first(&mut out);
    crate::folders::tag(&mut out);
    out
}

pub(crate) fn newest_first(meetings: &mut [MeetingSummary]) {
    // Dates carry different UTC offsets, so compare instants, not strings.
    let instant = |m: &MeetingSummary| {
        m.date
            .as_deref()
            .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
            .map(|d| d.timestamp_millis())
            .unwrap_or(0)
    };
    meetings.sort_by(|a, b| instant(b).cmp(&instant(a)).then_with(|| b.path.cmp(&a.path)));
}

/// The library without the hidden meetings: the menu bar and search show only these.
pub fn list_shown() -> Vec<MeetingSummary> {
    list().into_iter().filter(|m| m.folder != crate::folders::HIDDEN).collect()
}

/// List entries by file, kept while the file's size and modification time stay the same.
/// Files without meeting frontmatter are cached too (as `None`), so they aren't re-read.
type SummaryCache = HashMap<PathBuf, (Option<SystemTime>, u64, Option<MeetingSummary>)>;

fn cached_summaries(files: Vec<PathBuf>) -> Vec<MeetingSummary> {
    static CACHE: OnceLock<Mutex<SummaryCache>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let mut fresh = SummaryCache::with_capacity(files.len());
    let mut busy = Vec::new();
    for path in files {
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        let (modified, len) = (meta.modified().ok(), meta.len());
        let summary = match cache.remove(&path) {
            Some((m, l, summary)) if m == modified && l == len && modified.is_some() => summary,
            old => match read_head(&path) {
                Ok(content) => content.and_then(|content| summarize_text(&path, &content)),
                // Another program has the file. Show what the list had, and keep nothing, so
                // that the next list reads it again. A kept `None` hides the meeting for good.
                Err(error) => {
                    tracing::info!(%error, "a meeting file could not be read for the list");
                    busy.extend(old.and_then(|(_, _, summary)| summary));
                    continue;
                }
            },
        };
        fresh.insert(path, (modified, len, summary));
    }
    let out = fresh.values().filter_map(|(_, _, s)| s.clone()).chain(busy).collect();
    // Files that are gone drop out here.
    *cache = fresh;
    out
}

fn collect(root: &Path, dir: &Path, store: &crate::folders::Store, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if dir == root && path.is_dir() && store.place_named(&name) != crate::folders::Place::NotSorted {
            // Everything below a folder belongs to it, and Ask can read it. So show it.
            out.extend(crate::folders::files_below(&path));
        } else if path.is_dir() {
            // One level deep (memos/), never the archive or failure folders.
            if dir == root && !SKIP_DIRS.contains(&name.as_str()) {
                collect(root, &path, store, out);
            }
        } else if name.ends_with(".md") {
            out.push(path);
        }
    }
}

/// The user, or another program, marked this meeting with `sensitivity: restricted`. Then
/// Claude never gets it (D113). Core has the same rule for agent programs. A value that nobody
/// knows counts as restricted, and so does a header that cannot be read and has the word.
pub fn is_restricted(content: &str) -> bool {
    let content = content.trim_start_matches('\u{feff}');
    if !content.starts_with("---") {
        return false;
    }
    let (fm, _) = split_frontmatter(content);
    match serde_yaml::from_str::<serde_yaml::Value>(fm) {
        Ok(serde_yaml::Value::Mapping(keys)) => keys.iter().any(|(k, v)| k.as_str().is_some_and(|k| k.eq_ignore_ascii_case("sensitivity")) && v.as_str() != Some("normal")),
        _ => content.split("\n## ").next().unwrap_or_default().to_lowercase().contains("sensitivity"),
    }
}

/// The `date` of a meeting as it is in the file. It stays the same for the life of a meeting.
pub fn date_of(path: &Path) -> String {
    crate::fsutil::read_meeting(path).ok().and_then(|c| str_field(&frontmatter(&c).0, "date")).unwrap_or_default()
}

/// A file with meeting frontmatter (`type:` present).
pub fn is_meeting_file(path: &Path) -> bool {
    crate::fsutil::read_meeting(path).is_ok_and(|c| frontmatter(&c).0.get("type").is_some())
}

/// `.md` files directly in `dir` that carry meeting frontmatter.
pub fn meeting_files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .filter(|p| is_meeting_file(p))
        .collect()
}

pub(crate) fn frontmatter(content: &str) -> (serde_yaml::Value, &str) {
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
/// `Ok(None)` when it is not text.
fn read_head(path: &Path) -> std::io::Result<Option<String>> {
    use std::io::Read;
    const HEAD: usize = 16 * 1024;
    let buf = crate::fsutil::when_free(|| {
        let mut buf = Vec::with_capacity(HEAD);
        std::fs::File::open(path)?.take(HEAD as u64).read_to_end(&mut buf)?;
        Ok(buf)
    })?;
    let n = buf.len();
    let text = match String::from_utf8(buf) {
        Ok(t) => t,
        // Cut inside a multi-byte character: drop the partial tail.
        Err(e) => {
            let valid = e.utf8_error().valid_up_to();
            let mut b = e.into_bytes();
            b.truncate(valid);
            String::from_utf8(b).unwrap_or_default()
        }
    };
    // Frontmatter longer than the head (unusual): read it all.
    if n == HEAD && text.starts_with("---") && !text[3..].contains("\n---") {
        return crate::fsutil::read_meeting(path).map(Some);
    }
    Ok(Some(text))
}

/// The list entry of a meeting file from its text, or from the start of its text.
pub(crate) fn summarize_text(path: &Path, content: &str) -> Option<MeetingSummary> {
    let (fm, body) = frontmatter(content);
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
        // A title that core cut in the middle of a word ends at a word (titles.rs, D124).
        title: str_field(&fm, "title").map(crate::titles::shown).unwrap_or_else(|| file_title(path)),
        date: str_field(&fm, "date"),
        duration: str_field(&fm, "duration"),
        kind: str_field(&fm, "type").unwrap_or_else(|| "meeting".into()),
        status: str_field(&fm, "status"),
        snippet,
        people: string_list(&fm, "attendees"),
        conflict_of: None,
        folder: String::new(),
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
                Some(c) => c.get(3).map_or("", |m| split_source(m.as_str()).1).to_string(),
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
pub fn turn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\[(?:(.+?) )?(\d+:\d{2}(?::\d{2})?)\]\s?(.*)$").unwrap())
}

/// The capture source that core puts before the text of a call line, and the text.
fn split_source(text: &str) -> (Option<&'static str>, &str) {
    for (tag, source) in [("[MICROPHONE] ", "MICROPHONE"), ("[SYSTEM] ", "SYSTEM")] {
        if let Some(rest) = text.strip_prefix(tag) {
            return (Some(source), rest);
        }
    }
    (None, text)
}

pub(crate) fn parse_transcript(body: &str) -> Vec<Turn> {
    let re = turn_re();
    let mut turns: Vec<Turn> = Vec::new();
    for line in body.lines() {
        if let Some(c) = re.captures(line.trim()) {
            // Call recordings: `[SPEAKER_0 0:22] [MICROPHONE] text` carries the source too.
            let (source, text) = split_source(&c[3]);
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

/// The transcript and `speaker_map` of a whole meeting file, for `people`.
pub fn transcript_of(content: &str) -> (Vec<Turn>, Vec<Named>) {
    let (fm, body) = frontmatter(content);
    let spans = section_spans(body);
    let transcript = spans.iter().find(|s| s.heading == "Transcript");
    (transcript.map(|s| parse_transcript(&body[s.content_start..s.end])).unwrap_or_default(), speaker_map(&fm))
}

pub fn speaker_map(fm: &serde_yaml::Value) -> Vec<Named> {
    fm.get("speaker_map")
        .and_then(|v| v.as_sequence())
        .map(|seq| {
            seq.iter()
                .filter_map(|e| {
                    let label = e.get("speaker_label")?.as_str()?.to_string();
                    let source = name_source(&label, e.get("source").and_then(|v| v.as_str()), e.get("confidence").and_then(|v| v.as_str()));
                    Some(Named { name: e.get("name")?.as_str()?.to_string(), label, source })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// How sure a `speaker_map` entry is. Core writes both fields, so an entry with neither
/// was written by hand.
fn name_source(label: &str, source: Option<&str>, confidence: Option<&str>) -> Source {
    match (source, confidence) {
        (None | Some("manual"), None | Some("high")) => Source::User,
        (Some("deterministic"), Some("high" | "medium")) if label == "SPEAKER_0" => Source::OwnVoice,
        _ => Source::Guess,
    }
}

/// The `date` of a meeting file, or an empty string.
pub fn read_summary_date(path: &Path) -> Result<String, String> {
    let content = crate::fsutil::read_meeting(path).map_err(|e| format!("Could not open meeting: {e}"))?;
    Ok(summarize_text(path, &content).and_then(|s| s.date).unwrap_or_default())
}

pub fn read(path: &Path) -> Result<MeetingDetail, String> {
    ensure_inside_output(path)?;
    let content = crate::fsutil::read_meeting(path).map_err(|e| format!("Could not open meeting: {e}"))?;
    let mut summary = summarize_text(path, &content).ok_or("This file has no meeting frontmatter.")?;
    crate::folders::tag(std::slice::from_mut(&mut summary));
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
    let speakers = people::speakers(&transcript, &map);
    let attendees = string_list(&fm, "attendees");
    let action_items = action_items(&fm, body);
    let capture_notice = crate::capturenotice::of(&fm);
    Ok(MeetingDetail {
        summary,
        attendees,
        sections: all
            .into_iter()
            .filter(|s| s.heading != "Notes" && s.heading != "Transcript")
            .collect(),
        screens: crate::capturelog::screens_of(&content, &crate::paths::local_audio_dir()),
        notes,
        revision: crate::fswatch::revision(content.as_bytes()),
        transcript,
        speakers,
        in_obsidian_vault: obsidian_vault_for(path).is_some(),
        has_audio: recording_beside(path).is_some() || crate::localaudio::linked(path).is_some(),
        added_from: None,
        made_from: None,
        made_into: None,
        action_items,
        typed_on: None,
        summarizing: false,
        times: None,
        capture_notice,
        missing: Vec::new(),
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
        let content = crate::fsutil::read_meeting(path).map_err(|e| e.to_string())?;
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
    let path = &crate::moves::follow(path);
    ensure_inside_output(path)?;
    recording_beside(path)
        // Moved to this Mac (D213).
        .or_else(|| crate::localaudio::linked(path))
        .ok_or_else(|| "This meeting has no recording.".into())
}

/// A recording from Margin is a WAV. An added one keeps its own type (audiofile.rs).
fn recording_beside(path: &Path) -> Option<PathBuf> {
    crate::audiofile::STORED.iter().map(|ext| path.with_extension(ext)).find(|p| p.is_file())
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
    save_and_announce(path, notes, None)
}

/// Saves notes that waited in a draft, with no person there to answer a question. When another
/// app changed the notes of the file since `loaded`, both stay.
pub fn merge_notes(path: &Path, notes: &str, loaded: Option<&Loaded>) -> Result<(), String> {
    save_and_announce(path, notes, loaded)
}

fn save_and_announce(path: &Path, notes: &str, loaded: Option<&Loaded>) -> Result<(), String> {
    // The save keeps a change another app made a moment before it, and the watcher drops
    // that file's event because the file now holds Margin's write: say it here (D211).
    if save_notes(path, notes, loaded, OnClash::KeepBoth)? == Saved::Reload {
        crate::fswatch::announce_outside_change(path);
    }
    Ok(())
}

/// The content of a meeting file that an editor started from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Loaded {
    pub notes: String,
    pub revision: String,
}

/// What to do when another app changed the notes too.
#[derive(Clone, Copy, PartialEq)]
pub enum OnClash {
    Ask,
    KeepBoth,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Saved {
    Saved,
    /// Saved, and the file has a change of another app that the view does not show yet.
    Reload,
    /// Not saved: another app changed the notes, so the person must choose.
    Ask,
}

/// Saves the notes that a person typed in a view that shows `loaded`. `None`: they replace the
/// notes of the file, whatever these are now.
pub fn save_notes(path: &Path, notes: &str, loaded: Option<&Loaded>, on_clash: OnClash) -> Result<Saved, String> {
    crate::fsutil::with_file_lock(path, || save_notes_locked(path, notes, loaded, on_clash))
}

fn save_notes_locked(path: &Path, notes: &str, loaded: Option<&Loaded>, on_clash: OnClash) -> Result<Saved, String> {
    let content = crate::fsutil::read_meeting(path).map_err(|e| e.to_string())?;
    let written = notes_in(&content);
    let same = |a: &str, b: &str| stored_notes(a, "\n") == stored_notes(b, "\n");
    let clash = loaded.is_some_and(|l| !same(&written, &l.notes) && !same(&written, notes));
    if clash && on_clash == OnClash::Ask {
        return Ok(Saved::Ask);
    }
    let notes = if clash { crate::processing::with_both_notes(&written, notes) } else { notes.to_string() };
    let updated = splice_notes(&content, &notes);
    if updated == content {
        return Ok(Saved::Saved);
    }
    // The last defence: never write a file where a save changed more than the notes.
    if let Err(reason) = only_notes_changed(&content, &updated) {
        tracing::warn!(reason, old_bytes = content.len(), new_bytes = updated.len(), "notes save refused: it would change other parts of the meeting file");
        return Err(concat!(app_name!(), " did not save your notes, because the save would change other parts of the meeting file. Copy your notes, then reopen the meeting.").into());
    }
    // After a start, the table of own writes is empty. Then only the view knows this content.
    let known = loaded.is_some_and(|l| l.revision == crate::fswatch::revision(content.as_bytes())) || crate::fswatch::is_own_write(path, content.as_bytes());
    crate::fsutil::write_atomic(path, updated.as_bytes(), None).map_err(|e| e.to_string())?;
    let cfg = corecfg::load();
    let _ = minutes_core::derived::refresh_derived_views(path, &cfg, &Default::default());
    Ok(if known { Saved::Saved } else { Saved::Reload })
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

pub fn has_summary(path: &Path) -> bool {
    crate::fsutil::read_meeting(path).is_ok_and(|content| sections(split_frontmatter(&content).1).iter().any(|s| s.heading == "Summary" && !s.body.trim().is_empty()))
}

/// The body of the `## Notes` section as it is on disk now.
pub fn notes_section(path: &Path) -> Option<String> {
    let content = crate::fsutil::read_meeting(path).ok()?;
    Some(notes_in(&content))
}

fn notes_in(content: &str) -> String {
    sections(split_frontmatter(content).1).into_iter().find(|s| s.heading == "Notes").map(|s| s.body).unwrap_or_default()
}

/// The notes as the file stores them.
fn stored_notes(notes: &str, eol: &str) -> String {
    // A level-2 heading typed into notes would split the section on the next read.
    // src/notes.ts `storedNotes` repeats these rules: keep the two in step.
    notes
        .trim()
        .lines()
        .map(|l| match l.strip_prefix("## ") {
            Some(rest) => format!("### {rest}"),
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join(eol)
}

pub fn splice_notes(content: &str, notes: &str) -> String {
    let (_, body) = split_frontmatter(content);
    let head = &content[..content.len() - body.len()];
    // A file saved with CRLF (Windows, some sync apps) keeps CRLF: the section is written in
    // the file's own line ending, so a notes save does not leave the file with mixed endings.
    let eol = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let notes = stored_notes(notes, eol);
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
        let content = crate::fsutil::read_meeting(path).map_err(|e| e.to_string())?;
        let updated = crate::frontmatter::edit(&content, |fm| fm.title = title.to_string())?;
        write_if_changed(path, &content, &updated)
    })
    .map_err(|e| format!("Couldn't rename the meeting: {e}"))?;
    let cfg = corecfg::load();
    let _ = minutes_core::derived::refresh_derived_views(path, &cfg, &Default::default());
    Ok(())
}

/// Mark the meeting `sensitivity: restricted`, so that Claude never gets it (D113).
pub fn set_restricted(path: &Path) -> Result<(), String> {
    ensure_inside_output(path)?;
    crate::fsutil::with_file_lock(path, || {
        let content = crate::fsutil::read_meeting(path).map_err(|e| e.to_string())?;
        if is_restricted(&content) {
            return Ok(());
        }
        let updated = crate::frontmatter::edit(&content, |fm| fm.sensitivity = Some(minutes_core::markdown::Sensitivity::Restricted))?;
        write_if_changed(path, &content, &updated)
    })
}

/// Put a calendar event into a finished meeting: its people and its name, and with `title` also
/// the title. Core writes the same keys for a recording that started from an event. A person who
/// is in the file already stays.
pub fn set_event(path: &Path, title: Option<&str>, people: &[String], event: &str) -> Result<(), String> {
    ensure_inside_output(path)?;
    let event = minutes_core::pipeline::meaningful_calendar_title(event);
    let title = title.and_then(minutes_core::pipeline::meaningful_calendar_title);
    crate::fsutil::with_file_lock(path, || {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let updated = crate::frontmatter::edit(&content, |fm| {
            if let Some(title) = title {
                fm.title = title;
            }
            for person in people {
                if !fm.attendees.iter().any(|a| a.eq_ignore_ascii_case(person)) {
                    fm.attendees.push(person.clone());
                }
            }
            fm.calendar_event = event;
        })?;
        write_if_changed(path, &content, &updated)
    })
    .map_err(|e| format!("Couldn't change the meeting: {e}"))?;
    let _ = minutes_core::derived::refresh_derived_views(path, &corecfg::load(), &Default::default());
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct SearchHit {
    pub path: String,
    pub excerpt: String,
    /// Found by meaning, not by its words (D216). The excerpt is the related passage.
    pub by_meaning: bool,
    /// The line that the excerpt shows, so a click can open the meeting there. None when the
    /// hit is in the title or the people only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<At>,
}

/// A line of a meeting file, as the view can find it again (D121).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct At {
    /// The heading of the section: "Summary", "Notes", "Transcript" and so on.
    pub section: String,
    /// In the transcript, the number of the line as `parse_transcript` counts it, from 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<usize>,
    /// The line as the file has it.
    pub line: String,
}

/// What a search answers: the hits, and when the query found nothing and a near-miss
/// spelling did, the query that was used instead (D93). The window shows "Showing results
/// for ...". Serialized as `{ "hits": [...], "corrected": "warranty" | null }`.
#[derive(Debug, Serialize)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub corrected: Option<String>,
    /// The dates that the search took from the query (D120).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dates: Option<DatesUsed>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DatesUsed {
    /// The first and the last day, as "2026-12-15".
    pub from: String,
    pub to: String,
    /// The word that the search looked for too, "may" or "march".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub word: Option<String>,
    /// No meeting of these days matched, so the hits are for the words as typed.
    pub none: bool,
}

/// The search of the window. `place` is where it looks: None or "all" for every meeting that
/// is not hidden, else a folder's id, "" for Not sorted, or "hidden". A hidden meeting is
/// found only when Hidden is the place (D107).
/// With search by meaning on, the meetings related by meaning join the word hits
/// (meaning.rs, D216).
pub fn search(query: &str, place: Option<&str>) -> SearchResults {
    let meetings = in_place(list(), place);
    let mut results = search_dated(&meetings, query, chrono::Local::now().date_naive(), &|m| crate::fsutil::read_meeting(&m.path).ok());
    if let Some(meaning) = crate::meaning::hits(query) {
        // A related meeting outside the place that was searched is left out.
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
        by_path.entry(path.clone()).or_insert(SearchHit { path, excerpt, by_meaning: true, at: None });
    }
    order.into_iter().filter_map(|p| by_path.remove(&p)).collect()
}

fn in_place(mut meetings: Vec<MeetingSummary>, place: Option<&str>) -> Vec<MeetingSummary> {
    match place {
        Some(place) if place != "all" => meetings.retain(|m| m.folder == place),
        _ => meetings.retain(|m| m.folder != crate::folders::HIDDEN),
    }
    meetings
}

/// The day of a meeting, as the list shows it: in the time zone of this computer.
fn day_of(m: &MeetingSummary) -> Option<chrono::NaiveDate> {
    let date = m.date.as_deref()?;
    match chrono::DateTime::parse_from_rfc3339(date) {
        Ok(at) => Some(at.with_timezone(&chrono::Local).date_naive()),
        // A date that another program wrote with no offset.
        Err(_) => chrono::NaiveDate::parse_from_str(date.get(..10)?, "%Y-%m-%d").ok(),
    }
}

/// `words` stands in `text` with no letter or digit beside it. Both are lowercase.
pub(crate) fn has_words(text: &str, words: &str) -> bool {
    text.match_indices(words).any(|(at, _)| {
        let free = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        free(text[..at].chars().next_back()) && free(text[at + words.len()..].chars().next())
    })
}

/// A search whose query names days, such as "pricing last week". The meetings of those days
/// match the other words. A meeting with the date words in its title matches too, and for
/// "may" and "march" alone, a meeting that has the word. When no meeting of those days
/// matches, the words are searched as typed, so nothing that a plain search finds is lost.
fn search_dated(meetings: &[MeetingSummary], query: &str, today: chrono::NaiveDate, read: &Reader) -> SearchResults {
    let Some(date) = crate::datewords::parse(query, today) else {
        return search_with(meetings, query, read);
    };
    let rest = date.rest.join(" ");
    let of_those_days: Vec<MeetingSummary> = meetings.iter().filter(|m| day_of(m).is_some_and(|d| d >= date.from && d <= date.to)).cloned().collect();
    let dated = match rest.as_str() {
        "" => SearchResults {
            hits: of_those_days.iter().map(|m| SearchHit { path: m.path.clone(), excerpt: String::new(), by_meaning: false, at: None }).collect(),
            corrected: None,
            dates: None,
        },
        rest => search_with(&of_those_days, rest, read),
    };
    let used = |word: Option<String>, none| {
        Some(DatesUsed { from: date.from.to_string(), to: date.to.to_string(), word, none })
    };
    if dated.hits.is_empty() {
        let plain = search_with(meetings, query, read);
        // "may" with no meeting in May is only the word. There is nothing to say about days.
        let dates = if date.also_word && !plain.hits.is_empty() { None } else { used(None, true) };
        return SearchResults { dates, ..plain };
    }
    // The date words as words of their own: a meeting called "Monday planning" stays findable.
    let words = date.words.join(" ");
    let by_word: Vec<SearchHit> = par_filter_map(meetings, |m| {
        let titled = has_words(&m.title.to_lowercase(), &words);
        if !titled && !date.also_word {
            return None;
        }
        let content = read(m)?;
        let (_, body) = split_frontmatter(&content);
        let line = body.lines().find(|l| has_words(&l.to_lowercase(), &words));
        if !titled && line.is_none() {
            return None;
        }
        match rest.as_str() {
            "" => Some(SearchHit { path: m.path.clone(), excerpt: line.map(plain_line).unwrap_or_default(), by_meaning: false, at: line.and_then(|l| at_line(body, l)) }),
            rest => search_file(m, &content, rest),
        }
    });
    // In the order of the library, each meeting once.
    let mut found: HashMap<String, SearchHit> = by_word.into_iter().map(|h| (h.path.clone(), h)).collect();
    let word = (date.also_word && !found.is_empty()).then(|| words.clone());
    found.extend(dated.hits.into_iter().map(|h| (h.path.clone(), h)));
    let hits = meetings.iter().filter_map(|m| found.remove(&m.path)).collect();
    SearchResults { hits, corrected: dated.corrected, dates: used(word, false) }
}

/// The text of one meeting file, for a search.
pub(crate) type Reader<'a> = dyn Fn(&MeetingSummary) -> Option<String> + Sync + 'a;

/// The search rules, with the caller's way to read a file. The MCP server (mcp.rs) reads
/// each file through its guard.
pub(crate) fn search_with(meetings: &[MeetingSummary], query: &str, read: &Reader) -> SearchResults {
    let hits = search_exact(meetings, query, read);
    if !hits.is_empty() {
        return SearchResults { hits, corrected: None, dates: None };
    }
    let corrected = corrected_query_in(query, &corpus_words(meetings, read));
    let hits = corrected.as_deref().map(|c| search_exact(meetings, c, read)).unwrap_or_default();
    // A correction that finds nothing is not shown: the person sees "no results" for the
    // query as typed.
    SearchResults { corrected: (!hits.is_empty()).then_some(corrected).flatten(), hits, dates: None }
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
fn search_exact(meetings: &[MeetingSummary], query: &str, read: &Reader) -> Vec<SearchHit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    par_filter_map(meetings, |m| search_file(m, &read(m)?, &q))
}

/// Every word of 3 to 24 letters in the library with the number of times it occurs, in
/// titles, people and bodies.
fn corpus_words(meetings: &[MeetingSummary], read: &Reader) -> HashMap<String, usize> {
    let per_meeting = par_filter_map(meetings, |m| {
        let content = read(m)?;
        let (_, body) = split_frontmatter(&content);
        let mut counts: HashMap<String, usize> = HashMap::new();
        for word in format!("{} {} {body}", m.title, m.people.join(" ")).to_lowercase().split(|c: char| !c.is_alphabetic()) {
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

/// A meeting is a hit when each word of `q` is in its title, its people or its text, in any
/// order. People remember "pricing" and "Maya", not the exact words that stood together.
fn search_file(m: &MeetingSummary, content: &str, q: &str) -> Option<SearchHit> {
    let (_, body) = split_frontmatter(content);
    let title = m.title.to_lowercase();
    // The words as typed, side by side, are the best line to show.
    let phrase = find_line(body, q);
    let line = match phrase {
        Some(_) => phrase,
        None if title.contains(q) => None,
        None => {
            let people = m.people.join("\n").to_lowercase();
            let lowered = body.to_lowercase();
            let words: Vec<&str> = q.split_whitespace().collect();
            if !words.iter().all(|w| title.contains(w) || people.contains(w) || lowered.contains(w)) {
                return None;
            }
            best_line(body, &words)
        }
    };
    let person = || {
        let named = m.people.iter().find(|p| q.split_whitespace().any(|w| p.to_lowercase().contains(w)))?;
        Some(format!("With {named}"))
    };
    Some(SearchHit { path: m.path.clone(), at: line.and_then(|l| at_line(body, l)), excerpt: line.map(plain_line).or_else(person).unwrap_or_default(), by_meaning: false })
}

/// Where `line`, a part of `body`, is in the meeting.
fn at_line(body: &str, line: &str) -> Option<At> {
    let offset = (line.as_ptr() as usize).checked_sub(body.as_ptr() as usize)?;
    let span = section_spans(body).into_iter().find(|s| offset >= s.content_start && offset < s.end)?;
    let turn = (span.heading == "Transcript")
        .then(|| {
            let upto = &body[span.content_start..offset + line.len()];
            upto.lines().filter(|l| turn_re().is_match(l.trim())).count().checked_sub(1)
        })
        .flatten();
    Some(At { section: span.heading, turn, line: line.trim_end().to_string() })
}

/// The line of `body` with the most of `words` in it, the first one on a tie. `None` when no
/// line has any.
fn best_line<'a>(body: &'a str, words: &[&str]) -> Option<&'a str> {
    let mut best: Option<(usize, &str)> = None;
    for line in body.lines() {
        let lowered = line.to_lowercase();
        let found = words.iter().filter(|w| lowered.contains(**w)).count();
        if found > best.map_or(0, |(n, _)| n) {
            best = Some((found, line));
            if found == words.len() {
                break;
            }
        }
    }
    best.map(|(_, line)| line)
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
        Some(c) => split_source(&c[3]).1.to_string(),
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
    // The move of the audio (localaudio.rs) holds this lock too, so no audio comes after the delete.
    crate::fsutil::with_file_lock(path, || {
        let unfinished = crate::localaudio::settle_for_trash(path);
        let mut items = files_to_trash(path);
        for audio in unfinished.iter().flat_map(|(_, audio)| audio) {
            if !items.iter().any(|item| crate::processing::same_file(item, audio)) {
                items.push(audio.clone());
            }
        }
        crate::trashcan::put(&items).map_err(|e| format!("Could not move to Trash: {e}"))?;
        for (journal, _) in unfinished {
            let _ = std::fs::remove_file(journal);
        }
        Ok(())
    })
}

/// What a delete takes: the files beside the meeting, and the audio (D213) and the snapshots
/// (D222) that Margin keeps on this computer for it. A move leaves those where they are, or
/// they would go into the synced folder.
pub fn files_to_trash(path: &Path) -> Vec<PathBuf> {
    let mut items = meeting_files(path);
    items.extend(crate::localaudio::owned_files(path));
    items.extend(crate::capturelog::owned_folder(path, &crate::paths::local_audio_dir()));
    items
}

/// A meeting file and every file beside it that belongs to it and exists: the audio, the
/// stems, the voice embeddings, and the hidden backups that core's "summarize again" keeps
/// (`.<name>.md.pre-resummarize.<time>.bak`), those of a run that wrote the file again
/// (nooverwrite.rs), the lines the scrub removed (`scrub::scrubbed_path`) and the folder
/// of screen snapshots (D207). A crash in the middle of a save leaves one more hidden copy
/// (`.<name>.md.margin-tmp-<pid>-<n>`, `fsutil::write_atomic`). Each one is a full copy of
/// the meeting, so a delete must take them too (D10).
pub fn meeting_files(path: &Path) -> Vec<PathBuf> {
    let mut items = vec![path.to_path_buf()];
    items.extend(minutes_core::capture::meeting_audio_artifact_paths(path).into_iter().filter(|p| p.exists()));
    items.extend(Some(crate::scrub::scrubbed_path(path)).filter(|p| p.exists()));
    items.extend(Some(crate::capturelog::screens_dir_for(path)).filter(|p| p.is_dir()));
    // Core's list has WAV and MOV only.
    for audio in crate::audiofile::STORED.iter().map(|ext| path.with_extension(ext)) {
        if audio.is_file() && !items.contains(&audio) {
            items.push(audio);
        }
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let prefixes = ["pre-resummarize", crate::nooverwrite::BEFORE].map(|kind| format!(".{name}.{kind}."));
    let unfinished = format!(".{name}.margin-tmp-");
    if let (Some(dir), false) = (path.parent(), name.is_empty()) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut backups: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| {
                    let file = e.file_name();
                    let file = file.to_string_lossy();
                    let backup = prefixes.iter().find_map(|prefix| file.strip_prefix(prefix.as_str())).and_then(|rest| rest.strip_suffix(".bak"));
                    backup.is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())) || file.starts_with(&unfinished)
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
    fn a_restricted_meeting_is_known_in_every_form() {
        let file = |line: &str| format!("---\ntitle: T\ntype: meeting\n{line}\n---\n\n## Notes\n\nsensitivity: restricted\n");
        for line in ["sensitivity: restricted", "sensitivity: \"restricted\"", "Sensitivity: Restricted", "sensitivity: secret", "sensitivity:", "sensitivity: restricted\nowner: a: b", "sensitivity: normal\nsensitivity: restricted"] {
            assert!(is_restricted(&file(line)), "{line}");
            assert!(is_restricted(&format!("\u{feff}{}", file(line))), "{line}");
            assert!(is_restricted(&file(line).replace('\n', "\r\n")), "{line}");
        }
        for line in ["sensitivity: normal", "tags: []", "owner: a: b"] {
            assert!(!is_restricted(&file(line)), "{line}");
        }
        assert!(!is_restricted("sensitivity: restricted") && !is_restricted(""), "no header");
    }

    #[test]
    fn an_excerpt_has_no_source_tag() {
        assert_eq!(plain_snippet("[SPEAKER_0 0:00] [MICROPHONE] hi\n[SYSTEM 0:05] yes"), "hi yes");
        assert_eq!(plain_line("[SPEAKER_2 0:05] [SYSTEM] the plan"), "the plan");
    }

    #[test]
    fn speaker_map_says_how_sure_each_name_is() {
        let entry = |label: &str, rest: &str| format!("- speaker_label: {label}\n  name: Maya Chen\n{rest}");
        let how = |source: &str, confidence: &str| format!("  confidence: {confidence}\n  source: {source}\n");
        let yaml = [
            entry("SPEAKER_2", &how("manual", "high")),
            entry("SPEAKER_2", ""),
            entry("SPEAKER_0", &how("deterministic", "medium")),
            entry("SPEAKER_2", &how("deterministic", "medium")),
            entry("SPEAKER_0", &how("deterministic", "low")),
            entry("SPEAKER_2", &how("llm", "medium")),
            entry("SPEAKER_2", &how("llm", "high")),
            entry("SPEAKER_2", &how("manual", "low")),
            entry("SPEAKER_2", &how("enrollment", "high")),
        ]
        .concat();
        let map = speaker_map(&serde_yaml::from_str(&format!("speaker_map:\n{yaml}")).unwrap());
        let sources: Vec<Source> = map.iter().map(|n| n.source).collect();
        use Source::{Guess, OwnVoice, User};
        assert_eq!(sources, [User, User, OwnVoice, Guess, Guess, Guess, Guess, Guess, Guess]);
    }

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
        let save = |notes: &str| save_notes(&file, notes, None, OnClash::Ask).unwrap();
        assert_eq!(save("- first"), Saved::Saved, "Margin's own first save took in nothing");

        let edited = std::fs::read_to_string(&file).unwrap().replace("] yo", "] yo, edited elsewhere");
        std::fs::write(&file, &edited).unwrap();
        assert_eq!(save("- second"), Saved::Reload, "the save took in the outside edit and says so");
        let disk = std::fs::read_to_string(&file).unwrap();
        assert!(disk.contains("edited elsewhere") && disk.contains("- second"), "both changes are on disk: {disk}");
        assert_eq!(save("- third"), Saved::Saved, "the next plain save is Margin's own again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a view holds after it read `file`.
    fn loaded(file: &Path) -> Loaded {
        let content = std::fs::read_to_string(file).unwrap();
        Loaded { notes: notes_in(&content), revision: crate::fswatch::revision(content.as_bytes()) }
    }

    #[test]
    fn the_first_save_after_a_start_is_not_a_change_of_another_app() {
        let dir = crate::audiofile::tests::temp_dir("notes-first-save");
        let file = dir.join("m.md");
        // Not written by this Margin, as after each start.
        std::fs::write(&file, FILE).unwrap();
        let view = loaded(&file);
        assert_eq!(save_notes(&file, "- first", Some(&view), OnClash::Ask).unwrap(), Saved::Saved);

        // A change of another part, before the first save, is one.
        std::fs::write(&file, FILE).unwrap();
        std::fs::write(&file, FILE.replace("] yo", "] yo, edited elsewhere")).unwrap();
        assert_eq!(save_notes(&file, "- first", Some(&view), OnClash::Ask).unwrap(), Saved::Reload);
        let disk = std::fs::read_to_string(&file).unwrap();
        assert!(disk.contains("edited elsewhere") && disk.contains("- first"), "{disk}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn notes_that_another_app_changed_are_not_replaced_without_a_question() {
        let dir = crate::audiofile::tests::temp_dir("notes-clash");
        let file = dir.join("m.md");
        std::fs::write(&file, FILE).unwrap();
        let view = loaded(&file);
        let theirs = FILE.replace("- a\n", "- a\n- from Obsidian\n");
        std::fs::write(&file, &theirs).unwrap();

        assert_eq!(save_notes(&file, "- a\n- typed", Some(&view), OnClash::Ask).unwrap(), Saved::Ask);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), theirs, "nothing is written");
        merge_notes(&file, "- a\n- typed", Some(&view)).unwrap();
        assert_eq!(notes_section(&file).unwrap(), "- a\n- from Obsidian\n- typed");
        save_notes(&file, "- mine", None, OnClash::Ask).unwrap();
        assert_eq!(notes_section(&file).unwrap(), "- mine", "Keep mine");

        // Only the form differs: CRLF, a heading that Margin stores at another level, blank ends.
        std::fs::write(&file, FILE.replace("- a\n", "### Plan\n- a\n").replace('\n', "\r\n")).unwrap();
        let typed = Loaded { notes: "## Plan\n- a\n\n".into(), revision: String::new() };
        assert_ne!(save_notes(&file, "- b", Some(&typed), OnClash::Ask).unwrap(), Saved::Ask);
        std::fs::remove_dir_all(dir).unwrap();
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

    /// A search with no date words, over the files of the list.
    fn search_in(meetings: &[MeetingSummary], query: &str) -> SearchResults {
        search_with(meetings, query, &|m| std::fs::read_to_string(&m.path).ok())
    }

    /// Meetings on days of December 2026, newest first, as the list gives them. Noon, so the
    /// day is the same in every time zone of a test computer.
    fn dated_library(name: &str, files: &[(&str, &str, &str, &str)]) -> (PathBuf, Vec<MeetingSummary>) {
        let dir = std::env::temp_dir().join(format!("margin-dated-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = Vec::new();
        for (file, date, title, body) in files {
            let path = dir.join(file);
            std::fs::write(&path, format!("---\ntitle: {title}\ntype: meeting\ndate: {date}T12:00:00+00:00\n---\n\n## Transcript\n\n{body}\n")).unwrap();
            out.extend(summarize_text(&path, &std::fs::read_to_string(&path).unwrap()));
        }
        (dir, out)
    }

    const DATED: &[(&str, &str, &str, &str)] = &[
        ("wed.md", "2026-12-23", "Weekly sync", "[0:00] the pricing is final"),
        ("tue.md", "2026-12-15", "Vendor review", "[0:00] pricing for the vendor\n[0:05] we may ship on Friday"),
        ("nov.md", "2026-11-03", "Monday planning", "[0:00] as we said yesterday, pricing waits"),
        ("may.md", "2026-05-12", "Offsite", "[0:00] the march of the roadmap"),
    ];

    fn dated_search(name: &str, query: &str) -> (Vec<String>, Option<DatesUsed>, Option<String>) {
        let (dir, meetings) = dated_library(name, DATED);
        // Thursday, 24 December 2026.
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        let r = search_dated(&meetings, query, today, &|m| std::fs::read_to_string(&m.path).ok());
        std::fs::remove_dir_all(dir).ok();
        let files = r.hits.iter().map(|h| Path::new(&h.path).file_name().unwrap().to_string_lossy().into_owned()).collect();
        (files, r.dates, r.corrected)
    }

    fn used(from: &str, to: &str) -> Option<DatesUsed> {
        Some(DatesUsed { from: from.into(), to: to.into(), word: None, none: false })
    }

    #[test]
    fn a_date_alone_finds_the_meetings_of_those_days() {
        let (files, dates, _) = dated_search("day", "yesterday");
        assert_eq!(files, ["wed.md"], "not the meeting that only says the word");
        assert_eq!(dates, used("2026-12-23", "2026-12-23"));
        assert_eq!(dated_search("week", "last week").0, ["tue.md"]);
        assert_eq!(dated_search("month", "december").0, ["wed.md", "tue.md"]);
        assert_eq!(dated_search("number", "15/12").0, ["tue.md"]);
        assert_eq!(dated_search("name", "15 dec").0, ["tue.md"]);
    }

    #[test]
    fn a_note_from_an_added_file_is_found_by_its_day_and_its_words() {
        let (dir, mut meetings) = dated_library("note", DATED);
        // A Note has its words with no speaker, and it can be in a folder.
        let path = dir.join("Work/voice.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "---\ntitle: Voice memo\ntype: memo\ndate: 2026-12-16T12:00:00+00:00\n---\n\n## Transcript\n\n[0:00] ask about the pricing\n").unwrap();
        meetings.extend(summarize_text(&path, &std::fs::read_to_string(&path).unwrap()));
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        let found = |query: &str| search_dated(&meetings, query, today, &|m| std::fs::read_to_string(&m.path).ok()).hits;
        let files = |query: &str| found(query).iter().map(|h| Path::new(&h.path).file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(files("pricing last week"), ["tue.md", "voice.md"]);
        assert_eq!(files("16 dec"), ["voice.md"]);
        assert_eq!(found("ask about the pricing")[0].at.as_ref().unwrap().line, "[0:00] ask about the pricing");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn words_and_a_date_must_both_match() {
        let (files, dates, _) = dated_search("both", "pricing last week");
        assert_eq!(files, ["tue.md"]);
        assert_eq!(dates, used("2026-12-14", "2026-12-20"));
        assert_eq!(dated_search("typo", "pricng last week"), (vec!["tue.md".to_string()], used("2026-12-14", "2026-12-20"), Some("pricing".to_string())));
    }

    #[test]
    fn may_and_march_find_the_month_and_the_word() {
        let (files, dates, _) = dated_search("may", "may");
        assert_eq!(files, ["tue.md", "may.md"], "the word in December and the month of May");
        assert_eq!(dates, Some(DatesUsed { from: "2026-05-01".into(), to: "2026-05-31".into(), word: Some("may".into()), none: false }));
        // No meeting in March: the word alone, and nothing to say about days.
        assert_eq!(dated_search("march", "march"), (vec!["may.md".to_string()], None, None));
    }

    #[test]
    fn a_title_with_the_date_word_is_still_found() {
        let (files, dates, _) = dated_search("title", "monday");
        assert_eq!(files, ["nov.md"], "no meeting on Monday 21 December, and one is called so");
        assert!(dates.unwrap().none);
    }

    #[test]
    fn days_with_no_meeting_fall_back_to_the_words_and_say_so() {
        let (files, dates, _) = dated_search("none", "pricing 1 december");
        assert!(files.is_empty(), "{files:?}");
        assert_eq!(dates, Some(DatesUsed { from: "2026-12-01".into(), to: "2026-12-01".into(), word: None, none: true }));
        let (files, dates, _) = dated_search("said", "said yesterday");
        assert_eq!(files, ["nov.md"], "nothing of yesterday says it, so the words are searched");
        assert!(dates.unwrap().none);
    }

    #[test]
    fn a_hidden_meeting_is_searched_only_in_hidden() {
        let m = |path: &str, folder: &str| MeetingSummary { path: path.into(), title: String::new(), date: None, duration: None, kind: "meeting".into(), status: None, snippet: String::new(), people: vec![], folder: folder.into(), conflict_of: None };
        let all = vec![m("a", ""), m("b", "work"), m("c", "hidden")];
        let paths = |place| in_place(all.clone(), place).into_iter().map(|m| m.path).collect::<Vec<_>>();
        assert_eq!(paths(None), ["a", "b"]);
        assert_eq!(paths(Some("all")), ["a", "b"]);
        assert_eq!(paths(Some("work")), ["b"]);
        assert_eq!(paths(Some("")), ["a"], "Not sorted");
        assert_eq!(paths(Some("hidden")), ["c"]);
    }

    #[test]
    fn a_hit_says_where_its_line_is() {
        let dir = std::env::temp_dir().join(format!("margin-search-at-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.md");
        let body = "## Summary\n\nThe beta moves.\n\n## Notes\n\n- call the vendor\n\n## Transcript\n\n[SPEAKER_0 0:00] hello\n[SPEAKER_1 0:09] the import fix\nships on Thursday\n[SPEAKER_0 0:20] fine\n";
        std::fs::write(&path, format!("---\r\ntitle: T\r\ntype: meeting\r\n---\r\n\r\n{}", body.replace('\n', "\r\n"))).unwrap();
        let meetings: Vec<_> = summarize_text(&path, &std::fs::read_to_string(&path).unwrap()).into_iter().collect();
        let at = |query: &str| search_in(&meetings, query).hits.remove(0).at;
        let line = |section: &str, turn, line: &str| Some(At { section: section.into(), turn, line: line.into() });
        assert_eq!(at("beta"), line("Summary", None, "The beta moves."));
        assert_eq!(at("vendor"), line("Notes", None, "- call the vendor"));
        assert_eq!(at("import fix"), line("Transcript", Some(1), "[SPEAKER_1 0:09] the import fix"));
        // A second line of a turn belongs to it.
        assert_eq!(at("thursday"), line("Transcript", Some(1), "ships on Thursday"));
        // The title only: nothing to scroll to.
        let only_title = MeetingSummary { title: "Zebra".into(), ..meetings[0].clone() };
        assert_eq!(search_in(&[only_title], "zebra").hits[0].at, None);
        std::fs::remove_dir_all(dir).ok();
    }

    /// A library in a temp folder, as the list that `search_in` takes.
    fn library_of(name: &str, files: &[(&str, &str)]) -> (PathBuf, Vec<MeetingSummary>) {
        let dir = std::env::temp_dir().join(format!("margin-search-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = Vec::new();
        for (file, body) in files {
            let path = dir.join(file);
            std::fs::write(&path, format!("---\ntitle: {file}\ntype: meeting\n---\n\n## Transcript\n\n{body}\n")).unwrap();
            out.extend(summarize_text(&path, &std::fs::read_to_string(&path).unwrap()));
        }
        (dir, out)
    }

    #[test]
    fn meaning_hits_join_word_hits_by_rank_fusion() {
        let (dir, meetings) = library_of("fuse", &[("a.md", "warranty"), ("b.md", "pricing"), ("c.md", "renewal terms")]);
        let path = |f: &str| dir.join(f).display().to_string();
        let words = search_exact(&meetings, "warranty", &|m| std::fs::read_to_string(&m.path).ok());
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
        assert_eq!(summarize_text(&file, &std::fs::read_to_string(&file).unwrap()).unwrap().title, "I Have Kept People in Love, I Am Giving You a Split…");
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

    /// Meetings with a title and attendees, for the word search.
    fn library_with_people(name: &str) -> (PathBuf, Vec<MeetingSummary>) {
        let dir = std::env::temp_dir().join(format!("margin-search-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = [
            ("a.md", "Vendor review", "Maya Chen", "[Maya Chen 0:00] the pricing is final\n[Maya Chen 0:09] we ship the import fix on Friday"),
            ("b.md", "Hiring sync", "Daniel Okafor", "[Daniel Okafor 0:00] the pricing page can wait"),
            ("c.md", "\u{92c}\u{91c}\u{91f} review", "Maya Chen", "[Maya Chen 0:00] \u{915}\u{932} \u{92d}\u{947}\u{91c} \u{926}\u{947}\u{902}\u{917}\u{947}"),
        ];
        let mut out = Vec::new();
        for (file, title, person, body) in files {
            let path = dir.join(file);
            std::fs::write(&path, format!("---\ntitle: {title}\ntype: meeting\nattendees:\n  - {person}\n---\n\n## Transcript\n\n{body}\n")).unwrap();
            out.extend(summarize_text(&path, &std::fs::read_to_string(&path).unwrap()));
        }
        (dir, out)
    }

    fn files_found(meetings: &[MeetingSummary], query: &str) -> Vec<String> {
        search_in(meetings, query).hits.iter().map(|h| Path::new(&h.path).file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn search_finds_words_that_are_not_side_by_side() {
        let (dir, meetings) = library_with_people("words");
        assert_eq!(files_found(&meetings, "friday pricing"), ["a.md"], "any order, on two lines");
        assert_eq!(files_found(&meetings, "pricing maya"), ["a.md"], "a word of the text and a person");
        assert_eq!(files_found(&meetings, "vendor friday"), ["a.md"], "the title and the text");
        assert!(files_found(&meetings, "pricing friday daniel").is_empty(), "each word must be in the same meeting");
        assert_eq!(files_found(&meetings, "\u{92c}\u{91c}\u{91f} \u{915}\u{932}"), ["c.md"], "Hindi words too");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn search_finds_people_and_says_who() {
        let (dir, meetings) = library_with_people("people");
        // The name is also in the transcript label of b.md, so the excerpt is that line.
        assert_eq!(files_found(&meetings, "daniel"), ["b.md"]);
        let only_invited = MeetingSummary { people: vec!["Priya Nair".into()], ..meetings[1].clone() };
        let r = search_in(&[only_invited], "priya");
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.hits[0].excerpt, "With Priya Nair");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn the_excerpt_is_the_line_with_the_most_words() {
        let (dir, meetings) = library_with_people("excerpt");
        let r = search_in(&meetings, "import pricing ship");
        assert_eq!(r.hits[0].excerpt, "we ship the import fix on Friday");
        // The words as typed win over the count.
        let r = search_in(&meetings, "pricing is");
        assert_eq!(r.hits[0].excerpt, "the pricing is final");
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
        let none = serde_json::to_value(SearchResults { hits: vec![], corrected: None, dates: None }).unwrap();
        assert_eq!(none, serde_json::json!({ "hits": [], "corrected": null }));
        let some = SearchResults { hits: vec![SearchHit { path: "/a.md".into(), excerpt: "x".into(), by_meaning: false, at: None }], corrected: Some("warranty".into()), dates: None };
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
            meetings.extend(summarize_text(&path, &std::fs::read_to_string(&path).unwrap()));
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
        println!("{} files, {} KB of text, {} distinct words in the files", meetings.len(), bytes / 1024, corpus_words(&meetings, &|m| std::fs::read_to_string(&m.path).ok()).len());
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
            // An added recording keeps its own type (D108).
            "2026-11-10-call.m4a",
            ".2026-11-10-call.md.pre-resummarize.1784000001.bak",
            ".2026-11-10-call.md.pre-resummarize.1784000002000000000.bak",
            ".2026-11-10-call.md.margin-tmp-4242-7",
        ];
        let others = [
            ".2026-11-10-call-2.md.pre-resummarize.1784000001.bak",
            ".2026-11-10-call.md.pre-resummarize.x.bak",
            "2026-11-10-call-2.md",
            "2026-11-10-call-2.m4a",
        ];
        for f in mine.iter().chain(&others) {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        // The snapshot folder of this meeting goes too (D207), and another meeting's stays.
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
