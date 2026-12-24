//! Offers to start notes when a calendar event begins, like the call banner but from the
//! calendar (D67). Every 30 seconds, when setup is done, nothing records and the switch
//! "Start notes from my calendar" is on, the thread asks core for the events that start
//! within a minute or started up to 5 minutes ago. Core runs its `calendar-events` helper
//! for that (docs/architecture.md), so a Google calendar added in System Settings works.
//! Each event that looks like a meeting gets one offer: a banner in the window and, when
//! the window is not in front, a notification with Start notes. Nothing records without
//! the click. Start notes opens the call link when it is an `https://` link, and records
//! a call under the event's title.
//!
//! The thread starts on macOS only. Core reads no calendar on other systems.
//!
//! The start page asks for the rest of today with the same function, when the page shows it
//! (`today`, D123).

use crate::events::CalendarOffer;
use crate::recorder::{Kind, RecorderView};
use chrono::{NaiveDateTime, Timelike};
use minutes_core::calendar::CalendarEvent;
use std::collections::HashSet;

/// An event is offered from this many minutes before its start...
const LEAD_MINUTES: i64 = 1;
/// ...until this many minutes after it, for a call that you join a little late.
const LATE_MINUTES: i64 = 5;

/// True for an event that starts soon or just started and looks like a meeting: it has a
/// call link or at least two attendees. A lone reminder or focus block gets no offer.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn qualifies(e: &CalendarEvent) -> bool {
    let timely = (-LATE_MINUTES..=LEAD_MINUTES).contains(&e.minutes_until);
    timely && meeting_like(e)
}

/// The meetings of today that have not ended, in the order they start, for the start page.
/// It reads what the offers read, with a window up to midnight, and only when "Start notes
/// from my calendar" is on. Core's helper never asks for access.
pub fn today() -> Vec<CalendarOffer> {
    if !crate::corecfg::load().calendar.enabled {
        return Vec::new();
    }
    let now = chrono::Local::now().naive_local();
    let past = now.time().num_seconds_from_midnight() / 60;
    later_today(&minutes_core::calendar::schedule_events(past, 24 * 60 - past), now)
}

/// Of `events`, the ones of today that look like a meeting and have not ended at `now`. A
/// source that gives no end time counts an event as over 5 minutes after its start.
fn later_today(events: &[CalendarEvent], now: NaiveDateTime) -> Vec<CalendarOffer> {
    let time = |text: &str| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").ok();
    events
        .iter()
        .filter(|e| meeting_like(e))
        .filter(|e| {
            let Some(start) = time(&e.start).filter(|s| s.date() == now.date()) else { return false };
            match e.end.as_deref().and_then(time) {
                Some(end) => end > now,
                None => start + chrono::Duration::minutes(LATE_MINUTES) >= now,
            }
        })
        .map(offer)
        .collect()
}

fn offer(e: &CalendarEvent) -> CalendarOffer {
    CalendarOffer { title: e.title.clone(), start: e.start.clone(), url: e.url.clone(), attendees: e.attendees.clone() }
}

/// A call link, or at least two attendees. A lone reminder or focus block is no meeting.
fn meeting_like(e: &CalendarEvent) -> bool {
    e.url.as_deref().is_some_and(|u| !u.trim().is_empty()) || e.attendees.len() >= 2
}

/// The key that keeps an event from getting a second offer.
fn key(e: &CalendarEvent) -> String {
    format!("{}|{}", e.start, e.title)
}

/// The offers to make now: each qualifying event, once across calls.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn new_offers(events: &[CalendarEvent], offered: &mut HashSet<String>) -> Vec<CalendarOffer> {
    events
        .iter()
        .filter(|e| qualifies(e))
        .filter(|e| offered.insert(key(e)))
        .map(offer)
        .collect()
}

/// One pass of the watcher. `fetch` reads the calendar, and it runs only when `ready`.
/// A test passes a fake, because core's calendar calls start a real helper.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn check(ready: bool, fetch: impl FnOnce() -> Vec<CalendarEvent>, offered: &mut HashSet<String>) -> Vec<CalendarOffer> {
    if !ready {
        return Vec::new();
    }
    new_offers(&fetch(), offered)
}

/// Compiled for every system, as `calldetect::spawn` is. `main.rs` starts it on macOS only.
pub fn spawn() {
    use crate::events::{self, Notice};
    use std::time::Duration;
    std::thread::Builder::new()
        .name("margin-calendar-watch".into())
        .spawn(|| {
            let mut offered: HashSet<String> = HashSet::new();
            loop {
                std::thread::sleep(Duration::from_secs(30));
                let ready = crate::prefs::load().onboarding_complete
                    && !crate::recorder::recorder().is_recording()
                    && crate::corecfg::load().calendar.enabled;
                // Core's window: events that began up to LATE_MINUTES ago, or begin within
                // the next LEAD_MINUTES. `qualifies` keeps the exact edges.
                let fetch = || minutes_core::calendar::schedule_events(LATE_MINUTES as u32, LEAD_MINUTES as u32 + 1);
                for offer in check(ready, fetch, &mut offered) {
                    events::emit("calendar-upcoming", &offer);
                    // Shown only when the window is not in front, where the banner is.
                    events::notify(Notice {
                        title: offer.title.clone(),
                        body: "Starting now. Start notes in Margin?".into(),
                        meeting: None,
                        call_app: None,
                        job: None,
                        calendar: Some(offer),
                    });
                }
                if offered.len() > 500 {
                    offered.clear();
                }
            }
        })
        .expect("spawn calendar watch");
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

/// Start notes for an offer: record a call under the event's title, then open the call
/// link. The link opens only after the recording started, so a failed start does not
/// leave a call open with no notes.
pub fn start_notes(offer: &CalendarOffer) -> Result<RecorderView, String> {
    start_with(
        offer,
        |title| crate::commands::ops::start_recording(Kind::Call, title),
        open_url,
    )
}

fn start_with<T>(
    offer: &CalendarOffer,
    record: impl FnOnce(Option<String>) -> Result<T, String>,
    open: impl FnOnce(&str),
) -> Result<T, String> {
    let title = Some(offer.title.trim().to_string()).filter(|t| !t.is_empty());
    let view = record(title)?;
    if let Some(url) = offer.url.as_deref().and_then(https_url) {
        open(url);
    }
    Ok(view)
}

/// `open` takes the URL as one argument and runs no shell.
#[cfg(target_os = "macos")]
fn open_url(url: &str) {
    if let Err(error) = std::process::Command::new("/usr/bin/open").arg(url).status() {
        tracing::warn!(%error, "could not open the event's call link");
    }
}

/// Offers come only from the macOS calendar, so other systems open nothing.
#[cfg(not(target_os = "macos"))]
fn open_url(_url: &str) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn event(title: &str, minutes_until: i64, url: Option<&str>, attendees: usize) -> CalendarEvent {
        serde_json::from_value(serde_json::json!({
            "title": title,
            "start": "2026-11-27 10:00",
            "minutes_until": minutes_until,
            "attendees": (0..attendees).map(|i| format!("p{i}@example.com")).collect::<Vec<_>>(),
            "url": url,
        }))
        .unwrap()
    }

    fn offer(url: Option<&str>) -> CalendarOffer {
        CalendarOffer { title: "Event title".into(), start: "2026-11-27 10:00".into(), url: url.map(String::from), attendees: vec![] }
    }

    #[test]
    fn only_timely_meeting_like_events_qualify() {
        assert!(qualifies(&event("a", 1, Some("https://meet.example.com/abc"), 0)));
        assert!(qualifies(&event("b", 0, None, 2)));
        assert!(qualifies(&event("c", -5, Some("https://meet.example.com/x"), 0)));
        assert!(!qualifies(&event("d", 2, Some("https://meet.example.com/x"), 3)), "too early");
        assert!(!qualifies(&event("e", -6, Some("https://meet.example.com/x"), 3)), "too late");
        assert!(!qualifies(&event("f", 0, None, 1)), "a focus block");
        assert!(!qualifies(&event("g", 0, Some("  "), 0)), "a blank link");
    }

    #[test]
    fn the_start_page_shows_the_meetings_of_today_that_have_not_ended() {
        let at = |start: &str, end: Option<&str>, attendees: usize| -> CalendarEvent {
            serde_json::from_value(serde_json::json!({
                "title": start, "start": start, "end": end, "minutes_until": 0,
                "attendees": (0..attendees).map(|i| format!("p{i}@example.com")).collect::<Vec<_>>(),
            }))
            .unwrap()
        };
        let now = NaiveDateTime::parse_from_str("2026-11-27 10:00", "%Y-%m-%d %H:%M").unwrap();
        let events = [
            at("2026-11-27 08:00", Some("2026-11-27 09:00"), 2),
            at("2026-11-27 09:30", Some("2026-11-27 10:30"), 2),
            at("2026-11-27 09:50", None, 2),
            at("2026-11-27 09:57", None, 2),
            at("2026-11-27 12:00", Some("2026-11-27 13:00"), 1),
            at("2026-11-27 15:00", Some("2026-11-27 15:30"), 3),
            at("2026-11-28 09:00", Some("2026-11-28 10:00"), 2),
        ];
        let shown: Vec<String> = later_today(&events, now).into_iter().map(|e| e.title).collect();
        assert_eq!(shown, ["2026-11-27 09:30", "2026-11-27 09:57", "2026-11-27 15:00"]);
    }

    #[test]
    fn an_event_is_offered_once() {
        let mut offered = HashSet::new();
        let events = vec![event("a", 1, Some("https://meet.example.com/abc"), 3), event("b", 0, None, 0)];
        let first = new_offers(&events, &mut offered);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].title, "a");
        assert_eq!(first[0].url.as_deref(), Some("https://meet.example.com/abc"));
        assert!(new_offers(&events, &mut offered).is_empty(), "the next check offers nothing new");
    }

    #[test]
    fn the_calendar_is_read_only_when_the_watcher_is_ready() {
        let mut offered = HashSet::new();
        let reads = Cell::new(0);
        let fetch = || {
            reads.set(reads.get() + 1);
            vec![event("a", 0, Some("https://meet.example.com/abc"), 0)]
        };
        assert!(check(false, fetch, &mut offered).is_empty());
        assert_eq!(reads.get(), 0, "no read while the switch is off, setup is open or a recording runs");
        assert_eq!(check(true, fetch, &mut offered).len(), 1);
        assert_eq!(reads.get(), 1);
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
        let o = offer(Some("https://meet.example.com/abc"));
        start_with(&o, |t| { order.borrow_mut().push(format!("record {t:?}")); Ok(()) }, |u| order.borrow_mut().push(format!("open {u}"))).unwrap();
        assert_eq!(*order.borrow(), vec!["record Some(\"Event title\")".to_string(), "open https://meet.example.com/abc".to_string()]);
    }

    #[test]
    fn start_notes_opens_nothing_without_an_https_link() {
        for url in [None, Some("http://meet.example.com/a"), Some("javascript:alert(1)"), Some("file:///etc/hosts")] {
            let opened = Cell::new(false);
            start_with(&offer(url), |_| Ok(()), |_| opened.set(true)).unwrap();
            assert!(!opened.get(), "{url:?}");
        }
    }

    #[test]
    fn a_failed_start_opens_no_link() {
        let opened = Cell::new(false);
        let r: Result<(), String> = start_with(&offer(Some("https://meet.example.com/a")), |_| Err("no models".into()), |_| opened.set(true));
        assert_eq!(r.unwrap_err(), "no models");
        assert!(!opened.get());
    }
}
