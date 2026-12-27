//! Against a stand-in for Google. Nothing here reaches the real one.

use super::*;
use crate::calendar::net::tests::{server, text};
use crate::calendar::sandbox;
use crate::calendar::sources::Choice;
use serde_json::{json, Value};

const NOW: i64 = 1_767_600_000;
const PATIENT: Duration = Duration::from_secs(20);

/// What the stand-in knows. Each account has the name `maya` or `sam`.
#[derive(Default)]
struct World {
    /// The challenge that the browser saw, for the check of PKCE.
    challenge: String,
    /// Scopes that the person ticked. Empty means both.
    scope: String,
    /// The error that the token endpoint gives.
    token_error: String,
    /// The keys for an hour that end early.
    dead_access: bool,
    busy: bool,
    paged: bool,
    events: HashMap<String, Vec<Value>>,
    /// All requests, as `METHOD host/path`.
    seen: Vec<String>,
    revoked: Vec<String>,
    refreshed: usize,
}

struct Google {
    wire: Wire,
    world: Arc<Mutex<World>>,
}

fn client_for_tests() -> Client {
    Client { id: "test-client".into(), secret: "SECRET-of-the-client".into() }
}

fn google() -> Google {
    let world = Arc::new(Mutex::new(World::default()));
    let shared = world.clone();
    let server = server(move |path, mut request| {
        let mut world = shared.lock().unwrap();
        let url = Url::parse(&format!("http://x{path}")).unwrap();
        let mut body = String::new();
        std::io::Read::read_to_string(request.as_reader(), &mut body).unwrap();
        let form: HashMap<String, String> = Url::parse(&format!("http://x/?{body}")).unwrap().query_pairs().into_owned().collect();
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let bearer = request.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.to_string()).unwrap_or_default();
        let mark = request.headers().iter().find(|h| h.field.equiv("If-None-Match")).map(|h| h.value.to_string());
        world.seen.push(format!("{} {}", request.method(), url.path()));
        assert!(!path.contains("SECRET"), "a key in an address: {path}");
        let response = world.answer(url.path(), &form, &query, &bearer, mark);
        drop(world);
        request.respond(response).unwrap();
    });
    Google { wire: server.wire, world }
}

type Response = tiny_http::Response<std::io::Cursor<Vec<u8>>>;

fn ok(body: Value) -> Response {
    text(200, &body.to_string(), &[])
}

impl World {
    fn answer(&mut self, path: &str, form: &HashMap<String, String>, query: &HashMap<String, String>, bearer: &str, mark: Option<String>) -> Response {
        let account = bearer.strip_prefix("Bearer SECRET-access-").unwrap_or_default().split('-').next().unwrap_or_default().to_string();
        match path {
            "/oauth2.googleapis.com/token" => {
                assert_eq!((form["client_id"].as_str(), form["client_secret"].as_str()), ("test-client", "SECRET-of-the-client"));
                if !self.token_error.is_empty() {
                    return text(400, &json!({ "error": self.token_error }).to_string(), &[]);
                }
                let who = match form["grant_type"].as_str() {
                    "authorization_code" => {
                        assert!(form["redirect_uri"].starts_with("http://127.0.0.1:"));
                        if challenge_of(&form["code_verifier"]) != self.challenge {
                            return text(400, r#"{"error":"invalid_grant"}"#, &[]);
                        }
                        form["code"].strip_prefix("SECRET-code-").unwrap().to_string()
                    }
                    _ => {
                        self.refreshed += 1;
                        self.dead_access = false;
                        form["refresh_token"].strip_prefix("SECRET-refresh-").unwrap().to_string()
                    }
                };
                let scope = if self.scope.is_empty() { SCOPES.join(" ") } else { self.scope.clone() };
                ok(json!({ "access_token": format!("SECRET-access-{who}-{}", self.refreshed), "refresh_token": format!("SECRET-refresh-{who}"), "expires_in": 3599, "token_type": "Bearer", "scope": scope }))
            }
            "/oauth2.googleapis.com/revoke" => {
                self.revoked.push(form["token"].clone());
                ok(json!({}))
            }
            _ if self.dead_access => text(401, r#"{"error":{"errors":[{"reason":"authError"}]}}"#, &[]),
            _ if self.busy => text(429, r#"{"error":{"errors":[{"reason":"rateLimitExceeded"}]}}"#, &[("Retry-After", "1200")]),
            "/www.googleapis.com/calendar/v3/users/me/calendarList" => {
                let own = json!({ "id": format!("{account}@example.com"), "summary": format!("{account}@example.com"), "primary": true, "accessRole": "owner" });
                let team = json!({ "id": "team@group.calendar.google.com", "summary": "Team", "summaryOverride": "My team", "accessRole": "reader" });
                match (self.paged, query.get("pageToken")) {
                    (true, None) => ok(json!({ "items": [team], "nextPageToken": "2" })),
                    (true, Some(_)) => ok(json!({ "items": [own] })),
                    _ => ok(json!({ "items": [team, own] })),
                }
            }
            _ => {
                let id = path.strip_prefix("/www.googleapis.com/calendar/v3/calendars/").and_then(|p| p.strip_suffix("/events")).unwrap_or_else(|| panic!("{path}")).replace("%40", "@");
                assert_eq!(query["singleEvents"], "true");
                assert!(!query["fields"].contains("id,"), "Margin asks only for what it needs");
                let all = self.events.get(&id).cloned().unwrap_or_default();
                if self.paged {
                    let at: usize = query.get("pageToken").map_or(0, |t| t.parse().unwrap());
                    let mut page = json!({ "items": all.get(at..at + 1).unwrap_or_default() });
                    if at + 1 < all.len() {
                        page["nextPageToken"] = json!((at + 1).to_string());
                    }
                    return ok(page);
                }
                let tag = format!("\"{}\"", all.len());
                if mark.as_deref() == Some(&tag) {
                    return text(304, "", &[]);
                }
                text(200, &json!({ "items": all }).to_string(), &[("ETag", &tag)])
            }
        }
    }
}

/// What the person does in the browser: open the page, and send the answer to Margin.
fn browser(google: &Google, answer: impl Fn(&HashMap<String, String>) -> Vec<String> + Send + 'static) -> impl FnOnce(&str) {
    let world = google.world.clone();
    move |url: &str| {
        let url = Url::parse(url).unwrap();
        assert_eq!(url.path(), "/accounts.google.com/o/oauth2/v2/auth");
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!((query["response_type"].as_str(), query["code_challenge_method"].as_str(), query["scope"].as_str()), ("code", "S256", SCOPES.join(" ").as_str()));
        world.lock().unwrap().challenge = query["code_challenge"].clone();
        std::thread::spawn(move || {
            for part in answer(&query) {
                let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
                let _ = agent.get(format!("{}/{part}", query["redirect_uri"])).call();
            }
        });
    }
}

fn yes(who: &'static str) -> impl Fn(&HashMap<String, String>) -> Vec<String> + Send + 'static {
    move |q| vec![format!("?state={}&code=SECRET-code-{who}&scope=x", q["state"])]
}

fn sign_in_as(google: &Google, who: &'static str, again: Option<&str>) -> Result<(), Refusal> {
    sign_in(google.wire, &client_for_tests(), again, browser(google, yes(who)), PATIENT)
}

fn switch_on() {
    sources::edit(|s| {
        s.on = true;
        Ok(())
    })
    .unwrap();
}

fn event(title: &str, start: &str) -> Value {
    let end = chrono::DateTime::parse_from_rfc3339(start).unwrap() + chrono::Duration::minutes(30);
    json!({ "status": "confirmed", "summary": title, "iCalUID": format!("{title}@google.com"), "start": { "dateTime": start }, "end": { "dateTime": end.to_rfc3339() }, "eventType": "default" })
}

fn source(id: &str) -> Source {
    sources::load().get(id).unwrap().clone()
}

// ---------------------------------------------------------------- the sign-in

#[test]
fn a_good_sign_in_adds_the_account_with_its_calendars() {
    sandbox::run("calendar::google::tests::a_good_sign_in_adds_the_account_with_its_calendars", || {
        switch_on();
        let google = google();
        sign_in_as(&google, "maya", None).unwrap();
        let all = sources::load().sources;
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].kind, all[0].label.as_str(), all[0].provider.as_str()), (Kind::Google, "maya@example.com", "Google"));
        let calendars: Vec<_> = all[0].calendars.iter().map(|c| (c.name.as_str(), c.on)).collect();
        assert_eq!(calendars, [("maya@example.com", true), ("My team", false)], "a calendar of other people has no tick");
        assert_eq!(secrets::load(&all[0].id).unwrap().expose(), "SECRET-refresh-maya");
        let world = google.world.lock().unwrap();
        assert!(world.revoked.is_empty());
        assert_eq!(world.seen.iter().filter(|s| s.ends_with("/events")).count(), 1, "only the calendar with a tick: {:?}", world.seen);
    });
}

#[test]
fn two_accounts_stand_beside_each_other_and_the_same_one_is_refused() {
    sandbox::run("calendar::google::tests::two_accounts_stand_beside_each_other_and_the_same_one_is_refused", || {
        switch_on();
        let google = google();
        sign_in_as(&google, "maya", None).unwrap();
        sign_in_as(&google, "sam", None).unwrap();
        let ids: Vec<String> = sources::load().sources.iter().map(|s| s.id.clone()).collect();
        assert_eq!(ids.len(), 2);
        let refused = sign_in_as(&google, "maya", None).unwrap_err();
        assert_eq!(refused.text(), "maya@example.com is already here.");
        assert!(google.world.lock().unwrap().revoked.is_empty(), "a revoke would also end the account that is here");
        assert_eq!(sources::load().sources.len(), 2);

        // Each account has its own choices.
        let folder = Choice::None;
        settings::set_calendar(&ids[0], "maya@example.com", false, folder.clone()).unwrap();
        assert_eq!((source(&ids[0]).calendars[0].on, &source(&ids[0]).calendars[0].folder), (false, &folder));
        assert_eq!((source(&ids[1]).calendars[0].on, &source(&ids[1]).calendars[0].folder), (true, &Choice::Invites));

        // Remove one: its key is gone here, Google hears nothing, and the other one stays.
        refresh::ask_now(google.wire, &ids[1]);
        assert_eq!(settings::remove(&ids[0]).unwrap().sources.len(), 1);
        assert!(google.world.lock().unwrap().revoked.is_empty(), "the other computer of the user stays signed in");
        assert_eq!(secrets::load(&ids[0]), Err(secrets::Trouble::Missing));
        assert_eq!(refresh::cache(&ids[0]), Cache::default());
        assert!(refresh::cache(&ids[1]).updated.is_some() && secrets::load(&ids[1]).is_ok());
    });
}

#[test]
fn an_answer_with_another_state_is_not_the_answer() {
    sandbox::run("calendar::google::tests::an_answer_with_another_state_is_not_the_answer", || {
        switch_on();
        let google = google();
        let answers = |q: &HashMap<String, String>| {
            let state = &q["state"];
            vec!["favicon.ico".into(), "?state=guess&code=SECRET-code-sam".into(), "?code=SECRET-code-sam".into(), "?state=guess&error=access_denied".into(), format!("?state={state}&code=SECRET-code-maya"), format!("?state={state}&code=SECRET-code-sam")]
        };
        sign_in(google.wire, &client_for_tests(), None, browser(&google, answers), PATIENT).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let all = sources::load().sources;
        assert_eq!(all.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["maya@example.com"], "the guesses and the second answer do nothing");

        let only_guesses = |_: &HashMap<String, String>| vec!["?state=guess&code=SECRET-code-sam".to_string()];
        assert_eq!(sign_in(google.wire, &client_for_tests(), None, browser(&google, only_guesses), Duration::from_secs(1)), Err(Refusal::Closed));
    });
}

/// Another program can take the code. Without the verifier it is worth nothing.
#[test]
fn a_code_for_another_question_is_refused() {
    sandbox::run("calendar::google::tests::a_code_for_another_question_is_refused", || {
        switch_on();
        let google = google();
        let world = google.world.clone();
        let open = browser(&google, yes("maya"));
        let result = sign_in(google.wire, &client_for_tests(), None, |url| { open(url); world.lock().unwrap().challenge = "another".into(); }, PATIENT);
        assert_eq!(result, Err(Refusal::Other));
        assert!(sources::load().sources.is_empty());
    });
}

#[test]
fn each_way_that_a_sign_in_ends_has_one_plain_sentence() {
    sandbox::run("calendar::google::tests::each_way_that_a_sign_in_ends_has_one_plain_sentence", || {
        switch_on();
        let google = google();
        let with_error = |error: &'static str| sign_in(google.wire, &client_for_tests(), None, browser(&google, move |q| vec![format!("?state={}&error={error}", q["state"])]), PATIENT).unwrap_err();
        assert_eq!(with_error("access_denied").text(), "Google gave no access, because you did not allow it.");
        assert_eq!(with_error("admin_policy_enforced").text(), "Your company does not allow this app. Ask your admin, or add a calendar link.");
        assert_eq!(with_error("something_new").text(), "Google did not accept the sign-in. Try again.");
        assert!(google.world.lock().unwrap().seen.is_empty(), "nothing is asked after a no");

        // The person closes the browser.
        let started = Instant::now();
        let closed = sign_in(google.wire, &client_for_tests(), None, |_| {}, Duration::from_secs(1)).unwrap_err();
        assert_eq!(closed.text(), "The sign-in did not finish. Try again.");
        assert!(started.elapsed() < Duration::from_secs(5));

        // Only one of the two ticks.
        google.world.lock().unwrap().scope = SCOPES[0].into();
        assert_eq!(sign_in_as(&google, "maya", None).unwrap_err().text(), concat!(app_name!(), " needs both permissions to see your meetings. Try again and tick both."));
        google.world.lock().unwrap().scope.clear();

        google.world.lock().unwrap().token_error = "admin_policy_enforced".into();
        assert_eq!(sign_in_as(&google, "maya", None), Err(Refusal::Blocked));
        google.world.lock().unwrap().token_error.clear();

        // No network: a port that nobody listens to.
        let nobody = Wire { fake: Some(std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()) };
        let offline = sign_in(nobody, &client_for_tests(), None, browser(&google, yes("maya")), PATIENT).unwrap_err();
        assert_eq!(offline.text(), concat!(app_name!(), " could not reach Google. Check your connection, and try again."));
        assert!(sources::load().sources.is_empty(), "no attempt left a row");
    });
}

#[test]
fn cancel_and_a_second_sign_in_end_the_first_one() {
    sandbox::run("calendar::google::tests::cancel_and_a_second_sign_in_end_the_first_one", || {
        switch_on();
        let google = google();
        let wire = google.wire;
        let first = std::thread::spawn(move || sign_in(wire, &client_for_tests(), None, |_| {}, PATIENT));
        std::thread::sleep(Duration::from_millis(300));
        sign_in_as(&google, "maya", None).unwrap();
        assert_eq!(first.join().unwrap(), Err(Refusal::Cancelled));
        let second = std::thread::spawn(move || sign_in(wire, &client_for_tests(), None, |_| {}, PATIENT));
        std::thread::sleep(Duration::from_millis(300));
        cancel();
        assert_eq!(second.join().unwrap(), Err(Refusal::Cancelled));
    });
}

// ---------------------------------------------------------------- the access

#[test]
fn an_ended_access_asks_for_a_new_sign_in_of_the_same_account() {
    sandbox::run("calendar::google::tests::an_ended_access_asks_for_a_new_sign_in_of_the_same_account", || {
        switch_on();
        let google = google();
        sign_in_as(&google, "maya", None).unwrap();
        let id = sources::load().sources[0].id.clone();
        settings::set_calendar(&id, "maya@example.com", true, Choice::None).unwrap();

        // The hour is over: a new key, and no question.
        google.world.lock().unwrap().dead_access = true;
        ask_account(google.wire, &client_for_tests(), &source(&id), &Cache::default(), NOW).unwrap();
        assert_eq!(google.world.lock().unwrap().refreshed, 1);

        // The person took the access back at Google.
        google.world.lock().unwrap().token_error = "invalid_grant".into();
        forget_access(&id);
        assert_eq!(ask_account(google.wire, &client_for_tests(), &source(&id), &Cache::default(), NOW), Err((Problem::SignIn, None)));
        assert_eq!(Problem::SignIn.text(), concat!(app_name!(), " has no access to this account any more. Sign in again."));
        google.world.lock().unwrap().token_error.clear();

        // Another account does not take the place of this one.
        let wrong = sign_in_as(&google, "sam", Some(&id)).unwrap_err();
        assert_eq!(wrong.text(), "You signed in as sam@example.com. Sign in as maya@example.com.");
        assert!(google.world.lock().unwrap().revoked.is_empty(), "sam can use Margin on another computer");
        sign_in_as(&google, "maya", Some(&id)).unwrap();
        assert_eq!(sources::load().sources.len(), 1);
        assert_eq!(source(&id).calendars[0].folder, Choice::None, "the choices stay");
    });
}

#[test]
fn too_many_requests_wait_and_a_company_rule_says_so() {
    sandbox::run("calendar::google::tests::too_many_requests_wait_and_a_company_rule_says_so", || {
        switch_on();
        let google = google();
        sign_in_as(&google, "maya", None).unwrap();
        let account = sources::load().sources[0].clone();
        google.world.lock().unwrap().busy = true;
        assert_eq!(ask_account(google.wire, &client_for_tests(), &account, &Cache::default(), NOW), Err((Problem::Busy, Some(1200))));
        let reply = |body: Value| Reply { status: 403, body: body.to_string().into_bytes(), ..Reply::default() };
        assert_eq!(problem_of_403(&reply(json!({ "error": { "errors": [{ "reason": "userRateLimitExceeded" }] } }))), Problem::Busy);
        assert_eq!(problem_of_403(&reply(json!({ "error": { "details": [{ "reason": "ACCESS_TOKEN_SCOPE_INSUFFICIENT" }] } }))), Problem::SignIn);
        assert_eq!(problem_of_403(&reply(json!({ "error": { "errors": [{ "reason": "domainPolicy" }] } }))), Problem::Blocked);
        assert_eq!(problem_of_403(&Reply { status: 403, body: b"<html>".to_vec(), ..Reply::default() }), Problem::Busy);
    });
}

// ---------------------------------------------------------------- the events

#[test]
fn every_page_is_read_and_an_unchanged_calendar_is_not_sent_again() {
    sandbox::run("calendar::google::tests::every_page_is_read_and_an_unchanged_calendar_is_not_sent_again", || {
        switch_on();
        let google = google();
        sign_in_as(&google, "maya", None).unwrap();
        let account = sources::load().sources[0].clone();
        let events = vec![event("One", "2026-01-05T10:00:00+05:30"), event("Two", "2026-01-06T10:00:00+05:30"), event("Three", "2026-01-07T10:00:00+05:30")];
        google.world.lock().unwrap().events.insert("maya@example.com".into(), events);
        let ask = |old: &Cache| ask_account(google.wire, &client_for_tests(), &account, old, NOW).unwrap();

        google.world.lock().unwrap().paged = true;
        let paged = ask(&Cache::default());
        assert_eq!(paged.cache.events.len(), 3);
        assert_eq!(paged.calendars.unwrap().len(), 2, "the list of calendars has pages too");
        assert!(paged.cache.marks.is_empty(), "a mark of one page says nothing about the others");

        google.world.lock().unwrap().paged = false;
        let first = ask(&Cache::default());
        let again = ask(&first.cache);
        assert_eq!((again.cache.events.len(), &again.cache.marks), (3, &first.cache.marks));
        google.world.lock().unwrap().events.get_mut("maya@example.com").unwrap().pop();
        assert_eq!(ask(&first.cache).cache.events.len(), 2);
    });
}

#[test]
fn only_meetings_become_events() {
    let id = CalendarId { source: "s".into(), calendar: "c".into() };
    let read = |change: Value| {
        let mut e = event("Sync", "2026-01-05T10:00:00+05:30");
        e.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        event_of(serde_json::from_value(e).unwrap(), &id)
    };
    let waits = |answer: &str| read(json!({ "attendees": [{ "email": "maya@example.com", "self": true, "responseStatus": answer }] })).unwrap().waiting;
    assert!(waits("needsAction") && !waits("accepted") && !waits("tentative"));
    let me = |answer: &str| json!({ "attendees": [{ "email": "maya@example.com", "self": true, "responseStatus": answer }, { "email": "sam@example.com", "responseStatus": "declined" }] });
    assert!(read(json!({})).is_some() && read(me("accepted")).is_some() && read(me("needsAction")).is_some());
    for out in [me("declined"), json!({ "status": "cancelled" }), json!({ "start": { "date": "2026-01-05" } }), json!({ "eventType": "focusTime" }), json!({ "end": { "dateTime": "2026-01-07T10:00:00+05:30" } })] {
        assert_eq!(read(out.clone()), None, "{out}");
    }
    let full = read(json!({
        "transparency": "transparent", "organizer": { "email": "Maya@Example.com" }, "location": "Room 4",
        "attendees": [{ "email": "Maya@Example.com", "displayName": "Maya Chen" }, { "email": "room@example.com", "resource": true }],
        "conferenceData": { "entryPoints": [{ "entryPointType": "phone", "uri": "tel:+1" }, { "entryPointType": "video", "uri": "https://meet.google.com/abc-defg-hij" }] },
    })).unwrap();
    assert_eq!((full.start, full.end, full.free, full.online), (1_767_587_400, 1_767_589_200, true, true));
    assert_eq!((full.url.as_deref(), full.organizer.as_deref()), (Some("https://meet.google.com/abc-defg-hij"), Some("maya@example.com")));
    assert_eq!(full.people, [Person { name: "Maya Chen".into(), email: "maya@example.com".into() }]);
    let zoom = read(json!({ "description": "Join <a href=\"https://zoom.us/j/123?pwd=x\">here</a>", "hangoutLink": "http://not-safe.example.com" })).unwrap();
    assert_eq!(zoom.url.as_deref(), Some("https://zoom.us/j/123?pwd=x"));
}

/// The same meeting from a link and from an account has one UID and one time.
#[test]
fn a_meeting_from_a_link_and_from_an_account_is_one_meeting() {
    let mut e = event("Sync", "2026-01-05T10:00:00+05:30");
    e["iCalUID"] = json!("one@google.com");
    let account = event_of(serde_json::from_value(e).unwrap(), &CalendarId { source: "g".into(), calendar: "c".into() }).unwrap();
    let feed = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:one@google.com\r\nSUMMARY:Renamed\r\nDTSTART;TZID=Asia/Kolkata:20260105T100000\r\nDTEND;TZID=Asia/Kolkata:20260105T103000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut link = crate::calendar::ics::read(feed.as_bytes(), refresh::days(NOW), None, &crate::calendar::ics::Zone::System).unwrap().events;
    link[0].calendars = vec![CalendarId { source: "l".into(), calendar: "0".into() }];
    let one = crate::calendar::merge::merge(vec![account, link.remove(0)]);
    assert_eq!((one.len(), one[0].calendars.len()), (1, 2));
}

#[test]
fn the_challenge_is_the_one_of_the_standard() {
    // RFC 7636, appendix B.
    assert_eq!(challenge_of("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    assert_eq!((base64url(b""), base64url(b"a"), base64url(b"ab"), base64url(b"\xff\xff\xff")), ("".into(), "YQ".into(), "YWI".into(), "____".into()));
    let (one, two) = (secret_text().unwrap(), secret_text().unwrap());
    assert!(one.len() == 43 && one != two && one.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
}
