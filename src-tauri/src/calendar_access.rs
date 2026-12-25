//! Calendars access for "Start notes from my calendar" (D67).
//!
//! The pinned minutes-core helper (`calendar-events`) reads events but never asks for
//! access. Margin asks in its own process, so the macOS prompt names Margin. The Swift
//! bridge `calendar/calendar-access.swift` starts the prompt on the main thread. Then this
//! module asks core's `--status` probe once a second, until macOS has an answer or 2
//! minutes pass. The probe never prompts and never reads an event.
//!
//! `request` blocks. Call it from a blocking task, never from the main thread or an
//! async executor thread. The wait logic is a pure function with injected status, sleep
//! and clock, so a test needs no helper and no calendar.

use minutes_core::calendar::CalendarAccess;
use std::time::Duration;

/// How long Margin waits for the person to answer the macOS prompt.
const WAIT: Duration = Duration::from_secs(120);
/// How often Margin asks for the status while it waits.
const POLL: Duration = Duration::from_secs(1);

/// The result of asking for Calendars access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access {
    /// Full access: Margin can read events.
    Granted,
    /// The person refused.
    Denied,
    /// A policy (MDM or parental controls) blocks Calendars.
    Restricted,
    /// Add-only access. Reads return nothing.
    WriteOnly,
    /// The prompt got no answer in time.
    NoAnswer,
    /// No helper, no status, or not macOS.
    Unavailable,
}

impl Access {
    /// One plain sentence for the UI. `None` when access is granted.
    pub fn message(self) -> Option<&'static str> {
        match self {
            Access::Granted => None,
            Access::WriteOnly => Some(concat!(app_name!(), " needs full access to read events. Choose Full Access for ", app_name!(), " in System Settings → Privacy & Security → Calendars.")),
            Access::Denied => Some(concat!("Calendars access is off for ", app_name!(), ". Turn it on in System Settings → Privacy & Security → Calendars.")),
            Access::Restricted => Some(concat!("A policy on this Mac blocks Calendars access for ", app_name!(), ".")),
            Access::NoAnswer => Some("macOS did not answer the Calendars question. Try again."),
            Access::Unavailable => Some(concat!(app_name!(), " cannot read the calendar on this computer.")),
        }
    }
}

/// The answer for a status that is final. `None` while macOS has not decided.
fn decided(status: CalendarAccess) -> Option<Access> {
    match status {
        CalendarAccess::FullAccess => Some(Access::Granted),
        CalendarAccess::WriteOnly => Some(Access::WriteOnly),
        CalendarAccess::Denied => Some(Access::Denied),
        CalendarAccess::Restricted => Some(Access::Restricted),
        // The helper can also answer Unknown for one slow probe, so keep asking.
        CalendarAccess::NotDetermined | CalendarAccess::Unknown => None,
    }
}

/// Asks `status` until it is final or `limit` has passed on `elapsed`. `sleep` waits one
/// poll step. The status is read at least once, and once more after each sleep.
fn wait_for_answer(
    mut status: impl FnMut() -> CalendarAccess,
    mut sleep: impl FnMut(),
    mut elapsed: impl FnMut() -> Duration,
    limit: Duration,
) -> Access {
    loop {
        if let Some(answer) = decided(status()) {
            return answer;
        }
        if elapsed() >= limit {
            return Access::NoAnswer;
        }
        sleep();
    }
}

/// What the QA bridge and the developer CLI get. They never raise a macOS prompt (D11), so they
/// never call `request`.
pub const REFUSED_IN_BRIDGE: &str = concat!("The QA bridge cannot ask for Calendars access. Turn this on in the ", app_name!(), " app.");

/// The asker for a caller that has no app: it refuses.
pub fn refuse_in_bridge() -> Result<Access, String> {
    Err(REFUSED_IN_BRIDGE.into())
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// `calendar/calendar-access.swift`. Main thread only. False when no prompt will show.
    fn margin_request_calendar_access() -> bool;
}

/// Asks for full Calendars access and waits for the answer (up to 2 minutes).
#[cfg(target_os = "macos")]
pub fn request(app: &tauri::AppHandle) -> Access {
    match minutes_core::calendar::calendar_access_status() {
        CalendarAccess::NotDetermined => {}
        // No helper: the status is Unknown, and a prompt could not be read back.
        CalendarAccess::Unknown => return Access::Unavailable,
        other => return decided(other).unwrap_or(Access::Unavailable),
    }
    let started = app.run_on_main_thread(|| {
        // Safety: the Swift bridge must run on the main thread, and this closure does.
        unsafe { margin_request_calendar_access() };
    });
    if started.is_err() {
        return Access::Unavailable;
    }
    let clock = std::time::Instant::now();
    wait_for_answer(minutes_core::calendar::calendar_access_status, || std::thread::sleep(POLL), || clock.elapsed(), WAIT)
}

/// Windows and other systems have no Calendars access to ask for.
#[cfg(not(target_os = "macos"))]
pub fn request(_app: &tauri::AppHandle) -> Access {
    Access::Unavailable
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A clock that moves only when the test sleeps, one poll step each time.
    fn run(statuses: Vec<CalendarAccess>) -> (Access, u32) {
        let now = Cell::new(Duration::ZERO);
        let reads = Cell::new(0u32);
        let mut list = statuses.into_iter();
        let answer = wait_for_answer(
            || {
                reads.set(reads.get() + 1);
                list.next().unwrap_or(CalendarAccess::NotDetermined)
            },
            || now.set(now.get() + POLL),
            || now.get(),
            WAIT,
        );
        (answer, reads.get())
    }

    #[test]
    fn a_final_status_answers_at_once() {
        assert_eq!(run(vec![CalendarAccess::FullAccess]), (Access::Granted, 1));
        assert_eq!(run(vec![CalendarAccess::Denied]).0, Access::Denied);
        assert_eq!(run(vec![CalendarAccess::Restricted]).0, Access::Restricted);
        assert_eq!(run(vec![CalendarAccess::WriteOnly]).0, Access::WriteOnly);
    }

    #[test]
    fn it_waits_while_the_status_is_not_decided() {
        let (answer, reads) = run(vec![CalendarAccess::NotDetermined, CalendarAccess::Unknown, CalendarAccess::NotDetermined, CalendarAccess::FullAccess]);
        assert_eq!((answer, reads), (Access::Granted, 4));
    }

    #[test]
    fn it_gives_up_after_the_limit() {
        let (answer, reads) = run(vec![]);
        assert_eq!(answer, Access::NoAnswer);
        // One read at 0 s, then one after each of the 120 one-second sleeps.
        assert_eq!(reads, 121);
    }

    #[test]
    fn only_a_granted_answer_has_no_message() {
        for access in [Access::Denied, Access::Restricted, Access::WriteOnly, Access::NoAnswer, Access::Unavailable] {
            assert!(access.message().is_some(), "{access:?}");
        }
        assert_eq!(Access::Granted.message(), None);
        assert!(Access::WriteOnly.message().unwrap().contains("full access"));
        assert!(Access::Denied.message().unwrap().contains("Privacy & Security → Calendars"));
    }
}
