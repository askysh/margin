//! One calendar event for each recording, so that core takes the rolling pieces (D105, D118).
//!
//! Core puts the title and the attendees of the calendar event into the decode hints, and it
//! refuses a piece whose hints are not those of the final pass. When the pieces and the final
//! pass each look up the calendar, the answers can differ: a calendar can give the attendees in
//! another order, and an event can change during the meeting.
//!
//! So `Lookup` reads the calendars once for a recording and chooses one event. The pieces get
//! the hints of that event, and the job gets the event itself. Core's final pass then does no
//! lookup, also not in a retry or after a restart. The folder of the meeting comes from the same
//! answer (`calendar/merge.rs`).
//!
//! Core has no public way to make the hints from an event (UPSTREAM-PATCHES.md, 25). Its public
//! function looks up the calendar itself, and it can do that only on macOS and only for the
//! calendars of the Mac. A calendar link is in neither. So `hints_of` makes the hints with a copy
//! of core's rule. The tests compare it with core's own function, so a new core that changes the
//! rule fails the tests. A difference that no test sees makes a meeting slow, and not wrong: core
//! refuses the pieces and transcribes the audio again.

use crate::calendar::merge::Seen;
use crate::calendar::{self, Event};
use chrono::{DateTime, Local};
use minutes_core::calendar::CalendarEvent;
use minutes_core::config::Config;
use minutes_core::pipeline::meaningful_calendar_title;
use minutes_core::transcribe::DecodeHints;
use std::sync::OnceLock;

/// The calendars as one recording saw them.
pub struct Lookup {
    at: DateTime<Local>,
    /// The event of the offer that started this recording.
    offer: Option<Event>,
    /// The meetings within 2 hours, the most likely one first, and whether every calendar gave
    /// its answer.
    answer: OnceLock<(Vec<Event>, bool)>,
}

impl Lookup {
    pub fn new(at: DateTime<Local>, offer: Option<Event>) -> Self {
        Lookup { at, offer, answer: OnceLock::new() }
    }

    /// Read the calendars. The answer holds for the whole recording. It may run the helper for
    /// some seconds, so never call it on the thread of Start.
    pub fn read(&self) -> &[Event] {
        &self.answer().0
    }

    fn answer(&self) -> &(Vec<Event>, bool) {
        self.answer.get_or_init(|| {
            let at = self.at.timestamp();
            let (mut events, complete) = calendar::read_near(at);
            events.sort_by_key(|e| calendar::merge::rank(e, at));
            tracing::info!(events = events.len(), complete, "calendars read for this recording");
            (events, complete)
        })
    }

    /// The event of a recording with this title: the one of the offer, else the first
    /// meeting for a recording with no title, else the first one that shares a word with it.
    fn choose(&self, title: Option<&str>) -> Option<&Event> {
        let title = title.map(str::trim).filter(|t| !t.is_empty());
        // An event with no people and no link is a block of time, and gives no name (D67).
        let mut meetings = self.read().iter().filter(|e| e.online || !e.people.is_empty());
        self.offer.as_ref().or_else(|| meetings.find(|e| title.is_none_or(|t| share_a_word(t, &e.title))))
    }

    /// The decode hints for a job with this title, and the event that the job must get.
    pub fn hints(&self, title: Option<&str>, cfg: &Config) -> (DecodeHints, CalendarEvent) {
        let event = self.job_event(title);
        (hints_of(&event, title, cfg, minutes_core::vocabulary::load().ok()), event)
    }

    /// The event for the job. With none, core would look for one, so "no event" is an event with
    /// no title and no people. It adds nothing to the meeting.
    pub fn job_event(&self, title: Option<&str>) -> CalendarEvent {
        self.choose(title).map_or_else(|| given("", "", 0, vec![]), |e| given(&e.title, &e.local_start(), (e.start - self.at.timestamp()) / 60, e.names()))
    }

    /// What decides the folder of the meeting. `event` is the one that the job got.
    pub fn seen(&self, event: &CalendarEvent) -> Seen {
        let chosen = self.offer.as_ref().or_else(|| self.read().iter().find(|e| e.title == event.title && e.local_start() == event.start && !event.start.is_empty()));
        Seen { unsure: !self.answer().1, ..Seen::new(chosen, self.offer.is_some(), self.read(), self.at.timestamp()) }
    }
}

/// An event with the fields that core uses for a job: the job record keeps no call link and no
/// calendar name.
fn given(title: &str, start: &str, minutes_until: i64, attendees: Vec<String>) -> CalendarEvent {
    CalendarEvent { title: title.into(), start: start.into(), minutes_until, attendees, url: None, calendar: None, end: None, location: None, uid: None }
}

fn share_a_word(a: &str, b: &str) -> bool {
    const SMALL: &[&str] = &["and", "call", "for", "meeting", "prep", "session", "sync", "the", "with"];
    let words = |text: &str| -> Vec<String> { text.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase).filter(|w| w.len() >= 3 && !SMALL.contains(&w.as_str())).collect() };
    let b = words(b);
    words(a).iter().any(|w| b.contains(w))
}

// ---------------------------------------------------------------- core's rule for the hints

/// `queued_meeting_decode_hints_for_event` of core v0.34.2, which is private there.
fn hints_of(event: &CalendarEvent, title: Option<&str>, cfg: &Config, vocabulary: Option<minutes_core::vocabulary::VocabularyStore>) -> DecodeHints {
    let mut names: Vec<String> = Vec::new();
    let me = &cfg.identity;
    if let Some(name) = me.name.as_deref().map(str::trim).filter(|n| is_invited(n, &me.all_user_aliases(), &event.attendees)) {
        names.push(name.into());
        names.extend(me.aliases.iter().map(|a| plain_name(a.trim()).to_string()).filter(|a| !a.is_empty()));
    }
    for name in event.attendees.iter().filter_map(|a| person(a)) {
        let name = plain_name(&name).to_string();
        let parts: Vec<String> = name.split(['.', '_']).filter(|p| !p.is_empty()).map(capital).collect();
        match name.contains(['.', '_']) && !parts.is_empty() {
            true => names.push(parts.join(" ")),
            false if !name.is_empty() => names.push(name),
            false => {}
        }
    }
    names.extend(vocabulary.map(|v| v.decode_phrases(8)).unwrap_or_default());
    let topics: Vec<String> = [title.map(str::to_string), meaningful_calendar_title(&event.title)].iter().flatten().flat_map(|t| fragments(t)).collect();
    DecodeHints::from_candidates(&names, &topics)
}

fn fragments(text: &str) -> Vec<String> {
    let parts = text.replace(['\u{2014}', '&', ',', '/'], "|");
    parts.split('|').flat_map(|p| p.split(" with ")).map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect()
}

/// The name of an attendee. `Speaker 2` is nobody, and `Speaker 2 (Maya)` is Maya.
fn person(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let at_less = raw.trim_start_matches('@').trim();
    let number = at_less.get(..7).filter(|s| s.eq_ignore_ascii_case("speaker")).map(|_| at_less[7..].trim_start_matches(['_', ' '])).filter(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    if let Some(rest) = number {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit()).trim();
        let bracket = rest.starts_with('(') && rest.ends_with(')');
        let name = rest.strip_prefix('/').or(bracket.then(|| rest.trim_start_matches('(').trim_end_matches(')')))?.trim();
        return (!name.is_empty()).then(|| name.to_string());
    }
    (!raw.is_empty()).then(|| first_name_of_two(raw).to_string())
}

/// `Mat / Matthew` → `Mat`.
fn first_name_of_two(name: &str) -> &str {
    name.split_once(" / ").map_or(name, |(first, _)| first.trim_end())
}

/// The part before the @ of an address, or the name.
fn plain_name(name: &str) -> &str {
    let name = first_name_of_two(name);
    name.split_once('@').filter(|(who, domain)| !who.is_empty() && domain.contains('.')).map_or(name, |(who, _)| who).trim()
}

fn capital(word: &str) -> String {
    let word = word.to_lowercase();
    let mut letters = word.chars();
    letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default()
}

fn slug(text: &str) -> String {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
}

fn is_invited(name: &str, aliases: &[String], attendees: &[String]) -> bool {
    if slug(name).is_empty() {
        return false;
    }
    let own: Vec<String> = std::iter::once(slug(name)).chain(aliases.iter().map(|a| slug(plain_name(a.trim())))).filter(|s| !s.is_empty()).collect();
    attendees.iter().filter_map(|a| person(a)).any(|a| own.contains(&slug(plain_name(&a))))
}

/// Core and Margin find the helper beside the running binary. So each test makes a folder with a
/// link to this test binary and a fake helper beside it, and runs `child` from there: one process
/// for the pieces and one for the final pass, as in the app. The hints of the final pass are
/// core's own. The real calendar is never read. `pgrep` and `osascript` are fakes too, because
/// core asks Calendar.app when a helper fails.
#[cfg(all(test, target_os = "macos"))]
#[path = "calendar_lookup_tests.rs"]
mod tests;
