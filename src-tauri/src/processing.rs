//! Post-recording processing (transcribe, diarize, summarize, write the Markdown). It runs in
//! a child process, as in both upstream frontends: whisper and ONNX get their own address
//! space, and processing keeps going if the window is closed.

use crate::recorder::LiveLine;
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
    let mut cfg = corecfg::load();
    // The meeting opens as soon as the transcript and speakers are done; Margin writes the
    // summary afterwards, in the app (DECISIONS.md D40). A long meeting no longer waits
    // minutes for its summary before you can read it.
    // The wiki takes decisions and action items from the summary. When Margin writes one
    // later, it updates the wiki then (summaries.rs), so the worker leaves the wiki alone and
    // the meeting gets one log entry, not two. A summary that fails, or a meeting with no
    // speech, still reaches the wiki (summaries::ingest_without_summary, D70).
    if crate::summaries::wiki_waits_for_summary(&cfg) {
        cfg.knowledge.enabled = false;
    }
    cfg.summarization.engine = "none".into();
    // Held until the queue is empty and the worker returns. A refused request does not stop
    // the transcript (D97).
    let _awake = crate::power::KeepAwake::new("Margin is transcribing a meeting");
    let facts = crate::jobfacts::Worker::start(Some(cfg.transcription.model.clone()), Some(cfg.transcription.engine.clone()));
    // The jobs this worker ran: the ids that core reported, each one once.
    let mut ran: std::collections::HashSet<String> = std::collections::HashSet::new();
    let code = match jobs::process_pending_jobs(&cfg, |job| {
        tracing::info!(id = %job.id, state = ?job.state, "job update");
        ran.insert(job.id.clone());
        facts.update(job);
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
    facts.finish();
    minutes_core::hooks::drain(minutes_core::hooks::HOOK_DEADLINE);
    // The one line that says the worker ended on its own. A worker that has no such line
    // was killed, or crashed.
    tracing::info!(exit_code = code, jobs = ran.len(), "processing worker finished");
    code
}

pub fn spawn_worker() {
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
    if let Ok(log) = log {
        if let Ok(clone) = log.try_clone() {
            cmd.stdout(clone);
        }
        cmd.stderr(log);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    crate::win::detach(&mut cmd);
    match minutes_core::spawn_reaped(&mut cmd) {
        Ok(_) => tracing::info!("processing worker started"),
        Err(error) => tracing::error!(%error, "could not start processing worker"),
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

pub fn live_draft(job_id: &str) -> Vec<LiveLine> {
    std::fs::read(live_draft_path(job_id))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// The job that core may still write `path` for, if any.
fn active_job_for(path: &Path) -> Option<jobs::ProcessingJob> {
    jobs::active_jobs()
        .into_iter()
        .find(|j| j.output_path.as_deref().is_some_and(|o| same_file(Path::new(o), path)))
}

/// Edits that rewrite the meeting file (title, speakers, action items, summary, Trash)
/// wait until core is done with it. A write in between makes core's last rewrite fail.
pub fn ensure_not_processing(path: &Path) -> Result<(), String> {
    match active_job_for(path) {
        Some(_) => Err("Margin is still finishing this meeting. Try again when it's done.".into()),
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
pub fn save_notes(path: &Path, notes: &str) -> Result<(), String> {
    let drafts = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((id, failed)) = notes_job_for(path) {
        // An empty draft is kept too: it means "the notes were cleared".
        crate::fsutil::write_atomic(&notes_draft_path(&id), notes.as_bytes(), Some(0o600)).map_err(|e| e.to_string())?;
        if !failed {
            return Ok(());
        }
    }
    drop(drafts);
    crate::summaries::save_notes(&path.display().to_string(), notes, || library::replace_notes(path, notes))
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
        .title("Margin is still transcribing")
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
    format!("{what} If you quit now, transcription can stop and start again from the beginning when you open Margin.")
}

pub fn job_views() -> Vec<JobView> {
    jobs::display_jobs(Some(30), true)
        .into_iter()
        .map(|j| JobView {
            times: JobTimes::of(&j),
            draft: std::fs::read_to_string(notes_draft_path(&j.id)).ok(),
            title: shown_title(&paths::drafts_dir(), &j.id, j.title),
            id: j.id,
            state: j.state,
            stage: j.stage,
            output_path: j.output_path,
            created_at: j.created_at.to_rfc3339(),
            error: j.error,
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

/// The newest job that wrote the meeting file at `path`, active or archived.
pub fn job_for(path: &Path) -> Option<jobs::ProcessingJob> {
    let key = path_key(&path.to_string_lossy());
    if let Some(found) = newest_job(&jobs::list_jobs(), &key) {
        return Some(found.clone());
    }
    // The archive listing reads one file per finished job. Keep it until the archive
    // folder changes, as the jobs watcher does (D32).
    static ARCHIVE: Mutex<Option<(Option<std::time::SystemTime>, Vec<jobs::ProcessingJob>)>> = Mutex::new(None);
    let stamp = std::fs::metadata(jobs::archive_dir()).and_then(|m| m.modified()).ok();
    let mut cache = ARCHIVE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.as_ref().map(|(s, _)| s) != Some(&stamp) {
        let finished = jobs::display_jobs(None, true).into_iter().filter(|j| j.state.is_terminal()).collect();
        *cache = Some((stamp, finished));
    }
    cache.as_ref().and_then(|(_, all)| newest_job(all, &key)).cloned()
}

/// Of the jobs that wrote `key`, the newest. A file can have more than one job when it was
/// processed again.
fn newest_job<'a>(all: &'a [jobs::ProcessingJob], key: &str) -> Option<&'a jobs::ProcessingJob> {
    all.iter().filter(|j| j.output_path.as_deref().is_some_and(|p| path_key(p) == key)).max_by_key(|j| j.created_at)
}

#[cfg(test)]
fn newest_for(all: &[jobs::ProcessingJob], key: &str) -> Option<JobTimes> {
    newest_job(all, key).map(JobTimes::of)
}

/// One spelling per file: /tmp and /private/tmp, or a symlinked folder, name the same file.
fn path_key(path: &str) -> String {
    std::fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string())
}

/// Polls job files, pushes changes to the UI, and puts the user's exact notes into the
/// finished meeting file.
///
/// Each second it reads only the active job files (usually none) and the timestamps of the
/// archive and drafts folders. The full listing, which reads every archived job, runs only
/// when one of those changed (docs/perf.md).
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
            let mut last: HashMap<String, JobView> = HashMap::new();
            let mut last_key = None;
            let mut first = true;
            let mut idle_polls = 0u32;
            loop {
                // list_jobs also re-queues jobs whose worker died, so it runs every poll.
                let active = jobs::list_jobs();
                let key = change_key(&active);
                if last_key.as_ref() != Some(&key) {
                    last_key = Some(key);
                    let views = job_views();
                    let mut changed = false;
                    for view in &views {
                        let before = last.get(&view.id);
                        if before != Some(view) {
                            changed = true;
                            if view.state.is_terminal() {
                                // Announce a job once, when it ends. A later change of its view
                                // (a draft or a title marker that `finish` removed) runs
                                // `finish` again, with no second notice.
                                let ended = before.map_or(true, |old| old.state != view.state);
                                finish(view, !first && ended);
                            }
                        }
                    }
                    first = false;
                    if changed || views.len() != last.len() {
                        events::emit("jobs", &views);
                        last = views.into_iter().map(|v| (v.id.clone(), v)).collect();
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
        body: "Open Margin to see why and try again.".into(),
        meeting: None,
        call_app: None,
        job: Some(job_id.to_string()),
        calendar: None,
    }
}

/// `announce` is false on the first poll, so old jobs from the archive don't each fire
/// "meeting-ready". Their leftover drafts are still restored.
fn finish(job: &JobView, announce: bool) {
    if announce && job.state == JobState::Failed {
        events::notify(failure_notice(&job.id));
    }
    let Some(output) = job.output_path.as_deref() else {
        return;
    };
    settle_title(&paths::drafts_dir(), &job.id, job.state, Path::new(output), library::set_title);
    // A failed job may be retried, and a retry rewrites the file. Keep the drafts until a
    // run succeeds, and put a copy of the notes in the file it wrote, if any.
    if job.state == JobState::Failed {
        copy_notes_to_failed(job, Path::new(output));
        return;
    }
    if !matches!(job.state, JobState::Complete | JobState::NeedsReview) {
        return;
    }
    restore_notes(job, Path::new(output));
    // Before the scrub and the summary read the file: the held spans and the snapshots.
    crate::capturelog::apply(&job.id, Path::new(output));
    let _ = std::fs::remove_file(live_draft_path(&job.id));
    let untitled = std::fs::remove_file(untitled_marker(&job.id)).is_ok();
    // Only a job queued by this Margin and not cleaned yet: the first poll at launch passes
    // every archived job here, and the scrub must never rewrite a meeting that was done.
    let fresh = std::fs::remove_file(clean_marker(&job.id)).is_ok();
    let no_speech = fresh && clean_transcript(Path::new(output), untitled);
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
            title: "Meeting ready".into(),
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
    if no_speech {
        tracing::info!("no speech in the meeting; no summary or title is made from nothing");
        let output = output.to_string();
        std::thread::spawn(move || crate::summaries::ingest_without_summary(Path::new(&output)));
    } else {
        crate::summaries::summarize_in_background(output.to_string(), untitled);
    }
}

/// Before the summary reads the transcript: remove what Whisper made up (D71, D90), say so
/// when nothing real is left (D91), and cut a title that core ended with "..." (D92). Returns
/// true for a meeting with no speech. The worker synced the derived views (the vault copy)
/// before these edits, so they sync again.
fn clean_transcript(path: &Path, untitled: bool) -> bool {
    let removed = crate::scrub::clean_file(path).unwrap_or_else(|error| {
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
fn restore_notes(job: &JobView, out: &Path) {
    let _drafts = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
    let draft = notes_draft_path(&job.id);
    let Ok(notes) = std::fs::read_to_string(&draft) else {
        return;
    };
    // Core wrote the notes sent with Stop, as cleaned bullets. If the section differs from
    // that, someone (Obsidian, say, while Margin was closed) edited it since: theirs wins.
    let queued = jobs::load_job(&job.id).and_then(|j| j.user_notes);
    if !core_wrote_these_notes(&library::notes_section(out).unwrap_or_default(), queued.as_deref()) {
        tracing::info!(job = %job.id, "notes changed since processing; keeping them");
        let _ = std::fs::remove_file(&draft);
        return;
    }
    match library::replace_notes(out, &notes) {
        Ok(()) => {
            let _ = std::fs::remove_file(&draft);
        }
        Err(error) => tracing::warn!(%error, job = %job.id, "could not restore notes"),
    }
}

/// A job that failed after it wrote the meeting file: copy its notes draft into the file,
/// and keep the draft for a retry. Notes edited in the file since (Obsidian) win, as in
/// `restore_notes`.
fn copy_notes_to_failed(job: &JobView, out: &Path) {
    let _drafts = DRAFTS.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(notes) = std::fs::read_to_string(notes_draft_path(&job.id)) else { return };
    let Some(written) = library::notes_section(out) else { return };
    let queued = jobs::load_job(&job.id).and_then(|j| j.user_notes);
    if !core_wrote_these_notes(&written, queued.as_deref()) {
        return;
    }
    if let Err(error) = library::replace_notes(out, &notes) {
        tracing::warn!(%error, job = %job.id, "could not copy notes into the file of a failed job");
    }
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
