//! The second review of D118: attacks on the promises of the calendar. Every server is local and
//! every feed is made up. A test that fails today is `#[ignore]`d, and the reason names the hole.
//! Run those with `cargo test calendar::attack_tests -- --ignored`.

use super::ics::{self, Zone};
use super::merge::{self, Seen};
use super::net::tests::{server, text, Server};
use super::net::{is_public, Limits, Trouble, Wire, FEED};
use super::refresh::{self, Cache};
use super::secrets::{self, Secret};
use super::sources::{self, Calendar, Choice, Kind, Source, Sources};
use super::{google, sandbox, settings, CalendarId, Event, Person};
use crate::calendar_lookup::Lookup;
use crate::folders::{self, tests::folder};
use chrono::TimeZone;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: i64 = 24 * 60 * 60;

fn feed(body: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{}END:VCALENDAR\r\n", body.replace("\r\n", "\n").replace('\n', "\r\n"))
}

fn stamp(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).unwrap().format("%Y%m%dT%H%M%SZ").to_string()
}

/// A VEVENT of 30 minutes with these extra lines.
fn vevent(title: &str, at: i64, lines: &str) -> String {
    format!("BEGIN:VEVENT\nUID:{title}@example.com\nSUMMARY:{title}\nDTSTART:{}\nDTEND:{}\n{lines}END:VEVENT\n", stamp(at), stamp(at + 1800))
}

const GUESTS: &str = "ATTENDEE;CN=Lena:mailto:lena@example.net\nATTENDEE;CN=Sam:mailto:sam@example.net\n";

fn event(title: &str, start: i64, calendar: &str) -> Event {
    Event {
        uid: title.into(),
        title: title.into(),
        start,
        end: start + 1800,
        people: vec![Person { name: "Lena".into(), email: "lena@example.net".into() }, Person { name: "Sam".into(), email: "sam@example.net".into() }],
        calendars: vec![CalendarId { source: calendar.into(), calendar: "0".into() }],
        ..Event::default()
    }
}

fn two_folders() -> folders::Store {
    folders::Store { started: true, folders: vec![folder("w", "Work", &["@example.com"]), folder("p", "Personal", &["@example.org"])], ..Default::default() }
}

fn link_source(id: &str, folder: Choice) -> Source {
    Source { id: id.into(), kind: Kind::Link, provider: "Google".into(), label: id.into(), on: true, calendars: vec![Calendar { id: "0".into(), name: id.into(), on: true, folder }] }
}

/// A computer with a work calendar (→ Work) and a home calendar (→ Personal).
fn work_and_home() -> Sources {
    sources::edit(|s| {
        s.on = true;
        s.sources = vec![link_source("work", Choice::Folder("w".into())), link_source("home", Choice::Folder("p".into()))];
        Ok(())
    })
    .unwrap();
    sources::load()
}

/// The folder of a recording that starts by hand, with no title, now: the way of the app from
/// Start to the folder.
fn folder_by_hand(sources: &Sources, now: i64) -> Option<String> {
    let lookup = Lookup::new(chrono::Local.timestamp_opt(now, 0).unwrap(), None);
    lookup.seen(&lookup.job_event(None)).folder(sources, &two_folders())
}

/// Give a source the answer of its provider.
fn answered(id: &str, link: &str, body: &str, now: i64) {
    let body = body.to_string();
    let server = server(move |_, r| r.respond(text(200, &body, &[])).unwrap());
    refresh::keep(id, &refresh::ask_link(server.wire, id, &Secret::new(link), &Cache::default(), now).unwrap().cache);
}

/// The memory of this process now, in MB.
fn used_mb() -> u64 {
    let out = std::process::Command::new("/bin/ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().unwrap() / 1024
}

// ---------------------------------------------------------------- 1. secrets

/// The provider answers slowly. The person clicks Remove in between.
#[test]
#[ignore = "fails: replace_link saves the link after Remove, so an entry with no source stays in the Keychain"]
fn a_link_that_is_replaced_during_remove_does_not_stay_in_the_keychain() {
    sandbox::run("calendar::attack_tests::a_link_that_is_replaced_during_remove_does_not_stay_in_the_keychain", || {
        settings::set_on(true).unwrap();
        let victim: Arc<Mutex<Option<String>>> = Arc::default();
        let id = victim.clone();
        let server = server(move |_, r| {
            if let Some(id) = id.lock().unwrap().take() {
                settings::remove(Wire::default(), &id).unwrap();
            }
            r.respond(text(200, &feed(""), &[])).unwrap();
        });
        let id = settings::add_link(server.wire, "https://a.example.com/SECRET-one.ics", "A").unwrap().sources[0].id.clone();
        *victim.lock().unwrap() = Some(id.clone());
        assert!(settings::replace_link(server.wire, &id, "https://a.example.com/SECRET-two.ics").is_err());
        assert!(sources::load().sources.is_empty());
        assert_eq!(secrets::load(&id), Err(secrets::Trouble::Missing), "Remove said that the link is gone");
    });
}

/// Reset waits for no request that is on its way.
#[test]
#[ignore = "fails: add_link saves the link and the source after a Reset"]
fn a_link_that_is_added_during_reset_does_not_come_back() {
    sandbox::run("calendar::attack_tests::a_link_that_is_added_during_reset_does_not_come_back", || {
        settings::set_on(true).unwrap();
        let server = server(move |_, r| {
            settings::reset();
            r.respond(text(200, &feed(""), &[])).unwrap();
        });
        let _ = settings::add_link(server.wire, "https://a.example.com/SECRET-one.ics", "A");
        let left = sources::load().sources;
        assert!(left.is_empty(), "Reset removes all of it, and {} source is back", left.len());
    });
}

/// `without_link` cleans the title, the UID, the names and the link of the call. A server can
/// put the address in other places too.
#[test]
#[ignore = "fails: Last-Modified, the address of a guest and the organizer are saved as they come"]
fn a_link_is_not_saved_from_the_other_fields_of_an_answer() {
    let now = refresh::now();
    let link = Secret::new("https://calendar.example.com/private-SECRET0123456789/basic.ics");
    let body = feed(&vevent("Sync", now, "ORGANIZER:mailto:private-SECRET0123456789@example.com\nATTENDEE:mailto:private-SECRET0123456789@example.com\n"));
    let server = server(move |_, r| r.respond(text(200, &body, &[("Last-Modified", "private-SECRET0123456789")])).unwrap());
    let fresh = refresh::ask_link(server.wire, "s", &link, &Cache::default(), now).unwrap();
    // The address is in small letters by then.
    let kept = serde_json::to_string(&fresh.cache).unwrap().to_lowercase();
    assert_eq!(kept.matches("secret0123456789").count(), 0, "{kept}");
}

/// The key of an account changes during Remove: Google can send a new one with each answer.
#[test]
#[ignore = "fails: access_for saves the new key after Remove, with no source"]
fn a_new_key_that_comes_during_remove_is_not_kept() {
    sandbox::run("calendar::attack_tests::a_new_key_that_comes_during_remove_is_not_kept", || {
        sources::edit(|s| {
            s.on = true;
            s.sources = vec![Source { kind: Kind::Google, ..link_source("g", Choice::Invites) }];
            Ok(())
        })
        .unwrap();
        secrets::save("g", &Secret::new("SECRET-old")).unwrap();
        let server = server(move |path, r| {
            if path.ends_with("/token") {
                // The part of Remove before it tells Google.
                std::thread::spawn(|| settings::remove(Wire { fake: Some("127.0.0.1:9".parse().unwrap()) }, "g").unwrap()).join().unwrap();
                return r.respond(text(200, r#"{"access_token":"SECRET-a","refresh_token":"SECRET-new","expires_in":3599}"#, &[])).unwrap();
            }
            r.respond(text(200, r#"{"items":[]}"#, &[])).unwrap();
        });
        refresh::ask_now(server.wire, "g");
        assert!(sources::load().sources.is_empty());
        assert_eq!(secrets::load("g"), Err(secrets::Trouble::Missing));
    });
}

// ---------------------------------------------------------------- 2. the sign-in

const SCOPE: &str = "https://www.googleapis.com/auth/calendar.events.readonly https://www.googleapis.com/auth/calendar.calendarlist.readonly";

/// A stand-in for Google with one account. `scope` is what the person ticked.
fn google_with(scope: &'static str, revoked: Arc<Mutex<Vec<String>>>) -> Server {
    server(move |path, mut r| {
        let mut body = String::new();
        std::io::Read::read_to_string(r.as_reader(), &mut body).unwrap();
        let answer = match path.split('?').next().unwrap() {
            "/oauth2.googleapis.com/token" => format!(r#"{{"access_token":"SECRET-a","refresh_token":"SECRET-r","expires_in":3599,"scope":"{scope}"}}"#),
            "/oauth2.googleapis.com/revoke" => {
                revoked.lock().unwrap().push(body);
                "{}".into()
            }
            "/www.googleapis.com/calendar/v3/users/me/calendarList" => r#"{"items":[{"id":"maya@example.com","summary":"Maya","primary":true,"accessRole":"owner"}]}"#.into(),
            _ => r#"{"items":[]}"#.into(),
        };
        r.respond(text(200, &answer, &[])).unwrap();
    })
}

fn get(address: &str) -> Option<u16> {
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(3))).build().into();
    agent.get(address).call().ok().map(|r| r.status().as_u16())
}

/// The address and the state of the door, from the page that Margin opens.
fn door_of(page: &str) -> (String, String) {
    let url = tauri::Url::parse(page).unwrap();
    let get = |name: &str| url.query_pairs().find(|(k, _)| k == name).unwrap().1.into_owned();
    (get("redirect_uri"), get("state"))
}

/// Other programs and web pages reach the door too. They hold connections open, guess, send a
/// POST, and send the wrong Host, as a name that points to this computer does. The real answer
/// still comes through, and nothing of theirs counts.
#[test]
fn the_door_stays_open_for_the_person_and_shut_for_everybody_else() {
    sandbox::run("calendar::attack_tests::the_door_stays_open_for_the_person_and_shut_for_everybody_else", || {
        settings::set_on(true).unwrap();
        let google = google_with(SCOPE, Arc::default());
        let refused = Arc::new(AtomicBool::new(true));
        let all_refused = refused.clone();
        let open = move |page: &str| {
            let (door, state) = door_of(page);
            assert!(door.starts_with("http://127.0.0.1:"), "only this computer: {door}");
            std::thread::spawn(move || {
                let at = door.trim_start_matches("http://").to_string();
                let idle: Vec<_> = (0..60).map(|_| std::net::TcpStream::connect(&at).unwrap()).collect();
                for n in 0..150 {
                    let guess = get(&format!("{door}/?state={n}&code=SECRET-bad"));
                    all_refused.fetch_and(guess == Some(400), Ordering::SeqCst);
                }
                // A name that somebody points to 127.0.0.1, with no state.
                let mut rebound = std::net::TcpStream::connect(&at).unwrap();
                std::io::Write::write_all(&mut rebound, b"GET /?code=SECRET-bad HTTP/1.1\r\nHost: evil.example.com\r\nConnection: close\r\n\r\n").unwrap();
                let mut said = String::new();
                std::io::Read::read_to_string(&mut rebound, &mut said).unwrap();
                all_refused.fetch_and(said.starts_with("HTTP/1.1 400") && !said.to_lowercase().contains("access-control"), Ordering::SeqCst);
                assert_eq!(get(&format!("{door}/?state={state}&code=SECRET-good")), Some(200));
                drop(idle);
            });
        };
        let client = google::client().unwrap();
        google::sign_in(google.wire, &client, None, open, Duration::from_secs(30)).unwrap();
        assert!(refused.load(Ordering::SeqCst), "a guess got more than a 400");
        assert_eq!(sources::load().sources.len(), 1);
    });
}

#[test]
fn the_door_is_closed_soon_after_the_answer() {
    sandbox::run("calendar::attack_tests::the_door_is_closed_soon_after_the_answer", || {
        settings::set_on(true).unwrap();
        let google = google_with(SCOPE, Arc::default());
        let at = Arc::new(Mutex::new(String::new()));
        let seen = at.clone();
        let open = move |page: &str| {
            let (door, state) = door_of(page);
            *seen.lock().unwrap() = door.clone();
            std::thread::spawn(move || get(&format!("{door}/?state={state}&code=SECRET-good")));
        };
        google::sign_in(google.wire, &google::client().unwrap(), None, open, Duration::from_secs(10)).unwrap();
        std::thread::sleep(Duration::from_secs(7));
        assert_eq!(get(&at.lock().unwrap()), None, "nobody listens any more");
    });
}

/// Google ends every key of the app for the account, so a revoke here also ends the row.
#[test]
#[ignore = "fails: a second sign-in with one tick missing revokes the account that already works"]
fn a_second_sign_in_with_one_tick_missing_does_not_end_the_account() {
    sandbox::run("calendar::attack_tests::a_second_sign_in_with_one_tick_missing_does_not_end_the_account", || {
        settings::set_on(true).unwrap();
        let answer = |page: &str| {
            let (door, state) = door_of(page);
            std::thread::spawn(move || get(&format!("{door}/?state={state}&code=SECRET-good")));
        };
        let client = google::client().unwrap();
        google::sign_in(google_with(SCOPE, Arc::default()).wire, &client, None, answer, Duration::from_secs(10)).unwrap();
        let id = sources::load().sources[0].id.clone();
        let revoked: Arc<Mutex<Vec<String>>> = Arc::default();
        let half = google_with("https://www.googleapis.com/auth/calendar.events.readonly", revoked.clone());
        assert_eq!(google::sign_in(half.wire, &client, Some(&id), answer, Duration::from_secs(10)), Err(google::Refusal::Partial));
        assert!(revoked.lock().unwrap().is_empty(), "the access of the account that is here ended");
    });
}

// ---------------------------------------------------------------- 3. the fetch

#[test]
fn more_forms_of_a_local_address_are_refused() {
    let ok = |url: &str| super::net::checked(tauri::Url::parse(url).unwrap()).is_ok();
    for bad in ["https://127.1/a", "https://0177.0.0.1/a", "https://127.0.0.1./a", "https://LOCALHOST./a", "https://a.localhost/a", "https://[::ffff:7f00:1]/a", "https://[::ffff:0:7f00:1]/a", "https://[fec0::1]/a", "https://①②⑦.0.0.1/a", "https://@example.com:x@10.0.0.1/a"] {
        assert!(tauri::Url::parse(bad).is_err() || !ok(bad), "{bad}");
    }
    for local in ["64:ff9b:1::a00:1", "::ffff:169.254.169.254", "100:64::1", "192.0.0.8", "240.0.0.1", "2002:7f00:1::"] {
        assert!(!is_public(local.parse().unwrap()), "{local}");
    }
}

/// 200 MB of nothing in 200 kB.
#[cfg(unix)]
#[test]
fn a_small_answer_that_unpacks_to_much_is_too_large() {
    let packed = std::process::Command::new("/bin/sh").args(["-c", "head -c 200000000 /dev/zero | gzip -c"]).output().unwrap().stdout;
    assert!(packed.len() < 1_000_000);
    let server = server(move |_, r| r.respond(tiny_http::Response::from_data(packed.clone()).with_header(tiny_http::Header::from_bytes("Content-Encoding", "gzip").unwrap())).unwrap());
    let started = Instant::now();
    let limits = Limits { time: Duration::from_secs(20), ..FEED };
    assert_eq!(server.wire.send("https://a.example.com/bomb", &Default::default(), limits), Err(Trouble::TooLarge));
    assert!(started.elapsed() < Duration::from_secs(20));
}

/// A time zone of the file can have a rule for each hour. Each event then keeps its own copy of
/// all the changes. This feed has 28 kB. With 5000 events and 60 rules it has 700 kB, and the
/// copies need about 48 GB.
#[cfg(unix)]
#[test]
#[ignore = "fails: a feed of 28 kB takes 600 to 900 MB, because each event copies the changes of its zone"]
fn a_zone_with_many_changes_does_not_fill_the_memory() {
    sandbox::run("calendar::attack_tests::a_zone_with_many_changes_does_not_fill_the_memory", || {
        let now = refresh::now();
        let part = "BEGIN:STANDARD\nDTSTART:20200101T000000\nTZOFFSETFROM:+0100\nTZOFFSETTO:+0100\nRRULE:FREQ=HOURLY\nEND:STANDARD\n";
        let zone = format!("BEGIN:VTIMEZONE\nTZID:Odd Place\n{}END:VTIMEZONE\n", part.repeat(20));
        let day = chrono::DateTime::from_timestamp(now, 0).unwrap().format("%Y%m%d");
        let events: String = (0..300).map(|n| format!("BEGIN:VEVENT\nUID:{n}\nSUMMARY:S{n}\nDTSTART;TZID=Odd Place:{day}T100000\nEND:VEVENT\n")).collect();
        let body = feed(&(zone + &events));
        let before = used_mb();
        let done = Arc::new(AtomicBool::new(false));
        let (stop, most) = (done.clone(), Arc::new(Mutex::new(0)));
        let seen = most.clone();
        let watch = std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let now = used_mb();
                let mut most = seen.lock().unwrap();
                *most = now.max(*most);
                drop(most);
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let read = ics::read(body.as_bytes(), refresh::days(now), None, &Zone::System).unwrap();
        done.store(true, Ordering::SeqCst);
        watch.join().unwrap();
        let used = most.lock().unwrap().saturating_sub(before);
        println!("a feed of {} kB used {used} MB for {} events", body.len() / 1000, read.events.len());
        assert!(used < 200, "a feed of {} kB used {used} MB", body.len() / 1000);
    });
}

/// `MAX_EVENTS` counts what is in the file, and not what the rules make of it. All of them go to
/// the disk, and the watcher reads that file every 30 seconds.
#[test]
#[ignore = "fails: one event of 200 bytes becomes 10000 events, and a feed can have 5000 of those"]
fn the_rules_of_a_feed_do_not_make_more_events_than_the_limit() {
    let now = refresh::now();
    let minutes = (0..60).map(|m| m.to_string()).collect::<Vec<_>>().join(",");
    let body = feed(&vevent("Sync", now - DAY, &format!("RRULE:FREQ=HOURLY;BYMINUTE={minutes}\n")));
    let read = ics::read(body.as_bytes(), refresh::days(now), None, &Zone::System).unwrap();
    assert!(read.events.len() <= 5_000, "one event became {}", read.events.len());
}

/// A rule with a COUNT starts at its first day, and one that never matches runs to today.
#[test]
#[ignore = "fails: a rule with a COUNT that never matches takes 8.5 ms in an optimized build, so 43 s for a feed of 5000"]
fn rules_that_never_match_do_not_hold_the_feed_back() {
    let now = refresh::now();
    let rule = |n: usize| format!("BEGIN:VEVENT\nUID:{n}\nSUMMARY:S\nDTSTART:00010101T000000Z\nRRULE:FREQ=HOURLY;COUNT=9;BYMONTH=2;BYMONTHDAY=30\nEND:VEVENT\n");
    let body = feed(&(0..50).map(rule).collect::<String>());
    let started = Instant::now();
    ics::read(body.as_bytes(), refresh::days(now), None, &Zone::System).unwrap();
    let each = started.elapsed() / 50;
    println!("{each:?} for each event, {:?} for a full feed of 5000", each * 5000);
    assert!(each * 5000 < Duration::from_secs(40), "{:?} for a full feed", each * 5000);
}

/// Broken, odd and hostile files. Not one stops the reader.
#[test]
fn a_file_that_makes_no_sense_gives_no_panic() {
    let now = refresh::now();
    let bodies = [
        "BEGIN:VEVENT\n".repeat(5000),
        "BEGIN:VTIMEZONE\n".repeat(5000),
        format!("BEGIN:VTIMEZONE\nTZID:X\n{}END:VTIMEZONE\n", "BEGIN:STANDARD\n".repeat(20_000)),
        vevent("a", now, &"BEGIN:VALARM\n".repeat(5000)),
        vevent("b", now, "RRULE:FREQ=DAILY;INTERVAL=65535;BYSETPOS=-366,366;BYWEEKNO=-53,53;BYYEARDAY=-366\n"),
        vevent("c", now, "RRULE:FREQ=WEEKLY;COUNT=0;UNTIL=99991231T235959Z\nRRULE:FREQ=\nEXDATE:\nRDATE;VALUE=PERIOD:/\n"),
        "BEGIN:VEVENT\nUID:d\nDTSTART:99991231T235959Z\nDURATION:P99999999W\nEND:VEVENT\n".into(),
        "BEGIN:VEVENT\nUID:e\nDTSTART;TZID=\"/a/../b\":20260230T250000\nEND:VEVENT\n".into(),
        format!("BEGIN:VEVENT\nUID:f\nSUMMARY:{}\nDTSTART:{}\nEND:VEVENT\n", "é\n ".repeat(20_000), stamp(now)),
    ];
    for (n, body) in bodies.iter().enumerate() {
        let started = Instant::now();
        let _ = ics::read(feed(body).as_bytes(), refresh::days(now), Some("maya@example.com"), &Zone::System);
        assert!(started.elapsed() < Duration::from_secs(10), "body {n} took {:?}", started.elapsed());
    }
    let _ = ics::read(b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:\xff\xfe\r\nEND:VEVENT", refresh::days(now), None, &Zone::System);
}

/// The watcher does this every 30 seconds, and a Start does it too.
#[test]
#[ignore = "fails in a debug build: merge compares each event with each other one. An optimized build needs 0.2 s, and about 5 s for 5000"]
fn a_thousand_events_at_one_time_are_merged_quickly() {
    let all: Vec<Event> = (0..1000).map(|n| event(&format!("Meeting number {n}"), 0, "work")).collect();
    let started = Instant::now();
    assert_eq!(merge::merge(all).len(), 1000);
    println!("1000 events took {:?}; 5000 take 25 times as long", started.elapsed());
    assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
}

// ---------------------------------------------------------------- 4. the folder

/// The home calendar has a private meeting now, and Margin cannot read that event.
#[test]
#[ignore = "fails: an event that could not be read is no doubt, so a private recording goes to Work"]
fn an_event_that_could_not_be_read_is_a_doubt() {
    sandbox::run("calendar::attack_tests::an_event_that_could_not_be_read_is_a_doubt", || {
        let (sources, now) = (work_and_home(), refresh::now());
        answered("work", "https://a.example.com/w.ics", &feed(&vevent("Standup", now, GUESTS)), now);
        // A description with a pasted picture is over the limit of one event.
        let large = vevent("Doctor", now, &format!("{GUESTS}DESCRIPTION:{}\n", "x".repeat(300_000)));
        answered("home", "https://a.example.com/h.ics", &feed(&large), now);
        assert_eq!(folder_by_hand(&sources, now), None);
    });
}

/// The link of the home calendar ended 6 days ago. Margin knows nothing about the days since.
#[test]
#[ignore = "fails: a calendar with a problem counts as complete for 8 days, so a private recording goes to Work"]
fn a_calendar_that_stopped_answering_days_ago_is_a_doubt() {
    sandbox::run("calendar::attack_tests::a_calendar_that_stopped_answering_days_ago_is_a_doubt", || {
        let (sources, now) = (work_and_home(), refresh::now());
        answered("work", "https://a.example.com/w.ics", &feed(&vevent("Standup", now, GUESTS)), now);
        let old = now - 6 * DAY;
        refresh::keep("home", &Cache { updated: Some(old), problem: Some(refresh::Problem::Gone), failures: 100, first_day: refresh::days(old).start, ..Cache::default() });
        assert_eq!(folder_by_hand(&sources, now), None);
    });
}

/// One calendar of an account answers 404. The others hide that.
#[test]
#[ignore = "fails: a calendar of an account that answers 404 is skipped, and the answer still counts as complete"]
fn a_calendar_of_an_account_that_did_not_answer_is_a_doubt() {
    sandbox::run("calendar::attack_tests::a_calendar_of_an_account_that_did_not_answer_is_a_doubt", || {
        let now = refresh::now();
        let start = chrono::DateTime::from_timestamp(now, 0).unwrap();
        let standup = format!(r#"{{"items":[{{"summary":"Standup","iCalUID":"s","start":{{"dateTime":"{}"}},"end":{{"dateTime":"{}"}},"attendees":[{{"email":"a@example.net"}},{{"email":"b@example.net"}}]}}]}}"#, start.to_rfc3339(), (start + chrono::Duration::minutes(30)).to_rfc3339());
        let server = server(move |path, r| {
            let (status, body) = match path.split('?').next().unwrap() {
                p if p.ends_with("/token") => (200, r#"{"access_token":"SECRET-a","expires_in":3599}"#.to_string()),
                p if p.ends_with("/calendarList") => (200, r#"{"items":[{"id":"job","summary":"Job","primary":true,"accessRole":"owner"},{"id":"home","summary":"Home","accessRole":"owner"}]}"#.to_string()),
                p if p.contains("/calendars/job/") => (200, standup.clone()),
                _ => (404, "{}".to_string()),
            };
            r.respond(text(status, &body, &[])).unwrap();
        });
        let calendar = |id: &str, folder: &str| Calendar { id: id.into(), name: id.into(), on: true, folder: Choice::Folder(folder.into()) };
        sources::edit(|s| {
            s.on = true;
            s.sources = vec![Source { kind: Kind::Google, calendars: vec![calendar("job", "w"), calendar("home", "p")], ..link_source("g", Choice::Invites) }];
            Ok(())
        })
        .unwrap();
        secrets::save("g", &Secret::new("SECRET-r")).unwrap();
        refresh::ask_now(server.wire, "g");
        assert_eq!(refresh::cache("g").events.len(), 1, "the job calendar answered");
        assert_eq!(folder_by_hand(&sources::load(), now), None);
    });
}

/// A stranger sends an invite, and the provider puts it in the work calendar. Nobody answered it.
/// The person records a private call by hand at that time.
#[test]
#[ignore = "fails: an invite that the person never answered moves a private recording to Work"]
fn an_invite_from_a_stranger_does_not_choose_the_folder() {
    sandbox::run("calendar::attack_tests::an_invite_from_a_stranger_does_not_choose_the_folder", || {
        let (sources, now) = (work_and_home(), refresh::now());
        let invite = "ORGANIZER:mailto:stranger@example.net\nATTENDEE;PARTSTAT=ACCEPTED:mailto:stranger@example.net\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:maya@example.com\n";
        answered("work", "https://calendar.example.com/ical/maya%40example.com/private-0123456789/basic.ics", &feed(&vevent("Offer", now, invite)), now);
        answered("home", "https://a.example.com/h.ics", &feed(""), now);
        assert_eq!(folder_by_hand(&sources, now), None);
    });
}

/// The other way round: a stranger cannot pull a work recording into Personal, because the work
/// meeting at that time makes two. A copy with the UID and the times of the work meeting makes
/// one meeting with two answers.
#[test]
fn an_invite_from_a_stranger_beside_a_work_meeting_gives_no_folder() {
    let sources = Sources { on: true, sources: vec![link_source("work", Choice::Folder("w".into())), link_source("home", Choice::Folder("p".into()))] };
    let standup = event("Standup", 0, "work");
    let forged = [Event { uid: "other".into(), title: "Offer".into(), ..event("Offer", 0, "home") }, Event { calendars: vec![CalendarId { source: "home".into(), calendar: "0".into() }], ..standup.clone() }, event("..\u{202e}/Standup", 60, "home")];
    for invite in forged {
        let all = merge::merge(vec![standup.clone(), invite.clone()]);
        for first in &all {
            assert_eq!(Seen::new(Some(first), false, &all, 60).folder(&sources, &two_folders()), None, "{invite:?}");
        }
    }
}

/// "A time that shows as free does not count" is for the second meeting. The only event at that
/// time still decides, also when it is a note of a colleague.
#[test]
#[ignore = "fails: an event that shows the time as free chooses the folder when it is the only one"]
fn an_event_that_shows_as_free_does_not_choose_the_folder() {
    sandbox::run("calendar::attack_tests::an_event_that_shows_as_free_does_not_choose_the_folder", || {
        let (sources, now) = (work_and_home(), refresh::now());
        answered("work", "https://a.example.com/w.ics", &feed(&vevent("Lena is away", now, &format!("{GUESTS}TRANSP:TRANSPARENT\n"))), now);
        answered("home", "https://a.example.com/h.ics", &feed(""), now);
        assert_eq!(folder_by_hand(&sources, now), None);
    });
}

/// The banner and the notification stay until somebody closes them.
#[test]
#[ignore = "fails: a click on an offer from this morning gives the folder of this morning's meeting"]
fn an_offer_that_is_over_does_not_choose_the_folder() {
    let sources = Sources { on: true, sources: vec![link_source("work", Choice::Folder("w".into()))] };
    let morning = event("Standup", 0, "work");
    assert_eq!(Seen::new(Some(&morning), true, &[], 5 * 60 * 60).folder(&sources, &two_folders()), None);
}

/// macOS and Google can answer with an empty or a short list, for example while an account
/// syncs or signs in again. The next list has the calendar again.
#[test]
#[ignore = "fails: a calendar that is missing from one answer loses its tick and its folder, and No folder becomes By who is invited"]
fn a_calendar_that_was_missing_once_keeps_its_choice() {
    let mut source = link_source("s", Choice::None);
    source.calendars[0].on = false;
    let listed = vec![Calendar { id: "0".into(), name: "Private".into(), on: true, folder: Choice::default() }];
    source.update_calendars(vec![]);
    source.update_calendars(listed);
    assert_eq!((source.calendars[0].on, &source.calendars[0].folder), (false, &Choice::None));
}

// ---------------------------------------------------------------- 5. text from outside

#[test]
fn text_from_a_feed_is_one_line_and_not_too_long() {
    let now = refresh::now();
    let nasty = "---\\ntitle: x\\n../../../etc\\u0000 \u{2028}<img src=x onerror=alert(1)>\u{7}";
    let lines = format!("ATTENDEE;CN=\"{}\":mailto:a@example.com\nATTENDEE;CN=\"a^nb\":mailto:b@example.com\n", "n".repeat(5000));
    let body = feed(&vevent("x", now, &lines).replace("SUMMARY:x", &format!("SUMMARY:{nasty}{}", "t".repeat(5000))));
    let e = ics::read(body.as_bytes(), refresh::days(now), None, &Zone::System).unwrap().events.remove(0);
    for text in std::iter::once(&e.title).chain(e.people.iter().map(|p| &p.name)) {
        assert!(!text.chars().any(|c| c.is_control() || c == '\u{2028}'), "{text:?}");
        assert!(text.chars().count() <= 300);
    }
}

/// A person with no name goes into the meeting file and the hints with the address.
#[test]
#[ignore = "fails: an address, a call link and a direction mark are not limited or cleaned"]
fn an_address_and_a_title_from_a_feed_are_cleaned_too() {
    let now = refresh::now();
    let body = feed(&vevent("x", now, &format!("ATTENDEE:mailto:{}@example.com\n", "a".repeat(100_000))).replace("SUMMARY:x", "SUMMARY:Sync\u{202e}gnp.exe"));
    let e = ics::read(body.as_bytes(), refresh::days(now), None, &Zone::System).unwrap().events.remove(0);
    let longest = e.names().iter().map(String::len).max().unwrap();
    assert!(longest <= 320 && !e.title.contains('\u{202e}'), "a name of {longest} letters, title {:?}", e.title);
}

// ---------------------------------------------------------------- 8. PRIVACY.md

/// "The events that you do not record never go to Claude."
#[test]
#[ignore = "fails: a recording with no title gets the title and the people of a meeting up to 2 hours away"]
fn a_meeting_that_was_not_recorded_is_not_in_the_recording() {
    sandbox::run("calendar::attack_tests::a_meeting_that_was_not_recorded_is_not_in_the_recording", || {
        let (_, now) = (work_and_home(), refresh::now());
        answered("work", "https://a.example.com/w.ics", &feed(""), now);
        answered("home", "https://a.example.com/h.ics", &feed(&vevent("Doctor", now + 100 * 60, GUESTS)), now);
        let given = Lookup::new(chrono::Local.timestamp_opt(now, 0).unwrap(), None).job_event(None);
        assert_eq!((given.title.as_str(), given.attendees.len()), ("", 0), "the meeting starts in 100 minutes");
    });
}
