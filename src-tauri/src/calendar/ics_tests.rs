//! The feeds are made up. Each one has the shape of what a real provider sends.

use super::*;

/// Monday 5 January 2026, 00:00 UTC, and the 7 days after it.
const MONDAY: i64 = 1_767_571_200;
const WEEK: Range<i64> = MONDAY..MONDAY + 7 * DAY;

fn feed(body: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\nX-WR-CALNAME:Team\r\n{}\r\nEND:VCALENDAR\r\n", body.trim().replace("\r\n", "\n").replace('\n', "\r\n"))
}

fn event(lines: &str) -> String {
    feed(&format!("BEGIN:VEVENT\nUID:one@example.com\n{}\nEND:VEVENT", lines.trim()))
}

fn here() -> Zone {
    named("Asia/Kolkata").unwrap()
}

fn read_in(text: &str, days: Range<i64>) -> Vec<Event> {
    read(text.as_bytes(), days, None, &here()).unwrap().events
}

/// The starts, as local time in this zone.
fn starts_in(text: &str, days: Range<i64>, zone: &str) -> Vec<String> {
    let zone = named(zone).unwrap();
    read_in(text, days).iter().map(|e| zone.local(e.start).unwrap().format("%m-%d %H:%M").to_string()).collect()
}

fn utc(text: &str) -> i64 {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap().and_utc().timestamp()
}

// ---------------------------------------------------------------- one event

#[test]
fn an_event_has_its_title_time_people_and_call_link() {
    let text = event(
        "SUMMARY:Launch plan\\, week 1\nDTSTART;TZID=Asia/Kolkata:20260105T100000\nDTEND;TZID=Asia/Kolkata:20260105T103000\n\
         ORGANIZER;CN=Maya Chen:mailto:Maya@Example.com\n\
         ATTENDEE;CN=\"Chen, Maya\";PARTSTAT=ACCEPTED:mailto:maya@example.com\n\
         ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:daniel@example.org\n\
         ATTENDEE;CN=Room 4;CUTYPE=ROOM:mailto:room4@example.com\n\
         X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\nLOCATION:Room 4",
    );
    let feed = read(text.as_bytes(), WEEK, None, &here()).unwrap();
    assert_eq!((feed.name.as_deref(), feed.broken, feed.events.len()), (Some("Team"), 0, 1));
    let e = &feed.events[0];
    assert_eq!((e.title.as_str(), e.uid.as_str()), ("Launch plan, week 1", "one@example.com"));
    assert_eq!((e.start, e.end), (utc("2026-01-05 04:30"), utc("2026-01-05 05:00")));
    assert_eq!(e.url.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
    assert_eq!(e.organizer.as_deref(), Some("maya@example.com"));
    let people: Vec<_> = e.people.iter().map(|p| (p.name.as_str(), p.email.as_str())).collect();
    assert_eq!(people, [("Chen, Maya", "maya@example.com"), ("", "daniel@example.org")], "a room is not a person");
    assert!(e.online && !e.free);
}

#[test]
fn the_call_link_comes_from_the_text_of_the_event_too() {
    let of = |line: &str| read_in(&event(&format!("SUMMARY:A\nDTSTART:20260105T100000Z\n{line}")), WEEK).remove(0);
    assert_eq!(of("LOCATION:https://zoom.us/j/123456?pwd=x").url.as_deref(), Some("https://zoom.us/j/123456?pwd=x"));
    assert_eq!(of("DESCRIPTION:Join here:\\nhttps://teams.microsoft.com/meet/2468?p=abc\\nThanks").url.as_deref(), Some("https://teams.microsoft.com/meet/2468?p=abc"));
    let outlook = of("LOCATION:Microsoft Teams Meeting");
    assert_eq!((outlook.url, outlook.online), (None, true), "Outlook leaves the link out, and it is still a call");
    assert!(of("TRANSP:TRANSPARENT").free && of("X-MICROSOFT-CDO-BUSYSTATUS:FREE").free && !of("TRANSP:OPAQUE").free);
    let trap = of("X-GOOGLE-CONFERENCE:javascript:alert(1)");
    assert_eq!((trap.url, trap.online), (None, false));
}

#[test]
fn an_event_with_no_end_and_one_with_a_duration() {
    let e = &read_in(&event("SUMMARY:A\nDTSTART:20260105T100000Z"), WEEK)[0];
    assert_eq!(e.end - e.start, 30 * 60);
    let e = &read_in(&event("SUMMARY:A\nDTSTART:20260105T100000Z\nDURATION:PT1H15M\nBEGIN:VALARM\nTRIGGER:-PT10M\nDURATION:PT5M\nEND:VALARM"), WEEK)[0];
    assert_eq!(e.end - e.start, 75 * 60, "the alarm has a DURATION of its own");
    let e = &read_in(&event("SUMMARY:A\nDTSTART:20260105T100000Z\nDTEND:20260105T090000Z"), WEEK)[0];
    assert_eq!(e.end - e.start, 30 * 60, "an end before the start");
}

#[test]
fn whole_days_cancelled_and_declined_events_are_left_out() {
    for lines in [
        "DTSTART;VALUE=DATE:20260106\nDTEND;VALUE=DATE:20260107",
        "DTSTART:20260106",
        "DTSTART:20260106T000000Z\nDTEND:20260107T000000Z\nX-MICROSOFT-CDO-ALLDAYEVENT:TRUE",
        "DTSTART:20260106T000000Z\nDTEND:20260108T000000Z",
        "DTSTART:20260106T100000Z\nSTATUS:CANCELLED",
    ] {
        assert!(read_in(&event(&format!("SUMMARY:A\n{lines}")), WEEK).is_empty(), "{lines}");
    }
    assert!(read_in(&event("SUMMARY:Canceled: Weekly sync\nDTSTART:20260106T100000Z"), WEEK).is_empty(), "what Outlook writes");

    let invite = |mine: &str| event(&format!("SUMMARY:A\nDTSTART:20260106T100000Z\nATTENDEE;PARTSTAT={mine}:mailto:maya@example.com\nATTENDEE;PARTSTAT=DECLINED:mailto:daniel@example.com"));
    let count = |text: &str, me: Option<&str>| read(text.as_bytes(), WEEK, me, &here()).unwrap().events.len();
    assert_eq!(count(&invite("DECLINED"), Some("Maya@example.com")), 0);
    assert_eq!(count(&invite("ACCEPTED"), Some("maya@example.com")), 1, "another person declined");
    assert_eq!(count(&invite("DECLINED"), None), 1, "the feed does not say who the owner is");
    let named_by_address = invite("DECLINED").replace("X-WR-CALNAME:Team", "X-WR-CALNAME:maya@example.com");
    assert_eq!(count(&named_by_address, None), 0, "Google names the main calendar with the address");
}

// ---------------------------------------------------------------- time zones

#[test]
fn a_time_zone_can_have_the_name_of_windows() {
    let at = |tzid: &str| read_in(&event(&format!("SUMMARY:A\nDTSTART;TZID={tzid}:20260105T090000")), WEEK)[0].start;
    assert_eq!(at("India Standard Time"), utc("2026-01-05 03:30"));
    assert_eq!(at("\"W. Europe Standard Time\""), utc("2026-01-05 08:00"));
    assert_eq!(at("Eastern Standard Time"), utc("2026-01-05 14:00"));
    assert_eq!(at("America/New_York"), utc("2026-01-05 14:00"));
}

#[test]
fn a_time_with_no_zone_is_the_time_on_this_computer() {
    assert_eq!(read_in(&event("SUMMARY:A\nDTSTART:20260105T090000"), WEEK)[0].start, utc("2026-01-05 03:30"));
}

#[test]
fn an_unknown_zone_uses_its_own_rules_or_the_zone_of_the_calendar() {
    let zone = "BEGIN:VTIMEZONE\nTZID:Customized Time Zone\n\
        BEGIN:STANDARD\nDTSTART:16010101T030000\nTZOFFSETFROM:+0200\nTZOFFSETTO:+0100\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=10\nEND:STANDARD\n\
        BEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:+0100\nTZOFFSETTO:+0200\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE\n";
    let text = |day: &str| feed(&format!("{zone}BEGIN:VEVENT\nUID:a\nSUMMARY:A\nDTSTART;TZID=Customized Time Zone:{day}T090000\nEND:VEVENT"));
    assert_eq!(read_in(&text("20260105"), WEEK)[0].start, utc("2026-01-05 08:00"), "winter");
    let july = utc("2026-07-06 00:00");
    assert_eq!(read_in(&text("20260706"), july..july + DAY)[0].start, utc("2026-07-06 07:00"), "summer");

    let nothing = event("SUMMARY:A\nDTSTART;TZID=My zone:20260105T090000").replace("X-WR-CALNAME:Team", "X-WR-TIMEZONE:Europe/Paris");
    assert_eq!(read_in(&nothing, WEEK)[0].start, utc("2026-01-05 08:00"));
}

#[test]
fn a_weekly_meeting_keeps_its_hour_when_the_clocks_change() {
    // New York changes on 8 March 2026.
    let text = event("SUMMARY:A\nDTSTART;TZID=America/New_York:20260302T090000\nDTEND;TZID=America/New_York:20260302T093000\nRRULE:FREQ=WEEKLY");
    let days = utc("2026-03-01 00:00")..utc("2026-03-17 00:00");
    let events = read_in(&text, days);
    assert_eq!(events.iter().map(|e| e.start).collect::<Vec<_>>(), [utc("2026-03-02 14:00"), utc("2026-03-09 13:00"), utc("2026-03-16 13:00")]);
    assert!(events.iter().all(|e| e.end - e.start == 30 * 60));
}

#[test]
fn a_time_that_the_clock_skips_and_a_time_that_comes_twice() {
    let at = |start: &str, day: i64| read_in(&event(&format!("SUMMARY:A\nDTSTART;TZID=America/New_York:{start}")), day..day + 2 * DAY)[0].start;
    assert_eq!(at("20260308T023000", utc("2026-03-08 00:00")), utc("2026-03-08 07:30"), "02:30 does not exist, so 03:30");
    assert_eq!(at("20261101T013000", utc("2026-11-01 00:00")), utc("2026-11-01 05:30"), "the first 01:30");
}

// ---------------------------------------------------------------- repeats

#[test]
fn a_daily_meeting_from_years_ago_gives_only_these_days() {
    let text = event("SUMMARY:Stand-up\nDTSTART;TZID=Asia/Kolkata:20150105T100000\nRRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR");
    assert_eq!(starts_in(&text, WEEK, "Asia/Kolkata"), ["01-05 10:00", "01-06 10:00", "01-07 10:00", "01-08 10:00", "01-09 10:00"]);
}

#[test]
fn every_second_week_keeps_its_rhythm_over_the_years() {
    // 6 January 2025 plus 26 times 14 days is 5 January 2026.
    let text = |start: &str| event(&format!("SUMMARY:A\nDTSTART;TZID=Asia/Kolkata:{start}T100000\nRRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH"));
    assert_eq!(starts_in(&text("20250106"), WEEK, "Asia/Kolkata"), ["01-05 10:00", "01-08 10:00"]);
    assert!(starts_in(&text("20250113"), WEEK, "Asia/Kolkata").is_empty(), "the other weeks");
}

/// `calcard` alone compares the UTC time of UNTIL with the local time, so a zone east of
/// London loses the last day.
#[test]
fn the_last_day_of_a_rule_counts_in_every_zone() {
    for (zone, until) in [("Asia/Kolkata", "20260107T033000Z"), ("America/New_York", "20260107T140000Z"), ("Asia/Kolkata", "20260107")] {
        let text = event(&format!("SUMMARY:A\nDTSTART;TZID={zone}:20260105T090000\nRRULE:FREQ=DAILY;UNTIL={until}"));
        assert_eq!(starts_in(&text, WEEK, zone), ["01-05 09:00", "01-06 09:00", "01-07 09:00"], "{zone} {until}");
    }
}

#[test]
fn a_rule_with_a_count_ends() {
    let text = event("SUMMARY:A\nDTSTART;TZID=Asia/Kolkata:20251231T090000\nRRULE:FREQ=DAILY;COUNT=7");
    assert_eq!(starts_in(&text, WEEK, "Asia/Kolkata"), ["01-05 09:00", "01-06 09:00"]);
}

#[test]
fn the_second_tuesday_and_the_last_friday() {
    let text = event("SUMMARY:A\nDTSTART;TZID=Asia/Kolkata:20250114T150000\nRRULE:FREQ=MONTHLY;BYDAY=2TU");
    assert_eq!(starts_in(&text, utc("2026-01-10 00:00")..utc("2026-01-17 00:00"), "Asia/Kolkata"), ["01-13 15:00"]);
    let text = event("SUMMARY:A\nDTSTART;TZID=Asia/Kolkata:20250131T150000\nRRULE:FREQ=MONTHLY;BYDAY=FR;BYSETPOS=-1");
    assert_eq!(starts_in(&text, utc("2026-01-26 00:00")..utc("2026-02-02 00:00"), "Asia/Kolkata"), ["01-30 15:00"]);
}

#[test]
fn one_repeat_can_be_removed_moved_cancelled_or_declined() {
    let series = "BEGIN:VEVENT\nUID:s\nSEQUENCE:0\nSUMMARY:Weekly\nDTSTART;TZID=Asia/Kolkata:20251201T100000\nDTEND;TZID=Asia/Kolkata:20251201T103000\nRRULE:FREQ=DAILY\nEXDATE;TZID=Asia/Kolkata:20260106T100000\nEXDATE;VALUE=DATE:20260110\nEND:VEVENT\n";
    // The exceptions have another SEQUENCE than the series, as those of Google do.
    let moved = "BEGIN:VEVENT\nUID:s\nSEQUENCE:3\nSUMMARY:Weekly, moved\nRECURRENCE-ID;TZID=Asia/Kolkata:20260107T100000\nDTSTART;TZID=Asia/Kolkata:20260107T160000\nDTEND;TZID=Asia/Kolkata:20260107T170000\nEND:VEVENT\n";
    let cancelled = "BEGIN:VEVENT\nUID:s\nSEQUENCE:1\nSTATUS:CANCELLED\nSUMMARY:Weekly\nRECURRENCE-ID:20260108T043000Z\nDTSTART;TZID=Asia/Kolkata:20260108T100000\nEND:VEVENT\n";
    let declined = "BEGIN:VEVENT\nUID:s\nSUMMARY:Weekly\nRECURRENCE-ID;TZID=Asia/Kolkata:20260109T100000\nDTSTART;TZID=Asia/Kolkata:20260109T100000\nATTENDEE;PARTSTAT=DECLINED:mailto:maya@example.com\nEND:VEVENT\n";
    // Another series at the same time. Its exception must not touch the first one.
    let other = "BEGIN:VEVENT\nUID:t\nSTATUS:CANCELLED\nSUMMARY:Other\nRECURRENCE-ID;TZID=Asia/Kolkata:20260105T100000\nDTSTART;TZID=Asia/Kolkata:20260105T100000\nEND:VEVENT\n";
    let text = feed(&format!("{moved}{series}{cancelled}{declined}{other}"));
    let events = read(text.as_bytes(), WEEK, Some("maya@example.com"), &here()).unwrap().events;
    let got: Vec<_> = events.iter().map(|e| (here().local(e.start).unwrap().format("%d %H:%M").to_string(), e.title.as_str(), (e.end - e.start) / 60)).collect();
    let want = [("05 10:00", "Weekly", 30), ("07 16:00", "Weekly, moved", 60), ("11 10:00", "Weekly", 30)];
    assert_eq!(got, want.map(|(at, title, minutes)| (at.to_string(), title, minutes)));
}

#[test]
fn a_change_of_this_and_all_later_repeats() {
    let text = feed(
        "BEGIN:VEVENT\nUID:s\nSUMMARY:Old\nDTSTART;TZID=Asia/Kolkata:20260105T100000\nRRULE:FREQ=DAILY;COUNT=4\nEND:VEVENT\n\
         BEGIN:VEVENT\nUID:s\nSUMMARY:New\nRECURRENCE-ID;RANGE=THISANDFUTURE;TZID=Asia/Kolkata:20260107T100000\nDTSTART;TZID=Asia/Kolkata:20260107T113000\nEND:VEVENT",
    );
    assert_eq!(starts_in(&text, WEEK, "Asia/Kolkata"), ["01-05 10:00", "01-06 10:00", "01-07 11:30", "01-08 11:30"]);
}

#[test]
fn extra_dates_and_the_newer_version_of_an_event() {
    let text = event("SUMMARY:A\nDTSTART;TZID=Asia/Kolkata:20260105T100000\nRDATE;TZID=Asia/Kolkata:20260107T120000,20260109T120000");
    assert_eq!(starts_in(&text, WEEK, "Asia/Kolkata"), ["01-05 10:00", "01-07 12:00", "01-09 12:00"]);
    let text = feed("BEGIN:VEVENT\nUID:v\nSEQUENCE:2\nSUMMARY:New\nDTSTART:20260106T100000Z\nEND:VEVENT\nBEGIN:VEVENT\nUID:v\nSEQUENCE:1\nSUMMARY:Old\nDTSTART:20260105T100000Z\nEND:VEVENT");
    assert_eq!(read_in(&text, WEEK).iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["New"]);
}

// ---------------------------------------------------------------- the file

#[test]
fn folded_lines_are_joined_also_in_the_middle_of_a_letter() {
    let text = event("SUMMARY:Caf\u{e9} planning\nDTSTART:20260105T100000Z");
    let bytes = text.as_bytes();
    let at = bytes.windows(2).position(|w| w == "\u{e9}".as_bytes()).unwrap() + 1;
    for fold in [&b"\r\n "[..], b"\r\n\t", b"\n "] {
        let folded = [&bytes[..at], fold, &bytes[at..]].concat();
        assert_eq!(read(&folded, WEEK, None, &here()).unwrap().events[0].title, "Caf\u{e9} planning");
    }
}

#[test]
fn line_ends_a_byte_order_mark_and_lower_case_do_not_matter() {
    let text = event("SUMMARY:A\nDTSTART:20260105T100000Z").replace("\r\n", "\n");
    assert_eq!(read_in(&format!("\u{feff}{text}"), WEEK).len(), 1);
    assert_eq!(read_in(&text.replace("BEGIN", "begin").replace("DTSTART", "dtstart"), WEEK).len(), 1);
}

#[test]
fn a_web_page_is_not_a_calendar_and_an_empty_calendar_is_one() {
    for text in ["", "<!doctype html><html>Sign in</html>", "BEGIN:VCARD\r\nEND:VCARD", "\u{0}\u{1}\u{2}"] {
        assert_eq!(read(text.as_bytes(), WEEK, None, &here()), Err(NotACalendar), "{text:?}");
    }
    assert_eq!(read(b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n", WEEK, None, &here()), Ok(Feed::default()));
}

#[test]
fn a_broken_event_does_not_hide_the_others() {
    let good = "BEGIN:VEVENT\nUID:g\nSUMMARY:Good\nDTSTART:20260105T100000Z\nEND:VEVENT\n";
    let bad = [
        "BEGIN:VEVENT\nUID:1\nSUMMARY:No start\nEND:VEVENT\n",
        "BEGIN:VEVENT\nUID:2\nSUMMARY:Bad start\nDTSTART:2026-13-45T99:99\nEND:VEVENT\n",
        "BEGIN:VEVENT\nUID:3\nSUMMARY:No end line\nDTSTART:20260106T100000Z\n",
        "BEGIN:VEVENT\nUID:4\nDTSTART:20260106T256199Z\nRRULE:FREQ=;INTERVAL=-1\nEND:VEVENT\n",
        "BEGIN:VEVENT\n:::;;;===\n\"\"\"\nEND:VEVENT\n",
    ];
    for one in bad {
        let feed = read(feed(&format!("{one}{good}{one}")).as_bytes(), WEEK, None, &here()).unwrap();
        assert_eq!(feed.events.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Good"], "{one}");
        assert!(feed.broken > 0, "{one}");
    }
}

/// Every prefix of a file, and the file with one byte changed: no panic, and no endless loop.
#[test]
fn a_file_that_ends_early_or_has_a_wrong_byte_is_safe() {
    let text = feed(
        "BEGIN:VTIMEZONE\nTZID:Mine\nBEGIN:STANDARD\nDTSTART:16010101T030000\nTZOFFSETTO:+0100\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\nEND:STANDARD\nEND:VTIMEZONE\n\
         BEGIN:VEVENT\nUID:s\nSUMMARY:A\nDTSTART;TZID=Mine:20251201T100000\nDURATION:PT30M\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20270101T000000Z\nEXDATE:20260105T090000Z\nATTENDEE;CN=Maya:mailto:maya@example.com\nEND:VEVENT",
    );
    let bytes = text.as_bytes();
    for end in 0..bytes.len() {
        let _ = read(&bytes[..end], WEEK, None, &here());
    }
    for at in 0..bytes.len() {
        for value in [0u8, b';', b'9', 0xff] {
            let mut changed = bytes.to_vec();
            changed[at] = value;
            let _ = read(&changed, WEEK, None, &here());
        }
    }
}

/// Rules that ask for far too much. None of them may take long.
#[test]
fn a_rule_that_asks_for_millions_of_days_ends_soon() {
    let started = std::time::Instant::now();
    for rule in [
        "FREQ=SECONDLY",
        "FREQ=MINUTELY;COUNT=4000000000",
        "FREQ=HOURLY;COUNT=4000000000",
        "FREQ=DAILY;COUNT=4000000000",
        "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=31",
        "FREQ=MONTHLY;BYMONTHDAY=31;BYMONTH=2;COUNT=5",
        "FREQ=WEEKLY;INTERVAL=65535",
        "FREQ=DAILY;INTERVAL=0",
        "FREQ=YEARLY;BYDAY=MO,TU,WE,TH,FR,SA,SU;BYHOUR=0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23;BYMINUTE=0,10,20,30,40,50",
    ] {
        let _ = read_in(&event(&format!("SUMMARY:A\nDTSTART:19700101T100000Z\nRRULE:{rule}")), WEEK);
        assert!(started.elapsed().as_secs() < 20, "{rule} took {:?}", started.elapsed());
    }
}

/// Ten years of a busy calendar: about 9 MB. Old events never reach the parser.
#[test]
fn a_huge_calendar_is_read_quickly() {
    let filler = "x".repeat(300);
    let old: String = (0..20_000)
        .map(|n| format!("BEGIN:VEVENT\nUID:old{n}\nSUMMARY:Old {n}\nDTSTART:{}0{}{:02}T100000Z\nDESCRIPTION:{filler}\nEND:VEVENT\n", 2016 + n % 9, 1 + n % 9, 1 + n % 28))
        .collect();
    let text = feed(&format!("{old}BEGIN:VEVENT\nUID:n\nSUMMARY:New\nDTSTART:20260105T100000Z\nEND:VEVENT\nBEGIN:VEVENT\nUID:p\nSUMMARY:Ended series\nDTSTART:20160105T100000Z\nRRULE:FREQ=DAILY;UNTIL=20200101T000000Z\nEND:VEVENT"));
    let started = std::time::Instant::now();
    assert_eq!(read_in(&text, WEEK).iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["New"]);
    assert!(started.elapsed().as_secs() < 10, "{:?} for {} bytes", started.elapsed(), text.len());
}

/// Text from outside must not break the window, a log line or a file.
#[test]
fn texts_are_one_line_and_not_too_long() {
    let long = "word ".repeat(200);
    let e = &read_in(&event(&format!("SUMMARY:Plan\\nfor\\tus \u{7} {long}\nDTSTART:20260105T100000Z")), WEEK)[0];
    assert!(e.title.starts_with("Plan for") && e.title.chars().count() <= 300 && !e.title.chars().any(char::is_control), "{}", e.title);
}
