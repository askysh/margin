//! Post-recording processing (transcribe, diarize, summarize, write the Markdown). It runs in
//! a child process, as in both upstream frontends: whisper and ONNX get their own address
//! space, and processing keeps going if the window is closed.

use crate::appname::APP_NAME;
use crate::recorder::LiveLine;
use crate::summaries::How;
use crate::{corecfg, events, library, paths};
use minutes_core::jobs::{self, JobState};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

pub const WORKER_FLAG: &str = "--process-queue-worker";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct JobView {
    pub id: String,
    pub title: Option<String>,
    pub state: JobState,
    pub stage: Option<String>,
    pub output_path: Option<String>,
    pub created_at: String,
    pub error: Option<String>,
    /// True when the user dismissed the notice of this failed job (core's
    /// `notice_dismissed_at`). The job stays in the list and can still be retried.
    pub dismissed: bool,
    /// Notes typed during the recording, until they're added to the meeting file.
    pub draft: Option<String>,
    /// When the recording started and stopped, and when processing ended (D58).
    #[serde(flatten)]
    pub times: JobTimes,
    /// Set for a recording that the user added (added.rs), not for one that Margin made.
    pub added: Option<AddedView>,
    /// The folder that the meeting goes to, when Margin knows it before the job ends: an id,
    /// "hidden", or "" for Not sorted (`placement::known`).
    pub folder: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AddedView {
    /// The file name of the source. It stands in for the title until there is one.
    pub name: String,
    pub note: bool,
}

/// The times in core's job record that Margin shows (D58). RFC 3339, or None when the
/// record does not have them.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct JobTimes {
    pub recording_started_at: Option<String>,
    pub recording_finished_at: Option<String>,
    /// When the job ended. Set only for a job that produced a meeting (Complete or
    /// NeedsReview), so it never shows the time a job failed.
    pub ready_at: Option<String>,
}

impl JobTimes {
    fn of(job: &jobs::ProcessingJob) -> Self {
        let produced = matches!(job.state, JobState::Complete | JobState::NeedsReview);
        JobTimes {
            recording_started_at: job.recording_started_at.map(|t| t.to_rfc3339()),
            recording_finished_at: job.recording_finished_at.map(|t| t.to_rfc3339()),
            ready_at: job.finished_at.filter(|_| produced).map(|t| t.to_rfc3339()),
        }
    }
}

/// Log a panic through tracing, then run the hook that was there. Without it, a panic in the
/// worker goes only to stderr, and the worker's log of tracing has no sign of it.
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(panic = %info, "processing worker panicked");
        default(info);
    }));
}

pub fn run_worker_mode() -> i32 {
    install_panic_hook();
    // When this worker is killed, what core started for it ends too (D136).
    #[cfg(windows)]
    if let Err(error) = crate::win::take_children_along() {
        tracing::warn!(%error, "the worker does not hold its children");
    }
    let cfg = worker_config(corecfg::load());
    // The first folder and the first Hide do not wait for this worker (D133).
    let _safe = crate::claude_job::safe_worker(&cfg);
    // Held until the queue is empty and the worker returns. A refused request does not stop
    // the transcript (D97).
    let _awake = crate::power::KeepAwake::new("Margin is transcribing a meeting");
    let facts = crate::jobfacts::Worker::start(Some(cfg.transcription.model.clone()), Some(cfg.transcription.engine.clone()));
    // The jobs this worker ran: the ids that core reported, each one once.
    let mut ran: std::collections::HashSet<String> = std::collections::HashSet::new();
    // The transcription model, while core may have it in memory (modellock.rs).
    let mut model = None;
    let state = paths::state_dir();
    let (folder, gone) = (cfg.output_dir.clone(), crate::homenotes::is_gone(&cfg.output_dir));
    let code = match jobs::process_pending_jobs(&cfg, |job| {
        tracing::info!(id = %job.id, state = ?job.state, "job update");
        ran.insert(job.id.clone());
        facts.update(job);
        follow_model(&mut model, job.state, &state);
        if let Err(error) = crate::nooverwrite::guard(job) {
            stop_before_overwriting(job, &error);
        }
        if job.state == JobState::Diarizing {
            hold_for_tests();
        }
    }) {
        Ok(()) => 0,
        Err(error) => {
            tracing::error!(%error, "processing worker failed");
            1
        }
    };
    drop(model);
    if gone && folder.is_dir() {
        crate::homenotes::made_again(&folder);
    }
    facts.finish();
    // The one line that says the worker ended on its own. A worker that has no such line
    // was killed, or crashed.
    tracing::info!(exit_code = code, jobs = ran.len(), "processing worker finished");
    code
}

/// Takes the transcription model before core loads it, and gives it back after (D114). Core
/// calls the worker when a job starts to transcribe, before it loads the model, and again
/// when the transcript is done or the job failed. Core's model is out of memory by then. So
/// the worker may wait here while the app finishes its last piece, and never holds a second
/// copy of the model.
fn follow_model(hold: &mut Option<crate::modellock::Hold>, state: JobState, dir: &Path) {
    if state != JobState::Transcribing {
        *hold = None;
    } else if hold.is_none() {
        let asked = std::time::Instant::now();
        *hold = Some(crate::modellock::acquire_worker(dir));
        let waited = asked.elapsed().as_secs_f64();
        if waited >= 0.1 {
            tracing::info!(waited, "waited for the app to release the model");
        }
    }
}

/// The config of the worker.
///
/// The meeting opens as soon as the transcript and speakers are done; Margin writes the
/// summary afterwards, in the app (DECISIONS.md D40). A long meeting no longer waits minutes
/// for its summary before you can read it.
///
/// With the engine "none", core still runs the agent CLI for one thing: it sends the first
/// 3000 characters of the transcript and the attendees to `claude`, to match speakers to
/// names (`run_speaker_mapping_via_agent`). In the worker the meeting has no folder yet, so
/// with folders no account may see it (D107). Without folders, this stays only for a user who
/// chose Claude for summaries: "No summaries" and Ollama promise that nothing goes to Claude.
///
/// Every caller of core's queue uses this, also the developer CLI.
pub fn worker_config(cfg: minutes_core::config::Config) -> minutes_core::config::Config {
    let folders = crate::folders::load().started;
    let mut cfg = worker_config_with(cfg, folders);
    // Claude, only while there is no folder: the script stops at the first one (claude_job.rs).
    if let Some(script) = crate::claude_job::script_in_worker().filter(|_| cfg.summarization.agent_command != no_claude()) {
        cfg.summarization.agent_command = script.display().to_string();
    }
    cfg
}

/// A full path that does not exist: core looks for nothing else, and the start fails.
pub fn no_claude() -> String {
    paths::state_dir().join("no-claude-here").join("none").display().to_string()
}

fn worker_config_with(mut cfg: minutes_core::config::Config, folders: bool) -> minutes_core::config::Config {
    // The meeting opens as soon as the transcript and speakers are done; Margin writes the
    // summary afterwards, in the app (DECISIONS.md D40). The wiki takes decisions and action
    // items from the summary, so the worker leaves it alone while a summary is coming
    // (summaries.rs ingests then, D70).
    if crate::summaries::wiki_waits_for_summary(&cfg) {
        cfg.knowledge.enabled = false;
    }
    if folders || cfg.summarization.engine != "agent" {
        cfg.summarization.agent_command = no_claude();
    }
    cfg.summarization.engine = "none".into();
    // The app runs it when the notes, the clean-up and the summary are in the file
    // (aftermeeting.rs, D224).
    cfg.hooks.post_record = None;
    if folders {
        // Core's knowledge base can run an agent. At that moment the meeting is in no folder.
        cfg.knowledge.enabled = false;
    }
    cfg
}

/// Core would write over a file of the user now, and it asks nobody. The one way to stop it is
/// to end this process. The job is a failed one with its audio, and Retry tries again. The
/// job watcher starts another worker for the jobs that wait.
fn stop_before_overwriting(job: &jobs::ProcessingJob, error: &std::io::Error) -> ! {
    tracing::error!(%error, id = %job.id, "a file with the name of this meeting cannot be moved");
    let _ = jobs::update_job_state(&job.id, |j| {
        (j.state, j.stage, j.owner_pid) = (JobState::Failed, JobState::Failed.default_stage(), None);
        j.finished_at = Some(chrono::Local::now());
        j.error = Some(format!("A file with the name of this meeting is there already, and {APP_NAME} cannot move it or copy it: {error}"));
    });
    std::process::exit(1)
}

pub fn spawn_worker() {
    mark_new();
    if jobs::worker_active() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let log_dir = paths::state_dir().join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    // The worker's tracing goes to `margin.log`. This file gets only what the worker writes to
    // stdout and stderr, which is nothing on a good run. A native crash prints here, and so
    // does the default panic message when the log is not open. It is empty most of the time
    // on purpose.
    let log = crate::logs::open_private(&log_dir.join("margin-worker.log"));
    let mut cmd = std::process::Command::new(exe);
    // The state directory, where core finds the summary-instructions template.
    cmd.arg(WORKER_FLAG).current_dir(paths::state_dir()).stdin(std::process::Stdio::null());
    crate::claude_job::order_for_worker(&mut cmd);
    match start_to_outlive_margin(&mut cmd, log.ok()) {
        Ok(_) => tracing::info!("processing worker started"),
        Err(error) => tracing::error!(%error, "could not start processing worker"),
    }
}

/// Start Margin's own program as a process that goes on when Margin closes.
pub fn start_to_outlive_margin(cmd: &mut std::process::Command, log: Option<std::fs::File>) -> std::io::Result<()> {
    #[cfg(windows)]
    return crate::win::start_worker(cmd, log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if let Some(log) = log {
            if let Ok(clone) = log.try_clone() {
                cmd.stdout(clone);
            }
            cmd.stderr(log);
        }
        cmd.process_group(0);
        minutes_core::spawn_reaped(cmd).map(|_| ())
    }
}

/// Debug builds only: while `$MARGIN_HOME/e2e-hold-speakers` exists, the worker waits at
/// "separating speakers" (at most two minutes). The e2e run uses it to look at a meeting
/// that is open while core still processes it. Release builds ignore it.
fn hold_for_tests() {
    if !cfg!(debug_assertions) {
        return;
    }
    let marker = paths::app_root().join("e2e-hold-speakers");
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while marker.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// What Margin keeps in the drafts folder for a job, by the end of the file name.
const LEFT: [&str; 10] = [".md", ".live.json", ".title", ".untitled", ".folder", ".event", ".lost.json", ".restricted", crate::capturelog::LOG, NEW];

/// The job is not over for Margin: its meeting has no summary and no notice yet. The mark is
/// there from the queue until `finish` is done, so a job that ends while Margin is closed is
/// finished at the next start (D132).
const NEW: &str = ".new";

/// Every job in the queue gets its mark. All the ways into the queue start the worker.
fn mark_new() {
    for job in jobs::active_jobs() {
        let mark = paths::drafts_dir().join(format!("{}{NEW}", job.id));
        if !mark.exists() {
            let _ = std::fs::write(mark, b"");
        }
    }
}

/// The jobs that have something in the drafts folder, with the ends of those names.
fn left_behind(drafts: &Path) -> HashMap<String, Vec<&'static str>> {
    let mut out: HashMap<String, Vec<&'static str>> = HashMap::new();
    for entry in std::fs::read_dir(drafts).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        if let Some((id, end)) = LEFT.iter().find_map(|end| Some((name.strip_suffix(end)?, *end))).filter(|(id, _)| *id != "current") {
            out.entry(id.to_string()).or_default().push(end);
        }
    }
    out.values_mut().for_each(|ends| ends.sort_unstable());
    out
}

fn notes_draft_path(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.md"))
}

fn live_draft_path(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.live.json"))
}

/// Present while a job's meeting had no title at Stop (D59).
fn untitled_marker(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.untitled"))
}

/// The meeting of this job had no title at Stop. When it is ready, its summary names it.
pub fn mark_untitled(job_id: &str) {
    let _ = std::fs::write(untitled_marker(job_id), b"");
}

/// Present from the queue until Margin has cleaned the finished transcript (D90). The worker
/// can finish while Margin is closed (Quit Anyway, D55), so "just finished" cannot be read
/// from the poll. A meeting from before has no marker, so it is never cleaned at a launch.
fn clean_marker(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.clean"))
}

/// A job was queued or retried: clean its transcript once, when it is ready.
pub fn mark_for_cleaning(job_id: &str) {
    let _ = std::fs::write(clean_marker(job_id), b"");
}

/// Holds the title that the user typed or changed after the first rolling piece started,
/// until the meeting is ready (D96). The job is queued with the title from that moment,
/// because that title makes the decode hints of the final pass, and the pieces of rolling
/// transcription match those.
fn title_marker(dir: &Path, job_id: &str) -> PathBuf {
    dir.join(format!("{job_id}.title"))
}

/// Keep the title the user typed after the first piece started. The job views show it,
/// and `finish` puts it in the meeting file. It wins over the summary's title (D59), so the meeting is not
/// marked untitled.
pub fn save_title(job_id: &str, title: &str) {
    if let Err(error) = save_title_in(&paths::drafts_dir(), job_id, title) {
        tracing::warn!(%error, "could not keep the title that was typed during the meeting");
    }
}

fn save_title_in(dir: &Path, job_id: &str, title: &str) -> std::io::Result<()> {
    crate::fsutil::write_atomic(&title_marker(dir, job_id), title.trim().as_bytes(), Some(0o600))
}

fn saved_title_in(dir: &Path, job_id: &str) -> Option<String> {
    let title = std::fs::read_to_string(title_marker(dir, job_id)).ok()?;
    Some(title.trim().to_string()).filter(|t| !t.is_empty())
}

/// The title to show for a job: the one the user typed after Start, while the marker
/// exists, else the job's own.
fn shown_title(dir: &Path, job_id: &str, job_title: Option<String>) -> Option<String> {
    saved_title_in(dir, job_id).or(job_title)
}

/// Write the title of `out` with whole words, when core cut it (titles.rs). The file keeps
/// its name.
fn tidy_file_title(out: &Path, set: impl Fn(&Path, &str) -> Result<(), String>) {
    let Ok(content) = crate::fsutil::read_meeting(out) else { return };
    let title = library::frontmatter(&content).0.get("title").and_then(|t| t.as_str()).and_then(crate::titles::tidied);
    let Some(title) = title else { return };
    if let Err(error) = set(out, &title) {
        tracing::warn!(%error, "a cut title stays as core wrote it");
    }
}

/// Put the saved title into the frontmatter of a meeting that is ready, and drop the
/// marker. The file name stays, as D59 does, so Obsidian links, the job times (D58) and
/// Ask's chat key keep working. A failed job keeps the marker, because a retry writes the
/// file again. If `set` fails, the marker stays and the next poll tries again.
fn settle_title(dir: &Path, job_id: &str, state: JobState, out: &Path, set: impl Fn(&Path, &str) -> Result<(), String>) {
    if !matches!(state, JobState::Complete | JobState::NeedsReview) {
        return;
    }
    let Some(title) = saved_title_in(dir, job_id) else { return };
    match set(out, &title) {
        Ok(()) => {
            let _ = std::fs::remove_file(title_marker(dir, job_id));
        }
        Err(error) => tracing::warn!(%error, job = %job_id, "could not put the typed title into the meeting"),
    }
}

/// The meetings that wait for a typed title, as (meeting file, title). Until `finish` puts
/// the title in the frontmatter, the file has core's fallback title, so the views of the
/// meeting must use this one (D96), the same way a notes draft stands in for the notes.
fn typed_titles_in(dir: &Path, output_of: impl Fn(&str) -> Option<String>) -> Vec<(PathBuf, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = name.strip_suffix(".title")?;
            Some((PathBuf::from(output_of(id)?), saved_title_in(dir, id)?))
        })
        .collect()
}

pub fn typed_titles() -> Vec<(PathBuf, String)> {
    typed_titles_in(&paths::drafts_dir(), |id| jobs::load_job(id)?.output_path)
}

/// The title to show for `path` while a typed title waits for the meeting to be ready.
pub fn typed_title_for(path: &Path) -> Option<String> {
    typed_titles().into_iter().find(|(out, _)| same_file(out, path)).map(|(_, title)| title)
}

/// Held while a notes draft is written, and while `finish` moves it into the meeting file,
/// so an edit can never land in a draft that was already moved.
static DRAFTS: Mutex<()> = Mutex::new(());

/// The notes sent with Stop. An empty recording leaves no draft.
pub fn save_draft(job_id: &str, notes: &str) {
    if notes.trim().is_empty() {
        return;
    }
    let _ = crate::fsutil::write_atomic(&notes_draft_path(job_id), notes.as_bytes(), Some(0o600));
}

/// The live transcript lines of the recording, kept with the job. The processing view shows
/// them as a draft transcript until the meeting file exists.
pub fn save_live_draft(job_id: &str, lines: &[LiveLine]) {
    if lines.is_empty() {
        return;
    }
    if let Ok(json) = serde_json::to_vec(lines) {
        let _ = crate::fsutil::write_atomic(&live_draft_path(job_id), &json, Some(0o600));
    }
}

/// The jobs that the person typed something for, or that have live lines, and no meeting yet.
pub fn jobs_with_drafts() -> Vec<String> {
    let mut ids: Vec<String> = left_behind(&paths::drafts_dir()).into_iter().filter(|(_, ends)| ends.iter().any(|end| [".md", ".title", ".live.json"].contains(end))).map(|(id, _)| id).collect();
    ids.sort();
    ids
}

/// The drafts of a job as one text, for a Reset that keeps the meetings (reset.rs).
pub fn draft_as_text(job_id: &str) -> Option<String> {
    let job = jobs::load_job(job_id);
    let typed = saved_title_in(&paths::drafts_dir(), job_id);
    let notes = std::fs::read_to_string(notes_draft_path(job_id)).ok().filter(|n| !n.trim().is_empty());
    let lines = live_draft(job_id);
    if typed.is_none() && notes.is_none() && lines.is_empty() {
        return None;
    }
    let title = typed.or_else(|| job.as_ref()?.title.clone()).unwrap_or_else(|| "Untitled recording".into());
    let mut text = format!("# {title}\n");
    if let Some(at) = job.as_ref().and_then(|j| j.recording_started_at) {
        text += &format!("\nRecorded on {}.\n", at.format("%Y-%m-%d at %H:%M"));
    }
    if let Some(notes) = notes {
        text += &format!("\n## Notes\n\n{}\n", notes.trim());
    }
    if !lines.is_empty() {
        text += "\n## Live transcript\n\n";
        for line in lines {
            let (secs, who) = (line.offset_ms / 1000, line.speaker.map_or(String::new(), |s| format!("{s} ")));
            text += &format!("[{who}{}:{:02}] {}\n", secs / 60, secs % 60, line.text.trim());
        }
    }
    Some(text)
}

fn lost_path(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.lost.json"))
}

/// The times at which the recording lost the device of a side (capturewatch.rs, D117). The
/// meeting does not exist yet, so they wait with the job.
pub fn save_lost(job_id: &str, parts: &[crate::capturewatch::Lost]) {
    if parts.is_empty() {
        return;
    }
    if let Ok(json) = serde_json::to_vec(parts) {
        let _ = crate::fsutil::write_atomic(&lost_path(job_id), &json, Some(0o600));
    }
}

/// Look for the missing parts of the meeting of a finished job. An old job of the archive
/// has nothing to add.
fn record_missing(job_id: &str, output: &Path, announce: bool) {
    let saved: Option<Vec<crate::capturewatch::Lost>> = std::fs::read(lost_path(job_id)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    if (!announce && saved.is_none()) || !jobs::load_job(job_id).as_ref().is_some_and(made_here) {
        return;
    }
    if let Ok(meeting) = library::read_summary_date(output) {
        crate::missingaudio::record(output, &meeting, saved.as_deref().unwrap_or_default());
        let _ = std::fs::remove_file(lost_path(job_id));
    }
}

pub fn live_draft(job_id: &str) -> Vec<LiveLine> {
    std::fs::read(live_draft_path(job_id))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// The job that core may still write `path` for, if any, or whose audio core still brings.
pub(crate) fn active_job_for(path: &Path) -> Option<jobs::ProcessingJob> {
    job_in_work(path, || job_for(path).into_iter().collect())
}

/// `active_job_for`, when the caller knows the jobs of the file (moves.rs). `jobs_of` gives
/// their records of this moment.
pub(crate) fn job_in_work(path: &Path, jobs_of: impl FnOnce() -> Vec<jobs::ProcessingJob>) -> Option<jobs::ProcessingJob> {
    let active = jobs::active_jobs().into_iter().find(|j| j.output_path.as_deref().is_some_and(|o| same_file(Path::new(o), path)));
    // Only a worker that runs brings audio, so most times no record is read.
    active.or_else(|| jobs::worker_active().then(jobs_of)?.into_iter().find(|j| audio_on_its_way(j, &jobs::jobs_dir(), jobs::worker_active)))
}

/// Core says that a job is complete, and moves its audio beside the meeting after that. A
/// meeting that moves to its folder in between leaves its audio behind, where nothing finds
/// it. Two minutes are enough for a copy to another disk, and an error of core then holds up
/// nothing for longer.
fn audio_on_its_way(job: &jobs::ProcessingJob, jobs_dir: &Path, worker: impl Fn() -> bool) -> bool {
    let just_ended = job.finished_at.is_some_and(|at| (chrono::Local::now() - at).num_seconds() < 120);
    if job.state != JobState::Complete || !just_ended || !worker() {
        return false;
    }
    let anchor = jobs_dir.join(format!("{}.md", job.id));
    let mut files = minutes_core::capture::meeting_audio_artifact_paths(&anchor);
    files.extend(crate::audiofile::STORED.iter().map(|ext| anchor.with_extension(ext)));
    files.iter().any(|f| f.exists())
}

/// Edits that rewrite the meeting file (title, speakers, action items, summary, Trash)
/// wait until core is done with it. A write in between makes core's last rewrite fail.
pub fn ensure_not_processing(path: &Path) -> Result<(), String> {
    match active_job_for(path) {
        Some(_) => Err(concat!(app_name!(), " is still finishing this meeting. Try again when it's done.").into()),
        None => Ok(()),
    }
}

/// The job whose notes draft stands in for the notes of `path`: a job that still writes the
/// file, or one whose draft is not in the file yet (it moves in when the job completes).
/// The flag is true for a failed job: a retry rewrites the file, so its draft stays.
fn notes_job_for(path: &Path) -> Option<(String, bool)> {
    if let Some(job) = active_job_for(path) {
        return Some((job.id, false));
    }
    let entries = std::fs::read_dir(paths::drafts_dir()).ok()?;
    entries.flatten().find_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let id = name.strip_suffix(".md").filter(|id| *id != "current")?;
        let job = jobs::load_job(id)?;
        let failed = job.state == JobState::Failed;
        job.output_path.as_deref().is_some_and(|o| same_file(Path::new(o), path)).then(|| (job.id, failed))
    })
}

/// The notes to show for `path`: the job's draft while it has one, else `None` (use the
/// file's own notes).
pub fn notes_draft_for(path: &Path) -> Option<String> {
    let (id, _) = notes_job_for(path)?;
    std::fs::read_to_string(notes_draft_path(&id)).ok()
}

/// Save notes typed in the meeting view. While core may still write the file, they go into
/// the job's notes draft, and `finish` puts them in the file when the job completes.
///
/// A job that failed after it wrote the file can be retried, and the retry writes the
/// file again with the notes from Stop. So its draft stays, and the notes go into the
/// file too. Then the file has them even if nobody retries, and after a Reset, which
/// deletes the drafts.
pub fn save_notes(path: &Path, notes: &str, how: How, loaded: Option<library::Loaded>) -> Result<library::Saved, String> {
    let drafts = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((id, failed)) = notes_job_for(path) {
        // An empty draft is kept too: it means "the notes were cleared".
        crate::fsutil::write_atomic(&notes_draft_path(&id), notes.as_bytes(), Some(0o600)).map_err(|e| e.to_string())?;
        if !failed {
            return Ok(library::Saved::Saved);
        }
    }
    drop(drafts);
    crate::summaries::save_notes(&path.display().to_string(), notes, how, loaded)
}

/// *Reload*: the typed notes go, and the notes of the file count.
pub fn drop_typed_notes(path: &Path) -> Result<(), String> {
    let _drafts = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some((id, true)), Some(written)) = (notes_job_for(path), library::notes_section(path)) {
        crate::fsutil::write_atomic(&notes_draft_path(&id), written.as_bytes(), Some(0o600)).map_err(|e| e.to_string())?;
    }
    crate::summaries::drop_notes_draft(&path.display().to_string());
    Ok(())
}

/// A meeting is queued or being processed.
pub fn busy() -> bool {
    !jobs::active_jobs().is_empty()
}

/// Asks before Quit while a meeting is still processing. True means quit.
///
/// The worker runs in its own process and should outlive Margin. On 2026-11-10 it stopped
/// 10 s after a Quit, cause unknown, and the retry transcribed the call again from the
/// start: 100 minutes of work lost (D55). Until a retry can resume, Quit asks first.
pub fn confirm_quit(app: &tauri::AppHandle) -> bool {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let active = jobs::active_jobs();
    if active.is_empty() {
        return true;
    }
    let keep = app
        .dialog()
        .message(quit_message(&active.iter().map(|j| j.title.clone()).collect::<Vec<_>>()))
        .title(concat!(app_name!(), " is still transcribing"))
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Keep Running".into(), "Quit Anyway".into()))
        .blocking_show();
    !keep
}

fn quit_message(titles: &[Option<String>]) -> String {
    let first = titles.iter().flatten().next().map_or("Your meeting".to_string(), |t| format!("“{t}”"));
    let what = match titles.len() {
        0 | 1 => format!("{first} is not ready yet."),
        2 => format!("{first} and 1 more meeting are not ready yet."),
        n => format!("{first} and {} more meetings are not ready yet.", n - 1),
    };
    format!("{what} If you quit now, transcription can stop and start again from the beginning when you open {APP_NAME}.")
}

/// The window shows this many jobs. The watcher has a list of its own (`spawn_watcher`).
const SHOWN: usize = 30;

pub fn job_views() -> Vec<JobView> {
    let mut newest = jobs::active_jobs();
    let finished = crate::records::finished();
    newest.extend(finished.jobs.iter().take(SHOWN).map(|j| jobs::ProcessingJob::clone(j)));
    newest.truncate(SHOWN);
    views_of(newest)
}

fn views_of(some: Vec<jobs::ProcessingJob>) -> Vec<JobView> {
    let added = crate::added::desk().ledger();
    some.into_iter()
        .map(|j| JobView {
            times: JobTimes::of(&j),
            added: added.for_job(&j.id).map(|e| AddedView { name: e.name.clone(), note: j.content_type == minutes_core::markdown::ContentType::Memo }),
            folder: crate::placement::known(&j.id),
            draft: std::fs::read_to_string(notes_draft_path(&j.id)).ok(),
            title: shown_title(&paths::drafts_dir(), &j.id, j.title).map(crate::titles::shown),
            id: j.id,
            state: j.state,
            stage: j.stage,
            output_path: j.output_path,
            created_at: j.created_at.to_rfc3339(),
            error: j.error.map(crate::jobfacts::plain_error),
            dismissed: j.notice_dismissed_at.is_some(),
        })
        .collect()
}

/// The times of the job that wrote the meeting file at `path`, or None for a meeting that
/// no job record names (an older meeting, a file renamed since, a meeting from the minutes
/// CLI). Core keeps every finished job in its archive and never prunes it (D58).
pub fn times_for(path: &Path) -> Option<JobTimes> {
    job_for(path).as_ref().map(JobTimes::of)
}

/// Margin recorded this itself. An added file and a meeting from a Note have no moment of
/// Stop (added.rs).
pub fn made_here(job: &jobs::ProcessingJob) -> bool {
    job.recording_finished_at.is_some()
}

/// The newest job that wrote the meeting file at `path`, active or archived. A file can have
/// more than one job when it was processed again.
pub fn job_for(path: &Path) -> Option<jobs::ProcessingJob> {
    let key = path_key(&path.to_string_lossy());
    if let Some(found) = newest_job(&jobs::list_jobs(), &key) {
        return Some(found.clone());
    }
    let finished = crate::records::finished();
    let newest = finished.of_file(path).into_iter().filter(|j| j.state.is_terminal()).max_by_key(|j| j.created_at);
    newest.map(|j| jobs::ProcessingJob::clone(j))
}

/// Of the jobs that wrote `key`, the newest. A file that came back from the Trash is found by
/// its mark (forget.rs).
fn newest_job<'a>(all: &'a [jobs::ProcessingJob], key: &str) -> Option<&'a jobs::ProcessingJob> {
    let mark = crate::forget::mark(key);
    all.iter().filter(|j| j.output_path.as_deref().is_some_and(|p| p == mark || path_key(p) == key)).max_by_key(|j| j.created_at)
}

#[cfg(test)]
fn newest_for(all: &[jobs::ProcessingJob], key: &str) -> Option<JobTimes> {
    newest_job(all, key).map(JobTimes::of)
}

/// One spelling per file: /tmp and /private/tmp, or a symlinked folder, name the same file.
pub(crate) fn path_key(path: &str) -> String {
    std::fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string())
}

/// Polls job files, pushes changes to the UI, and puts the user's exact notes into the
/// finished meeting file.
///
/// Each second it reads only the active job files (usually none) and the timestamps of the
/// archive and drafts folders. It looks at the finished jobs only when one of those changed
/// (docs/perf.md).
pub fn spawn_watcher() {
    // Resume anything left from a previous run (crash, quit mid-processing). A job queued
    // by a Margin from before the clean marker has none, and it is not finished yet.
    let active = jobs::active_jobs();
    for job in &active {
        mark_for_cleaning(&job.id);
    }
    if !active.is_empty() {
        spawn_worker();
    }
    std::thread::Builder::new()
        .name("margin-jobs".into())
        .spawn(move || {
            let mut watch = Watch::default();
            let mut last_key = None;
            let mut idle_polls = 0u32;
            loop {
                // list_jobs also re-queues jobs whose worker died, so it runs every poll.
                let active = jobs::list_jobs();
                let key = change_key(&active);
                if last_key.as_ref() != Some(&key) {
                    last_key = Some(key);
                    if !watch.look(&active) {
                        last_key = None;
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                }
                // A job queued just as the worker finished its loop would wait forever.
                let pending = active.iter().any(|j| j.state == JobState::Queued);
                idle_polls = if pending && !jobs::worker_active() { idle_polls + 1 } else { 0 };
                if idle_polls >= 5 {
                    idle_polls = 0;
                    spawn_worker();
                }
                std::thread::sleep(Duration::from_millis(1000));
            }
        })
        .expect("spawn job watcher");
}

/// What the watcher knows from its last look.
#[derive(Default)]
struct Watch {
    /// The state of every job. None before the first look.
    states: Option<HashMap<String, JobState>>,
    /// The jobs that have something left in the drafts folder, as they were when `finish` ran.
    /// It runs again only when something changed, or a failed job would keep it busy.
    done: HashMap<String, (JobView, Vec<&'static str>)>,
    /// What the window has.
    shown: Vec<JobView>,
}

impl Watch {
    /// Finish each job that ended since the last look, and each ended job that still has
    /// something in the drafts folder. The list of the window has only the newest jobs, and
    /// more can end together or while Margin is closed (D132). False: core still brings the
    /// audio of a job, so look again soon.
    fn look(&mut self, active: &[jobs::ProcessingJob]) -> bool {
        let finished = crate::records::finished();
        let mut left = left_behind(&paths::drafts_dir());
        let ended = |job: &jobs::ProcessingJob| self.states.as_ref().is_some_and(|all| all.get(&job.id) != Some(&job.state));
        // The oldest first, so the notices come in the order of the meetings.
        let over = finished.jobs.iter().rev().filter(|j| j.state.is_terminal() && !active.iter().any(|a| a.id == j.id));
        let todo: Vec<_> = over.filter(|j| ended(j) || left.contains_key(&j.id)).map(|j| (jobs::ProcessingJob::clone(j), ended(j))).collect();
        if todo.iter().any(|(j, _)| !self.done.contains_key(&j.id) && audio_on_its_way(j, &jobs::jobs_dir(), jobs::worker_active)) {
            return false;
        }
        let views = job_views();
        let mut done = HashMap::new();
        for (job, ended) in todo {
            let ends = left.remove(&job.id).unwrap_or_default();
            let announce = ended || ends.contains(&NEW) || (self.states.is_none() && ended_while_closed(&job, &ends));
            let Some(view) = views_of(vec![job]).pop() else { continue };
            let now = (view, ends);
            // A job is announced once, when it ends. A later change of what it left (notes that
            // were typed in a failed job) runs `finish` again, with no second notice.
            if (ended || self.done.get(&now.0.id) != Some(&now)) && finish_or_leave(&now.0.id, || finish(&now.0, announce)) {
                let _ = std::fs::remove_file(paths::drafts_dir().join(format!("{}{NEW}", now.0.id)));
            }
            if !now.1.is_empty() {
                done.insert(now.0.id.clone(), now);
            }
        }
        self.done = done;
        // A job can end between the two lists. Then the next look sees the change.
        self.states = Some(finished.jobs.iter().map(|j| (j.id.clone(), j.state)).chain(active.iter().map(|j| (j.id.clone(), j.state))).collect());
        if self.shown != views {
            events::emit("jobs", &views);
            self.shown = views;
        }
        true
    }
}

/// A job of a version that made no mark (`NEW`): it ended in the last day, it left something
/// behind, and its meeting has no summary. An older job gets its notes and its folder, and no
/// summary: an update must not send old meetings to Claude.
fn ended_while_closed(job: &jobs::ProcessingJob, ends: &[&str]) -> bool {
    let today = job.finished_at.is_some_and(|at| (0..24 * 3600).contains(&(chrono::Local::now() - at).num_seconds()));
    let produced = matches!(job.state, JobState::Complete | JobState::NeedsReview);
    let no_summary = || job.output_path.as_deref().is_some_and(|out| !library::has_summary(Path::new(out)));
    today && produced && !ends.is_empty() && no_summary()
}

/// Changes whenever a job view can change: an active job file, a job moved into or out of
/// the archive, or a draft written or removed. Core and Margin write all of these by
/// rename, which updates the folder's modification time.
fn change_key(active: &[jobs::ProcessingJob]) -> String {
    let stamp = |dir: std::path::PathBuf| std::fs::metadata(dir).and_then(|m| m.modified()).ok();
    format!(
        "{}|{:?}|{:?}",
        serde_json::to_string(active).unwrap_or_default(),
        stamp(jobs::archive_dir()),
        stamp(paths::drafts_dir()),
    )
}

/// The notification for a failed job. A click opens the job in the window (`open-job`).
fn failure_notice(job_id: &str) -> events::Notice {
    events::Notice {
        title: "A meeting couldn't be processed".into(),
        body: concat!("Open ", app_name!(), " to see why and try again.").into(),
        meeting: None,
        call_app: None,
        job: Some(job_id.to_string()),
        calendar: None,
    }
}

/// A job that makes `finish` panic must not end the thread that watches all jobs. It counts as not
/// finished, so the next start tries it again.
fn finish_or_leave(id: &str, finish: impl FnOnce() -> bool) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(finish)).unwrap_or_else(|_| {
        tracing::error!(job = id, "a panic while Margin finished a job; the other jobs go on");
        false
    })
}

/// Everything that Margin does with a job that ended. `announce` is false for a job that had
/// its notice before, or that is old: what it left behind is still put right. False when the
/// next start must do all of it again.
fn finish(job: &JobView, announce: bool) -> bool {
    if announce && job.state == JobState::Failed {
        events::notify(failure_notice(&job.id));
    }
    let Some(output) = job.output_path.as_deref() else { return true };
    settle_title(&paths::drafts_dir(), &job.id, job.state, Path::new(output), library::set_title);
    // Without its mark, the meeting goes to no folder and gets no summary. The next launch
    // tries again.
    if job.state.is_terminal() && Path::new(output).is_file() {
        if let Err(error) = crate::voicenote::settle_mark(&job.id, job.state, Path::new(output)) {
            tracing::error!(%error, job = %job.id, "a meeting from a restricted note has no mark");
            events::emit("error-toast", concat!(app_name!(), " could not mark a new meeting “sensitivity: restricted”, as its note is. No Claude account reads it until the next start of ", app_name!(), "."));
            return false;
        }
    }
    // A failed job may be retried, and a retry rewrites the file. Keep the drafts until a
    // run succeeds, and put a copy of the notes in the file it wrote, if any.
    if job.state == JobState::Failed {
        copy_notes_to_failed(job, Path::new(output));
        return true;
    }
    if !matches!(job.state, JobState::Complete | JobState::NeedsReview) {
        return true;
    }
    restore_notes(&job.id, Path::new(output));
    // Core cut a long title in the middle of a word. The file of a new meeting gets the
    // title with its whole words (D124). This comes before the summary, which can name it.
    if announce {
        tidy_file_title(Path::new(output), library::set_title);
    }
    // Before the scrub and the summary read the file: the held spans.
    crate::capturelog::apply(&job.id, Path::new(output));
    // The folder comes before the summary: it decides which Claude account may see the
    // meeting (D107).
    let output = &crate::placement::place(&job.id, Path::new(output)).display().to_string();
    // After the move, because what is found is kept under the path of the meeting (D117).
    record_missing(&job.id, Path::new(output), announce);
    let _ = std::fs::remove_file(live_draft_path(&job.id));
    let Cleaned { fresh, untitled, no_speech } = clean_once(&job.id, |untitled| clean_transcript(Path::new(output), untitled));
    // Only a meeting that just finished: the first poll at launch passes every archived job.
    if fresh || announce {
        let meeting = output.to_string();
        std::thread::spawn(move || {
            crate::localaudio::after_ready(Path::new(&meeting));
            crate::meaning::index_in_background();
        });
    }
    // A meeting that finished while Margin was closed is fresh but not announced. It still
    // needs its summary, which also updates the wiki (D70).
    if fresh && !announce {
        summarize_or_ingest(output, untitled, no_speech);
    }
    if announce {
        // Before the summary rewrites the file.
        let fallback_notice = std::fs::read_to_string(output).ok().and_then(|content| model_fallback_notice(output, &content));
        events::emit("meeting-ready", serde_json::json!({ "job_id": job.id, "path": output }));
        summarize_or_ingest(output, untitled, no_speech);
        // Settings → "Keep audio": a good moment to drop audio that is now too old.
        std::thread::spawn(|| corecfg::audio_cleanup(&corecfg::load()));
        events::notify(events::Notice {
            title: if job.added.as_ref().is_some_and(|a| a.note) { "Note ready" } else { "Meeting ready" }.into(),
            body: format!("“{}” is transcribed and saved.", job.title.as_deref().unwrap_or("Your meeting")),
            meeting: Some(output.to_string()),
            call_app: None,
            job: None,
            calendar: None,
        });
        if let Some(notice) = fallback_notice {
            events::notify(notice);
        }
        // A new meeting for the menu bar's recent list.
        events::refresh_tray();
    }
    true
}

/// Before a meeting goes to the Trash: notes that still wait in a draft go into its file, so
/// they are there when the user puts it back. The job of a failed run keeps its draft.
pub fn settle_notes(path: &Path) {
    if let Some(job) = job_for(path).filter(|j| matches!(j.state, JobState::Complete | JobState::NeedsReview)) {
        restore_notes(&job.id, path);
    }
    crate::summaries::settle_notes_draft(&path.display().to_string());
}

/// Core transcribed the meeting with a fallback model (its `model_fallback` processing
/// warning, D83). Margin's size check passes a large file that then fails to load, so only
/// the meeting file can say which model ran.
fn model_fallback_notice(output: &str, content: &str) -> Option<events::Notice> {
    use minutes_core::transcribe::{ModelFallback, ModelUnavailable};
    let frontmatter: minutes_core::markdown::Frontmatter = serde_yaml::from_str(minutes_core::markdown::split_frontmatter(content).0).ok()?;
    let fallback = ModelFallback::recorded_in(&frontmatter.processing_warnings)?;
    let model = if fallback.requested == "hinglish" { "Hindi + English model".to_string() } else { format!("The {} model", fallback.requested) };
    let what = match fallback.cause {
        ModelUnavailable::FailedToLoad => "failed to load",
        ModelUnavailable::Missing => "file was missing",
        ModelUnavailable::Empty => "file was empty",
    };
    Some(events::Notice {
        title: format!("{model} {what}"),
        body: format!("This meeting used {}.", fallback.used),
        meeting: Some(output.to_string()),
        call_app: None,
        job: None,
        calendar: None,
    })
}

/// A meeting with no speech gets no summary and no title made from nothing (D91). It still
/// reaches the wiki once.
fn summarize_or_ingest(output: &str, untitled: bool, no_speech: bool) {
    let first_step = crate::aftermeeting::begin(Path::new(output));
    if no_speech {
        tracing::info!("no speech in the meeting; no summary or title is made from nothing");
        let output = output.to_string();
        std::thread::spawn(move || {
            crate::summaries::ingest_without_summary(Path::new(&output));
            drop(first_step);
        });
    } else {
        crate::summaries::summarize_in_background(output.to_string(), untitled, first_step);
    }
}

struct Cleaned {
    /// A job queued by this Margin and not cleaned before.
    fresh: bool,
    untitled: bool,
    no_speech: bool,
}

/// Only a job with its mark: the first poll at launch passes every archived job here, and the
/// scrub must never rewrite a meeting that was done. The marks go after `clean`, so a panic in it
/// leaves them for the next start.
fn clean_once(job_id: &str, clean: impl FnOnce(bool) -> bool) -> Cleaned {
    let (untitled, fresh) = (untitled_marker(job_id).exists(), clean_marker(job_id).exists());
    let no_speech = fresh && clean(untitled);
    let _ = std::fs::remove_file(untitled_marker(job_id));
    let _ = std::fs::remove_file(clean_marker(job_id));
    Cleaned { fresh, untitled, no_speech }
}

/// Before the summary reads the transcript: remove what Whisper made up (D71, D90), say so
/// when nothing real is left (D91), and cut a title that core ended with "..." (D92). Returns
/// true for a meeting with no speech. The worker synced the derived views (the vault copy)
/// before these edits, so they sync again.
fn clean_transcript(path: &Path, untitled: bool) -> bool {
    let removed = crate::scrub::clean_file(path, untitled).unwrap_or_else(|error| {
        tracing::warn!(%error, "could not check the transcript for lines Whisper made up");
        0
    });
    if removed > 0 {
        tracing::info!(removed, "removed lines Whisper made up from the transcript");
    }
    let no_speech = crate::scrub::mark_no_speech(path, untitled, removed).unwrap_or_else(|error| {
        tracing::warn!(%error, "could not check the meeting for speech");
        false
    });
    let retitled = library::tidy_title_in_file(path).unwrap_or_else(|error| {
        tracing::warn!(%error, "could not cut the title at a word");
        false
    });
    if removed > 0 || retitled {
        let _ = minutes_core::derived::refresh_derived_views(path, &corecfg::load(), &Default::default());
    }
    no_speech
}

/// Put the notes draft (the exact notes, with edits made during processing) into the
/// finished file, then drop the draft.
fn restore_notes(job_id: &str, out: &Path) {
    let _drafts = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
    let draft = notes_draft_path(job_id);
    let Ok(notes) = std::fs::read_to_string(&draft) else {
        return;
    };
    let queued = jobs::load_job(job_id).and_then(|j| j.user_notes);
    let notes = with_notes_of_the_file(&library::notes_section(out).unwrap_or_default(), queued.as_deref(), notes);
    match library::replace_notes(out, &notes) {
        Ok(()) => {
            let _ = std::fs::remove_file(&draft);
        }
        Err(error) => tracing::warn!(%error, job = %job_id, "could not restore notes"),
    }
}

/// A job that failed after it wrote the meeting file: copy its notes draft into the file,
/// and keep the draft for a retry. Notes edited in the file since (Obsidian) stay, as in
/// `restore_notes`. The draft gets them too, because the retry writes the file again.
fn copy_notes_to_failed(job: &JobView, out: &Path) {
    let _drafts = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
    let draft = notes_draft_path(&job.id);
    let Ok(typed) = std::fs::read_to_string(&draft) else { return };
    let Some(written) = library::notes_section(out) else { return };
    let queued = jobs::load_job(&job.id).and_then(|j| j.user_notes);
    let notes = with_notes_of_the_file(&written, queued.as_deref(), typed.clone());
    if notes != typed {
        let _ = crate::fsutil::write_atomic(&draft, notes.as_bytes(), Some(0o600));
    }
    if let Err(error) = library::replace_notes(out, &notes) {
        tracing::warn!(%error, job = %job.id, "could not copy notes into the file of a failed job");
    }
}

/// The notes that another app wrote in the file, and the typed lines that they do not have.
pub(crate) fn with_both_notes(written: &str, typed: &str) -> String {
    with_notes_of_the_file(written, None, typed.to_string())
}

/// The notes for a file whose draft is `typed`. Core wrote the notes sent with Stop, as cleaned
/// bullets. If the section of the file differs from that, someone (Obsidian, say, while Margin
/// was closed) edited it since. Then both stay: the file's notes, and at the end the lines of
/// the draft that they do not have.
fn with_notes_of_the_file(written: &str, queued: Option<&str>, typed: String) -> String {
    if core_wrote_these_notes(written, queued) || written.trim() == typed.trim() {
        return typed;
    }
    let plain = |line: &str| line.trim().trim_start_matches(['-', '*', '•', '#']).trim().to_string();
    let there: std::collections::HashSet<String> = written.lines().map(plain).collect();
    let new: Vec<&str> = typed.lines().filter(|l| !plain(l).is_empty() && !there.contains(&plain(l))).collect();
    if new.is_empty() {
        return written.trim().to_string();
    }
    tracing::info!(lines = new.len(), "the notes changed in the file and in Margin; both stay");
    format!("{}\n{}", written.trim(), new.join("\n"))
}

/// True when `written` (the file's notes section) is what core renders for the notes it
/// was given: one bullet per line.
fn core_wrote_these_notes(written: &str, queued: Option<&str>) -> bool {
    let expected = queued
        .map(|n| n.lines().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default();
    written.trim().is_empty() || written.trim() == expected.trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD_MEETING: &str = "---\ntitle: Planning\ntype: meeting\ndate: 2026-11-20T10:00:00+05:30\nduration: 5m\nstatus: complete\n---\n\n## Transcript\n\n[SPEAKER_1 0:00] We ship on Friday.\n[SPEAKER_1 0:09] [SYSTEM] Продолжение следует...\n";

    fn finished_job(id: &str, file: &Path) -> JobView {
        JobView {
            id: id.into(),
            title: None,
            state: JobState::Complete,
            stage: None,
            output_path: Some(file.display().to_string()),
            created_at: "2026-11-20T10:05:00+05:30".into(),
            error: None,
            dismissed: false,
            draft: None,
            times: JobTimes::default(),
            added: None,
            folder: None,
        }
    }

    fn meeting_in_temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-finish-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.md");
        std::fs::write(&file, OLD_MEETING).unwrap();
        file
    }

    #[test]
    fn a_fallback_model_is_announced_from_the_meeting_file() {
        let file = "---\ntitle: Standup\ntype: meeting\ndate: 2026-11-27T10:00:00+05:30\nduration: 5m\nstatus: degraded\nprocessing_warnings:\n  - step: transcribe\n    reason: model_fallback\n    message: used large-v3-turbo because hinglish failed to load\n---\n\n## Transcript\n\nHello.\n";
        let notice = model_fallback_notice("/m/standup.md", file).expect("a notice");
        assert_eq!(notice.title, "Hindi + English model failed to load");
        assert_eq!(notice.body, "This meeting used large-v3-turbo.");
        assert_eq!(notice.meeting.as_deref(), Some("/m/standup.md"));
        let plain = file.replace("reason: model_fallback", "reason: summarize_failed");
        assert!(model_fallback_notice("/m/standup.md", &plain).is_none());
    }

    #[test]
    fn a_launch_poll_leaves_an_old_meeting_file_alone() {
        let file = meeting_in_temp("old");
        finish(&finished_job("finish-old", &file), false);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), OLD_MEETING);
        finish(&finished_job("finish-old", &file), true);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), OLD_MEETING, "no marker, no scrub, announced or not");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_meeting_that_finished_while_margin_was_closed_is_cleaned_once() {
        std::fs::create_dir_all(paths::drafts_dir()).unwrap();
        let file = meeting_in_temp("closed");
        mark_for_cleaning("finish-closed");
        finish(&finished_job("finish-closed", &file), false);
        let cleaned = std::fs::read_to_string(&file).unwrap();
        assert!(!cleaned.contains("Продолжение следует"), "{cleaned}");
        assert!(cleaned.contains("We ship on Friday."));
        assert!(!clean_marker("finish-closed").exists(), "the marker goes with the first clean");
        // A later view change of the same job does not clean or write again.
        std::fs::write(&file, OLD_MEETING).unwrap();
        finish(&finished_job("finish-closed", &file), false);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), OLD_MEETING);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn quit_message_names_the_meeting() {
        let one = super::quit_message(&[Some("Weekly".into())]);
        assert!(one.starts_with("“Weekly” is not ready yet. If you quit now"), "{one}");
        assert!(super::quit_message(&[None]).starts_with("Your meeting is not ready yet."));
        let two = super::quit_message(&[None, Some("Weekly".into())]);
        assert!(two.starts_with("“Weekly” and 1 more meeting are not ready yet."), "{two}");
        let three = super::quit_message(&[Some("A".into()), None, None]);
        assert!(three.starts_with("“A” and 2 more meetings are not ready yet."), "{three}");
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-processing-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Core runs `claude` for speaker names although the engine is "none". The worker's
    /// config must make that start fail, and core must then find no names.
    #[test]
    fn the_worker_never_sends_a_transcript_to_claude_behind_the_wall() {
        let mut cfg = minutes_core::config::Config::default();
        cfg.summarization.engine = "agent".into();
        cfg.summarization.agent_command = "/usr/local/bin/claude".into();
        cfg.hooks.post_record = Some("upload.sh".into());
        cfg.knowledge.enabled = true;
        let open = worker_config_with(cfg.clone(), false);
        assert!(!open.knowledge.enabled, "the wiki waits for the summary");
        assert!(open.hooks.post_record.is_none(), "the command waits for the notes, the clean-up and the summary (D224)");
        let mut no_summaries = cfg.clone();
        no_summaries.summarization.engine = "none".into();
        assert!(worker_config_with(no_summaries, false).knowledge.enabled, "as before folders");
        let wall = worker_config_with(cfg.clone(), true);
        assert!(wall.hooks.post_record.is_none() && !wall.knowledge.enabled);
        assert_eq!((open.summarization.engine.as_str(), open.summarization.agent_command.as_str()), ("none", "/usr/local/bin/claude"), "as before folders");
        let mut off = cfg.clone();
        off.summarization.engine = "none".into();
        let mut ollama = cfg.clone();
        ollama.summarization.engine = "ollama".into();
        for closed in [worker_config_with(cfg, true), worker_config_with(off, false), worker_config_with(ollama, false)] {
            assert_eq!(closed.summarization.engine, "none");
            let program = Path::new(&closed.summarization.agent_command);
            assert!(program.is_absolute() && !program.exists(), "{program:?}");
            let names = minutes_core::summarize::map_speakers("[SPEAKER_1 0:00] hi, Daniel here", &["Daniel Okafor".into()], &closed, None);
            assert!(names.is_empty());
        }
    }

    /// Whoever runs core's queue takes the config of the worker. The developer CLI did not.
    #[test]
    fn every_run_of_the_queue_has_the_config_of_the_worker() {
        for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("src")).unwrap().flatten().filter(|e| e.path().is_file()) {
            let text = std::fs::read_to_string(entry.path()).unwrap().replace("\r\n", "\n");
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
            let runs = code.lines().filter(|l| l.contains("process_pending_jobs(") && !l.trim_start().starts_with("//")).count();
            let configs = code.matches("worker_config(").count() - code.matches("fn worker_config(").count();
            // One closure can give the config to more than one run.
            assert!(configs >= runs || (configs > 0 && code.matches("process_pending_jobs(&cfg(),").count() == runs), "{:?} runs the queue with another config", entry.file_name());
        }
    }

    /// The user typed in Margin while the job ran, and wrote in the file in Obsidian. Both stay.
    #[test]
    fn notes_of_the_file_and_of_margin_both_stay() {
        let merged = |written: &str, typed: &str| with_notes_of_the_file(written, Some("ask about price\ncall Sam"), typed.into());
        let core = "- ask about price\n- call Sam";
        assert_eq!(merged(core, "ask about price\n**call Sam** today"), "ask about price\n**call Sam** today", "nobody changed the file");
        assert_eq!(merged("", "typed"), "typed");
        let edited = "- ask about price\n- call Sam\n- from Obsidian\n";
        let both = merged(edited, "ask about price\ncall Sam\n\n- typed in Margin\n");
        assert_eq!(both, "- ask about price\n- call Sam\n- from Obsidian\n- typed in Margin");
        assert_eq!(merged(&both, &both), both, "a second time adds nothing");
        assert_eq!(merged(edited, "call Sam"), edited.trim(), "the draft has nothing new");
        // A heading that `splice_notes` made smaller is the same line.
        assert_eq!(merged("### Plan\n- x", "## Plan\ny"), "### Plan\n- x\ny");
    }

    /// Core writes "complete" first and moves the audio after it. A meeting that goes to its
    /// folder in between would leave its audio behind.
    #[test]
    fn a_meeting_waits_for_its_audio() {
        let dir = temp_dir("audio-on-its-way");
        let ended = |state: &str, secs: i64| {
            job(serde_json::json!({ "id": "j1", "mode": "meeting", "content_type": "meeting", "title": null, "audio_path": dir.join("j1.wav"), "state": state,
                "created_at": chrono::Local::now(), "finished_at": chrono::Local::now() - chrono::Duration::seconds(secs) }))
        };
        assert!(!audio_on_its_way(&ended("complete", 0), &dir, || true), "the audio is there already");
        // Core changes the record first and moves the two sides of a call last.
        for file in ["j1.wav", "j1.system.wav", "j1.m4a"] {
            std::fs::write(dir.join(file), "x").unwrap();
            assert!(audio_on_its_way(&ended("complete", 0), &dir, || true), "{file}");
            assert!(!audio_on_its_way(&ended("complete", 0), &dir, || false), "no worker brings it");
            assert!(!audio_on_its_way(&ended("complete", 300), &dir, || true), "it does not wait for ever");
            assert!(!audio_on_its_way(&ended("needs-review", 0), &dir, || true), "core leaves this audio where it is");
            std::fs::remove_file(dir.join(file)).unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_worker_has_the_model_only_while_a_job_transcribes() {
        let dir = temp_dir("model");
        let mut hold = None;
        follow_model(&mut hold, JobState::Transcribing, &dir);
        assert!(crate::modellock::worker_wants(&dir));
        // A second call for the same job must not wait for itself.
        follow_model(&mut hold, JobState::Transcribing, &dir);
        assert!(hold.is_some());
        for state in [JobState::TranscriptOnly, JobState::Diarizing, JobState::Complete, JobState::NeedsReview, JobState::Failed] {
            follow_model(&mut hold, JobState::Transcribing, &dir);
            follow_model(&mut hold, state, &dir);
            assert!(!crate::modellock::worker_wants(&dir), "{state:?} keeps the model");
            assert!(crate::modellock::try_rolling(&dir).is_some());
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_new_meeting_with_a_cut_title_gets_whole_words_in_its_file() {
        let dir = temp_dir("tidy");
        let out = dir.join("2026-01-01-we-should-move-the-beta-to-thursday-because-the-import.md");
        let cut = "We Should Move the Beta to Thursday Because the Import Fi...";
        std::fs::write(&out, format!("---\ntitle: {cut}\ntype: meeting\n---\n")).unwrap();
        let set = std::cell::RefCell::new(Vec::new());
        let record = |path: &Path, title: &str| {
            set.borrow_mut().push((path.to_path_buf(), title.to_string()));
            Ok(())
        };
        tidy_file_title(&out, record);
        assert_eq!(*set.borrow(), vec![(out.clone(), "We Should Move the Beta to Thursday Because the Import…".to_string())]);
        // A title that core did not cut is not written again.
        std::fs::write(&out, "---\ntitle: Weekly sync\ntype: meeting\n---\n").unwrap();
        tidy_file_title(&out, record);
        assert_eq!(set.borrow().len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_typed_title_stands_in_for_the_title_of_its_meeting_file() {
        let dir = temp_dir("typed-titles");
        save_title_in(&dir, "j1", " Typed ").unwrap();
        save_title_in(&dir, "j2", "Other").unwrap();
        save_title_in(&dir, "j3", "No output").unwrap();
        let output_of = |id: &str| match id {
            "j1" => Some("/m/a.md".to_string()),
            "j2" => Some("/m/b.md".to_string()),
            _ => None,
        };
        let mut found = typed_titles_in(&dir, output_of);
        found.sort();
        assert_eq!(found, vec![(PathBuf::from("/m/a.md"), "Typed".to_string()), (PathBuf::from("/m/b.md"), "Other".to_string())]);
        // Once the marker is gone, the file's own title shows.
        std::fs::remove_file(title_marker(&dir, "j1")).unwrap();
        assert_eq!(typed_titles_in(&dir, output_of).len(), 1);
    }

    #[test]
    fn a_title_typed_after_start_shows_in_the_job_and_is_put_in_the_file_when_it_is_ready() {
        let dir = temp_dir("title");
        let out = dir.join("m.md");
        assert_eq!(shown_title(&dir, "j1", Some("From Start".into())), Some("From Start".into()));
        assert_eq!(shown_title(&dir, "j1", None), None);
        save_title_in(&dir, "j1", "  Typed later \n").unwrap();
        // The job views, and so the sidebar and "Meeting ready", show the typed title.
        assert_eq!(shown_title(&dir, "j1", Some("From Start".into())), Some("Typed later".into()));
        assert_eq!(shown_title(&dir, "j1", None), Some("Typed later".into()));
        assert_eq!(shown_title(&dir, "other", Some("Own".into())), Some("Own".into()));
        // A job that is still running keeps the marker.
        let set_seen = std::cell::RefCell::new(Vec::new());
        let set = |path: &Path, title: &str| {
            set_seen.borrow_mut().push((path.to_path_buf(), title.to_string()));
            Ok(())
        };
        settle_title(&dir, "j1", JobState::Diarizing, &out, set);
        assert!(set_seen.borrow().is_empty() && title_marker(&dir, "j1").exists());
        // A failed job keeps it too: a retry writes the file again.
        settle_title(&dir, "j1", JobState::Failed, &out, set);
        assert!(set_seen.borrow().is_empty() && title_marker(&dir, "j1").exists());
        // A title that could not be saved in the file stays for the next try.
        settle_title(&dir, "j1", JobState::Complete, &out, |_, _| Err("locked".into()));
        assert!(title_marker(&dir, "j1").exists());
        // A ready meeting gets the title, and the marker goes.
        settle_title(&dir, "j1", JobState::NeedsReview, &out, set);
        assert_eq!(*set_seen.borrow(), vec![(out.clone(), "Typed later".to_string())]);
        assert!(!title_marker(&dir, "j1").exists());
        assert_eq!(shown_title(&dir, "j1", Some("From Start".into())), Some("From Start".into()));
        // A job with no marker calls nothing.
        settle_title(&dir, "j2", JobState::Complete, &out, set);
        assert_eq!(set_seen.borrow().len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    fn job(json: serde_json::Value) -> jobs::ProcessingJob {
        let mut base = serde_json::json!({
            "id": "j", "mode": "meeting", "content_type": "meeting", "title": null,
            "audio_path": "/a.wav", "state": "complete", "created_at": "2026-11-10T12:24:05+05:30"
        });
        base.as_object_mut().unwrap().extend(json.as_object().unwrap().clone());
        serde_json::from_value(base).expect("a job record as core writes it")
    }

    /// The same instant. The record keeps a time in the zone of the computer, so the text
    /// differs on a computer in another zone, a CI runner for example.
    fn at(got: &Option<String>, want: &str) -> bool {
        let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).expect("an RFC 3339 time");
        got.as_deref().map(parse) == Some(parse(want))
    }

    #[test]
    fn job_times_come_from_the_newest_job_that_wrote_the_file() {
        let all = vec![
            job(serde_json::json!({ "id": "old", "output_path": "/m/a.md", "created_at": "2026-11-10T12:24:05+05:30",
                "recording_started_at": "2026-11-10T11:31:00+05:30", "recording_finished_at": "2026-11-10T12:24:03+05:30",
                "finished_at": "2026-11-10T12:30:00+05:30" })),
            job(serde_json::json!({ "id": "new", "output_path": "/m/a.md", "created_at": "2026-11-10T15:00:00+05:30",
                "recording_started_at": "2026-11-10T11:31:00+05:30", "recording_finished_at": "2026-11-10T12:24:03+05:30",
                "finished_at": "2026-11-10T15:00:41+05:30" })),
            job(serde_json::json!({ "id": "other", "output_path": "/m/b.md", "finished_at": "2026-11-10T09:00:00+05:30" })),
        ];
        let t = newest_for(&all, "/m/a.md").unwrap();
        assert!(at(&t.recording_started_at, "2026-11-10T11:31:00+05:30"), "{t:?}");
        assert!(at(&t.recording_finished_at, "2026-11-10T12:24:03+05:30"), "{t:?}");
        assert!(at(&t.ready_at, "2026-11-10T15:00:41+05:30"), "{t:?}");
        assert_eq!(newest_for(&all, "/m/c.md"), None);
    }

    #[test]
    fn job_times_leave_out_what_the_record_does_not_have() {
        // An old record with no recording times, and a failed job: no ready time.
        let old = job(serde_json::json!({ "output_path": "/m/a.md", "finished_at": "2026-11-10T12:30:00+05:30" }));
        assert_eq!(JobTimes::of(&old).recording_started_at, None);
        assert_eq!(JobTimes::of(&old).recording_finished_at, None);
        let failed = job(serde_json::json!({ "state": "failed", "finished_at": "2026-11-10T12:30:00+05:30",
            "recording_finished_at": "2026-11-10T12:24:03+05:30" }));
        assert_eq!(JobTimes::of(&failed).ready_at, None);
        assert!(at(&JobTimes::of(&failed).recording_finished_at, "2026-11-10T12:24:03+05:30"));
        let active = job(serde_json::json!({ "state": "transcribing", "started_at": "2026-11-10T12:24:10+05:30" }));
        assert_eq!(JobTimes::of(&active), JobTimes::default());
    }

    #[test]
    fn a_panic_in_the_clean_up_leaves_it_for_the_next_start() {
        std::fs::create_dir_all(paths::drafts_dir()).unwrap();
        mark_untitled("clean-panics");
        mark_for_cleaning("clean-panics");
        assert!(!finish_or_leave("clean-panics", || clean_once("clean-panics", |_| panic!("one bad file")).fresh));
        let again = clean_once("clean-panics", |untitled| untitled);
        assert!(again.fresh && again.untitled && again.no_speech);
        let done = clean_once("clean-panics", |_| panic!("a cleaned meeting is not cleaned again"));
        assert!(!done.fresh && !done.untitled && !done.no_speech);
    }

    #[test]
    fn a_job_that_panics_is_not_finished_and_the_thread_goes_on() {
        assert!(!finish_or_leave("bad", || panic!("one bad file")));
        assert!(finish_or_leave("good", || true));
    }

    #[test]
    fn a_panic_is_logged_through_tracing_before_the_default_hook_runs() {
        use std::io::Write;
        use std::sync::{Arc, Mutex};
        #[derive(Clone)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf(Arc::new(Mutex::new(Vec::new())));
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt().with_ansi(false).with_writer(move || writer.clone()).finish();
        let original = std::panic::take_hook();
        let ran_default = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = ran_default.clone();
        std::panic::set_hook(Box::new(move |_| flag.store(true, std::sync::atomic::Ordering::SeqCst)));
        install_panic_hook();
        tracing::subscriber::with_default(subscriber, || {
            let _ = std::panic::catch_unwind(|| panic!("a test panic"));
        });
        std::panic::set_hook(original);
        let text = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(text.contains("processing worker panicked") && text.contains("a test panic"), "{text}");
        assert!(ran_default.load(std::sync::atomic::Ordering::SeqCst), "the earlier hook ran");
    }

    #[test]
    fn the_notice_of_a_failed_job_names_the_job() {
        let notice = failure_notice("j7");
        assert_eq!(notice.job.as_deref(), Some("j7"));
        assert!(notice.meeting.is_none() && notice.call_app.is_none());
        // The QA bridge and the host pass the notice as JSON.
        let back: events::Notice = serde_json::from_value(serde_json::to_value(&notice).unwrap()).unwrap();
        assert_eq!(back.job.as_deref(), Some("j7"));
    }

    #[test]
    fn the_notes_guard_accepts_only_what_core_wrote() {
        assert!(core_wrote_these_notes("- a\n- b\n", Some("a\nb")));
        assert!(core_wrote_these_notes("", Some("a")));
        assert!(core_wrote_these_notes("", None));
        assert!(!core_wrote_these_notes("- a\n- edited in Obsidian", Some("a")));
        assert!(!core_wrote_these_notes("- something", None));
    }
}
