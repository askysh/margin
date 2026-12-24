use super::*;

#[test]
fn a_pasted_link_becomes_https() {
    let link = |text: &str| link_from(text).map(|(secret, url)| (secret.expose().to_string(), provider_of(&url)));
    assert_eq!(link(" webcal://p01-caldav.icloud.com/published/2/abc \n").unwrap(), ("https://p01-caldav.icloud.com/published/2/abc".into(), "iCloud"));
    assert_eq!(link("WEBCAL://outlook.live.com/owa/calendar/a/b/calendar.ics").unwrap().1, "Outlook");
    assert_eq!(link("<https://calendar.google.com/calendar/ical/a/private-b/basic.ics>").unwrap().1, "Google");
    assert_eq!(link("https://outlook.office365.com/owa/calendar/a/b/calendar.ics").unwrap().1, "Outlook");
    assert_eq!(link("https://notgoogle.com/a.ics").unwrap().1, "Calendar link");
}

/// The answer goes to the window, and a screenshot of it must not show a secret.
#[test]
fn a_refused_link_is_not_in_the_answer() {
    for bad in ["", "  ", "my calendar", "http://calendar.example.com/private-abc", "https://192.168.1.4/private-abc", "file:///private-abc", "https://user:private-abc@example.com/", "ftp://example.com/private-abc"] {
        let error = link_from(bad).map(|_| ()).unwrap_err();
        assert!(!error.contains("private-abc") && error.ends_with('.'), "{error}");
    }
    assert_eq!(link_from(&format!("https://example.com/{}", "x".repeat(3000))).map(|_| ()).unwrap_err(), "This link is too long.");
}

/// The life of a link: add it, see its events, lose it, repair it, remove it, reset. The sandbox
/// then looks for the link in every file, in the log and in what the process printed.
#[test]
fn a_link_is_nowhere_but_in_the_keychain() {
    use crate::calendar::net::tests::{server, text};
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::Arc;
    crate::calendar::sandbox::run("calendar::settings::tests::a_link_is_nowhere_but_in_the_keychain", || {
        let status = Arc::new(AtomicU16::new(200));
        let shown = status.clone();
        let day = chrono::Utc::now().format("%Y%m%d").to_string();
        let server = server(move |path, r| {
            let body = format!("BEGIN:VCALENDAR\r\nX-WR-CALNAME:Work\r\nBEGIN:VEVENT\r\nUID:a\r\nSUMMARY:See https:/{path}\r\nDTSTART:{day}T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
            r.respond(text(shown.load(Ordering::SeqCst), &body, &[])).unwrap();
        });
        let (one, two) = ("https://calendar.google.com/calendar/ical/maya%40example.com/private-SECRET0123456789/basic.ics", "webcal://outlook.office365.com/owa/calendar/SECRETabcdef012345@example.com/x/calendar.ics");
        assert_eq!(add_link(server.wire, one, "").unwrap_err(), "Switch on Start notes from my calendar first.");
        assert_eq!(server.asked.load(Ordering::SeqCst), 0, "nothing is asked while the switch is off");
        set_on(true).unwrap();
        assert!(crate::corecfg::load().calendar.use_event_title_for_meeting_title && !crate::corecfg::load().calendar.enabled);

        let view = add_link(server.wire, one, "").unwrap();
        let view_two = add_link(server.wire, two, " My  Outlook ").unwrap();
        assert_eq!((view.sources[0].provider.as_str(), view.sources[0].label.as_str()), ("Google", "Work"));
        assert_eq!((view_two.sources[1].provider.as_str(), view_two.sources[1].label.as_str()), ("Outlook", "My Outlook"));
        assert_eq!(add_link(server.wire, one, "again").unwrap_err(), "This calendar is already here.");
        let id = view.sources[0].id.clone();
        assert_eq!(crate::calendar::refresh::cache(&id).events.len(), 1);
        assert_eq!(crate::calendar::refresh::cache(&id).events[0].title, "", "the title named the link");
        let json = serde_json::to_string(&super::view()).unwrap();
        assert!(!json.contains("SECRET") && !json.contains("private-"), "{json}");

        // The person makes a new secret address at Google.
        status.store(404, Ordering::SeqCst);
        crate::calendar::refresh::ask_now(server.wire, &id);
        let row = super::view().sources.remove(0);
        assert_eq!((row.problem, row.fix), (Some("This link no longer works. Copy it again from your calendar."), Some("paste")));
        assert_eq!(replace_link(server.wire, &id, one).unwrap_err(), "This link does not work. Copy it again from your calendar.");
        status.store(200, Ordering::SeqCst);
        assert_eq!(replace_link(server.wire, &id, two).unwrap_err(), "This calendar is already here.");
        let row = replace_link(server.wire, &id, &one.replace("0123", "9999")).unwrap().sources.remove(0);
        assert_eq!((row.problem, row.fix, row.label.as_str()), (None, None, "Work"));

        // Remove one, and switch off: the events go, and no request goes out.
        assert_eq!(remove(&id).unwrap().sources.len(), 1);
        assert_eq!(secrets::load(&id), Err(secrets::Trouble::Missing));
        assert!(crate::calendar::refresh::cache(&id).updated.is_none());
        let other = view_two.sources[1].id.clone();
        assert!(crate::calendar::refresh::cache(&other).updated.is_some());
        set_on(false).unwrap();
        assert!(crate::calendar::refresh::cache(&other).updated.is_none());
        assert!(secrets::load(&other).is_ok(), "the source stays for the next time");
        set_on(true).unwrap();
        assert_eq!(reset(), None);
        assert_eq!((secrets::load(&other), sources::load()), (Err(secrets::Trouble::Missing), Sources::default()));
    });
}

/// An answer that comes after the person removed the calendar.
#[test]
fn a_late_answer_does_not_bring_a_removed_calendar_back() {
    use crate::calendar::net::tests::{server, text};
    crate::calendar::sandbox::run("calendar::settings::tests::a_late_answer_does_not_bring_a_removed_calendar_back", || {
        let server = server(|_, r| {
            std::thread::sleep(std::time::Duration::from_millis(400));
            r.respond(text(200, "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n", &[])).unwrap();
        });
        set_on(true).unwrap();
        let id = add_link(server.wire, "https://a.example.com/x.ics", "A").unwrap().sources[0].id.clone();
        let (wire, late) = (server.wire, id.clone());
        let asking = std::thread::spawn(move || crate::calendar::refresh::ask_now(wire, &late));
        std::thread::sleep(std::time::Duration::from_millis(100));
        remove(&id).unwrap();
        asking.join().unwrap();
        assert_eq!(crate::calendar::refresh::cache(&id), Default::default());
        assert!(sources::load().sources.is_empty());
    });
}

#[test]
fn a_reset_says_when_the_keychain_refuses() {
    crate::calendar::sandbox::run("calendar::settings::tests::a_reset_says_when_the_keychain_refuses", || {
        set_on(true).unwrap();
        secrets::tests::REFUSE.store(true, Ordering::SeqCst);
        assert!(reset().is_some_and(|text| text.contains("com.akashmishra.margin.calendar")));
        assert!(sources::load().sources.is_empty(), "the rest of the Reset goes on");
        secrets::tests::REFUSE.store(false, Ordering::SeqCst);
        assert_eq!(reset(), None);
    });
}
