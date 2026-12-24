//! The calendars of this Mac, as one source beside the others (D118).
//!
//! The `calendar-events` helper reads them, in a process of its own. Its first part is Margin's
//! `calendar/calendar-margin.swift`, which answers these two questions. The helper never asks
//! for access: `calendar_access.rs` does that. Margin keeps no copy of these events.

use super::sources::{Calendar, SYSTEM};
use super::{call_link, clean, clean_address, names_a_call, CalendarId, Event, Person};
use serde::Deserialize;
use std::ops::Range;
use std::time::Duration;

/// A slow calendar must not hold back a recording or an offer.
const TIME_LIMIT: Duration = Duration::from_secs(3);

/// Why there are no events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// macOS gives Margin no access.
    NoAccess,
    /// No helper, no answer in time, or not a Mac.
    Failed,
}

#[derive(Deserialize)]
struct Line {
    uid: Option<String>,
    title: Option<String>,
    start: f64,
    end: f64,
    calendar: String,
    free: bool,
    #[serde(default)]
    waiting: bool,
    /// The place, the link and the notes, to find the call link in. They go no further.
    place: Option<String>,
    link: Option<String>,
    notes: Option<String>,
    people: Vec<Person>,
    organizer: Option<String>,
}

/// The events that touch these days. Whole days, cancelled events and events that the person
/// declined are out already.
pub fn events(days: &Range<i64>) -> Result<Vec<Event>, Trouble> {
    Ok(parse_events(&ask(&["events", &days.start.to_string(), &days.end.to_string()])?))
}

fn parse_events(text: &str) -> Vec<Event> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Line>(line).ok())
        .map(|line| {
            let place = line.place.unwrap_or_default();
            let url = call_link(&[&place, line.link.as_deref().unwrap_or_default(), line.notes.as_deref().unwrap_or_default()]);
            let people = line.people.into_iter().map(|p| Person { name: clean(&p.name, 120), email: clean_address(&p.email) });
            Event {
                uid: clean(&line.uid.unwrap_or_default(), 500),
                title: clean(&line.title.unwrap_or_default(), 300),
                start: line.start as i64,
                end: line.end as i64,
                online: url.is_some() || names_a_call(&place),
                url,
                free: line.free,
                waiting: line.waiting,
                people: people.filter(|p| !(p.name.is_empty() && p.email.is_empty())).take(200).collect(),
                organizer: line.organizer.map(|o| clean_address(&o)).filter(|o| !o.is_empty()),
                calendars: vec![CalendarId { source: SYSTEM.into(), calendar: line.calendar }],
            }
        })
        .collect()
}

/// The calendars of this Mac, with a tick on each: that is what the switch meant before.
pub fn calendars() -> Result<Vec<Calendar>, Trouble> {
    #[derive(Deserialize)]
    struct Line {
        id: String,
        name: String,
        account: String,
    }
    let text = ask(&["calendars"])?;
    let mut all: Vec<Calendar> = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Line>(line).ok())
        .map(|c| Calendar { id: c.id, name: clean(&if c.account.is_empty() { c.name } else { format!("{} ({})", c.name, c.account) }, 120), on: true, folder: Default::default(), gone: None })
        .collect();
    all.sort_by_key(|c| c.name.to_lowercase());
    Ok(all)
}

#[cfg(target_os = "macos")]
fn ask(question: &[&str]) -> Result<String, Trouble> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    // Beside the binary, where Tauri puts it and where core looks first.
    let helper = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("calendar-events"))).filter(|p| p.is_file()).ok_or(Trouble::Failed)?;
    let mut child = Command::new(helper).arg("--margin").args(question).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| Trouble::Failed)?;
    let mut out = child.stdout.take().ok_or(Trouble::Failed)?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = out.read_to_end(&mut text);
        let _ = tx.send(text);
    });
    let text = rx.recv_timeout(TIME_LIMIT);
    if text.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| Trouble::Failed)?;
    match (text, status.code()) {
        (Ok(text), Some(0)) => Ok(String::from_utf8_lossy(&text).into_owned()),
        (_, Some(2)) => Err(Trouble::NoAccess),
        _ => {
            tracing::warn!("the calendar helper gave no answer");
            Err(Trouble::Failed)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn ask(_question: &[&str]) -> Result<String, Trouble> {
    let _ = TIME_LIMIT;
    Err(Trouble::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_the_helper_is_an_event() {
        let line = serde_json::json!({
            "uid": "u1", "title": "Launch\nplan", "start": 1000.0, "end": 2800.0, "calendar": "c1", "free": false,
            "place": "Room 4", "link": null, "notes": "Join: https://meet.google.com/abc-defg-hij",
            "people": [{ "name": "Maya Chen", "email": "Maya@Example.com" }, { "name": "", "email": "" }], "organizer": "Maya@example.com",
        });
        let events = parse_events(&format!("not json\n{line}\n"));
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!((e.title.as_str(), e.start, e.end, e.online), ("Launch plan", 1000, 2800, true));
        assert_eq!(e.url.as_deref(), Some("https://meet.google.com/abc-defg-hij"), "a link in the notes counts (D67 could not see it)");
        assert_eq!(e.people, [Person { name: "Maya Chen".into(), email: "maya@example.com".into() }]);
        assert_eq!(e.calendars, [CalendarId { source: SYSTEM.into(), calendar: "c1".into() }]);
    }
}
