//! Puts a meeting in its folder when core is done with it (D107).
//!
//! Core writes every new meeting directly in the meetings folder, which is Not sorted. So a
//! meeting has no Claude account until this module, or the user, moves it. That happens
//! before the summary starts (`processing::finish`).
//!
//! - The user chose a folder while core still worked: `drafts/<job>.folder` holds it.
//! - Else the user said which calendar event the recording is of, with a click on Margin's
//!   message or on the question in the window (calendar/suggest.rs). Then the calendar and the
//!   invited people decide (calendar/merge.rs, D118).
//! - Else the meeting stays in Not sorted. A start by hand never sorts itself. A guess from the
//!   time of an event put private recordings into the wrong folder in three reviews.
//!
//! The rules below are only for "Sort them now", which the user clicks. It is for the meetings
//! from before.

use crate::calendar::{sources, suggest};
use crate::folders::{self, Place, Store};
use crate::moves::{self, Report, Target};
use crate::{events, library, paths};
use minutes_core::markdown::split_frontmatter;
use std::path::{Path, PathBuf};

fn marker(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.folder"))
}

/// Remember the folder for a meeting that core still finishes.
pub fn wait(job_id: &str, place: &Place) -> Result<(), String> {
    crate::fsutil::write_atomic(&marker(job_id), place.id().as_bytes(), Some(0o600)).map_err(|e| e.to_string())
}

pub fn is_waiting(job_id: &str) -> bool {
    marker(job_id).exists()
}

/// Read and remove the choice.
pub fn take(job_id: &str) -> Option<Place> {
    let id = std::fs::read_to_string(marker(job_id)).ok()?;
    std::fs::remove_file(marker(job_id)).ok()?;
    Some(Place::from_id(id.trim()))
}

/// The place that the meeting of a job goes to, when Margin knows it already: the choice of the
/// user, or the calendar event that the user clicked. `place` asks the same two at the end. The
/// home page shows the job there (D140).
pub fn known(job_id: &str) -> Option<String> {
    if let Ok(id) = std::fs::read_to_string(marker(job_id)) {
        return Some(id.trim().to_string());
    }
    let pending = suggest::peek(job_id)?;
    let store = folders::load();
    store.started.then(|| pending.seen.folder(&sources::load(), &store)).flatten()
}

/// The meetings that wait for their folder, as (meeting file, place).
pub fn waiting() -> Vec<(PathBuf, Place)> {
    let Ok(entries) = std::fs::read_dir(paths::drafts_dir()) else { return vec![] };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = name.strip_suffix(".folder")?;
            let out = minutes_core::jobs::load_job(id)?.output_path?;
            Some((PathBuf::from(out), Place::from_id(std::fs::read_to_string(entry.path()).ok()?.trim())))
        })
        .collect()
}

/// Called once when a job ended. Returns where the meeting is now.
pub fn place(job_id: &str, out: &Path) -> PathBuf {
    let chosen = take(job_id);
    let pending = suggest::take(job_id);
    if let Some(event) = &pending.picked {
        if let Err(error) = library::set_event(out, None, &event.names(), &event.title) {
            tracing::warn!(%error, "could not put the people of a calendar event into the meeting");
        }
    }
    let store = folders::load();
    let by_event = || {
        let unsorted = store.place_of(&library::output_dir(), out) == Place::NotSorted;
        unsorted.then(|| pending.seen.folder(&sources::load(), &store)).flatten().map(Place::Folder)
    };
    let Some(place) = chosen.or_else(by_event).filter(|_| store.started) else {
        suggest::ask(out, pending);
        return out.to_path_buf();
    };
    match moves::move_meetings(&[out.display().to_string()], &Target::To(place)) {
        Ok(Report { failed, .. }) if !failed.is_empty() => {
            events::emit("error-toast", format!("A meeting stays in Not sorted. {}", failed[0].error));
        }
        Err(error) => events::emit("error-toast", format!("A meeting stays in Not sorted. {error}")),
        _ => {}
    }
    moves::follow(out)
}

// ---------------------------------------------------------------- rules

/// An event of the calendars near the start of a meeting.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub title: String,
    /// Seconds since 1970.
    pub start: f64,
    pub end: f64,
    pub emails: Vec<String>,
}

/// What the meeting file says about its event.
#[derive(Debug, Default, PartialEq)]
struct Invite {
    /// The title of the event that core matched, or None when it matched none.
    event: Option<String>,
    start: Option<f64>,
    /// Attendees that core could only name by their address.
    emails: Vec<String>,
}

fn invite_of(content: &str) -> Invite {
    let (fm, _) = split_frontmatter(content);
    let fm: serde_yaml::Value = serde_yaml::from_str(fm).unwrap_or(serde_yaml::Value::Null);
    let text = |key: &str| fm.get(key).and_then(|v| v.as_str()).map(String::from);
    let attendees = fm.get("attendees").and_then(|v| v.as_sequence()).cloned().unwrap_or_default();
    Invite {
        // Core writes the empty title of "no event" too.
        event: text("calendar_event").filter(|title| !title.trim().is_empty()),
        start: text("date").and_then(|d| chrono::DateTime::parse_from_rfc3339(&d).ok()).map(|d| d.timestamp() as f64),
        emails: attendees.iter().filter_map(|a| a.as_str()).filter(|a| a.contains('@') && !a.contains(char::is_whitespace)).map(String::from).collect(),
    }
}

/// The 2 hours on each side of a start that core looks at.
const NEAR: i64 = 2 * 60 * 60;

/// How long before its start an event can begin a recording and still count as the same time.
const EARLY: f64 = 10.0 * 60.0;

/// The event is on when the recording starts, or starts soon after.
fn is_now(event: &Event, start: f64) -> bool {
    event.start <= start + EARLY && event.end > start
}

/// The folder for an invite. The event is the one that the file names: the same title and the
/// nearest start. It must also be at the time of the recording. When no event passes, the answer
/// is None, also when the file has addresses, because they came from that event.
///
/// Another event at the same time that belongs to another folder makes the answer unsure. Then
/// it is None too.
fn decide(store: &Store, invite: &Invite, events: &[Event]) -> Option<String> {
    let mut emails = invite.emails.clone();
    if let Some(title) = &invite.event {
        let start = invite.start?;
        let same = events.iter().filter(|e| e.title.trim() == title.trim());
        let nearest = same.min_by(|a, b| (a.start - start).abs().total_cmp(&(b.start - start).abs()))?;
        if !is_now(nearest, start) {
            return None;
        }
        emails.extend(nearest.emails.iter().cloned());
    }
    let id = folders::match_rules(store, &emails)?;
    let start = invite.start.unwrap_or(f64::NAN);
    let rival = events
        .iter()
        .filter(|e| is_now(e, start))
        .filter(|e| !e.emails.is_empty())
        .any(|e| folders::matches_other(store, &e.emails, &id));
    (!rival).then_some(id)
}

/// `near` gives the events around a time.
fn by_rules(store: &Store, path: &Path, near: impl Fn(i64) -> Vec<crate::calendar::Event>) -> Option<String> {
    if store.folders.iter().all(|f| f.rules.is_empty()) {
        return None;
    }
    let invite = invite_of(&crate::fsutil::read_meeting(path).ok()?);
    let sources = sources::load();
    let near = match (&invite.event, invite.start) {
        (Some(_), Some(start)) => near(start as i64),
        _ => vec![],
    };
    let events: Vec<Event> = near.iter().map(|e| Event { title: e.title.clone(), start: e.start as f64, end: e.end as f64, emails: e.emails() }).collect();
    let id = decide(store, &invite, &events)?;
    // A calendar that says something else wins. When a calendar can say something and the event
    // is not there any more, nobody knows what it would say.
    let title = invite.event.as_deref().map(str::trim);
    let mut same = near.iter().filter(|e| Some(e.title.trim()) == title).peekable();
    let unknown = title.is_some() && same.peek().is_none() && sources.any_choice();
    (!unknown && same.all(|e| crate::calendar::merge::folder_of(e, &sources, store).as_deref() == Some(id.as_str()))).then_some(id)
}

/// The meetings in Not sorted that the rules send to this folder. Meetings that are in a
/// folder or hidden stay there: a person put them there.
fn matches_of(id: &str) -> Vec<String> {
    let store = folders::load();
    let (root, jobs) = (library::output_dir(), moves::Jobs::read());
    let unsorted: Vec<_> = library::list()
        .into_iter()
        .filter(|m| store.place_of(&root, Path::new(&m.path)) == Place::NotSorted && jobs.in_work(Path::new(&m.path)).is_none())
        .collect();
    // The calendars of the Mac are read in another process, so one question covers all the
    // meetings. macOS answers for 4 years at most.
    let starts: Vec<i64> = unsorted.iter().filter_map(|m| m.date.as_deref()).filter_map(|d| chrono::DateTime::parse_from_rfc3339(d).ok()).map(|d| d.timestamp()).collect();
    let last = starts.iter().max().copied().unwrap_or(0);
    let first = starts.iter().min().copied().unwrap_or(0).max(last - 4 * 365 * 24 * 3600);
    let all = std::cell::OnceCell::new();
    let near = |at: i64| -> Vec<crate::calendar::Event> {
        let all: &Vec<_> = all.get_or_init(|| crate::calendar::events(first - NEAR..last + NEAR));
        all.iter().filter(|e| e.end > at - NEAR && e.start < at + NEAR).cloned().collect()
    };
    unsorted.into_iter().map(|m| m.path).filter(|p| by_rules(&store, Path::new(p), near).as_deref() == Some(id)).collect()
}

/// How many meetings "Sort them now" would move.
pub fn preview(id: &str) -> usize {
    matches_of(id).len()
}

pub fn sort_existing(id: &str) -> Result<Report, String> {
    moves::move_meetings(&matches_of(id), &Target::To(Place::Folder(id.into())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::tests::folder;

    fn store() -> Store {
        Store { started: true, folders: vec![folder("w", "Work", &["@example.com"]), folder("p", "Personal", &["@example.org"])], ..Store::default() }
    }

    fn event(title: &str, start: f64, emails: &[&str]) -> Event {
        Event { title: title.into(), start, end: start + 1800.0, emails: emails.iter().map(|e| e.to_string()).collect() }
    }

    fn invite(title: &str, start: f64) -> Invite {
        Invite { event: Some(title.into()), start: Some(start), emails: vec![] }
    }

    #[test]
    fn the_event_that_core_matched_decides() {
        let events = [event("Sync", 1000.0, &["maya@example.com"]), event("Sync", 90_000.0, &["sam@example.org"])];
        assert_eq!(decide(&store(), &invite("Sync", 1010.0), &events).as_deref(), Some("w"));
        assert_eq!(decide(&store(), &invite("Sync", 90_010.0), &events).as_deref(), Some("p"), "the nearest one");
        assert_eq!(decide(&store(), &invite("Other", 1010.0), &events), None, "no event with this title");
        assert_eq!(decide(&store(), &Invite::default(), &events), None, "a meeting with no event");
    }

    /// The addresses in the file came from the event. They do not decide without it.
    #[test]
    fn an_event_that_is_gone_or_at_another_time_does_not_decide() {
        let named = Invite { emails: vec!["maya@example.com".into()], ..invite("Board prep", 0.0) };
        assert_eq!(decide(&store(), &named, &[]), None, "the event is gone");
        assert_eq!(decide(&store(), &named, &[event("Board prep", 6300.0, &["maya@example.com"])]), None, "the event is later");
        for (start, folder) in [(601.0, None), (600.0, Some("w")), (0.0, Some("w")), (-1799.0, Some("w")), (-1800.0, None)] {
            assert_eq!(decide(&store(), &named, &[event("Board prep", start, &[])]).as_deref(), folder, "{start}");
        }
    }

    /// You join a meeting late, or click Record some minutes before it.
    #[test]
    fn an_early_and_a_late_start_still_sort() {
        let events = [event("Sync", 6000.0, &["maya@example.com"])];
        for (start, folder) in [(5399.0, None), (5400.0, Some("w")), (6000.0, Some("w")), (7799.0, Some("w")), (7800.0, None)] {
            assert_eq!(decide(&store(), &invite("Sync", start), &events).as_deref(), folder, "{start}");
        }
    }

    /// D107: "When the event is gone, or has another title at the end, no event matches." Many
    /// events have the title "Sync", so one of another folder is often there.
    #[test]
    fn an_event_that_is_gone_is_not_replaced_by_one_with_its_title() {
        let other = [event("Sync", 5400.0, &["sam@example.org"])];
        assert_eq!(decide(&store(), &invite("Sync", 60.0), &other), None);
    }

    #[test]
    fn two_folders_at_the_same_time_give_none() {
        let s = store();
        // One event that invites people of both folders.
        assert_eq!(decide(&s, &invite("Sync", 0.0), &[event("Sync", 0.0, &["a@example.com", "b@example.org"])]), None);
        // Two events at once, for two folders: the match by time can be the wrong one.
        let both = [event("Sync", 0.0, &["a@example.com"]), event("Lunch", 300.0, &["b@example.org"])];
        assert_eq!(decide(&s, &invite("Sync", 0.0), &both), None);
        // The other event is over, or has no rule.
        let over = [event("Sync", 3600.0, &["a@example.com"]), event("Lunch", 0.0, &["b@example.org"])];
        assert_eq!(decide(&s, &invite("Sync", 3600.0), &over).as_deref(), Some("w"));
        let plain = [event("Sync", 0.0, &["a@example.com"]), event("Focus", 0.0, &["c@example.net"])];
        assert_eq!(decide(&s, &invite("Sync", 0.0), &plain).as_deref(), Some("w"));
    }

    #[test]
    fn an_address_in_the_attendees_counts_without_a_calendar() {
        let file = "---\ntitle: T\ntype: meeting\ndate: 2026-11-10T10:00:00+00:00\nattendees:\n- Maya Chen\n- daniel@example.com\n---\n";
        let none = invite_of(&file.replace("attendees:", "calendar_event: ''\nattendees:"));
        assert_eq!(none.event, None, "an added file has the empty event");
        let i = invite_of(file);
        assert_eq!((i.emails.as_slice(), i.event.as_deref(), i.start), (&["daniel@example.com".to_string()][..], None, Some(1_794_304_800.0)));
        assert_eq!(decide(&store(), &i, &[]).as_deref(), Some("w"));
    }
}
