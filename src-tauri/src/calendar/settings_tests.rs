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
