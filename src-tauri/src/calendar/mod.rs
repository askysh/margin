//! The calendars that Margin reads (D118).
//!
//! A **source** is one place with calendars: the calendars of this Mac, a private calendar
//! link, or an account. Each source gives the same thing, a list of `Event`. So the offer to
//! record, the title and the folder do not know where an event comes from.

pub mod ics;
pub mod net;
pub mod secrets;

use serde::{Deserialize, Serialize};

/// One meeting in one or more calendars. Times are seconds since 1970.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    /// The iCalendar UID. All repeats of an event have the same one.
    pub uid: String,
    pub title: String,
    pub start: i64,
    pub end: i64,
    /// The link that joins the call.
    pub url: Option<String>,
    /// The event is a call, also when it has no link that Margin can open.
    pub online: bool,
    /// The calendar shows the time as free.
    pub free: bool,
    pub people: Vec<Person>,
    /// The address of the organizer, for the folder rules.
    pub organizer: Option<String>,
    pub calendars: Vec<CalendarId>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub email: String,
}

/// One calendar of one source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CalendarId {
    pub source: String,
    pub calendar: String,
}

/// One line of text from outside: no control characters, no double spaces, and not too long.
pub fn clean(text: &str, max: usize) -> String {
    let spaced: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

/// The first link in these texts that joins a call.
pub fn call_link(texts: &[&str]) -> Option<String> {
    texts.iter().find_map(|t| minutes_core::calendar::extract_meeting_url(t).or_else(|| new_teams_link(t)))
}

/// The short links of Teams, which core does not know yet.
fn new_teams_link(text: &str) -> Option<String> {
    ["https://teams.microsoft.com/meet/", "https://teams.cloud.microsoft/meet/"].iter().find_map(|start| {
        let link = &text[text.find(start)?..];
        let end = link.find(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | ')' | ']')).unwrap_or(link.len());
        Some(link[..end].trim_end_matches(['.', ',', ';', '\'']).to_string()).filter(|l| l.len() > start.len())
    })
}

/// True when a place names a call program, as Outlook does when it leaves the link out.
pub fn names_a_call(place: &str) -> bool {
    let place = place.to_lowercase();
    ["teams meeting", "google meet", "zoom", "webex"].iter().any(|name| place.contains(name))
}
