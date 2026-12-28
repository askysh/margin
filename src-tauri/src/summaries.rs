//! Detects the optional summary backends: the user's own `claude` CLI, or a local Ollama.
//! Both are optional; with neither, meetings are saved with transcript and notes only.

use crate::library::{self, Loaded, OnClash, Saved};
use serde::Serialize;
use std::path::{Path, PathBuf};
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
        let _notes = lock_notes();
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
///
/// The same draft holds the notes while the view asks "Changed on disk. Reload?" (D211).
#[derive(serde::Serialize, serde::Deserialize)]
struct NotesDraft {
    path: String,
    notes: String,
    /// What the notes were typed on. None: they replace the notes of the file.
    #[serde(default)]
    loaded: Option<Loaded>,
}

/// How the view wants its notes saved.
#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum How {
    /// Into the file. When another app changed the notes too, only into the draft.
    Save,
    /// Only into the draft: the question shows.
    Hold,
    /// Into the file, beside the notes of another app. The view closes, so it cannot ask.
    Merge,
    /// *Keep mine*.
    Replace,
}

fn notes_draft_path(path: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    crate::paths::drafts_dir().join(format!("summary-{:016x}.json", h.finish()))
}

/// Saves the notes of `path`: into the draft while its summary is written or a question shows,
/// else into the file.
pub fn save_notes(path: &str, notes: &str, how: How, loaded: Option<Loaded>) -> Result<Saved, String> {
    let _notes = lock_notes();
    let draft = notes_draft_path(path);
    let loaded = loaded.filter(|_| how != How::Replace);
    if is_running(path) || how == How::Hold {
        write_draft(&draft, path, notes, how, loaded)?;
        return Ok(Saved::Saved);
    }
    let on_clash = if how == How::Merge { OnClash::KeepBoth } else { OnClash::Ask };
    let saved = library::save_notes(Path::new(path), notes, loaded.as_ref(), on_clash)?;
    if saved == Saved::Ask {
        write_draft(&draft, path, notes, how, loaded)?;
    } else {
        let _ = std::fs::remove_file(&draft);
    }
    if how == How::Merge && saved == Saved::Reload {
        // The view that saved is closed. The meeting can be open again in a new one.
        crate::fswatch::announce_outside_change(Path::new(path));
    }
    Ok(saved)
}

/// The notes of the file did not change with an earlier draft, so what that one was typed on
/// still counts.
fn write_draft(file: &Path, path: &str, notes: &str, how: How, loaded: Option<Loaded>) -> Result<(), String> {
    let loaded = match read_draft(file).filter(|_| how != How::Replace) {
        Some(earlier) => earlier.loaded,
        None => loaded,
    };
    let json = serde_json::to_vec(&NotesDraft { path: path.to_string(), notes: notes.to_string(), loaded }).map_err(|e| e.to_string())?;
    crate::fsutil::write_atomic(file, &json, Some(0o600)).map_err(|e| e.to_string())
}

fn read_draft(file: &Path) -> Option<NotesDraft> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// *Reload*, or the meeting is in the Trash: the typed notes go.
pub fn drop_notes_draft(path: &str) {
    let _notes = lock_notes();
    let _ = std::fs::remove_file(notes_draft_path(path));
}

/// No notes are saved while the caller holds this.
pub fn lock_notes() -> std::sync::MutexGuard<'static, ()> {
    NOTES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The draft of a meeting that moved keeps its meeting.
pub fn notes_draft_moved(_held: &std::sync::MutexGuard<'static, ()>, from: &Path, to: &Path) {
    let to = &to.display().to_string();
    let old = notes_draft_path(&from.display().to_string());
    let Some(draft) = read_draft(&old) else { return };
    match write_draft(&notes_draft_path(to), to, &draft.notes, How::Replace, draft.loaded) {
        Ok(()) => {
            let _ = std::fs::remove_file(old);
        }
        Err(error) => tracing::warn!(%error, "typed notes wait under the old place of their meeting"),
    }
}

/// The notes typed during the summary of `path`, while they wait in the draft.
pub fn notes_draft(path: &str) -> Option<String> {
    read_draft(&notes_draft_path(path)).map(|d| d.notes)
}

/// What the draft of `path` was typed on, while it waits for an answer and not for a summary.
pub fn typed_on(path: &str) -> Option<Loaded> {
    if is_running(path) {
        return None;
    }
    read_draft(&notes_draft_path(path)).and_then(|d| d.loaded)
}

fn apply_notes_draft(draft: &std::path::Path) {
    let Ok(bytes) = std::fs::read(draft) else { return };
    let Ok(d) = serde_json::from_slice::<NotesDraft>(&bytes) else {
        let _ = std::fs::remove_file(draft);
        return;
    };
    let path = &crate::moves::follow(std::path::Path::new(&d.path));
    if !path.exists() {
        // The meetings folder can be on a disk that is not connected, or another program renamed
        // the meeting. A delete in Margin takes the draft too.
        tracing::info!("the meeting of a notes draft is not there; the draft stays");
        return;
    }
    match library::merge_notes(path, &d.notes, d.loaded.as_ref()) {
        Ok(()) => {
            let _ = std::fs::remove_file(draft);
        }
        Err(error) => tracing::warn!(%error, "could not put the notes typed during a summary in the file"),
    }
}

/// Notes of `path` that wait in a draft and whose run is over go into the file now.
pub fn settle_notes_draft(path: &str) {
    let _notes = lock_notes();
    if !is_running(path) {
        apply_notes_draft(&notes_draft_path(path));
    }
}

/// At launch: notes typed during a summary that a Quit ended go into their files.
pub fn recover_notes_drafts() {
    let _notes = lock_notes();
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
/// names it too (D59). `first_step` ends with this step, also when there is no summary.
pub fn summarize_in_background(path: String, untitled: bool, first_step: crate::aftermeeting::FirstStep) {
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
    crate::summary_queue::expect_summary(std::path::Path::new(&path));
    std::thread::Builder::new()
        .name("margin-summary".into())
        .spawn(move || {
            let fallback = untitled.then(|| file_title(std::path::Path::new(&path))).flatten();
            let mut result = summarize_or_ingest(
                || crate::commands::ops::summarize_meeting_with(path.clone(), true, fallback),
                || is_running(&path),
                || ingest_without_summary(std::path::Path::new(&path)),
            );
            // The meeting can move while the summary is written.
            let path = crate::moves::follow(std::path::Path::new(&path)).display().to_string();
            if let Err(error) = &result {
                let gone = !std::path::Path::new(&path).exists();
                if gone {
                    // The user deleted it, and the Trash cleaned the log before this line. So
                    // the line has no name, and there is nothing to tell.
                    tracing::info!("no summary: the meeting is gone");
                } else {
                    tracing::warn!(%error, path, "summary after processing failed");
                }
                if gone || no_claude(&path) {
                    result = Ok(());
                } else {
                    crate::summary_queue::note_failure(&path, error);
                }
            }
            if result.is_ok() {
                crate::summary_queue::no_more_tries(std::path::Path::new(&path));
            }
            crate::events::emit(
                "summary-status",
                serde_json::json!({ "path": path, "running": false, "error": result.err() }),
            );
            crate::events::refresh_tray();
            drop(first_step);
        })
        .expect("spawn summary");
}

pub const ALREADY_WRITING: &str = "Margin is already writing this meeting's summary.";

/// The first summary of a new meeting also puts it in the knowledge wiki. When it fails, the
/// meeting goes in without a summary: the worker left the wiki to this step (D70). When a
/// Summarize click got there first, that run does not touch the wiki, so this waits for it
/// and then puts the meeting in with whatever summary it wrote.
fn summarize_or_ingest(
    summarize: impl FnOnce() -> Result<(), String>,
    still_writing: impl Fn() -> bool,
    ingest: impl FnOnce(),
) -> Result<(), String> {
    let result = summarize();
    match &result {
        Err(error) if error == ALREADY_WRITING => {
            let waited_until = std::time::Instant::now() + Duration::from_secs(30 * 60);
            while still_writing() && std::time::Instant::now() < waited_until {
                std::thread::sleep(Duration::from_millis(500));
            }
            ingest();
            Ok(())
        }
        Err(_) => {
            ingest();
            result
        }
        Ok(()) => result,
    }
}

/// With a summary engine set, the worker leaves the knowledge wiki to the app's summary step,
/// so a meeting gets one wiki log entry, not two (D70).
pub fn wiki_waits_for_summary(cfg: &minutes_core::config::Config) -> bool {
    cfg.summarization.engine != "none"
}

/// Folders keep the wiki off, as in the worker: it can run an agent, and the wiki is read
/// outside the folder's account (D107, D221). Keep the answer while the wiki is read or
/// written, so the first folder and the first Hide wait for it.
pub fn wiki_open(cfg: &minutes_core::config::Config) -> Option<crate::claude_job::BeforeWall> {
    crate::claude_job::before_wall().filter(|_| cfg.knowledge.enabled)
}

/// Puts a meeting whose first summary was not written by this step (it failed, a Summarize
/// click wrote it, or the meeting has no speech) in the knowledge wiki from the file as it is
/// now, with or without a summary, as the worker does when summaries are off. Does nothing
/// when the worker already did it.
pub fn ingest_without_summary(path: &std::path::Path) {
    let cfg = crate::corecfg::load();
    if !wiki_waits_for_summary(&cfg) {
        return;
    }
    let Some(_open) = wiki_open(&cfg) else { return };
    let report = minutes_core::derived::refresh_derived_views(path, &cfg, &minutes_core::derived::RefreshOptions { ingest_knowledge: true });
    for warning in report.warnings {
        tracing::warn!(%warning, "knowledge wiki update without a summary");
    }
}

fn file_title(path: &std::path::Path) -> Option<String> {
    let content = crate::fsutil::read_meeting(path).ok()?;
    let (fm, _) = minutes_core::markdown::split_frontmatter(&content);
    serde_yaml::from_str::<minutes_core::markdown::Frontmatter>(fm).ok().map(|f| f.title)
}

/// The words of a text, lowercase, without punctuation.
fn title_words(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
}

/// Only the automatic first summary of a newly finished meeting renames it, and only when
/// its title is the machine's (D92). A Summarize click never renames.
fn wants_new_title(after_processing: bool, fm: &minutes_core::markdown::Frontmatter, body: &str, fallback: Option<&str>) -> bool {
    after_processing && is_auto_title(fm, body, fallback)
}

/// The title came from the machine and nobody has changed it (D92). Margin does not record
/// renames, so this reads the file:
/// - the title is the fallback that Stop left (`fallback`, set for a meeting started with no
///   title).
/// - it is core's cut title that ends with "...", which no one types.
/// - it is two or more words that are the opening words of the transcript, as core titles an
///   untitled meeting.
/// A calendar meeting keeps its event title, and a one-word title is never taken for the
/// machine's, since "Standup" can be what the user typed.
fn is_auto_title(fm: &minutes_core::markdown::Frontmatter, body: &str, fallback: Option<&str>) -> bool {
    if fallback == Some(fm.title.as_str()) {
        return true;
    }
    if fm.calendar_event.is_some() {
        return false;
    }
    if crate::library::is_core_cut_title(&fm.title) {
        return true;
    }
    let title = title_words(&fm.title);
    if title.len() < 2 {
        return false;
    }
    let opening: Vec<String> = crate::library::parse_transcript(body).iter().take(3).flat_map(|t| title_words(&t.text)).take(40).collect();
    (0..=3).any(|skip| opening.get(skip..).is_some_and(|rest| rest.starts_with(&title)))
}

/// Names a meeting whose title is the machine's from its new summary, with core's title
/// prompt (D59, D92). The worker runs with summaries off (D40), so core's own title step had
/// no summary and kept its fallback, such as the first words of the transcript. Only the
/// frontmatter title changes. The file keeps its name, so links and the job record still find
/// it, as with a title typed in the meeting view. A title changed while the model ran is kept.
pub fn title_from_summary(path: &std::path::Path, after_processing: bool, fallback: Option<&str>) {
    let Ok(content) = crate::fsutil::read_meeting(path) else { return };
    let (fm_text, body) = minutes_core::markdown::split_frontmatter(&content);
    let Ok(fm) = serde_yaml::from_str::<minutes_core::markdown::Frontmatter>(fm_text) else { return };
    if !wants_new_title(after_processing, &fm, body, fallback) {
        return;
    }
    let refined = title_as_account(path).map(|title| title.map(|title| (fm.title, title)));
    let path = &crate::moves::follow(path);
    match refined {
        Ok(Some((before, title))) => {
            // The user may have renamed it while the model ran.
            if file_title(path).as_deref() != Some(before.as_str()) {
                return;
            }
            match crate::library::set_title(path, &title) {
                // The run's last summary-status event, after this, makes the view read it.
                Ok(()) => tracing::info!("named a meeting from its summary"),
                Err(error) => tracing::warn!(%error, "could not set the title from the summary"),
            }
        }
        Ok(None) => tracing::info!("no new title from the summary; the meeting keeps its title"),
        Err(error) => tracing::warn!(%error, "title from the summary failed"),
    }
}

/// Ask for the title as the account of the meeting's folder at this moment (D107).
fn title_as_account(path: &std::path::Path) -> Result<Option<String>, String> {
    use crate::wall::{self, Engine, Refusal};
    let cfg = crate::corecfg::load();
    let engine = wall::engine(&cfg).map_err(Refusal::message)?;
    loop {
        let gate = crate::moves::gate();
        let path = crate::moves::follow(path);
        let grant = match engine {
            Engine::Claude => Some(wall::for_meeting(&path).map_err(Refusal::message)?).filter(|g| !g.is_open()),
            Engine::Ollama => wall::check_ollama(&cfg, &path).map(|()| None).map_err(Refusal::message)?,
            _ => wall::check_restricted(&path).map(|()| None).map_err(Refusal::message)?,
        };
        let registered = crate::claude_job::register(&path);
        let _open = crate::claude_job::before_wall();
        drop(gate);
        match crate::claude_job::run(&registered, grant.as_ref(), &path, crate::claude_job::Kind::Title) {
            crate::claude_job::Outcome::Done { title, .. } => return Ok(title),
            crate::claude_job::Outcome::Failed(error) => return Err(error),
            crate::claude_job::Outcome::Interrupted => {}
        }
    }
}

/// Core's title prompt over the summary in the file. It runs in a process of its own
/// (claude_job.rs).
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
    let mut cfg = cfg.clone();
    let _forwarder = crate::ollama_proxy::route_ollama(&mut cfg);
    // The title is in the language the transcript was written in (D83).
    let fallback = minutes_core::transcribe::ModelFallback::recorded_in(&fm.processing_warnings);
    let cfg = minutes_core::summarize::config_for_transcript(&cfg, fallback.as_ref());
    let answer = minutes_core::summarize::refine_title(&text, &summary, &fm.entities, &cfg).map_err(|e| e.to_string())?;
    Ok(clean_title(&answer.title))
}

/// Core's rewrite of the summary, with the instructions from Settings. It runs in a process of
/// its own (claude_job.rs).
pub fn resummarize(path: &std::path::Path, cfg: &minutes_core::config::Config) -> Result<minutes_core::resummarize::ResummarizeReport, minutes_core::error::ResummarizeError> {
    use minutes_core::error::ResummarizeError::SummarizeFailed;
    let mut cfg = cfg.clone();
    let forwarder = crate::ollama_proxy::route_ollama(&mut cfg);
    let report = minutes_core::resummarize::resummarize_meeting(
        path,
        &cfg,
        &minutes_core::resummarize::ResummarizeOptions { apply: true, template_override: crate::extras::summary_template_slug(), refresh: Default::default() },
    );
    // Core gives `provider_error` for each failure of Ollama. The forwarder knows which one.
    report.map_err(|error| match (error, forwarder.and_then(|f| f.failure())) {
        (SummarizeFailed { engine, reason }, Some(failure)) if reason == "provider_error" => SummarizeFailed { engine, reason: failure },
        (error, _) => error,
    })
}

/// What the user reads when Ollama wrote no summary. Only a timeout is about the time limit and
/// a slow model.
pub fn ollama_failure(error: &str, minutes: u64, thinking: bool) -> String {
    // The status of the forwarder. An error of Ollama itself can hold "timed out" too, for example
    // when the model does not start.
    if !error.contains("HTTP 504") {
        return format!("Ollama couldn't write the summary. Check that Ollama works, then try again. ({error})");
    }
    // With the switch on, the model already answers without thinking first.
    let next = if thinking { "Turn on \u{201c}Answer without thinking first\u{201d} in Settings \u{2192} Summaries, or try" } else { "Try" };
    format!(
        "Ollama didn't finish the summary. Margin waits up to {minutes} minutes for each part of the meeting, and local models that think before answering (such as qwen3) are often slower than that. {next} llama3.2 or gemma3, or Claude. ({error})"
    )
}

/// Core wrote a summary in the file at `path` since it held `before`: core's own `last_run`
/// changed. An edit by another app does not change it.
pub fn core_wrote_summary(path: &Path, before: &str) -> bool {
    let last_run = |content: &str| {
        let (fm, _) = minutes_core::markdown::split_frontmatter(content);
        serde_yaml::from_str::<serde_yaml::Value>(fm).ok()?.get("summarization")?.get("last_run").cloned()
    };
    let now = crate::fsutil::read_meeting(path).ok().and_then(|now| last_run(&now));
    now.is_some() && now != last_run(before)
}

/// After core wrote a summary over the file that held `before`: the frontmatter keys that core
/// does not know go back, and the model's lead-in and closing offer go (D94). The caller holds
/// the file's lock.
pub fn settle_written_summary(path: &Path, before: &str) {
    if let Err(error) = crate::frontmatter::restore_unknown_keys(path, before) {
        tracing::warn!(%error, "frontmatter keys that core does not know were not put back");
    }
    match clean_summary_locked(path) {
        Ok(true) => tracing::info!("removed chatter from the summary"),
        Ok(false) => {}
        Err(error) => tracing::warn!(%error, "could not clean the summary"),
    }
    // Core wrote the file itself, so the folder watcher must not take it for another app's
    // change (D211). The summary event reloads the view.
    crate::fswatch::note_written_file(path);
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
    let title = line.trim_start_matches(wrap).trim_end_matches(|c: char| wrap(c) || matches!(c, '.' | '…' | ':' | ';'));
    let words = title.split_whitespace().count();
    let lower = title.to_lowercase();
    let chatty = ["here", "i ", "i'", "sure", "certainly", "based on", "the title"].iter().any(|p| lower.starts_with(p));
    ((2..=12).contains(&words) && title.chars().count() <= 80 && !chatty).then(|| title.to_string())
}

/// Node.js for Margin Desk. An app opened from Finder gets a short PATH, and Homebrew's
/// versioned `node@22` or nvm is often added only in `~/.zshrc`, which a login shell does
/// not read. So look on PATH, then in the usual install places, newest version first, then
/// ask an interactive login shell as the last resort.
pub fn find_node(home: &std::path::Path) -> Option<PathBuf> {
    if let Ok(found) = which::which("node") {
        return Some(found);
    }
    let mut candidates: Vec<PathBuf> = vec![PathBuf::from("/opt/homebrew/bin/node"), PathBuf::from("/usr/local/bin/node")];
    for root in [PathBuf::from("/opt/homebrew/opt"), PathBuf::from("/usr/local/opt"), home.join(".nvm/versions/node")] {
        let mut versions: Vec<PathBuf> = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("node") || n.starts_with('v')))
            .collect();
        versions.sort_by_key(|p| std::cmp::Reverse(node_version(p)));
        candidates.extend(versions.into_iter().map(|p| p.join("bin/node")));
    }
    if let Some(found) = candidates.into_iter().find(|p| is_executable(p)) {
        return Some(found);
    }
    let out = std::process::Command::new("/bin/zsh").args(["-lic", "command -v node"]).stdin(std::process::Stdio::null()).output().ok()?;
    let path = PathBuf::from(String::from_utf8(out.stdout).ok()?.lines().map(str::trim).rfind(|l| l.starts_with('/'))?);
    is_executable(&path).then_some(path)
}

/// The major version in a folder name such as `node@22` or `v20.11.0`, or 0 when there is none.
fn node_version(dir: &std::path::Path) -> u32 {
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.trim_start_matches("node").trim_start_matches(['@', 'v']).split('.').next().and_then(|n| n.parse().ok()).unwrap_or(0)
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
    fn node_versions_sort_newest_first() {
        assert_eq!(super::node_version(std::path::Path::new("/opt/homebrew/opt/node@22")), 22);
        assert_eq!(super::node_version(std::path::Path::new("/x/.nvm/versions/node/v20.11.0")), 20);
        assert_eq!(super::node_version(std::path::Path::new("/opt/homebrew/opt/node")), 0);
    }

    fn fm(title: &str, calendar: bool) -> minutes_core::markdown::Frontmatter {
        let cal = if calendar { "calendar_event: Standup 10:00\n" } else { "" };
        serde_yaml::from_str(&format!("title: \"{title}\"\ntype: meeting\ndate: 2026-11-26\nduration: 1m\n{cal}")).unwrap()
    }

    const BODY: &str = "\n## Transcript\n\n[SPEAKER_1 0:00] I have kept people in love, I am giving you a split in cash.\n[SPEAKER_1 0:09] And then we go.\n";

    #[test]
    fn a_title_made_from_the_opening_words_is_the_machines() {
        assert!(super::is_auto_title(&fm("I Have Kept People in Love", false), BODY, None));
        assert!(super::is_auto_title(&fm("Have Kept People", false), BODY, None));
        assert!(super::is_auto_title(&fm("Stop Here", false), BODY, Some("Stop Here")));
        assert!(super::is_auto_title(&fm("I Have Kept People in Love, I Am Giving You a Split in Ca...", false), "", None));
    }

    #[test]
    fn a_title_the_user_may_have_typed_or_the_calendar_gave_is_not_replaced() {
        assert!(!super::is_auto_title(&fm("Q3 Pricing Review", false), BODY, None));
        assert!(!super::is_auto_title(&fm("I", false), BODY, None));
        assert!(!super::is_auto_title(&fm("I Have Kept People in Love", true), BODY, None), "the calendar event's title wins");
        assert!(!super::is_auto_title(&fm("Wait for it...", false), BODY, None));
    }

    #[test]
    fn a_summarize_click_never_renames_the_meeting() {
        let typed = fm("I Have Kept People in Love", false);
        assert!(!super::wants_new_title(false, &typed, BODY, None), "a title typed as the opening words stays");
        assert!(!super::wants_new_title(false, &fm("Stop Here", false), BODY, Some("Stop Here")));
        assert!(super::wants_new_title(true, &typed, BODY, None), "the first summary after processing names it");
    }

    #[test]
    fn a_title_answer_never_ends_in_dots() {
        assert_eq!(clean_title("Warranty Flow for Pump Returns...").as_deref(), Some("Warranty Flow for Pump Returns"));
        assert_eq!(clean_title("Warranty Flow for Pump Returns…").as_deref(), Some("Warranty Flow for Pump Returns"));
    }

    #[test]
    fn a_failed_first_summary_still_reaches_the_wiki() {
        let ingested = std::cell::Cell::new(0);
        let failed = super::summarize_or_ingest(|| Err("Ollama isn't running.".into()), || false, || ingested.set(ingested.get() + 1));
        assert!(failed.is_err());
        assert_eq!(ingested.get(), 1, "the meeting goes in without a summary");
        assert!(super::summarize_or_ingest(|| Ok(()), || false, || ingested.set(ingested.get() + 1)).is_ok());
        assert_eq!(ingested.get(), 1, "a summary that ran did the ingest itself");
        let polls = std::cell::Cell::new(0);
        let busy = super::summarize_or_ingest(
            || Err(super::ALREADY_WRITING.into()),
            || {
                polls.set(polls.get() + 1);
                polls.get() < 3
            },
            || ingested.set(ingested.get() + 1),
        );
        assert!(busy.is_ok(), "a Summarize click in progress is not a failure");
        assert_eq!(polls.get(), 3, "waits for the click's summary to finish");
        assert_eq!(ingested.get(), 2, "then ingests once, with that summary");

        let mut cfg = minutes_core::config::Config::default();
        cfg.summarization.engine = "ollama".into();
        assert!(super::wiki_waits_for_summary(&cfg));
        cfg.summarization.engine = "none".into();
        assert!(!super::wiki_waits_for_summary(&cfg), "the worker ingests when summaries are off");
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

    /// A recording or a move can stop a run just after core wrote the file. The keys of Margin
    /// and Obsidian must still go back, and an edit by another app must stay.
    #[test]
    fn a_summary_that_core_wrote_is_finished_also_when_the_run_was_stopped() {
        let dir = std::env::temp_dir().join(format!("margin-stopped-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.md");
        let before = "---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\nduration: 5m\nlocal_screens: m.screens\n---\n\n## Transcript\n\n[A 0:00] hi\n";
        std::fs::write(&path, before.replace("local_screens: m.screens\n", "")).unwrap();
        assert!(!super::core_wrote_summary(&path, before), "another app took the key out");
        let after = "---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\nduration: 5m\nsummarization:\n  status: success\n  last_run: 2026-06-30T12:00:00-07:00\n---\n\n## Summary\n\nHere is a summary of the meeting:\n\nShip.\n\n## Transcript\n\n[A 0:00] hi\n";
        std::fs::write(&path, after).unwrap();
        assert!(super::core_wrote_summary(&path, before));
        super::settle_written_summary(&path, before);
        let settled = std::fs::read_to_string(&path).unwrap();
        assert!(settled.contains("local_screens: m.screens\n") && settled.contains("## Summary\n\nShip.\n"), "{settled}");
        assert!(!super::core_wrote_summary(&path, &settled));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_timeout_of_ollama_talks_about_the_time_limit() {
        let slow = super::ollama_failure("HTTP 504: timeout: global", 10, false);
        assert!(slow.contains("10 minutes") && slow.contains("Try llama3.2"), "{slow}");
        assert!(super::ollama_failure("HTTP 504: timeout: global", 10, true).contains("Turn on"));
        let broken = super::ollama_failure("HTTP 500: out of memory", 10, false);
        assert!(!broken.contains("minutes") && broken.contains("HTTP 500: out of memory"), "{broken}");
        let not_started = super::ollama_failure("HTTP 500: timed out waiting for llama runner to start", 10, false);
        assert!(!not_started.contains("minutes"), "{not_started}");
    }
}
