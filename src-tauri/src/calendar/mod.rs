//! The calendars that Margin reads (D118).
//!
//! A **source** is one place with calendars: the calendars of this Mac, a private calendar
//! link, or an account. Each source gives the same thing, a list of `Event`. So the offer to
//! record, the title and the folder do not know where an event comes from.

#[cfg(test)]
mod attack_tests;
pub mod google;
pub mod ics;
pub mod merge;
pub mod net;
pub mod refresh;
#[cfg(test)]
pub mod sandbox;
pub mod secrets;
pub mod settings;
pub mod sources;
pub mod suggest;
pub mod system;

use serde::{Deserialize, Serialize};
use std::ops::Range;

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
    /// The user has not answered this invitation. Anybody can send one.
    pub waiting: bool,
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

impl Event {
    /// Every address of the event, for the folder rules.
    pub fn emails(&self) -> Vec<String> {
        self.people.iter().map(|p| &p.email).chain(&self.organizer).filter(|e| e.contains('@')).cloned().collect()
    }

    /// The names of the invited people. A person with no name shows with the address, as in the
    /// calendar of the Mac.
    pub fn names(&self) -> Vec<String> {
        self.people.iter().map(|p| if p.name.is_empty() { p.email.clone() } else { p.name.clone() }).collect()
    }

    /// Core's form of a time: local, to the minute.
    pub fn local_start(&self) -> String {
        chrono::DateTime::from_timestamp(self.start, 0).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
    }
}

/// One calendar of one source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CalendarId {
    pub source: String,
    pub calendar: String,
}

/// The meetings that touch these times, in every calendar that is on, each once. It asks no
/// provider: the links are on the disk, and the helper reads the calendars of the Mac.
pub fn events(times: Range<i64>) -> Vec<Event> {
    read(times).0
}

/// The same, and whether every calendar gave its answer. When one did not, a meeting can be
/// missing, and nobody knows which.
pub fn read(times: Range<i64>) -> (Vec<Event>, bool) {
    let sources = sources::load();
    if !sources.on {
        return (vec![], true);
    }
    let mut complete = refresh::all_know(&sources, refresh::now());
    let mut all = refresh::stored_events(&sources);
    if sources.system_on() {
        // Twice, because a helper that ran longer than its time gives nothing (D105).
        let answer = system::events(&times).or_else(|t| if t == system::Trouble::Failed { system::events(&times) } else { Err(t) });
        complete &= answer.is_ok();
        all.extend(answer.unwrap_or_default());
    }
    all.retain(|e| e.end > times.start && e.start < times.end);
    for e in &mut all {
        e.calendars.retain(|c| sources.shows(c));
    }
    all.retain(|e| !e.calendars.is_empty());
    (merge::merge(all), complete)
}

/// The meetings within 2 hours of a time, as core looks for them.
pub fn events_near(at: i64) -> Vec<Event> {
    read_near(at).0
}

pub fn read_near(at: i64) -> (Vec<Event>, bool) {
    read(at - 2 * 60 * 60..at + 2 * 60 * 60)
}

/// At launch. The first start after D118 takes the old switch over. From then on core reads no
/// calendar itself: Margin gives each job its event.
pub fn start() {
    if let Err(error) = sources::edit(|_| Ok(())).and_then(|()| settings::tell_core(&sources::load())) {
        tracing::warn!(%error, "could not take over the calendar settings");
    }
    refresh::spawn();
}

/// Tell the window that the calendars changed.
pub fn changed() {
    crate::events::emit("calendars", settings::view());
}

/// A number that nobody can guess.
pub fn random() -> u64 {
    getrandom::u64().unwrap_or_else(|_| {
        use std::hash::{BuildHasher, Hasher};
        std::collections::hash_map::RandomState::new().build_hasher().finish()
    })
}

/// Characters that nobody sees and that change what others see: the marks that turn the
/// direction of a text, and spaces with no width.
fn is_hidden(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// One line of text from outside: no control or hidden characters, no double spaces, and not
/// too long.
pub fn clean(text: &str, max: usize) -> String {
    let spaced: String = text.chars().filter(|c| !is_hidden(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

/// An address from outside, in small letters. Empty when it is not one. 254 letters is the most
/// that an address can have (RFC 5321).
pub fn clean_address(text: &str) -> String {
    let text = text.trim().to_lowercase();
    let odd = |c: char| c.is_whitespace() || c.is_control() || is_hidden(c);
    if text.len() <= 254 && text.contains('@') && !text.contains(odd) { text } else { String::new() }
}

/// A link from outside that is short and has no odd letter.
pub fn clean_link(link: String) -> Option<String> {
    (link.len() <= 2_000 && !link.contains(|c: char| c.is_whitespace() || c.is_control() || is_hidden(c))).then_some(link)
}

/// The first link in these texts that joins a call.
pub fn call_link(texts: &[&str]) -> Option<String> {
    texts.iter().find_map(|t| minutes_core::calendar::extract_meeting_url(t).or_else(|| new_teams_link(t))).and_then(clean_link)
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
