//! *After each meeting, run this command*: when the command of the user starts (D224).
//!
//! Core runs `hooks.post_record` in the worker, right after the transcript. At that moment the
//! last typed notes, the clean-up and the summary are not in the file. So the worker does not
//! run it (processing.rs `worker_config`), and Margin does, once, when the first summary is
//! written or will not come.
//!
//! What is owed is in the list of the summary queue, on disk. So a summary that waits for a
//! recording, a second try, a move or a new start of Margin does not lose the command.
//!
//! The command runs in a process of its own, as it did in the worker: it goes on when Margin
//! closes. With folders it does not run, because it would get a meeting of any account (D107).

use crate::{claude_job, corecfg, paths, summary_queue};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FLAG: &str = "--after-meeting";

/// Meetings whose first summary step still runs in this process.
static FIRST_STEPS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Held while a new meeting gets its first summary. After it, the command runs, or it waits
/// for the next try of the summary.
pub struct FirstStep(PathBuf);

impl Drop for FirstStep {
    fn drop(&mut self) {
        let mut steps = FIRST_STEPS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = steps.iter().position(|p| *p == self.0) {
            steps.remove(at);
        }
        drop(steps);
        run_due();
    }
}

pub(crate) fn in_first_step(path: &Path) -> bool {
    FIRST_STEPS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| crate::processing::same_file(&crate::moves::follow(p), path))
}

/// A new meeting is ready. Call this before its first summary starts.
pub fn begin(path: &Path) -> FirstStep {
    FIRST_STEPS.lock().unwrap_or_else(|e| e.into_inner()).push(path.to_path_buf());
    if may_run(&corecfg::load()) {
        summary_queue::owe_command(path);
    }
    FirstStep(path.to_path_buf())
}

fn may_run(cfg: &minutes_core::config::Config) -> bool {
    cfg.hooks.post_record.as_deref().is_some_and(|command| !command.trim().is_empty()) && !crate::folders::load().started
}

/// Start the command for each meeting that waits for nothing more.
pub fn run_due() {
    let due = summary_queue::take_due_commands();
    if due.is_empty() || !may_run(&corecfg::load()) {
        return;
    }
    if let Err(error) = start(&due) {
        tracing::warn!(%error, "the command after a meeting did not start; Margin tries again");
        due.iter().for_each(|path| summary_queue::owe_command(Path::new(path)));
    }
}

fn start(meetings: &[String]) -> std::io::Result<()> {
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command.arg(FLAG).args(meetings).current_dir(paths::state_dir()).stdin(std::process::Stdio::null());
    crate::processing::start_to_outlive_margin(&mut command, None)
}

/// `margin --after-meeting <file>…`: the command, once for each file, one at a time.
pub fn child(meetings: &[String]) -> i32 {
    // The first folder and the first Hide wait for this process.
    let Some(_open) = claude_job::before_wall() else {
        tracing::info!("the command after a meeting did not run: there are folders (D107)");
        return 0;
    };
    #[cfg(windows)]
    if let Err(error) = crate::win::take_children_along() {
        tracing::warn!(%error, "the command after a meeting does not hold its programs");
    }
    let cfg = corecfg::load();
    for meeting in meetings {
        minutes_core::pipeline::run_post_record_hook(&cfg, Path::new(meeting));
        minutes_core::hooks::drain(minutes_core::hooks::HOOK_DEADLINE * 2);
    }
    // The command can start a program that goes on.
    #[cfg(windows)]
    if let Err(error) = crate::win::let_children_go() {
        tracing::warn!(%error, "a program that the command started ends with it");
    }
    0
}
