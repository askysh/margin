//! One calendar event for each recording, so that core takes the rolling pieces (D105, D118).
//!
//! Core puts the title and the attendees of the calendar event into the decode hints, and it
//! refuses a piece whose hints are not those of the final pass. So the event of a recording must
//! not change after Start.
//!
//! - The user clicked Record in Margin's message: the recording is of that event, from the first
//!   second. The pieces get its hints, and the job gets the event itself.
//! - The user started by hand: the job gets an event with no title and no people, also when the
//!   user says later which meeting it is (`calendar/suggest.rs`). Then the title and the people go
//!   into the file, and never to the decoder. The pieces stay valid.
//!
//! Fast gets no title in its hints (hinttitle.rs), and core makes hints from the title of the
//! event. So with Fast the event of the job has the people and no title, and the title goes into
//! the file when the meeting is ready.
//!
//! - The user clicked *Record call* on the start page long before the event (D123): the
//!   recording has its title, as if the user typed it, and no more. When it runs until the time
//!   of the event, Margin asks after Stop if it was that meeting.
//!
//! In each case core looks up no event, also not in a retry or after a restart.
//!
//! Core has no public way to make the hints from an event (UPSTREAM-PATCHES.md, 25). Its public
//! function looks up the calendar itself, and it can do that only on macOS and only for the
//! calendars of the Mac. A calendar link is in neither. So `hints_of` makes the hints with a copy
//! of core's rule. The tests compare it with core's own function, so a new core that changes the
//! rule fails the tests. A difference that no test sees makes a meeting slow, and not wrong: core
//! refuses the pieces and transcribes the audio again.

use crate::calendar::merge::{self, Seen};
use crate::calendar::{self, Event};
use chrono::{DateTime, Local};
use minutes_core::calendar::CalendarEvent;
use minutes_core::config::Config;
use minutes_core::pipeline::meaningful_calendar_title;
use minutes_core::transcribe::DecodeHints;
use std::sync::OnceLock;

/// The most meetings that Margin asks about.
const MAX_CHOICES: usize = 3;

/// The calendars as one recording saw them.
pub struct Lookup {
    at: DateTime<Local>,
    /// The event of the message that started this recording.
    offer: Option<Event>,
    /// The event that the user clicked long before its time.
    early: Option<Event>,
    /// The meetings within 2 hours, the most likely one first, and whether every calendar gave
    /// its whole answer.
    answer: OnceLock<(Vec<Event>, bool)>,
}

impl Lookup {
    /// `clicked` is the event of the message or of the start page.
    pub fn new(at: DateTime<Local>, clicked: Option<Event>) -> Self {
        let (offer, early) = match clicked {
            Some(e) if merge::at_time(&e, at.timestamp()) => (Some(e), None),
            Some(e) if e.start > at.timestamp() => (None, Some(e)),
            _ => (None, None),
        };
        Lookup { at, offer, early, answer: OnceLock::new() }
    }

    /// The start of the recording, in seconds since 1970.
    pub fn started(&self) -> i64 {
        self.at.timestamp()
    }

    /// Read the calendars. The answer holds for the whole recording. It may run the helper for
    /// some seconds, so never call it on the thread of Start.
    pub fn read(&self) -> &(Vec<Event>, bool) {
        self.answer.get_or_init(|| {
            let at = self.at.timestamp();
            let (mut events, complete) = calendar::read_near(at);
            events.sort_by_key(|e| merge::rank(e, at));
            tracing::info!(events = events.len(), complete, "calendars read for this recording");
            (events, complete)
        })
    }

    /// The meetings that a recording by hand can be of, for the question to the user. None when a
    /// calendar gave no full answer: then the right meeting can be missing. An invitation with no
    /// answer, and a time that shows as free, are choices beside a meeting, and never the only one.
    pub fn choices(&self) -> Vec<Event> {
        let (events, complete) = self.read();
        if self.offer.is_some() || self.early.is_some() || !complete {
            return vec![];
        }
        let fits = |e: &&Event| merge::at_time(e, self.at.timestamp()) && !e.title.is_empty() && (e.online || !e.people.is_empty());
        let (sure, open): (Vec<&Event>, Vec<&Event>) = events.iter().filter(fits).partition(|e| !e.free && !e.waiting);
        if sure.is_empty() {
            return vec![];
        }
        sure.into_iter().chain(open).take(MAX_CHOICES).cloned().collect()
    }

    /// What to ask about a recording that stopped at `stopped`, and the time that the question
    /// is about. An event that the user clicked too early is the question when the recording ran
    /// until then.
    pub fn choices_at_stop(&self, stopped: i64) -> (Vec<Event>, i64) {
        let Some(e) = &self.early else { return (self.choices(), self.started()) };
        let at = e.start.min(stopped).max(self.started());
        (if merge::at_time(e, at) && self.read().1 { vec![e.clone()] } else { vec![] }, at)
    }

    /// The decode hints for a job with this title, and the event that the job must get.
    pub fn hints(&self, title: Option<&str>, cfg: &Config) -> (DecodeHints, CalendarEvent) {
        let event = self.job_event(cfg);
        let title = crate::hinttitle::for_hints(title, cfg);
        (hints_of(&event, title, cfg, minutes_core::vocabulary::load().ok()), event)
    }

    /// The event for the job.
    pub fn job_event(&self, cfg: &Config) -> CalendarEvent {
        let title = |e: &Event| if crate::hinttitle::drops_title(cfg) { String::new() } else { e.title.clone() };
        self.offer.as_ref().map_or_else(no_event, |e| given(&title(e), &e.local_start(), (e.start - self.at.timestamp()) / 60, e.names()))
    }

    /// The event of the offer, when the job has it without its title. Its title must go into the
    /// file later.
    pub fn untitled_offer(&self, job: &CalendarEvent) -> Option<Event> {
        self.offer.clone().filter(|_| job.title.is_empty())
    }

    /// What decides the folder of the meeting. `picked` is the user's answer to the question.
    pub fn seen(&self, picked: Option<&Event>) -> Seen {
        let event = self.offer.as_ref().or(picked);
        Seen::new(event, event.is_some(), self.read().1, self.at.timestamp())
    }
}

/// The event of a job that has none: a start by hand, a file that the user adds, and a Note that
/// becomes a meeting. With no event at all, core would look for one. This one adds nothing.
pub fn no_event() -> CalendarEvent {
    given("", "", 0, vec![])
}

/// An event with the fields that core uses for a job: the job record keeps no call link and no
/// calendar name.
fn given(title: &str, start: &str, minutes_until: i64, attendees: Vec<String>) -> CalendarEvent {
    CalendarEvent { title: title.into(), start: start.into(), minutes_until, attendees, url: None, calendar: None, end: None, location: None, uid: None }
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
