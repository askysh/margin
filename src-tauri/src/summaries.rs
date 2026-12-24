//! Detects the optional summary backends: the user's own `claude` CLI, or a local Ollama.
//! Both are optional; with neither, meetings are saved with transcript and notes only.

use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Serialize)]
pub struct SummaryBackends {
    pub claude_path: Option<String>,
    pub ollama_running: bool,
    pub ollama_models: Vec<String>,
}

/// Windows: the usual install places, then the PATH. No shell runs. The native installer
/// puts `claude.exe` in `.local\bin`, and npm puts a `claude.cmd` shim in its own folder. A
/// real program comes before a shim, because a shim starts `node` through `cmd.exe`.
#[cfg(windows)]
pub fn find_claude() -> Option<String> {
    let mut candidates: Vec<PathBuf> = vec![crate::paths::home().join(".local").join("bin").join("claude.exe")];
    for dir in [dirs::data_dir(), dirs::data_local_dir()].into_iter().flatten() {
        candidates.push(dir.join("npm").join("claude.cmd"));
    }
    if let Some(found) = candidates.into_iter().find(|p| is_executable(p)) {
        return Some(found.display().to_string());
    }
    // `which` adds the extensions in PATHEXT, so it finds claude.exe and claude.cmd.
    which::which("claude").ok().filter(|p| is_executable(p)).map(|p| p.display().to_string())
}

/// Finder-launched apps get a minimal PATH, so look in the usual install places and fall
/// back to asking a login shell.
#[cfg(not(windows))]
pub fn find_claude() -> Option<String> {
    let home = crate::paths::home();
    let candidates: Vec<PathBuf> = vec![
        home.join(".local/bin/claude"),
        home.join(".claude/local/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
    ];
    if let Some(found) = candidates.into_iter().find(|p| is_executable(p)) {
        return Some(found.display().to_string());
    }
    if let Ok(found) = which::which("claude") {
        return Some(found.display().to_string());
    }
    let out = std::process::Command::new("/bin/zsh")
        .args(["-lc", "command -v claude"])
        .output()
        .ok()?;
    let path = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!path.is_empty() && is_executable(std::path::Path::new(&path))).then_some(path)
}

/// Windows has no executable bit. The file extension says what can run.
#[cfg(windows)]
pub(crate) fn is_executable(path: &std::path::Path) -> bool {
    let runs = path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["exe", "cmd", "bat", "com"].iter().any(|x| e.eq_ignore_ascii_case(x)));
    runs && path.is_file()
}

#[cfg(unix)]
pub(crate) fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

pub fn ollama_models(base_url: &str) -> Option<Vec<String>> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(800)))
        .build()
        .new_agent();
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    let body: serde_json::Value = agent.get(&url).call().ok()?.body_mut().read_json().ok()?;
    Some(
        body["models"]
            .as_array()
            .map(|models| {
                models
                    .iter()
                    .filter_map(|m| m["name"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// Does this model run where Ollama runs? A cloud model has the tag `cloud` or ends in
/// `-cloud`, and `/api/tags` names its `remote_host`, also when it was given another name.
/// `None` when Ollama does not answer or does not have the model.
pub fn ollama_runs_here(base_url: &str, model: &str) -> Option<bool> {
    let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_millis(1500))).build().new_agent();
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    let body: serde_json::Value = agent.get(&url).call().ok()?.body_mut().read_json().ok()?;
    model_is_local(&body, model)
}

fn model_is_local(tags: &serde_json::Value, model: &str) -> Option<bool> {
    let full = |name: &str| if name.contains(':') { name.to_lowercase() } else { format!("{}:latest", name.to_lowercase()) };
    let row = tags["models"].as_array()?.iter().find(|m| m["name"].as_str().is_some_and(|n| full(n) == full(model)))?;
    let set = |key: &str| row[key].as_str().is_some_and(|v| !v.is_empty());
    let name = model.to_lowercase();
    Some(!(name.ends_with(":cloud") || name.ends_with("-cloud") || set("remote_host") || set("remote_model")))
}

pub fn detect(ollama_url: &str) -> SummaryBackends {
    let models = ollama_models(ollama_url);
    SummaryBackends {
        claude_path: find_claude(),
        ollama_running: models.is_some(),
        ollama_models: models.unwrap_or_default(),
    }
}

/// Meetings whose summary is being written now.
static RUNNING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn is_running(path: &str) -> bool {
    RUNNING.lock().unwrap().iter().any(|p| p == path)
}

pub fn any_running() -> bool {
    !RUNNING.lock().unwrap().is_empty()
}

/// The same, when the caller can have another spelling of the path.
pub fn is_running_file(path: &std::path::Path) -> bool {
    let running = RUNNING.lock().unwrap().clone();
    running.iter().any(|p| crate::processing::same_file(std::path::Path::new(p), path))
}

/// Marks a meeting as summarizing for as long as the guard lives. `None` when a summary
/// for it is already being written.
pub fn start(path: &str) -> Option<RunningGuard> {
    let mut running = RUNNING.lock().unwrap();
    if running.iter().any(|p| p == path) {
        return None;
    }
    running.push(path.to_string());
    drop(running);
    let lock = crate::locks::share(&crate::locks::of_meeting(std::path::Path::new(path)));
    crate::events::emit("summary-status", serde_json::json!({ "path": path, "running": true }));
    Some(RunningGuard(path.to_string(), lock))
}

/// The second field tells the other Margin processes that this meeting is in use.
pub struct RunningGuard(String, #[allow(dead_code)] Option<crate::locks::Held>);

impl Drop for RunningGuard {
    /// Every run ends with `running: false`, also a run that failed or was refused, so the
    /// meeting view never keeps "Summarizing…" after it. The background run sends one more
    /// event with the error.
    fn drop(&mut self) {
        let _notes = NOTES.lock().unwrap_or_else(|e| e.into_inner());
        apply_notes_draft(&notes_draft_path(&self.0));
        RUNNING.lock().unwrap().retain(|p| p != &self.0);
        crate::events::emit("summary-status", serde_json::json!({ "path": self.0, "running": false }));
    }
}

/// Held while notes are saved and while a summary run ends, so a save never goes into a
/// draft after the draft was moved into the file.
static NOTES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Notes typed while a summary is written. Core's rewrite refuses to replace a file that
/// changed since it read it, and the model can take minutes. So the notes wait in a draft
/// beside the job drafts (D43), not behind the file lock, and go into the file when the
/// run ends. A Quit in between keeps the draft, and the next launch puts it in the file.
#[derive(serde::Serialize, serde::Deserialize)]
struct NotesDraft {
    path: String,
    notes: String,
}

fn notes_draft_path(path: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    crate::paths::drafts_dir().join(format!("summary-{:016x}.json", h.finish()))
}

/// Saves the notes of `path`: into the draft while its summary is written, else with
/// `write`.
pub fn save_notes(path: &str, notes: &str, write: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let _notes = NOTES.lock().unwrap_or_else(|e| e.into_inner());
    if !is_running(path) {
        return write();
    }
    let draft = NotesDraft { path: path.to_string(), notes: notes.to_string() };
    let json = serde_json::to_vec(&draft).map_err(|e| e.to_string())?;
    crate::fsutil::write_atomic(&notes_draft_path(path), &json, Some(0o600)).map_err(|e| e.to_string())
}

/// The notes typed during the summary of `path`, while they wait in the draft.
pub fn notes_draft(path: &str) -> Option<String> {
    let bytes = std::fs::read(notes_draft_path(path)).ok()?;
    serde_json::from_slice::<NotesDraft>(&bytes).ok().map(|d| d.notes)
}

fn apply_notes_draft(draft: &std::path::Path) {
    let Ok(bytes) = std::fs::read(draft) else { return };
    let Ok(d) = serde_json::from_slice::<NotesDraft>(&bytes) else {
        let _ = std::fs::remove_file(draft);
        return;
    };
    let path = &crate::moves::follow(std::path::Path::new(&d.path));
    if !path.exists() {
        tracing::info!("the meeting of a notes draft is gone; dropping the draft");
        let _ = std::fs::remove_file(draft);
        return;
    }
    match crate::library::replace_notes(path, &d.notes) {
        Ok(()) => {
            let _ = std::fs::remove_file(draft);
        }
        Err(error) => tracing::warn!(%error, "could not put the notes typed during a summary in the file"),
    }
}

/// Notes of `path` that wait in a draft and whose run is over go into the file now.
pub fn settle_notes_draft(path: &str) {
    let _notes = NOTES.lock().unwrap_or_else(|e| e.into_inner());
    if !is_running(path) {
        apply_notes_draft(&notes_draft_path(path));
    }
}

/// At launch: notes typed during a summary that a Quit ended go into their files.
pub fn recover_notes_drafts() {
    let _notes = NOTES.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(entries) = std::fs::read_dir(crate::paths::drafts_dir()) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("summary-") && name.ends_with(".json") {
            apply_notes_draft(&entry.path());
        }
    }
}

/// After a meeting is ready: write its summary, if summaries are on (D40). `untitled`: the
/// meeting had no title at Stop, so it has core's fallback title. Then the summary engine
/// names it too (D59).
pub fn summarize_in_background(path: String, untitled: bool) {
    if crate::corecfg::load().summarization.engine == "none" {
        return;
    }
    // A folder with no Claude is a choice, not a failure: say nothing (D107).
    let no_claude = |path: &str| {
        let (cfg, path) = (crate::corecfg::load(), crate::moves::follow(std::path::Path::new(path)));
        cfg.summarization.engine == "agent" && matches!(crate::wall::for_meeting(&path), Err(crate::wall::Refusal::NoClaude(_)))
    };
    if no_claude(&path) {
        tracing::info!("no summary: no Claude account may read this meeting");
        return;
    }
    std::thread::Builder::new()
        .name("margin-summary".into())
        .spawn(move || {
            let fallback = untitled.then(|| file_title(std::path::Path::new(&path))).flatten();
            let mut result = crate::commands::ops::summarize_meeting(path.clone());
            // The meeting can move while the summary is written.
            let path = crate::moves::follow(std::path::Path::new(&path)).display().to_string();
            if let Err(error) = &result {
                tracing::warn!(%error, path, "summary after processing failed");
                if no_claude(&path) {
                    result = Ok(());
                }
            }
            if let (Ok(()), Some(fallback)) = (&result, fallback) {
                title_from_summary(std::path::Path::new(&path), &fallback);
            }
            crate::events::emit(
                "summary-status",
                serde_json::json!({ "path": path, "running": false, "error": result.err() }),
            );
            crate::events::refresh_tray();
        })
        .expect("spawn summary");
}

fn file_title(path: &std::path::Path) -> Option<String> {
    let content = crate::fsutil::read_meeting(path).ok()?;
    let (fm, _) = minutes_core::markdown::split_frontmatter(&content);
    serde_yaml::from_str::<minutes_core::markdown::Frontmatter>(fm).ok().map(|f| f.title)
}

/// Names an untitled meeting from its new summary, with core's title prompt (D59). The
/// worker runs with summaries off (D40), so core's own title step had no summary and kept
/// its fallback, such as the first words of the transcript. Only the frontmatter title
/// changes. The file keeps its name, so links and the job record still find it, as with a
/// title typed in the meeting view. A title changed since Stop is kept.
fn title_from_summary(path: &std::path::Path, fallback: &str) {
    if file_title(path).as_deref() != Some(fallback) {
        return;
    }
    let refined = title_as_account(path);
    let path = &crate::moves::follow(path);
    match refined {
        Ok(Some(title)) => {
            // The user may have renamed it while the model ran: check again under the lock.
            if file_title(path).as_deref() != Some(fallback) {
                return;
            }
            match crate::library::set_title(path, &title) {
                // The run's last summary-status event, after this, makes the view read it.
                Ok(()) => tracing::info!("named an untitled meeting from its summary"),
                Err(error) => tracing::warn!(%error, "could not set the title from the summary"),
            }
        }
        Ok(None) => tracing::info!("no title from the summary; the meeting keeps its title"),
        Err(error) => tracing::warn!(%error, "title from the summary failed"),
    }
}

/// Ask for the title as the account of the meeting's folder at this moment (D107).
fn title_as_account(path: &std::path::Path) -> Result<Option<String>, String> {
    use crate::wall::{self, Engine, Refusal};
    let cfg = crate::corecfg::load();
    let engine = wall::engine(&cfg).map_err(Refusal::message)?;
    if engine != Engine::Claude {
        // The meeting counts as in use, so it cannot move to a place with another rule.
        let gate = crate::moves::gate();
        let path = crate::moves::follow(path);
        if engine == Engine::Ollama {
            wall::check_ollama(&cfg, &path).map_err(Refusal::message)?;
        } else {
            wall::check_restricted(&path).map_err(Refusal::message)?;
        }
        let _running = start(&path.display().to_string()).ok_or("Margin is already writing this meeting's summary.")?;
        let _open = crate::claude_job::before_wall();
        drop(gate);
        return ask_title(&path, &cfg);
    }
    loop {
        let gate = crate::moves::gate();
        let path = crate::moves::follow(path);
        let grant = crate::wall::for_meeting(&path).map_err(crate::wall::Refusal::message)?;
        if grant.is_open() {
            let _running = start(&path.display().to_string()).ok_or("Margin is already writing this meeting's summary.")?;
            let _open = crate::claude_job::before_wall();
            drop(gate);
            return ask_title(&path, &cfg);
        }
        let registered = crate::claude_job::register(&path);
        drop(gate);
        match crate::claude_job::run(&registered, &grant, &path, crate::claude_job::Kind::Title) {
            crate::claude_job::Outcome::Done { title, .. } => return Ok(title),
            crate::claude_job::Outcome::Failed(error) => return Err(error),
            crate::claude_job::Outcome::Interrupted => {}
        }
    }
}

/// Core's title prompt over the summary in the file. It runs in the app, or in the process
/// that has the account (claude_job.rs).
pub fn ask_title(path: &std::path::Path, cfg: &minutes_core::config::Config) -> Result<Option<String>, String> {
    let content = crate::fsutil::read_meeting(path).map_err(|e| e.to_string())?;
    let (fm_text, body) = minutes_core::markdown::split_frontmatter(&content);
    let fm: minutes_core::markdown::Frontmatter = serde_yaml::from_str(fm_text).map_err(|e| e.to_string())?;
    let Some(text) = crate::library::sections(body).into_iter().find(|s| s.heading == "Summary").map(|s| s.body) else {
        return Ok(None);
    };
    let summary = minutes_core::summarize::Summary {
        title: None,
        text: text.clone(),
        decisions: fm.decisions.iter().map(|d| d.text.clone()).collect(),
        action_items: fm.action_items.iter().map(|a| a.task.clone()).collect(),
        open_questions: vec![],
        commitments: vec![],
        key_points: vec![],
        participants: fm.attendees.clone(),
    };
    let answer = minutes_core::summarize::refine_title(&text, &summary, &fm.entities, cfg).map_err(|e| e.to_string())?;
    Ok(clean_title(&answer.title))
}

/// Core's rewrite of the summary, with the instructions from Settings. It runs in the app, or
/// in the process that has the account (claude_job.rs).
pub fn resummarize(path: &std::path::Path, cfg: &minutes_core::config::Config) -> Result<minutes_core::resummarize::ResummarizeReport, minutes_core::error::ResummarizeError> {
    minutes_core::resummarize::resummarize_meeting(
        path,
        cfg,
        &minutes_core::resummarize::ResummarizeOptions { apply: true, template_override: crate::extras::summary_template_slug(), refresh: Default::default() },
    )
}

const PREAMBLE_OPENERS: &[&str] = &[
    "based on the transcript", "based on the meeting", "based on the provided", "based on the conversation", "based on the audio",
    "here is", "here's", "here are", "below is", "below are", "the following is", "the following summary",
    "sure", "certainly", "of course", "absolutely", "okay", "i've summarized", "i have summarized", "this is a summary",
];
const PREAMBLE_TOPICS: &[&str] = &["summar", "overview", "takeaway", "notes", "recap", "breakdown"];
const POSTAMBLE_OPENERS: &[&str] = &["let me know", "i hope this", "feel free to", "if you'd like", "if you would like", "would you like me", "i can also"];

fn plain_lower(line: &str) -> String {
    line.trim().trim_start_matches(['*', '#', '>', '_', ' ']).to_lowercase()
}

/// A line that talks about the summary instead of being part of it: short, it begins like
/// an assistant's reply, and it names what it introduces.
fn is_preamble(line: &str) -> bool {
    let l = plain_lower(line);
    l.chars().count() <= 400 && PREAMBLE_OPENERS.iter().any(|o| l.starts_with(o)) && PREAMBLE_TOPICS.iter().any(|t| l.contains(t))
}

/// A closing line that offers more work.
fn is_postamble(line: &str) -> bool {
    let l = plain_lower(line);
    l.chars().count() <= 300 && POSTAMBLE_OPENERS.iter().any(|o| l.starts_with(o))
}

/// The meeting file with the model's lead-in line and closing offer removed from
/// `## Summary` (D94). `None` when there is nothing to remove. Only the first and the last
/// non-empty line of the section are read, and only when they read as chatter. Every byte
/// outside those lines, and outside the section, stays as it is.
pub fn strip_summary_chatter(content: &str) -> Option<String> {
    let (_, body) = minutes_core::markdown::split_frontmatter(content);
    let base = content.len() - body.len();
    let span = crate::library::section_spans(body).into_iter().find(|s| s.heading == "Summary")?;
    let (from, to) = (base + span.content_start, base + span.end);
    let lines: Vec<&str> = content[from..to].split_inclusive('\n').collect();
    let blank = |l: &str| l.trim().is_empty();
    let first = lines.iter().position(|l| !blank(l))?;
    let mut keep = vec![true; lines.len()];
    let mut changed = false;
    if is_preamble(lines[first]) {
        keep[first] = false;
        changed = true;
        // The blank lines after it go too, unless nothing else is left in the section: then
        // they separate the heading from the next one.
        if lines[first + 1..].iter().any(|l| !blank(l)) {
            for i in first + 1..lines.len() {
                if !blank(lines[i]) {
                    break;
                }
                keep[i] = false;
            }
        }
    }
    // An open code fence makes the last line part of the code, not an offer.
    let fences = lines.iter().filter(|l| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~")).count();
    if fences % 2 == 0 {
        if let Some(last) = (0..lines.len()).rev().find(|&i| keep[i] && !blank(lines[i])) {
            if is_postamble(lines[last]) {
                keep[last] = false;
                changed = true;
                // The blank lines before it go too. The ones after it stay.
                if (0..last).any(|i| keep[i] && !blank(lines[i])) {
                    let mut i = last;
                    while i > 0 && keep[i - 1] && blank(lines[i - 1]) {
                        i -= 1;
                        keep[i] = false;
                    }
                }
            }
        }
    }
    if !changed {
        return None;
    }
    let kept: String = lines.iter().zip(&keep).filter(|(_, k)| **k).map(|(l, _)| *l).collect();
    Some(format!("{}{}{}", &content[..from], kept, &content[to..]))
}

/// Removes the lead-in and the closing offer from the summary that core just wrote (D94).
/// The caller holds the file's lock. Returns true when it wrote the file. The file is not
/// written when nothing changes, and not when the new text differs from the old one anywhere
/// but in the Summary section. A failure leaves the summary as it is.
pub fn clean_summary_locked(path: &std::path::Path) -> Result<bool, String> {
    let content = crate::fsutil::read_meeting(path).map_err(|e| e.to_string())?;
    let Some(clean) = strip_summary_chatter(&content) else { return Ok(false) };
    if let Err(reason) = crate::library::only_section_changed(&content, &clean, "Summary", "a section other than Summary would change") {
        tracing::warn!(reason, "summary clean-up refused: it would change other parts of the meeting file");
        return Err(reason.into());
    }
    crate::fsutil::write_atomic(path, clean.as_bytes(), None).map_err(|e| e.to_string())?;
    let _ = minutes_core::derived::refresh_derived_views(path, &crate::corecfg::load(), &Default::default());
    Ok(true)
}

/// The model's answer as a title, or None when it is not one: one line, no label or
/// quotes, 2 to 12 words, at most 80 characters, and not a sentence about the task.
fn clean_title(answer: &str) -> Option<String> {
    let line = answer.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = ["Title:", "title:", "Meeting title:"].iter().fold(line, |l, p| l.strip_prefix(p).unwrap_or(l)).trim();
    let wrap = |c: char| matches!(c, '"' | '\'' | '`' | '*' | '#' | '-') || c.is_whitespace();
    let title = line.trim_start_matches(wrap).trim_end_matches(|c: char| wrap(c) || matches!(c, '.' | ':' | ';'));
    let words = title.split_whitespace().count();
    let lower = title.to_lowercase();
    let chatty = ["here", "i ", "i'", "sure", "certainly", "based on", "the title"].iter().any(|p| lower.starts_with(p));
    ((2..=12).contains(&words) && title.chars().count() <= 80 && !chatty).then(|| title.to_string())
}

#[cfg(test)]
mod tests {
    use super::{clean_title, model_is_local, strip_summary_chatter};

    #[test]
    fn a_cloud_model_is_seen_by_its_name_and_by_what_ollama_says() {
        let tags = serde_json::json!({ "models": [
            { "name": "llama3.2:latest" }, { "name": "gpt-oss:120b-cloud", "remote_host": "https://ollama.com:443" },
            { "name": "glm-4.6:cloud" }, { "name": "mine:latest", "remote_model": "gpt-oss:120b", "remote_host": "https://ollama.com:443" },
        ] });
        assert_eq!(model_is_local(&tags, "llama3.2"), Some(true));
        assert_eq!(model_is_local(&tags, "llama3.2:latest"), Some(true));
        for cloud in ["gpt-oss:120b-cloud", "glm-4.6:cloud", "mine", "mine:latest"] {
            assert_eq!(model_is_local(&tags, cloud), Some(false), "{cloud}");
        }
        assert_eq!(model_is_local(&tags, "gemma3"), None);
        assert_eq!(model_is_local(&serde_json::json!({}), "llama3.2"), None);
    }

    #[test]
    fn a_title_answer_is_cleaned_or_refused() {
        assert_eq!(clean_title("Title: \"Q3 Pricing Review\".\n").as_deref(), Some("Q3 Pricing Review"));
        assert_eq!(clean_title("**Hiring Plan for Platform Team**").as_deref(), Some("Hiring Plan for Platform Team"));
        assert_eq!(clean_title("Here is a concise title for the meeting"), None);
        assert_eq!(clean_title("- The team reviewed the launch plan.").as_deref(), Some("The team reviewed the launch plan"));
        assert_eq!(clean_title("Akash"), None);
        assert_eq!(clean_title(""), None);
        assert_eq!(clean_title(&"word ".repeat(20)), None);
    }

    /// A file with every kind of part around the summary: frontmatter with an unknown key,
    /// a fenced heading in the transcript, and sections after it.
    fn file(summary: &str, eol: &str) -> String {
        let lf = format!(
            "---\ntitle: T\ntype: meeting\nx_unknown: 1\n---\n\n## Summary\n\n{summary}\n\n## Notes\n\n- keep me\n\n## Decisions\n\n- one\n\n## Transcript\n\n[SPEAKER_0 0:00] hi\n```\n## Plan\nHere is a summary\nLet me know if x\n```\n[SPEAKER_1 0:05] there\n"
        );
        if eol == "\n" { lf } else { lf.replace('\n', eol) }
    }

    /// Every byte outside the Summary section.
    fn outside(content: &str) -> (String, String) {
        let (fm, body) = minutes_core::markdown::split_frontmatter(content);
        let span = crate::library::section_spans(body).into_iter().find(|s| s.heading == "Summary").unwrap();
        (format!("{fm}{}", &body[..span.start]), body[span.end..].to_string())
    }

    #[test]
    fn a_lead_in_line_is_removed_and_nothing_else_changes() {
        for eol in ["\n", "\r\n"] {
            let before = file("Based on the transcript provided, here is a structured summary.\n\nThe team agreed to ship on Friday.", eol);
            let after = strip_summary_chatter(&before).expect("changed");
            assert_eq!(after, file("The team agreed to ship on Friday.", eol), "{eol:?}");
            assert_eq!(outside(&after), outside(&before));
            assert_eq!(crate::library::only_section_changed(&before, &after, "Summary", "x"), Ok(()));
        }
    }

    #[test]
    fn a_closing_offer_is_removed_and_nothing_else_changes() {
        for eol in ["\n", "\r\n"] {
            let before = file("The team agreed to ship on Friday.\n\n- Budget approved\n\nLet me know if you want more detail.", eol);
            let after = strip_summary_chatter(&before).expect("changed");
            assert_eq!(after, file("The team agreed to ship on Friday.\n\n- Budget approved", eol), "{eol:?}");
            assert_eq!(outside(&after), outside(&before));
        }
    }

    #[test]
    fn both_ends_go_together() {
        let before = file("**Here's a summary of the meeting:**\n\nShip on Friday.\nI can also list the action items.", "\n");
        assert_eq!(strip_summary_chatter(&before).unwrap(), file("Ship on Friday.", "\n"));
    }

    #[test]
    fn a_normal_summary_is_not_changed() {
        let before = file("The team agreed to ship on Friday.\n\nSure, the budget is fine. Notes went to the team.", "\n");
        assert_eq!(strip_summary_chatter(&before), None);
        // The opener alone is not enough: the line must name a summary.
        assert_eq!(strip_summary_chatter(&file("Here is the plan: ship on Friday.", "\n")), None);
        // A closing offer in the middle is part of the text.
        assert_eq!(strip_summary_chatter(&file("Ship on Friday.\n\nLet me know if you want more detail.\n\nThen test.", "\n")), None);
    }

    #[test]
    fn a_summary_of_only_a_lead_in_keeps_the_heading_and_the_spacing() {
        let before = file("Here is a summary of the meeting:", "\n");
        let after = strip_summary_chatter(&before).unwrap();
        assert_eq!(after, file("", "\n").replacen("## Summary\n\n\n\n## Notes", "## Summary\n\n\n## Notes", 1));
        assert_eq!(outside(&after), outside(&before));
    }

    #[test]
    fn a_file_with_no_summary_section_is_left_alone() {
        let no_summary = "---\ntitle: T\n---\n\n## Notes\n\nHere is a summary\n\n## Transcript\n\n[0:00] hi\n";
        assert_eq!(strip_summary_chatter(no_summary), None);
        // A second Summary heading (core's headings start a section even inside a fence)
        // is another part of the file. Only the first Summary section changes.
        let two = "---\ntitle: T\n---\n\n## Summary\n\nHere is a summary:\n\nShip.\n\n## Transcript\n\n```\n## Summary\nHere is a summary:\n```\n";
        let out = strip_summary_chatter(two).unwrap();
        assert_eq!(out, "---\ntitle: T\n---\n\n## Summary\n\nShip.\n\n## Transcript\n\n```\n## Summary\nHere is a summary:\n```\n");
    }

    #[test]
    fn an_open_code_fence_hides_the_last_line() {
        let before = file("Ship on Friday.\n```\nLet me know if x", "\n");
        assert_eq!(strip_summary_chatter(&before), None);
    }

    #[test]
    fn the_clean_up_does_not_write_when_nothing_changes() {
        let dir = std::env::temp_dir().join(format!("margin-summary-clean-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.md");
        std::fs::write(&path, file("The team agreed to ship on Friday.", "\n")).unwrap();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(super::clean_summary_locked(&path), Ok(false));
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);
        std::fs::write(&path, file("Here is a summary of the meeting:\n\nShip.", "\n")).unwrap();
        assert_eq!(super::clean_summary_locked(&path), Ok(true));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), file("Ship.", "\n"));
        std::fs::remove_dir_all(dir).ok();
    }
}
