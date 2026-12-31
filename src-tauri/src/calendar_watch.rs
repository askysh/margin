//! Offers to record when a meeting in a calendar starts, like the call banner (D67, D118).
//!
//! Every 30 seconds, when setup is done, nothing records and the switch "Start notes from my
//! calendar" is on, the thread looks for meetings that start within a minute or started up to
//! 5 minutes ago (`calendar::events`). Each one gets one offer: a banner in the window and, when
//! the window is not in front, a notification. Meetings at one time come together, three at
//! most, with one notification. Nothing records without the click. The click records under the
//! title of the event, and opens the call link when it is an `https://` link. An offer ends with
//! its meeting.
//!
//! The start page shows the meetings of the rest of today (`today`, D123). *Record call* beside
//! one is a click on that event, like the click on an offer.
//!
//! `state/offered.json` remembers what was offered, so a restart does not ask again. It has only
//! a hash and a time for each.

use crate::appname::APP_NAME;
use crate::calendar::{self, Event};
use crate::events::CalendarOffer;
use crate::recorder::{Kind, RecorderView};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// An event is offered from this many seconds before its start...
const LEAD: i64 = 60;
/// ...until this many seconds after it, for a call that you join a little late.
const LATE: i64 = 5 * 60;

/// True for an event that starts soon or just started and looks like a meeting: it is a call or
/// has at least two people. A lone reminder or focus block gets no offer.
pub fn qualifies(e: &Event, now: i64) -> bool {
    (now - LATE..=now + LEAD).contains(&e.start) && meeting_like(e)
}

/// A call, or at least two people.
fn meeting_like(e: &Event) -> bool {
    e.online || e.people.len() >= 2
}

/// For this long after the start of a meeting that was offered, a call that starts is that
/// meeting: people join a few minutes late.
const SAME_CALL: i64 = 10 * 60;

/// The call that starts now has an offer from the calendar: one that came some minutes ago, or
/// one that the next look of the watcher brings. Then the call suggestion stays quiet
/// (calldetect.rs), also when the person closed the offer.
pub fn offers_now() -> bool {
    let now = calendar::refresh::now();
    let offered = LAST.lock().unwrap_or_else(|p| p.into_inner()).iter().any(|(_, e)| covers_call(e, now));
    offered || (calendar::sources::load().on && calendar::events(now - LATE..now + LEAD + 1).iter().any(|e| qualifies(e, now)))
}

fn covers_call(e: &Event, now: i64) -> bool {
    now < e.end && now < e.start + SAME_CALL
}

/// The most meetings that one message offers. A feed can have hundreds at one time.
const MAX_OFFERS: usize = 3;
/// How long an offer is remembered after the start of its meeting. It is not offered again after
/// `LATE`, and a clock can be wrong.
const REMEMBER: i64 = 24 * 60 * 60;

/// What was offered: a hash of each name of the event, and the start.
type Offered = HashMap<String, i64>;

/// The names that an event had. One name that was offered before is enough: the title or the
/// link of a meeting can change, and a calendar that comes back can bring another UID.
fn keys(e: &Event) -> Vec<String> {
    let parts = [("u", e.uid.as_str()), ("t", e.title.as_str()), ("l", e.url.as_deref().unwrap_or_default())];
    let mut keys: Vec<String> = parts.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{}|{k}|{v}", e.start)).collect();
    if keys.is_empty() {
        keys.push(format!("{}|", e.start));
    }
    keys.iter().map(|k| minutes_core::policy_fs::content_sha256_hex(k.as_bytes())[..32].to_string()).collect()
}

/// The events to offer now: each one that qualifies, once across calls. The likely ones come
/// first, and the ones over the limit count as offered too.
fn new_offers(events: &[Event], now: i64, offered: &mut Offered) -> Vec<Event> {
    offered.retain(|_, start| (now - REMEMBER..=now + REMEMBER).contains(start));
    let mut new = Vec::new();
    for e in events.iter().filter(|e| qualifies(e, now)) {
        let keys = keys(e);
        let known = keys.iter().any(|k| offered.contains_key(k));
        offered.extend(keys.into_iter().map(|k| (k, e.start)));
        if !known {
            new.push(e.clone());
        }
    }
    new.sort_by_key(|e| (e.waiting, e.free, (e.start - now).abs()));
    new.truncate(MAX_OFFERS);
    new
}

/// One pass of the watcher. `fetch` reads the calendars, and it runs only when `ready`.
fn check(ready: bool, now: i64, fetch: impl FnOnce() -> Vec<Event>, offered: &mut Offered) -> Vec<Event> {
    if !ready {
        return Vec::new();
    }
    new_offers(&fetch(), now, offered)
}

fn offered_file() -> std::path::PathBuf {
    crate::paths::state_dir().join("offered.json")
}

/// The events of the last offers. The window sends back only the id of an offer, so the people
/// and the calendars of the event stay here.
static LAST: Mutex<Vec<(String, Event)>> = Mutex::new(Vec::new());

/// The events of the start page, in the same way. The page reads them each minute, so an event
/// keeps its id.
static TODAY: Mutex<Vec<(String, Event)>> = Mutex::new(Vec::new());

/// The meetings of today that have not ended, for the start page, once each and in the order
/// they start. None when a calendar gave no whole answer: then the next one can be missing.
pub fn today() -> Vec<CalendarOffer> {
    use chrono::TimeZone;
    let now = calendar::refresh::now();
    let tomorrow = chrono::Local::now().date_naive().succ_opt().and_then(|d| d.and_hms_opt(0, 0, 0)).and_then(|t| chrono::Local.from_local_datetime(&t).earliest());
    let (events, complete) = calendar::read(now..tomorrow.map_or(now + 24 * 60 * 60, |t| t.timestamp()));
    let shown: Vec<(String, Event)> = if complete { later_today(events, now) } else { vec![] }.into_iter().map(|e| (format!("t{}", calendar::suggest::id_of(&e)), e)).collect();
    let (sources, folders) = (calendar::sources::load(), crate::folders::load());
    let offers = shown.iter().map(|(id, e)| home_offer(id, e, &sources, &folders)).collect();
    let mut last = TODAY.lock().unwrap_or_else(|p| p.into_inner());
    // A window can still show the list from before.
    last.retain(|(id, e)| e.end > now && !shown.iter().any(|(new, _)| new == id));
    last.extend(shown);
    let extra = last.len().saturating_sub(200);
    last.drain(..extra);
    offers
}

/// The ones that look like a meeting, started today and have not ended. A time that shows as
/// free is no meeting to join.
fn later_today(mut events: Vec<Event>, now: i64) -> Vec<Event> {
    let day = |at: i64| chrono::DateTime::from_timestamp(at, 0).map(|t| t.with_timezone(&chrono::Local).date_naive());
    events.retain(|e| meeting_like(e) && !e.free && e.end > now && day(e.start) == day(now));
    events.sort_by_key(|e| (e.start, e.waiting));
    events
}

fn offer_of(id: &str, e: &Event) -> CalendarOffer {
    CalendarOffer { id: id.into(), title: if e.title.is_empty() { "Meeting".into() } else { e.title.clone() }, start: e.local_start(), end: e.end, folder: None }
}

/// The offer of the home page also says the folder, because each folder has a page (D140).
fn home_offer(id: &str, e: &Event, sources: &calendar::sources::Sources, folders: &crate::folders::Store) -> CalendarOffer {
    let folder = folders.started.then(|| calendar::merge::folder_of(e, sources, folders)).flatten();
    CalendarOffer { folder, ..offer_of(id, e) }
}

fn offer(e: Event) -> CalendarOffer {
    let id = format!("o{:016x}", calendar::random());
    let offer = offer_of(&id, &e);
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    last.push((id, e));
    let extra = last.len().saturating_sub(20);
    last.drain(..extra);
    offer
}

/// One notification for all the meetings that start now. It shows only when the window is not in
/// front, where the banner is. With two or more, a click opens the window, and the user chooses
/// there.
fn notice_for(offers: &[CalendarOffer]) -> Option<crate::events::Notice> {
    let (title, body, calendar) = match offers {
        [] => return None,
        [one] => (one.title.clone(), "Starts now. Record call?".into(), Some(one.clone())),
        many => (format!("{} meetings start now", many.len()), format!("{}. Open {APP_NAME} to choose one.", many.iter().map(|o| o.title.as_str()).collect::<Vec<_>>().join(", ")), None),
    };
    Some(crate::events::Notice { title, body, meeting: None, call_app: None, job: None, calendar })
}

pub fn spawn() {
    use crate::events;
    let run = || {
        let mut offered: Offered = std::fs::read(offered_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // A debug build can look more often, for the end-to-end test.
        let every = if cfg!(debug_assertions) { std::env::var("MARGIN_CALENDAR_EVERY_MS").ok().and_then(|v| v.parse().ok()) } else { None };
        loop {
            std::thread::sleep(every.map_or(Duration::from_secs(30), Duration::from_millis));
            let ready = crate::prefs::load().onboarding_complete && !crate::recorder::recorder().is_recording() && calendar::sources::load().on;
            let now = calendar::refresh::now();
            let found = check(ready, now, || calendar::events(now - LATE..now + LEAD + 1), &mut offered);
            if found.is_empty() {
                continue;
            }
            let saved = serde_json::to_vec(&offered).map_err(|e| e.to_string()).and_then(|json| crate::fsutil::write_atomic(&offered_file(), &json, Some(0o600)).map_err(|e| e.to_string()));
            if let Err(error) = saved {
                tracing::warn!(%error, "could not remember which meetings were offered");
            }
            let offers: Vec<CalendarOffer> = found.into_iter().map(offer).collect();
            events::emit("calendar-upcoming", &offers);
            if let Some(notice) = notice_for(&offers) {
                events::notify(notice);
            }
        }
    };
    std::thread::Builder::new().name("margin-calendar-watch".into()).spawn(run).expect("spawn calendar watch");
}

/// The link, when Margin may open it: an `https://` URL with a host and no spaces or
/// control characters. Any other scheme (`http:`, `javascript:`, `file:`, an app's own)
/// could run something that the person did not choose, so it is never opened.
pub fn https_url(url: &str) -> Option<&str> {
    let url = url.trim();
    let rest = url.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")).map(|_| &url[8..])?;
    let host_ok = rest.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    (host_ok && !url.chars().any(|c| c.is_whitespace() || c.is_control())).then_some(url)
}

/// An offer ends with its meeting.
fn is_on(e: &Event, now: i64) -> bool {
    calendar::merge::at_time(e, now)
}

/// Record for an offer, under the event's title, then open the call link. The link opens only
/// after the recording started, so a failed start does not leave a call open with no notes.
pub fn start_notes(offer: &CalendarOffer) -> Result<RecorderView, String> {
    start_notes_with(offer, open_url)
}

/// `open` opens a link in the browser. The QA bridge gives one that does nothing.
pub fn start_notes_with(offer: &CalendarOffer, open: impl FnOnce(&str)) -> Result<RecorderView, String> {
    let find = |list: &Mutex<Vec<(String, Event)>>| list.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(id, _)| *id == offer.id).map(|(_, e)| e.clone());
    let now = calendar::refresh::now();
    // A notification from this morning can still be there. Then this is a start by hand.
    let event = find(&LAST).or_else(|| find(&TODAY)).filter(|e| e.end > now);
    // An hour before the meeting, the call link is of no use. The recording gets only the title
    // then (`Lookup::new`).
    let link = event.as_ref().filter(|e| is_on(e, now)).and_then(|e| e.url.clone());
    let title = event.as_ref().map(|_| offer.title.clone()).unwrap_or_default();
    start_with(&title, link.as_deref(), |title| crate::commands::ops::start_recording_of(Kind::Call, title, event), open)
}

fn start_with<T>(title: &str, link: Option<&str>, record: impl FnOnce(Option<String>) -> Result<T, String>, open: impl FnOnce(&str)) -> Result<T, String> {
    let title = Some(title.trim().to_string()).filter(|t| !t.is_empty());
    let view = record(title)?;
    if let Some(url) = link.and_then(https_url) {
        open(url);
    }
    Ok(view)
}

/// The system opens the URL. No shell reads it.
pub fn open_url(url: &str) {
    if let Err(error) = try_open_url(url) {
        tracing::warn!(%error, "could not open a link in the browser");
    }
}

/// `open_url` for a caller that tells the user when it fails.
pub fn try_open_url(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let opened = std::process::Command::new("/usr/bin/open").arg(url).status().and_then(|s| if s.success() { Ok(()) } else { Err(std::io::Error::other(s.to_string())) });
    #[cfg(windows)]
    let opened = crate::win::shell_open(url);
    #[cfg(not(any(target_os = "macos", windows)))]
    let opened: std::io::Result<()> = Err(std::io::Error::other(format!("no browser for {} characters", url.len())));
    opened
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::Person;
    use std::cell::{Cell, RefCell};

    const NOW: i64 = 1_767_600_000;

    fn event(title: &str, starts_in: i64, url: Option<&str>, people: usize) -> Event {
        Event {
            uid: title.into(),
            title: title.into(),
            start: NOW + starts_in,
            end: NOW + starts_in + 1800,
            online: url.is_some(),
            url: url.map(String::from),
            people: (0..people).map(|i| Person { name: String::new(), email: format!("p{i}@example.com") }).collect(),
            ..Event::default()
        }
    }

    #[test]
    fn only_timely_meeting_like_events_qualify() {
        let link = Some("https://meet.example.com/abc");
        assert!(qualifies(&event("a", 60, link, 0), NOW));
        assert!(qualifies(&event("b", 0, None, 2), NOW));
        assert!(qualifies(&event("c", -300, link, 0), NOW));
        assert!(!qualifies(&event("d", 61, link, 3), NOW), "too early");
        assert!(!qualifies(&event("e", -301, link, 3), NOW), "too late");
        assert!(!qualifies(&event("f", 0, None, 1), NOW), "a focus block");
        assert!(qualifies(&Event { online: true, ..event("g", 0, None, 0) }, NOW), "a Teams meeting whose link the feed leaves out");
    }

    #[test]
    fn an_event_is_offered_once_also_after_a_change() {
        let mut offered = Offered::new();
        let events = vec![event("a", 60, Some("https://meet.example.com/abc"), 3), event("b", 0, None, 0)];
        assert_eq!(new_offers(&events, NOW, &mut offered).iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["a"]);
        assert!(new_offers(&events, NOW, &mut offered).is_empty(), "the next check offers nothing new");
        let renamed = Event { title: "a, new title".into(), ..events[0].clone() };
        assert!(new_offers(&[renamed.clone()], NOW, &mut offered).is_empty());
        let other_copy = Event { uid: "another".into(), url: None, ..renamed };
        assert!(new_offers(&[other_copy], NOW, &mut offered).is_empty(), "the new title is known by now");
        let moved = Event { start: NOW + 30, ..events[0].clone() };
        assert_eq!(new_offers(&[moved], NOW, &mut offered).len(), 1, "another time is a new meeting");
    }

    #[test]
    fn many_meetings_at_one_time_give_three_offers_and_one_notification() {
        let all: Vec<Event> = (0..400).map(|n| Event { waiting: n < 390, ..event(&format!("m{n}"), 0, None, 2) }).collect();
        let mut offered = Offered::new();
        let first = new_offers(&all, NOW, &mut offered);
        assert_eq!(first.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["m390", "m391", "m392"], "an invitation with no answer comes last");
        assert!((0..5).all(|_| new_offers(&all, NOW, &mut offered).is_empty()));
        let offers: Vec<_> = first.into_iter().map(offer).collect();
        let notice = notice_for(&offers).unwrap();
        assert_eq!((notice.title.as_str(), notice.body.as_str(), notice.calendar.is_none()), ("3 meetings start now", concat!("m390, m391, m392. Open ", app_name!(), " to choose one."), true));
        assert_eq!(notice_for(&offers[..1]).unwrap().calendar.unwrap().title, "m390");
        // The next day, the old ones are gone from the list, by their time.
        new_offers(&[event("next", REMEMBER + 1, None, 2)], NOW + REMEMBER + 1, &mut offered);
        assert_eq!(offered.len(), 2);
    }

    #[test]
    fn the_start_page_shows_the_rest_of_today_with_ids_that_stay() {
        use chrono::TimeZone;
        let noon = chrono::Local.with_ymd_and_hms(2026, 1, 5, 12, 0, 0).unwrap().timestamp();
        let at = |title: &str, hours: i64, people: usize| Event { start: noon + hours * 3600, end: noon + hours * 3600 + 1800, ..event(title, 0, None, people) };
        let events = vec![
            at("late", 5, 2),
            Event { waiting: true, ..at("invited", 2, 2) },
            at("next", 2, 2),
            Event { end: noon + 60, ..at("now", -1, 2) },
            at("over", -2, 2),
            at("focus", 1, 1),
            Event { free: true, ..at("holiday", 1, 3) },
            at("tomorrow", 13, 2),
        ];
        let titles: Vec<String> = later_today(events, noon).into_iter().map(|e| e.title).collect();
        assert_eq!(titles, ["now", "next", "invited", "late"]);
        assert_eq!(calendar::suggest::id_of(&at("next", 2, 2)), calendar::suggest::id_of(&at("next", 2, 2)));
    }

    #[test]
    fn a_call_that_starts_near_an_offered_meeting_is_that_meeting() {
        let e = event("a", 0, None, 2);
        assert!(covers_call(&e, NOW - 60) && covers_call(&e, NOW + SAME_CALL - 1));
        assert!(!covers_call(&e, NOW + SAME_CALL), "later it can be another call");
        assert!(!covers_call(&Event { end: NOW + 300, ..e }, NOW + 300), "the meeting ended");
    }

    #[test]
    fn an_offer_ends_with_its_meeting() {
        let e = event("a", 0, None, 2);
        assert!(is_on(&e, NOW - 60) && is_on(&e, NOW + 1799) && !is_on(&e, NOW + 1800) && !is_on(&e, NOW + 5 * 3600));
    }

    #[test]
    fn two_meetings_at_one_time_are_both_offered() {
        let both = [event("a", 0, None, 2), event("b", 0, None, 2)];
        assert_eq!(new_offers(&both, NOW, &mut Offered::new()).len(), 2);
    }

    #[test]
    fn the_calendars_are_read_only_when_the_watcher_is_ready() {
        let mut offered = Offered::new();
        let reads = Cell::new(0);
        let fetch = || {
            reads.set(reads.get() + 1);
            vec![event("a", 0, Some("https://meet.example.com/abc"), 0)]
        };
        assert!(check(false, NOW, fetch, &mut offered).is_empty());
        assert_eq!(reads.get(), 0, "no read while the switch is off, setup is open or a recording runs");
        assert_eq!(check(true, NOW, fetch, &mut offered).len(), 1);
        assert_eq!(reads.get(), 1);
    }

    /// The window sees the title and the time of an event, and no person, address or link.
    #[test]
    fn an_offer_shows_only_the_title_and_the_time() {
        let shown = serde_json::to_value(offer(event("Hiring", 0, Some("https://meet.example.com/abc"), 2))).unwrap();
        assert_eq!(shown.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(), ["end", "id", "start", "title"]);
        assert_eq!(offer(event("", 0, None, 2)).title, "Meeting");
    }

    #[test]
    fn an_event_of_the_home_page_names_its_folder() {
        use crate::folders::{tests::folder, Store};
        let store = Store { started: true, folders: vec![folder("w", "Work", &["@example.com"])], ..Store::default() };
        let folder_of = |e: &Event, store: &Store| home_offer("t1", e, &Default::default(), store).folder;
        assert_eq!(folder_of(&event("Hiring", 0, None, 2), &store).as_deref(), Some("w"));
        assert_eq!(folder_of(&event("Focus", 0, None, 0), &store), None);
        assert_eq!(folder_of(&event("Hiring", 0, None, 2), &Store { started: false, ..store }), None, "no folders yet");
    }

    #[test]
    fn only_an_https_link_is_opened() {
        assert_eq!(https_url("https://meet.example.com/abc-defg?x=1"), Some("https://meet.example.com/abc-defg?x=1"));
        assert_eq!(https_url("  HTTPS://meet.example.com/a "), Some("HTTPS://meet.example.com/a"));
        for bad in [
            "http://meet.example.com/a",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "zoommtg://zoom.us/join?confno=1",
            "ftp://example.com",
            "https:/example.com",
            "https://",
            "https://exa mple.com",
            "https://example.com/\nopen",
            "x https://example.com",
            "",
        ] {
            assert_eq!(https_url(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn start_notes_records_under_the_title_then_opens_an_https_link() {
        let order = RefCell::new(Vec::new());
        start_with("Event title", Some("https://meet.example.com/abc"), |t| { order.borrow_mut().push(format!("record {t:?}")); Ok(()) }, |u| order.borrow_mut().push(format!("open {u}"))).unwrap();
        assert_eq!(*order.borrow(), vec!["record Some(\"Event title\")".to_string(), "open https://meet.example.com/abc".to_string()]);
    }

    #[test]
    fn start_notes_opens_nothing_without_an_https_link() {
        for url in [None, Some("http://meet.example.com/a"), Some("javascript:alert(1)"), Some("file:///etc/hosts")] {
            let opened = Cell::new(false);
            start_with("T", url, |_| Ok(()), |_| opened.set(true)).unwrap();
            assert!(!opened.get(), "{url:?}");
        }
    }

    #[test]
    fn a_failed_start_opens_no_link() {
        let opened = Cell::new(false);
        let r: Result<(), String> = start_with("T", Some("https://meet.example.com/a"), |_| Err("no models".into()), |_| opened.set(true));
        assert_eq!(r.unwrap_err(), "no models");
        assert!(!opened.get());
    }
}
