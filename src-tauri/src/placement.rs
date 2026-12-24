//! Puts a meeting in its folder when core is done with it (D107).
//!
//! Core writes every new meeting directly in the meetings folder, which is Not sorted. So a
//! meeting has no Claude account until this module, or the user, moves it. That happens
//! before the summary starts (`processing::finish`).
//!
//! - The user chose a folder while core still worked: `drafts/<job>.folder` holds it.
//! - Else the calendar event decides, by its calendar and by the invited addresses
//!   (calendar/merge.rs, D118). `drafts/<job>.event` holds what the calendars said at Start.
//! - A meeting with no such file, from an older version or for "Sort them now", gets the rules
//!   below, with the addresses that the calendars give now.

use crate::calendar::merge::Seen;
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

/// Read and remove the choice.
pub fn take(job_id: &str) -> Option<Place> {
    let id = std::fs::read_to_string(marker(job_id)).ok()?;
    std::fs::remove_file(marker(job_id)).ok()?;
    Some(Place::from_id(id.trim()))
}

fn event_file(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.event"))
}

/// Keep what the calendars said when this recording started, until it has its folder.
pub fn remember(job_id: &str, seen: &Seen) {
    if !crate::calendar::sources::load().on {
        return;
    }
    let saved = serde_json::to_vec(seen).map_err(|e| e.to_string()).and_then(|json| crate::fsutil::write_atomic(&event_file(job_id), &json, Some(0o600)).map_err(|e| e.to_string()));
    if let Err(error) = saved {
        tracing::warn!(%error, "could not keep the calendar event; the meeting stays in Not sorted");
    }
}

/// The person dismissed a job that failed. It has the names and addresses of an event.
pub fn forget_event(job_id: &str) {
    let _ = std::fs::remove_file(event_file(job_id));
}

/// Read and remove it.
fn seen(job_id: &str) -> Option<Seen> {
    let bytes = std::fs::read(event_file(job_id)).ok()?;
    let _ = std::fs::remove_file(event_file(job_id));
    // A file that is broken is a doubt, and an empty `Seen` gives no folder.
    Some(serde_json::from_slice(&bytes).unwrap_or_default())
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
    let seen = seen(job_id);
    let store = folders::load();
    if !store.started {
        return out.to_path_buf();
    }
    let place = chosen.or_else(|| {
        let unsorted = store.place_of(&library::output_dir(), out) == Place::NotSorted;
        let by_calendar = || match &seen {
            Some(seen) => seen.folder(&crate::calendar::sources::load(), &store),
            None => by_rules(&store, out, job_event_start(job_id), crate::calendar::events_near),
        };
        (fresh && unsorted).then(by_calendar).flatten().map(Place::Folder)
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
        event: text("calendar_event"),
        event_start: None,
        start: text("date").and_then(|d| chrono::DateTime::parse_from_rfc3339(&d).ok()).map(|d| d.timestamp() as f64),
        emails: attendees.iter().filter_map(|a| a.as_str()).filter(|a| a.contains('@') && !a.contains(char::is_whitespace)).map(String::from).collect(),
    }
}

/// The 2 hours on each side of a start that core looks at.
const NEAR: i64 = 2 * 60 * 60;

/// How long before its start an event can begin a recording and still count as the same time.
const EARLY: f64 = 10.0 * 60.0;

/// The start of the event in the job record, in seconds since 1970.
fn job_event_start(job_id: &str) -> Option<f64> {
    event_start(&minutes_core::jobs::load_job(job_id)?.calendar_event?.start)
}

/// Core writes the start as local time, to the minute.
fn event_start(text: &str) -> Option<f64> {
    let local = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").ok()?.and_local_timezone(chrono::Local).earliest()?;
    Some(local.timestamp() as f64)
}

/// The folder for an invite. The event is the one that core matched: the same title, and the
/// start that the job names, else the nearest start. Another event at the same time that belongs to another folder makes the
/// answer unsure, because core picks between two events by time alone. Then it is None.
fn decide(store: &Store, invite: &Invite, events: &[Event]) -> Option<String> {
    let mut emails = invite.emails.clone();
    if let (Some(title), Some(start)) = (&invite.event, invite.start) {
        let at = invite.event_start.unwrap_or(start);
        let same = events.iter().filter(|e| e.title.trim() == title.trim());
        if let Some(e) = same.min_by(|a, b| (a.start - at).abs().total_cmp(&(b.start - at).abs())) {
            emails.extend(e.emails.iter().cloned());
        }
    }
    let id = folders::match_rules(store, &emails)?;
    let start = invite.start.unwrap_or(f64::NAN);
    let rival = events
        .iter()
        .filter(|e| e.start <= start + EARLY && e.end > start)
        .filter(|e| !e.emails.is_empty())
        .any(|e| folders::matches_other(store, &e.emails, &id));
    (!rival).then_some(id)
}

/// `near` gives the events around a time.
fn by_rules(store: &Store, path: &Path, event_start: Option<f64>, near: impl Fn(i64) -> Vec<crate::calendar::Event>) -> Option<String> {
    if store.folders.iter().all(|f| f.rules.is_empty()) {
        return None;
    }
    let invite = Invite { event_start, ..invite_of(&std::fs::read_to_string(path).ok()?) };
    let sources = crate::calendar::sources::load();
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
    let root = library::output_dir();
    let unsorted: Vec<_> = library::list()
        .into_iter()
        .filter(|m| store.place_of(&root, Path::new(&m.path)) == Place::NotSorted && processing::active_job_for(Path::new(&m.path)).is_none())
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
    unsorted.into_iter().map(|m| m.path).filter(|p| by_rules(&store, Path::new(p), None, near).as_deref() == Some(id)).collect()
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

    /// The pieces and the job have one event (D105). A second event with the same title must
    /// not decide the folder, also when it is nearer now.
    #[test]
    fn the_event_of_the_job_decides_and_not_a_copy_of_it() {
        let events = [event("Sync", 0.0, &["maya@example.com"]), event("Sync", 4000.0, &["sam@example.org"])];
        let i = invite("Sync", 2500.0);
        assert_eq!(decide(&store(), &i, &events).as_deref(), Some("p"));
        assert_eq!(decide(&store(), &Invite { event_start: Some(0.0), ..i }, &events).as_deref(), Some("w"));
        // Core's form of the start, and the empty one of "no event".
        let noon = chrono::NaiveDate::from_ymd_opt(2026, 12, 24).unwrap().and_hms_opt(12, 0, 0).unwrap();
        assert_eq!(event_start("2026-12-24 12:00"), Some(noon.and_local_timezone(chrono::Local).unwrap().timestamp() as f64));
        assert_eq!(event_start(""), None);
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
        let i = invite_of(file);
        assert_eq!((i.emails.as_slice(), i.event.as_deref(), i.start), (&["daniel@example.com".to_string()][..], None, Some(1_794_304_800.0)));
        assert_eq!(decide(&store(), &i, &[]).as_deref(), Some("w"));
    }
}
