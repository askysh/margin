//! Puts a meeting in its folder when core is done with it (D107).
//!
//! Core writes every new meeting directly in the meetings folder, which is Not sorted. So a
//! meeting has no Claude account until this module, or the user, moves it. That happens
//! before the summary starts (`processing::finish`).
//!
//! - The user chose a folder while core still worked: `drafts/<job>.folder` holds it.
//! - Else the rules decide, from the invited addresses of the meeting's calendar event. The
//!   job names that event (D105). Its record has names and no addresses, so the addresses
//!   come from the calendar, for that one event.

use crate::folders::{self, Place, Store};
use crate::moves::{self, Report, Target};
use crate::{events, library, paths, processing};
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

/// Called once when a job ended. Returns where the meeting is now. `fresh` is false for an
/// old job that the watcher only sees again: a rule must not move that meeting.
pub fn place(job_id: &str, out: &Path, fresh: bool) -> PathBuf {
    let chosen = take(job_id);
    let store = folders::load();
    if !store.started {
        return out.to_path_buf();
    }
    let place = chosen.or_else(|| {
        let unsorted = store.place_of(&library::output_dir(), out) == Place::NotSorted;
        (fresh && unsorted).then(|| by_rules(&store, out, job_event(job_id))).flatten().map(Place::Folder)
    });
    let Some(place) = place else { return out.to_path_buf() };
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

/// An event of the calendar near the start of a meeting (calendar_people.rs).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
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
    /// The start of the event that Margin gave to the job, when there is one (D105).
    event_start: Option<f64>,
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
        event_start: None,
        start: text("date").and_then(|d| chrono::DateTime::parse_from_rfc3339(&d).ok()).map(|d| d.timestamp() as f64),
        emails: attendees.iter().filter_map(|a| a.as_str()).filter(|a| a.contains('@') && !a.contains(char::is_whitespace)).map(String::from).collect(),
    }
}

/// How long before its start an event can begin a recording and still count as the same time.
const EARLY: f64 = 10.0 * 60.0;

/// How far the start in the job record can be from the start in the calendar. The record has no
/// seconds.
const SAME_START: f64 = 60.0;

/// The title and the start of the event in the job record. An event with no title is "no event".
fn job_event(job_id: &str) -> Option<(String, f64)> {
    let event = minutes_core::jobs::load_job(job_id)?.calendar_event?;
    Some((event.title, event_start(&event.start)?)).filter(|(title, _)| !title.trim().is_empty())
}

/// Core writes the start as local time, to the minute.
fn event_start(text: &str) -> Option<f64> {
    let local = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").ok()?.and_local_timezone(chrono::Local).earliest()?;
    Some(local.timestamp() as f64)
}

/// The event is on when the recording starts, or starts soon after.
fn is_now(event: &Event, start: f64) -> bool {
    event.start <= start + EARLY && event.end > start
}

/// The folder for an invite. The event is the one that core matched: the same title, and the
/// start that the job names, else the nearest start. Core looks up to 2 hours away, so the
/// event must also be at the time of the recording. When no event passes, the answer is None,
/// also when the file has addresses, because they came from that event.
///
/// Another event at the same time that belongs to another folder makes the answer unsure,
/// because core picks between two events by time alone. Then it is None too.
fn decide(store: &Store, invite: &Invite, events: &[Event]) -> Option<String> {
    let mut emails = invite.emails.clone();
    if let Some(title) = &invite.event {
        let start = invite.start?;
        let at = invite.event_start.unwrap_or(start);
        let same = events.iter().filter(|e| e.title.trim() == title.trim());
        let nearest = same.min_by(|a, b| (a.start - at).abs().total_cmp(&(b.start - at).abs()))?;
        let is_the_one = invite.event_start.is_none_or(|named| (nearest.start - named).abs() <= SAME_START);
        if !is_the_one || !is_now(nearest, start) {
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

/// `given` is the event of the job. Core leaves out a title such as "Busy" in the file, but the
/// people in the file still came from that event.
fn by_rules(store: &Store, path: &Path, given: Option<(String, f64)>) -> Option<String> {
    if store.folders.iter().all(|f| f.rules.is_empty()) {
        return None;
    }
    let mut invite = invite_of(&crate::fsutil::read_meeting(path).ok()?);
    if let Some((title, start)) = given {
        (invite.event, invite.event_start) = (Some(title), Some(start));
    }
    let events = match (&invite.event, invite.start) {
        (Some(_), Some(start)) => crate::calendar_people::events_near(start),
        _ => vec![],
    };
    decide(store, &invite, &events)
}

/// The meetings in Not sorted that the rules send to this folder. Meetings that are in a
/// folder or hidden stay there: a person put them there.
fn matches_of(id: &str) -> Vec<String> {
    let store = folders::load();
    let root = library::output_dir();
    library::list()
        .into_iter()
        .map(|m| m.path)
        .filter(|p| store.place_of(&root, Path::new(p)) == Place::NotSorted && processing::active_job_for(Path::new(p)).is_none())
        .filter(|p| by_rules(&store, Path::new(p), None).as_deref() == Some(id))
        .collect()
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
        Invite { event: Some(title.into()), start: Some(start), event_start: None, emails: vec![] }
    }

    #[test]
    fn the_event_that_core_matched_decides() {
        let events = [event("Sync", 1000.0, &["maya@example.com"]), event("Sync", 90_000.0, &["sam@example.org"])];
        assert_eq!(decide(&store(), &invite("Sync", 1010.0), &events).as_deref(), Some("w"));
        assert_eq!(decide(&store(), &invite("Sync", 90_010.0), &events).as_deref(), Some("p"), "the nearest one");
        assert_eq!(decide(&store(), &invite("Other", 1010.0), &events), None, "no event with this title");
        assert_eq!(decide(&store(), &Invite::default(), &events), None, "a meeting with no event");
    }

    /// You click Record some minutes before the meeting, or join it late.
    #[test]
    fn an_early_and_a_late_start_still_sort() {
        let events = [event("Sync", 6000.0, &["maya@example.com"])];
        // From 10 minutes before the start to the last second. The event is 30 minutes long.
        for (start, folder) in [(5399.0, None), (5400.0, Some("w")), (5700.0, Some("w")), (6000.0, Some("w")), (7200.0, Some("w")), (7799.0, Some("w")), (7800.0, None)] {
            for event_start in [None, Some(6000.0), Some(6059.0)] {
                assert_eq!(decide(&store(), &Invite { event_start, ..invite("Sync", start) }, &events).as_deref(), folder, "{start} {event_start:?}");
            }
        }
        // Moved in the calendar since: it is not the event of the job any more.
        assert_eq!(decide(&store(), &Invite { event_start: Some(5900.0), ..invite("Sync", 6000.0) }, &events), None);
    }

    /// The addresses in the file came from the event. They do not decide without it.
    #[test]
    fn the_addresses_of_an_event_that_does_not_count_do_not_decide() {
        let named = Invite { emails: vec!["maya@example.com".into()], ..invite("Board prep", 0.0) };
        assert_eq!(decide(&store(), &named, &[]), None, "the event is gone");
        assert_eq!(decide(&store(), &named, &[event("Board prep", 6300.0, &["maya@example.com"])]), None, "the event is later");
        assert_eq!(decide(&store(), &named, &[event("Board prep", 300.0, &[])]).as_deref(), Some("w"));
    }

    #[test]
    fn the_start_in_a_job_record_is_read() {
        // Core's form of the start, and the empty one of "no event".
        let noon = chrono::NaiveDate::from_ymd_opt(2026, 12, 24).unwrap().and_hms_opt(12, 0, 0).unwrap();
        assert_eq!(event_start("2026-12-24 12:00"), Some(noon.and_local_timezone(chrono::Local).unwrap().timestamp() as f64));
        assert_eq!(event_start(""), None);
    }

    /// D107: "When the event is gone, or has another title at the end, no event matches." Many
    /// events have the title "Sync", so one of another folder is often there.
    #[test]
    fn an_event_that_is_gone_is_not_replaced_by_one_with_its_title() {
        let other = [event("Sync", 5400.0, &["sam@example.org"])];
        let i = Invite { event_start: Some(0.0), ..invite("Sync", 60.0) };
        assert_eq!(decide(&store(), &i, &other), None);
    }

    /// Core takes the nearest event within 2 hours of the start. PRIVACY.md promises that a rule
    /// needs a call "at the time of" the event.
    #[test]
    fn an_event_long_after_the_start_does_not_decide() {
        let later = [event("Board prep", 6300.0, &["maya@example.com"])];
        let i = Invite { event_start: Some(6300.0), ..invite("Board prep", 0.0) };
        assert_eq!(decide(&store(), &i, &later), None);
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
