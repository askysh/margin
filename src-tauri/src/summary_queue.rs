//! A meeting whose first summary failed gets one in the background (D218).
//!
//! The first summary of a new meeting runs right after processing (summaries.rs) and used to
//! be the only try. Between 24 Nov and 19 Dec, 34 of the 42 meetings Margin recorded stayed
//! transcript-only, 32 of them with 300 words or more, because one chunk of one
//! request ran past a fixed 2 minutes and core dropped the whole summary.
//!
//! A new meeting goes into this queue just before its first summary (`expect_summary`), and
//! leaves it when that is written. So a Quit in the middle does not lose the summary. An old
//! meeting with no summary is not in it, because its summary would use the plan of the user
//! without a question. The queue looks
//! at every launch and every two minutes after, newest first, and writes the summaries one at a
//! time with the same call as the Summarize button. It waits while a recording, a
//! transcription or another summary is running, while Ollama is not answering, and while the
//! Claude account of the meeting is signed out. A recording that starts stops its run. A
//! meeting is tried three times, 10 minutes and then an hour apart, and then left to the
//! Summarize button. The tries are kept in `state/summary-queue.json`.

use crate::{claude_job, corecfg, library, paths, processing, recorder::recorder, summaries, wall};
use minutes_core::resummarize::AI_SECTIONS;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

pub const MAX_ATTEMPTS: u32 = 3;
const FIRST_LOOK: Duration = Duration::from_secs(90);
const LOOK_EVERY: Duration = Duration::from_secs(120);

/// How long to wait before the next try, after `attempts` failed ones. None: stop trying.
fn wait_after(attempts: u32) -> Option<Duration> {
    match attempts {
        0 => Some(Duration::ZERO),
        1 => Some(Duration::from_secs(10 * 60)),
        2 => Some(Duration::from_secs(60 * 60)),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Entry {
    attempts: u32,
    last_try: u64,
    last_error: String,
    /// False in a file from the builds that put every old meeting with no summary in the queue.
    #[serde(default)]
    after_meeting: bool,
    /// The command after each meeting did not run for this meeting yet (aftermeeting.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command_since: Option<u64>,
}

type State = BTreeMap<String, Entry>;

fn is_due(entry: Option<&Entry>, now: u64) -> bool {
    let Some(entry) = entry.filter(|e| e.after_meeting) else { return false };
    wait_after(entry.attempts).is_some_and(|wait| now >= entry.last_try + wait.as_secs())
}

/// The first meeting, in the order given (newest first), that is due a try and that the
/// summary engine can have now. A meeting that waits for its account does not hold up the others.
fn pick<'a>(paths: &'a [String], state: &State, now: u64, ready: impl Fn(&str) -> bool) -> Option<&'a String> {
    paths.iter().find(|p| is_due(state.get(*p), now) && ready(p))
}

fn record_failure(state: &mut State, path: &str, error: &str, now: u64) {
    let entry = state.entry(path.to_string()).or_default();
    if !entry.after_meeting {
        *entry = Entry { after_meeting: true, command_since: entry.command_since, ..Entry::default() };
    }
    entry.attempts += 1;
    entry.last_try = now;
    entry.last_error = error.chars().take(300).collect();
}

/// True for a finished meeting with a transcript of any length and no summary: transcript-only
/// or degraded, and none of the sections that core replaces with a summary (`AI_SECTIONS`),
/// because the user can have written them. Imported notes and meetings with no speech are left
/// alone.
pub fn needs_summary(content: &str) -> bool {
    let (front, body) = minutes_core::markdown::split_frontmatter(content);
    let front: serde_yaml::Value = serde_yaml::from_str(front).unwrap_or(serde_yaml::Value::Null);
    let status = front.get("status").and_then(|s| s.as_str());
    if !matches!(status, Some("transcript-only" | "degraded")) {
        return false;
    }
    // Two sections with one name are an error here, and that meeting is left alone too.
    if AI_SECTIONS.iter().any(|name| !matches!(minutes_core::markdown::find_unique_section(body, name), Ok(None))) {
        return false;
    }
    let transcript = body.split_once("\n## Transcript").map_or("", |(_, t)| t);
    !transcript.trim().is_empty()
}

static STATE_LOCK: Mutex<()> = Mutex::new(());

fn state_path() -> std::path::PathBuf {
    paths::state_dir().join("summary-queue.json")
}

fn load_state(file: &Path) -> State {
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn change_state(file: &Path, change: impl FnOnce(&mut State)) {
    let _one_at_a_time = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The process of the command after a meeting writes the file too (aftermeeting.rs).
    let _in_all_processes = crate::locks::wait("summary-queue");
    let mut state = load_state(file);
    change(&mut state);
    let Ok(bytes) = serde_json::to_vec_pretty(&state) else { return };
    if let Err(error) = crate::fsutil::write_atomic(file, &bytes, None) {
        tracing::warn!(%error, "could not save the summary queue");
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The first summary of a new meeting starts now. If Margin quits before it ends, the queue
/// writes it at the next start.
pub fn expect_summary(path: &Path) {
    let path = as_listed(path);
    change_state(&state_path(), |state| {
        let entry = state.entry(path).or_default();
        *entry = Entry { after_meeting: true, command_since: entry.command_since, ..Entry::default() };
    });
}

/// The first summary is written, or none is wanted any more.
pub fn no_more_tries(path: &Path) {
    let listed = as_listed(path);
    summary_done(&state_path(), |tried| tried == listed || Path::new(tried) == path);
}

/// The automatic summary of a new meeting failed. It counts as the first try, so the queue
/// looks again in 10 minutes. The meeting can have moved during the try, or gone to the Trash.
/// Then its old path must not come back into the list (D122).
pub fn note_failure(path: &str, error: &str) {
    note_failure_in(&state_path(), &as_listed(Path::new(path)), error);
}

/// The job can have another spelling of the path, for example with a link in it. The queue
/// looks for the one of the library.
fn as_listed(path: &Path) -> String {
    let now = crate::moves::follow(path);
    let listed = library::list().into_iter().map(|m| m.path).find(|listed| processing::same_file(Path::new(listed), &now));
    listed.unwrap_or_else(|| path.display().to_string())
}

fn note_failure_in(file: &Path, path: &str, error: &str) {
    let now = crate::moves::follow(Path::new(path));
    if now.is_file() {
        change_state(file, |state| record_failure(state, &now.display().to_string(), error, now_secs()));
    }
}

/// The command after each meeting waits this long at most for a summary, for example while
/// Claude is signed out. Then it gets the file as it is.
const COMMAND_WAITS: u64 = 24 * 60 * 60;

/// The command after each meeting must run for this meeting (aftermeeting.rs).
pub fn owe_command(path: &Path) {
    let path = as_listed(path);
    change_state(&state_path(), |state| state.entry(path).or_default().command_since = Some(now_secs()));
}

/// The meetings whose command must run now.
pub fn due_commands() -> Vec<String> {
    let off = corecfg::load().summarization.engine == "none";
    due_commands_in(&state_path(), now_secs(), |path, entry| {
        let path = Path::new(path);
        let next_try = !off && wait_after(entry.attempts).is_some() && entry.after_meeting;
        crate::aftermeeting::in_first_step(path) || summaries::is_running_file(path) || (next_try && std::fs::read_to_string(path).is_ok_and(|c| needs_summary(&c)))
    })
}

fn due_commands_in(file: &Path, now: u64, waits: impl Fn(&str, &Entry) -> bool) -> Vec<String> {
    let late = |entry: &Entry| entry.command_since.is_some_and(|since| now >= since + COMMAND_WAITS);
    let (there, gone): (Vec<_>, Vec<_>) = load_state(file).into_iter().filter(|(_, entry)| entry.command_since.is_some()).partition(|(path, _)| Path::new(path).is_file());
    for (path, _) in gone.iter().filter(|(_, entry)| late(entry)) {
        take_command_in(file, path);
    }
    there.into_iter().filter(|(path, entry)| late(entry) || !waits(path, entry)).map(|(path, _)| path).collect()
}

/// The command of this meeting starts now. True once, for the process that must start it.
pub fn take_command(path: &str) -> bool {
    take_command_in(&state_path(), path)
}

fn take_command_in(file: &Path, path: &str) -> bool {
    let mut owed = false;
    change_state(file, |state| {
        owed = state.get_mut(path).is_some_and(|entry| entry.command_since.take().is_some());
        state.retain(|_, entry| entry.after_meeting || entry.command_since.is_some());
    });
    owed
}

/// The summary is there: no more tries. The command after the meeting is still to run.
fn summary_done(file: &Path, is_meeting: impl Fn(&str) -> bool) {
    change_state(file, |state| {
        state.retain(|path, entry| !is_meeting(path) || entry.command_since.is_some());
        state.iter_mut().filter(|(path, _)| is_meeting(path)).for_each(|(_, entry)| *entry = Entry { command_since: entry.command_since, ..Entry::default() });
    });
}

/// A meeting moved: its tries go with it.
pub fn moved(from: &Path, to: &Path) {
    moved_in(&state_path(), from, to);
}

fn moved_in(file: &Path, from: &Path, to: &Path) {
    let (from, to) = (from.display().to_string(), to.display().to_string());
    if load_state(file).contains_key(&from) {
        change_state(file, |state| {
            if let Some(entry) = state.remove(&from) {
                state.insert(to, entry);
            }
        });
    }
}

/// Take a meeting that went to the Trash out of `file`, the list of tries (forget.rs, D122).
pub fn forget(file: &Path, is_source: &dyn Fn(&str) -> bool) {
    if load_state(file).keys().any(|path| is_source(path)) {
        change_state(file, |state| state.retain(|path, _| !is_source(path)));
    }
}

/// Meetings of the queue that still need a summary, newest first.
fn meetings_without_summary(state: &State) -> Vec<String> {
    library::list()
        .into_iter()
        .filter(|m| state.contains_key(&m.path))
        .filter(|m| m.conflict_of.is_none() && matches!(m.status.as_deref(), Some("transcript-only" | "degraded")))
        .filter(|m| std::fs::read_to_string(&m.path).is_ok_and(|c| needs_summary(&c)))
        .map(|m| m.path)
        .collect()
}

/// The user is waiting for something else, or the model is not there to ask.
fn busy_elsewhere() -> bool {
    if recorder().is_recording() || processing::busy() || summaries::any_running() {
        return true;
    }
    let cfg = corecfg::load();
    match cfg.summarization.engine.as_str() {
        "none" => true,
        "ollama" => !summaries::ollama_models(&cfg.summarization.ollama_url)
            .is_some_and(|installed| installed.iter().any(|m| m == &cfg.summarization.ollama_model || m.trim_end_matches(":latest") == cfg.summarization.ollama_model)),
        _ => false,
    }
}

fn work_once() {
    if busy_elsewhere() {
        return;
    }
    let state = load_state(&state_path());
    let waiting = meetings_without_summary(&state);
    // The step of a new meeting writes its first summary itself.
    let ready = |path: &str| !crate::aftermeeting::in_first_step(Path::new(path)) && wall::ready(&corecfg::load(), &crate::moves::follow(Path::new(path)));
    let Some(path) = pick(&waiting, &state, now_secs(), ready).cloned() else { return };
    tracing::info!(path, waiting = waiting.len(), "summary queue: writing a summary");
    // `true`: the meeting's first summary, which may also name an untitled meeting (D92).
    match crate::commands::ops::summarize_meeting_with(path.clone(), true, None) {
        Ok(()) => {
            let now = crate::moves::follow(Path::new(&path)).display().to_string();
            summary_done(&state_path(), |tried| tried == path || tried == now);
        }
        Err(error) if error == summaries::ALREADY_WRITING => {}
        // Not a failure of the summary, so it does not use up a try.
        Err(error) if error.contains(claude_job::STOPPED_FOR_RECORDING) || !ready(&path) => {
            tracing::info!(%error, path, "summary queue: the summary waits");
        }
        Err(error) => {
            tracing::warn!(%error, path, "summary queue: the summary failed");
            note_failure(&path, &error);
            crate::events::emit("summary-status", serde_json::json!({ "path": path, "running": false, "error": error }));
        }
    }
    crate::events::refresh_tray();
}

pub fn start() {
    spawn(FIRST_LOOK, LOOK_EVERY);
}

/// Debug builds only: the bridge (devserve.rs) runs the queue when `MARGIN_SUMMARY_QUEUE_MS`
/// says how often it looks.
pub fn start_in_bridge() {
    let every = std::env::var("MARGIN_SUMMARY_QUEUE_MS").ok().and_then(|ms| ms.parse().ok()).map(Duration::from_millis);
    if let Some(every) = every.filter(|_| cfg!(debug_assertions)) {
        spawn(every, every);
    }
}

fn spawn(first: Duration, every: Duration) {
    let spawned = std::thread::Builder::new().name("margin-summary-queue".into()).spawn(move || {
        claude_job::give_way_to_recordings();
        std::thread::sleep(first);
        loop {
            work_once();
            crate::aftermeeting::run_due();
            std::thread::sleep(every);
        }
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "the summary queue did not start; Summarize still works by hand");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(status: &str, summary: bool, words: usize) -> String {
        let said = vec!["word"; words].join(" ");
        let summary = if summary { "## Summary\n\n- Done.\n\n" } else { "" };
        format!("---\ntitle: T\ntype: meeting\nstatus: {status}\n---\n\n{summary}## Transcript\n\n[SPEAKER_0 0:00] {said}\n")
    }

    #[test]
    fn a_transcript_without_a_summary_needs_one() {
        assert!(needs_summary(&file("transcript-only", false, 400)));
        assert!(needs_summary(&file("transcript-only", false, 20)), "its first summary had no lower limit either");
        assert!(needs_summary(&file("degraded", false, 400)));
    }

    #[test]
    fn finished_imported_empty_and_summarized_meetings_are_left_alone() {
        assert!(!needs_summary(&file("complete", false, 400)), "complete");
        assert!(!needs_summary(&file("imported", false, 400)), "a Granola import");
        assert!(!needs_summary(&file("no-speech", false, 400)), "no speech");
        assert!(!needs_summary(&file("transcript-only", true, 400)), "already has a summary");
        assert!(!needs_summary("---\ntitle: T\nstatus: transcript-only\n---\n\n## Transcript\n\n"), "nothing was said");
        assert!(!needs_summary("no frontmatter here\n## Transcript\nword word"), "not a meeting file");
    }

    #[test]
    fn a_meeting_with_a_section_that_a_summary_replaces_is_left_alone() {
        let plain = file("transcript-only", false, 400);
        for heading in ["Summary", "Decisions", "Action Items", "Open Questions", "Commitments"] {
            let own = plain.replace("## Transcript", &format!("## {heading}\n\n- Written by hand.\n\n## Transcript"));
            assert!(!needs_summary(&own), "{heading}");
            assert!(!needs_summary(&own.replace('\n', "\r\n")), "{heading} with CRLF");
            let twice = own.replace("## Transcript", &format!("## {heading}\n\n- Again.\n\n## Transcript"));
            assert!(!needs_summary(&twice), "{heading} twice");
        }
        assert!(needs_summary(&plain.replace("## Transcript", "## Notes\n\n- mine\n\n## Transcript")), "typed notes stay, so they do not count");
    }

    #[test]
    fn a_failed_meeting_waits_10_minutes_then_an_hour_then_stops() {
        let mut state = State::new();
        assert!(!is_due(state.get("a"), 1000), "no failure was noted: not in the queue");
        record_failure(&mut state, "a", "timeout", 1000);
        assert!(!is_due(state.get("a"), 1000 + 599), "10 minutes after the first failure");
        assert!(is_due(state.get("a"), 1000 + 600));
        record_failure(&mut state, "a", "timeout", 2000);
        assert!(!is_due(state.get("a"), 2000 + 3599));
        assert!(is_due(state.get("a"), 2000 + 3600));
        record_failure(&mut state, "a", "timeout", 9000);
        assert!(!is_due(state.get("a"), u64::MAX / 2), "three tries are all it gets");
        assert_eq!(state["a"].attempts, MAX_ATTEMPTS);
    }

    #[test]
    fn the_newest_due_meeting_goes_first_and_a_waiting_one_is_skipped() {
        let paths: Vec<String> = ["new", "mid", "old"].iter().map(|s| s.to_string()).collect();
        let mut state = State::new();
        let next = |state: &State, now| pick(&paths, state, now, |_| true).map(String::as_str);
        record_failure(&mut state, "new", "x", 500);
        record_failure(&mut state, "mid", "x", 6);
        record_failure(&mut state, "old", "x", 7);
        assert_eq!(next(&state, 8), None, "everything is waiting");
        assert_eq!(next(&state, 700), Some("mid"), "new waits 10 minutes");
        assert_eq!(next(&state, 500 + 600), Some("new"));
        assert_eq!(pick(&paths, &state, 1100, |p| p != "new").map(String::as_str), Some("mid"), "new waits for its account");
    }

    #[test]
    fn the_old_archive_and_the_entries_of_an_earlier_build_are_not_tried() {
        let paths: Vec<String> = ["archive", "tried"].iter().map(|s| s.to_string()).collect();
        let mut state: State = serde_json::from_str(r#"{"tried":{"attempts":2,"last_try":5,"last_error":"timeout"}}"#).unwrap();
        assert_eq!(pick(&paths, &state, u64::MAX / 2, |_| true), None);
        record_failure(&mut state, "tried", "x", 10);
        assert_eq!(state["tried"].attempts, 1, "a failure after a meeting starts from the first try");
        assert_eq!(pick(&paths, &state, 10 + 600, |_| true).map(String::as_str), Some("tried"));
    }

    #[test]
    fn the_tries_of_a_meeting_move_with_it() {
        let file = std::env::temp_dir().join(format!("margin-queue-moved-{}.json", std::process::id()));
        change_state(&file, |state| {
            record_failure(state, "/m/a.md", "timeout", 5);
            record_failure(state, "/m/b.md", "timeout", 6);
        });
        moved_in(&file, Path::new("/m/a.md"), Path::new("/m/Work/a.md"));
        let state = load_state(&file);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(state.keys().collect::<Vec<_>>(), ["/m/Work/a.md", "/m/b.md"]);
        assert_eq!((state["/m/Work/a.md"].attempts, state["/m/Work/a.md"].last_try), (1, 5));
    }

    #[test]
    fn a_failure_of_a_meeting_that_is_gone_is_not_noted() {
        let place = |ext: &str| std::env::temp_dir().join(format!("margin-queue-gone-{}.{ext}", std::process::id()));
        let (file, meeting) = (place("json"), place("md"));
        note_failure_in(&file, &meeting.display().to_string(), "timeout");
        assert!(!file.exists());
        std::fs::write(&meeting, "x").unwrap();
        note_failure_in(&file, &meeting.display().to_string(), "timeout");
        let noted = load_state(&file).len();
        for path in [file, meeting] {
            std::fs::remove_file(path).unwrap();
        }
        assert_eq!(noted, 1, "a meeting that is there");
    }

    /// The list is read from the disk each time, so a new start of Margin changes nothing.
    #[test]
    fn the_command_after_a_meeting_waits_for_the_last_try_and_is_given_out_once() {
        let dir = std::env::temp_dir().join(format!("margin-queue-command-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, meeting) = (dir.join("queue.json"), dir.join("m.md"));
        std::fs::write(&meeting, "x").unwrap();
        let path = meeting.display().to_string();
        let owe = |since| change_state(&file, |state| state.entry(path.clone()).or_default().command_since = Some(since));
        let due = |now, waits: &dyn Fn(&str, &Entry) -> bool| due_commands_in(&file, now, waits);
        let next_try = |_: &str, entry: &Entry| entry.after_meeting && wait_after(entry.attempts).is_some();

        owe(100);
        assert_eq!(due(101, &|_, _| true), Vec::<String>::new(), "the first summary still runs");
        change_state(&file, |state| record_failure(state, &path, "timeout", 101));
        assert_eq!(due(102, &next_try), Vec::<String>::new(), "the queue tries again");
        assert_eq!(load_state(&file)[&path].attempts, 1, "to wait uses up no try");
        change_state(&file, |state| (0..2).for_each(|_| record_failure(state, &path, "timeout", 103)));
        assert_eq!(due(104, &next_try), [path.clone()], "no more tries");
        assert_eq!(due(105, &next_try), [path.clone()], "a process that ends before the command starts loses nothing");
        assert!(take_command_in(&file, &path) && !take_command_in(&file, &path));
        assert_eq!(due(105, &next_try), Vec::<String>::new(), "once");

        change_state(&file, |state| state.clear());
        change_state(&file, |state| record_failure(state, &path, "timeout", 101));
        owe(100);
        summary_done(&file, |tried| tried == path);
        assert_eq!(due(105, &next_try), [path.clone()], "the second try wrote the summary");
        assert!(take_command_in(&file, &path) && load_state(&file).is_empty());

        owe(100);
        assert_eq!(due(100 + COMMAND_WAITS, &|_, _| true), [path.clone()], "a day is the longest wait");
        std::fs::remove_file(&meeting).unwrap();
        assert_eq!(due(101, &|_, _| false), Vec::<String>::new(), "the meetings folder can come back");
        assert_eq!(load_state(&file).len(), 1);
        assert_eq!(due(100 + COMMAND_WAITS, &|_, _| false), Vec::<String>::new());
        assert!(load_state(&file).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_state_survives_a_save_and_a_long_error_is_cut() {
        let mut state = State::new();
        record_failure(&mut state, "/m/a.md", &"e".repeat(1000), 42);
        assert_eq!(state["/m/a.md"].last_error.len(), 300);
        let back: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(back, state);
    }
}
