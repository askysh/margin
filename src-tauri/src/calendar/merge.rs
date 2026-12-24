//! One meeting that is in two calendars, and the folder that a meeting belongs to (D118).
//!
//! The folder decides which Claude account can read a meeting. So every doubt gives no folder,
//! and the meeting stays in Not sorted.

use super::sources::{Choice, Sources};
use super::Event;
use crate::folders;
use serde::{Deserialize, Serialize};

/// How long before its start an event can begin a recording and still be the same meeting.
const EARLY: i64 = 10 * 60;

/// The same meeting: the same start and end, and the same UID, call link or title.
fn same(a: &Event, b: &Event) -> bool {
    let equal = |x: &str, y: &str| !x.trim().is_empty() && plain(x) == plain(y);
    (a.start, a.end) == (b.start, b.end) && (equal(&a.uid, &b.uid) || equal(&a.title, &b.title) || equal(a.url.as_deref().unwrap_or_default(), b.url.as_deref().unwrap_or_default()))
}

fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Every meeting once, by start. A copy adds its calendars, and what the first one lacks.
pub fn merge(events: Vec<Event>) -> Vec<Event> {
    let mut kept: Vec<Event> = Vec::new();
    for mut event in events {
        // Two events that are kept can both be this one: one by title, one by link.
        while let Some(at) = kept.iter().position(|k| same(k, &event)) {
            event = join(kept.remove(at), event);
        }
        kept.push(event);
    }
    kept.sort_by(|a, b| (a.start, a.end, &a.title, &a.uid).cmp(&(b.start, b.end, &b.title, &b.uid)));
    kept
}

fn join(mut a: Event, b: Event) -> Event {
    if a.uid.is_empty() {
        a.uid = b.uid;
    }
    // A calendar that shares only "Busy" has no real title.
    if minutes_core::pipeline::meaningful_calendar_title(&a.title).is_none() {
        a.title = b.title;
    }
    a.url = a.url.or(b.url);
    a.organizer = a.organizer.or(b.organizer);
    a.online |= b.online;
    a.free &= b.free;
    for person in b.people {
        let known = |p: &super::Person| if person.email.is_empty() || p.email.is_empty() { plain(&p.name) == plain(&person.name) } else { p.email.eq_ignore_ascii_case(&person.email) };
        match a.people.iter_mut().find(|p| known(p)) {
            Some(p) => {
                if p.name.is_empty() {
                    p.name = person.name;
                }
                if p.email.is_empty() {
                    p.email = person.email;
                }
            }
            None => a.people.push(person),
        }
    }
    for calendar in b.calendars {
        if !a.calendars.contains(&calendar) {
            a.calendars.push(calendar);
        }
    }
    a
}

/// True when a recording that starts at `at` can be this meeting.
pub fn at_time(event: &Event, at: i64) -> bool {
    event.start <= at + EARLY && event.end > at
}

/// The most likely meeting of a recording comes first: one at that time, then the closest one.
/// A time that shows as free comes after the meetings at that time.
pub fn rank(event: &Event, at: i64) -> (bool, i64) {
    (event.free || !at_time(event, at), (event.start - at).abs())
}

/// What the calendars said when a recording started. Margin keeps it until the meeting has its
/// folder, and then deletes it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    /// The meeting that this recording is of. None when no meeting was at that time.
    pub event: Option<Event>,
    /// The person clicked Record call on the offer for this event, so there is no doubt.
    pub offered: bool,
    /// The other meetings at that time.
    pub others: Vec<Event>,
    /// A calendar gave no answer, so there can be another meeting.
    pub unsure: bool,
}

impl Seen {
    pub fn new(event: Option<&Event>, offered: bool, all: &[Event], at: i64) -> Self {
        let event = event.filter(|e| offered || at_time(e, at)).cloned();
        let others = all.iter().filter(|e| at_time(e, at) && !e.free && !event.as_ref().is_some_and(|own| same(own, e))).cloned().collect();
        Seen { event, offered, others, unsure: false }
    }

    /// The one folder for this meeting, or None when there is a doubt.
    pub fn folder(&self, sources: &Sources, folders: &folders::Store) -> Option<String> {
        if !self.offered && (self.unsure || !self.others.is_empty()) {
            return None;
        }
        folder_of(self.event.as_ref()?, sources, folders)
    }
}

/// The folder from the calendars of an event and from the invited people. The two must agree.
pub fn folder_of(event: &Event, sources: &Sources, folders: &folders::Store) -> Option<String> {
    let emails = event.emails();
    let mut said = event.calendars.iter().map(|c| sources.choice(c)).filter(|c| *c != Choice::Invites);
    let Some(first) = said.next() else { return folders::match_rules(folders, &emails) };
    if said.any(|other| other != first) {
        return None;
    }
    match first {
        Choice::Folder(id) if folders.folder(&id).is_ok() && !folders::matches_other(folders, &emails, &id) => Some(id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{sources::tests::calendar, CalendarId, Person};
    use crate::folders::tests::folder;

    fn event(title: &str, start: i64, calendars: &[&str], emails: &[&str]) -> Event {
        Event {
            uid: format!("{title}-{start}"),
            title: title.into(),
            start,
            end: start + 1800,
            people: emails.iter().map(|e| Person { name: String::new(), email: e.to_string() }).collect(),
            calendars: calendars.iter().map(|c| CalendarId { source: "s".into(), calendar: c.to_string() }).collect(),
            ..Event::default()
        }
    }

    fn folders() -> folders::Store {
        folders::Store { started: true, folders: vec![folder("w", "Work", &["@example.com"]), folder("p", "Personal", &["@example.org"])], ..Default::default() }
    }

    /// Calendars: `work` → Work, `home` → Personal, `open` → by who is invited, `never` → no folder,
    /// `gone` → a folder that was deleted.
    fn sources() -> Sources {
        let to = |id: &str| Choice::Folder(id.into());
        Sources::with("s", vec![calendar("work", to("w")), calendar("home", to("p")), calendar("open", Choice::Invites), calendar("never", Choice::None), calendar("gone", to("x"))])
    }

    fn folder_by_hand(all: Vec<Event>, at: i64) -> Option<String> {
        let all = merge(all);
        let nearest = all.iter().min_by_key(|e| rank(e, at)).cloned();
        Seen::new(nearest.as_ref(), false, &all, at).folder(&sources(), &folders())
    }

    // ---- the same meeting twice

    #[test]
    fn a_copy_has_the_same_times_and_the_same_uid_link_or_title() {
        let a = Event { url: Some("https://meet.example.com/a".into()), ..event("Sync", 0, &["work"], &["maya@example.com"]) };
        let by_uid = Event { title: "Renamed".into(), url: None, ..a.clone() };
        let by_title = Event { uid: "x".into(), url: None, title: " sync ".into(), ..a.clone() };
        let by_link = Event { uid: "y".into(), title: "Other".into(), ..a.clone() };
        for copy in [&by_uid, &by_title, &by_link] {
            assert_eq!(merge(vec![a.clone(), copy.clone()]).len(), 1, "{copy:?}");
        }
        let longer = Event { end: 3600, ..a.clone() };
        let later = Event { start: 60, end: 1860, ..a.clone() };
        let other = Event { uid: "z".into(), title: "Hiring".into(), url: Some("https://meet.example.com/b".into()), ..a.clone() };
        let nameless = |uid: &str| Event { uid: uid.into(), title: String::new(), url: None, ..a.clone() };
        for not in [longer, later, other, nameless("n")] {
            assert_eq!(merge(vec![a.clone(), not]).len(), 2);
        }
        assert_eq!(merge(vec![nameless(""), nameless("")]).len(), 2, "two events that say nothing are not proof");
    }

    #[test]
    fn a_copy_adds_what_the_first_one_lacks() {
        let work = Event { uid: String::new(), title: "Busy".into(), url: Some("https://meet.example.com/a".into()), ..event("Busy", 0, &["work"], &["maya@example.com"]) };
        let named = Person { name: "Maya Chen".into(), email: "Maya@example.com".into() };
        let home = Event { people: vec![named.clone(), Person { name: "Daniel".into(), email: String::new() }], title: "Sync".into(), url: work.url.clone(), ..event("Sync", 0, &["home"], &[]) };
        for order in [vec![work.clone(), home.clone()], vec![home, work]] {
            let one = merge(order).remove(0);
            assert_eq!((one.title.as_str(), one.calendars.len(), one.people.len()), ("Sync", 2, 2));
            assert!(one.people.iter().any(|p| p.name == named.name && p.email.eq_ignore_ascii_case(&named.email)));
        }
    }

    #[test]
    fn a_third_copy_joins_two_that_did_not_look_the_same() {
        let link = Some("https://meet.example.com/a".to_string());
        let a = Event { uid: "a".into(), title: "One".into(), ..event("One", 0, &["work"], &[]) };
        let b = Event { uid: "b".into(), title: "Two".into(), url: link.clone(), ..event("Two", 0, &["home"], &[]) };
        let c = Event { uid: "a".into(), title: "Three".into(), url: link, ..event("Three", 0, &["open"], &[]) };
        let one = merge(vec![a, b, c]);
        assert_eq!((one.len(), one[0].calendars.len()), (1, 3));
    }

    // ---- the folder

    #[test]
    fn a_calendar_decides_the_folder() {
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["work"], &[])], 60).as_deref(), Some("w"));
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["home"], &["sam@example.net"])], 60).as_deref(), Some("p"));
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["never"], &["maya@example.com"])], 60), None, "No folder wins over the invited people");
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["gone"], &["maya@example.com"])], 60), None, "the folder is deleted");
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["new"], &["maya@example.com"])], 60).as_deref(), Some("w"), "a calendar with no choice yet");
    }

    #[test]
    fn by_who_is_invited_is_the_rule_of_before() {
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["open"], &["maya@example.com"])], 60).as_deref(), Some("w"));
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["open"], &["maya@example.com", "sam@example.org"])], 60), None);
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["open"], &["x@example.net"])], 60), None);
        let organizer = Event { organizer: Some("maya@example.com".into()), ..event("Sync", 0, &["open"], &[]) };
        assert_eq!(folder_by_hand(vec![organizer], 60).as_deref(), Some("w"));
    }

    #[test]
    fn one_meeting_in_two_calendars_with_two_answers_stays() {
        let twice = |a: &str, b: &str| folder_by_hand(vec![event("Sync", 0, &[a], &[]), event("Sync", 0, &[b], &[])], 60);
        assert_eq!(twice("work", "home"), None);
        assert_eq!(twice("work", "never"), None);
        assert_eq!(twice("work", "gone"), None);
        assert_eq!(twice("work", "open").as_deref(), Some("w"), "nobody of another folder is invited");
        assert_eq!(twice("work", "work").as_deref(), Some("w"));
    }

    #[test]
    fn a_calendar_and_the_invited_people_that_disagree_stay() {
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["work"], &["sam@example.org"])], 60), None);
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["work"], &["maya@example.com", "sam@example.org"])], 60), None);
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["work"], &["maya@example.com"])], 60).as_deref(), Some("w"));
        let copy = vec![event("Sync", 0, &["work"], &[]), event("Sync", 0, &["open"], &["sam@example.org"])];
        assert_eq!(folder_by_hand(copy, 60), None, "the people of the copy count");
    }

    #[test]
    fn two_meetings_at_the_time_of_a_start_by_hand_stay() {
        let both = || vec![event("Sync", 0, &["work"], &[]), event("Dentist", 300, &["home"], &[])];
        assert_eq!(folder_by_hand(both(), 60), None);
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["work"], &[]), event("Hiring", 0, &["work"], &[])], 60), None, "two meetings are always a doubt");
        // The click on the offer says which one it is.
        let all = merge(both());
        let sync = all.iter().find(|e| e.title == "Sync");
        assert_eq!(Seen::new(sync, true, &all, 60).folder(&sources(), &folders()).as_deref(), Some("w"));
        // A time that shows as free is not a second meeting.
        let free = Event { free: true, ..event("Focus", 0, &["home"], &[]) };
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["work"], &[]), free], 60).as_deref(), Some("w"));
        // The other one is over.
        assert_eq!(folder_by_hand(vec![event("Old", -1800, &["home"], &[]), event("Sync", 0, &["work"], &[])], 0).as_deref(), Some("w"));
    }

    #[test]
    fn a_calendar_that_gave_no_answer_is_a_doubt() {
        let all = [event("Sync", 0, &["work"], &[])];
        let seen = |offered| Seen { unsure: true, ..Seen::new(all.first(), offered, &all, 60) };
        assert_eq!(seen(false).folder(&sources(), &folders()), None, "it can have a meeting at this time too");
        assert_eq!(seen(true).folder(&sources(), &folders()).as_deref(), Some("w"));
    }

    #[test]
    fn a_recording_with_no_meeting_at_that_time_stays() {
        assert_eq!(folder_by_hand(vec![event("Sync", 3600, &["work"], &[])], 0), None, "the meeting is in an hour");
        assert_eq!(folder_by_hand(vec![event("Sync", 0, &["work"], &[])], 1800), None, "the meeting is over");
        assert_eq!(folder_by_hand(vec![event("Sync", 600, &["work"], &[])], 0).as_deref(), Some("w"), "ten minutes early");
        assert_eq!(Seen::default().folder(&sources(), &folders()), None);
    }
}
