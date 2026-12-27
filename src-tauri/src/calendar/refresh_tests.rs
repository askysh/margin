use super::*;
use crate::calendar::net::tests::{server, text, Server};

/// Monday 5 January 2026, 08:00 UTC.
const NOW: i64 = 1_767_600_000;
const URL: &str = "https://calendar.google.com/calendar/ical/maya%40example.com/private-0123456789abcdef0123456789abcdef/basic.ics";

fn feed(events: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nX-WR-CALNAME:Team\r\n{events}END:VCALENDAR\r\n")
}

fn meeting(title: &str, day: &str) -> String {
    format!("BEGIN:VEVENT\r\nUID:{title}@example.com\r\nSUMMARY:{title}\r\nDTSTART:{day}T100000Z\r\nEND:VEVENT\r\n")
}

fn ask_at(server: &Server, old: &Cache, now: i64) -> Result<Fresh, Failed> {
    ask_link(server.wire, "s", &Secret::new(URL), old, now)
}

#[test]
fn a_link_gives_the_events_of_the_next_seven_days() {
    let body = feed(&["20260103", "20260104", "20260105", "20260112", "20260113"].map(|day| meeting(day, day)).concat());
    let server = server(move |_, r| r.respond(text(200, &body, &[])).unwrap());
    let fresh = ask_at(&server, &Cache::default(), NOW).unwrap();
    assert_eq!(fresh.name.as_deref(), Some("Team"));
    assert_eq!(fresh.cache.events.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["20260104", "20260105", "20260112"]);
    assert_eq!(fresh.cache.events[0].calendars, [CalendarId { source: "s".into(), calendar: "0".into() }]);
    assert_eq!((fresh.cache.updated, fresh.cache.problem), (Some(NOW), None));
}

#[test]
fn an_unchanged_calendar_is_not_read_again_until_the_next_day() {
    let server = server(|_, r| {
        let same = r.headers().iter().any(|h| h.field.equiv("If-None-Match") && h.value == "\"v1\"");
        r.respond(if same { text(304, "", &[]) } else { text(200, &feed(&meeting("Sync", "20260105")), &[("ETag", "\"v1\"")]) }).unwrap();
    });
    let first = ask_at(&server, &Cache::default(), NOW).unwrap().cache;
    let failed = Cache { problem: Some(Problem::Offline), failures: 3, ..first.clone() };
    let again = ask_at(&server, &failed, NOW + 300).unwrap();
    assert_eq!(again.name, None, "304");
    assert_eq!((again.cache.updated, again.cache.problem, again.cache.failures), (Some(NOW + 300), None, 0));
    assert_eq!(again.cache.events, first.events);
    let tomorrow = ask_at(&server, &first, NOW + DAY).unwrap();
    assert!(tomorrow.name.is_some(), "the 7 days moved, so Margin asks for the whole file");
}

#[test]
fn a_changed_calendar_replaces_the_events() {
    let count = std::sync::atomic::AtomicUsize::new(0);
    let server = server(move |_, r| {
        let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        r.respond(text(200, &feed(&meeting(if n < 2 { "Old" } else { "New" }, "20260105")), &[])).unwrap();
    });
    let first = ask_at(&server, &Cache::default(), NOW).unwrap().cache;
    let same = ask_at(&server, &first, NOW).unwrap();
    assert_eq!((same.name, same.cache.events.len()), (None, 1), "the same bytes are not read again");
    let new = ask_at(&server, &first, NOW).unwrap().cache;
    assert_eq!(new.events.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["New"]);
}

#[test]
fn each_answer_that_is_not_a_calendar_has_its_problem() {
    let server = server(|path, r| {
        let response = match path.rsplit('/').next().unwrap() {
            "page" => text(200, "<!doctype html><title>Sign in</title>", &[]),
            "busy" => text(429, "", &[("Retry-After", "900")]),
            "broken" => text(503, "", &[]),
            "login" => text(302, "", &[("Location", "http://login.example.com/")]),
            code => text(code.parse().unwrap(), "", &[]),
        };
        r.respond(response).unwrap();
    });
    let ask = |path: &str| ask_link(server.wire, "s", &Secret::new(format!("https://a.example.com/{path}")), &Cache::default(), NOW).unwrap_err();
    for (path, want) in [
        ("404", (Problem::Gone, None)), ("410", (Problem::Gone, None)), ("401", (Problem::Gone, None)), ("403", (Problem::Gone, None)), ("304", (Problem::Gone, None)),
        ("page", (Problem::NotACalendar, None)), ("busy", (Problem::Busy, Some(900))), ("broken", (Problem::Busy, None)), ("login", (Problem::Address, None)),
    ] {
        assert_eq!(ask(path), want, "{path}");
    }
}

#[test]
fn a_link_that_ends_is_told_once_and_its_events_stay() {
    let good = Cache { updated: Some(NOW), events: vec![Event::default()], ..Cache::default() };
    let (first, wait, news) = settle(good, Err((Problem::Gone, None)));
    assert_eq!((first.problem, first.events.len(), wait, news), (Some(Problem::Gone), 1, 600, false), "one wrong answer is no news");
    let (second, wait, news) = settle(first, Err((Problem::Gone, None)));
    assert_eq!((wait, news), (1200, true));
    // The file keeps that the person knows, also over a restart.
    let read: Cache = serde_json::from_str(&serde_json::to_string(&second).unwrap()).unwrap();
    let (third, _, news) = settle(read, Err((Problem::NotACalendar, None)));
    assert!(!news && third.updated == Some(NOW));
    // It works again, and ends again: that is news.
    let (well, _, _) = settle(third, Ok(Fresh { cache: Cache { updated: Some(NOW), ..Cache::default() }, name: None, calendars: None }));
    let (again, _, _) = settle(well, Err((Problem::Gone, None)));
    assert!(settle(again, Err((Problem::Gone, None))).2);
}

#[test]
fn an_account_that_ended_is_told_at_once_and_once() {
    let (first, _, news) = settle(Cache::default(), Err((Problem::SignIn, None)));
    assert!(news);
    assert!(!settle(first, Err((Problem::SignIn, None))).2);
}

#[test]
fn no_network_is_never_a_notification() {
    let mut cache = Cache::default();
    for _ in 0..20 {
        let (next, wait, news) = settle(cache, Err((Problem::Offline, None)));
        assert!(!news && wait <= LONGEST);
        cache = next;
    }
    assert_eq!(settle(Cache::default(), Err((Problem::Busy, Some(7200)))).1, 7200, "the provider says how long");
    assert_eq!(settle(Cache::default(), Err((Problem::Busy, Some(u64::MAX)))).1, DAY);
}

#[test]
fn a_source_is_asked_when_it_is_time_and_never_while_the_switch_is_off() {
    let mut sources = sources::Sources::with("s", vec![]);
    sources.sources.push(Source::system());
    let due = HashMap::from([("s".to_string(), Due { at: NOW + 100, hold: false })]);
    let ids = |s: &sources::Sources, due: &HashMap<String, Due>, now, all| to_ask(s, due, now, all).iter().map(|s| s.id.clone()).collect::<Vec<_>>();
    assert!(ids(&sources, &due, NOW, false).is_empty());
    assert_eq!(ids(&sources, &due, NOW + 100, false), ["s"], "the calendars of the Mac need no request");
    assert_eq!(ids(&sources, &due, NOW, true), ["s"], "after a wake, and when Settings opens");
    assert_eq!(ids(&sources, &HashMap::new(), NOW, false), ["s"], "a new start");
    let held = HashMap::from([("s".to_string(), Due { at: NOW + 100, hold: true })]);
    assert!(ids(&sources, &held, NOW, true).is_empty(), "the provider asked for fewer requests");
    assert_eq!(ids(&sources, &held, NOW + 100, false), ["s"]);
    sources.sources[0].on = false;
    assert!(ids(&sources, &HashMap::new(), NOW, true).is_empty());
    sources.sources[0].on = true;
    sources.on = false;
    assert!(ids(&sources, &HashMap::new(), NOW, true).is_empty());
}

/// A feed can name its own address. Margin does not write it down.
#[test]
fn a_feed_that_repeats_its_own_link_does_not_put_it_on_the_disk() {
    let secret = "private-0123456789abcdef0123456789abcdef";
    let body = format!(
        "BEGIN:VCALENDAR\r\nX-WR-CALNAME:{URL}\r\nSOURCE:{URL}\r\nBEGIN:VEVENT\r\nUID:{URL}\r\nSUMMARY:See {URL}\r\nX-GOOGLE-CONFERENCE:{URL}\r\nLOCATION:{URL}\r\nATTENDEE;CN=\"{URL}\":mailto:a@example.com\r\nDTSTART:20260105T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let etag = format!("\"{secret}\"");
    let server = server(move |_, r| r.respond(text(200, &body, &[("ETag", &etag)])).unwrap());
    let fresh = ask_at(&server, &Cache::default(), NOW).unwrap();
    assert_eq!(fresh.cache.events.len(), 1);
    let kept = format!("{fresh:?}{}", serde_json::to_string(&fresh.cache).unwrap());
    assert!(!kept.contains(secret) && !kept.contains("calendar.google.com"), "{kept}");
}

#[test]
fn the_link_of_google_names_the_owner() {
    assert_eq!(owner_of(&Secret::new(URL)).as_deref(), Some("maya@example.com"));
    assert_eq!(owner_of(&Secret::new("https://calendar.google.com/calendar/ical/abc%40group.calendar.google.com/private-1/basic.ics")), None);
    assert_eq!(owner_of(&Secret::new("https://outlook.office365.com/owa/calendar/a1/b2/calendar.ics")), None);
}

#[test]
fn a_round_asks_each_source_and_then_waits_its_five_minutes() {
    crate::calendar::sandbox::run("calendar::refresh::tests::a_round_asks_each_source_and_then_waits_its_five_minutes", || {
        let server = server(|_, r| r.respond(text(200, &feed(""), &[])).unwrap());
        let (wire, asked) = (server.wire, server.asked.clone());
        let count = || asked.swap(0, std::sync::atomic::Ordering::SeqCst);
        crate::calendar::settings::set_on(true).unwrap();
        for n in 0..2 {
            crate::calendar::settings::add_link(wire, &format!("https://a.example.com/SECRET{n}.ics"), &format!("{n}")).unwrap();
        }
        assert_eq!(count(), 2);
        let done = std::thread::spawn(move || {
            round(wire, false);
            round(wire, true);
        });
        let started = std::time::Instant::now();
        while !done.is_finished() {
            assert!(started.elapsed() < Duration::from_secs(10), "the round waits for itself");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(count(), 2, "only the round after a wake asked");
        crate::calendar::settings::set_on(false).unwrap();
        round(wire, true);
        assert_eq!(count(), 0);
    });
}

#[test]
fn only_a_whole_and_recent_answer_says_what_is_on_now() {
    crate::calendar::sandbox::run("calendar::refresh::tests::only_a_whole_and_recent_answer_says_what_is_on_now", || {
        let mut sources = sources::Sources::with("s", vec![crate::calendar::sources::tests::calendar("0", Default::default())]);
        assert!(!all_know(&sources, NOW), "no answer yet");
        let good = Cache { updated: Some(NOW), first_day: days(NOW).start, complete: true, ..Cache::default() };
        let knows = |sources: &sources::Sources, cache: Cache, now| {
            write("s", &cache);
            all_know(sources, now)
        };
        assert!(knows(&sources, good.clone(), NOW) && all_know(&sources, NOW + RECENT));
        assert!(!all_know(&sources, NOW + RECENT + 1), "the answer is old");
        assert!(!knows(&sources, Cache { complete: false, ..good.clone() }, NOW));
        assert!(!knows(&sources, Cache { problem: Some(Problem::Offline), ..good.clone() }, NOW));
        // A calendar that left the list is a doubt for a day.
        sources.sources[0].calendars[0].gone = Some(NOW);
        assert!(!knows(&sources, Cache { updated: Some(NOW), ..good.clone() }, NOW));
        assert!(knows(&sources, Cache { updated: Some(NOW + DAY), ..good }, NOW + DAY));
        assert!(all_know(&sources::Sources { sources: vec![Source::system()], ..sources }, NOW), "the calendars of the Mac are asked at that moment");
    });
}

/// "While the switch is off, Margin asks nobody."
#[test]
fn the_switch_stops_a_round_that_runs() {
    crate::calendar::sandbox::run("calendar::refresh::tests::the_switch_stops_a_round_that_runs", || {
        crate::calendar::settings::set_on(true).unwrap();
        let off = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let now_off = off.clone();
        let server = server(move |_, r| {
            if now_off.load(std::sync::atomic::Ordering::SeqCst) {
                crate::calendar::settings::set_on(false).unwrap();
            }
            r.respond(text(200, &feed(""), &[])).unwrap();
        });
        for n in 0..3 {
            crate::calendar::settings::add_link(server.wire, &format!("https://a.example.com/SECRET{n}.ics"), &n.to_string()).unwrap();
        }
        off.store(true, std::sync::atomic::Ordering::SeqCst);
        server.asked.store(0, std::sync::atomic::Ordering::SeqCst);
        round(server.wire, true);
        assert_eq!(server.asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    });
}
