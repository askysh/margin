//! Sign-in with Google, and the calendars of a Google account (D118).
//!
//! It follows Google's rules for a desktop app (OAuth 2.0 for Desktop Apps, read in December
//! 2026): the browser of the system, an answer on `127.0.0.1` with a free port, PKCE with S256,
//! and a random `state`. Margin asks for two scopes and nothing else: read the events, and read
//! the list of calendars. It does not ask who the person is. The id of the main calendar is the
//! address of the account, and that is the label.
//!
//! The refresh token goes to the Keychain or the Credential Manager. The access token stays in
//! memory and lives for an hour. Neither is in a log, an error or a file.
//!
//! The id and the secret of the client are not in this repository. A build takes them from
//! `MARGIN_GOOGLE_CLIENT_ID` and `MARGIN_GOOGLE_CLIENT_SECRET` (docs/releasing.md). With no id,
//! the window shows no button. Google says that the secret of a desktop app is no secret.

use super::net::{Ask, Limits, Reply, Trouble as NetTrouble, Wire};
use super::refresh::{self, Cache, Failed, Fresh, Problem};
use super::secrets::{self, Secret};
use super::sources::{self, Calendar, Kind, Source};
use super::{call_link, clean, clean_address, clean_link, names_a_call, settings, CalendarId, Event, Person};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::Url;

const AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const API: &str = "https://www.googleapis.com/calendar/v3";
const SCOPES: [&str; 2] = ["https://www.googleapis.com/auth/calendar.events.readonly", "https://www.googleapis.com/auth/calendar.calendarlist.readonly"];

const LIMITS: Limits = Limits { bytes: 10 * 1024 * 1024, time: Duration::from_secs(30) };
/// How long the person has in the browser.
const PATIENCE: Duration = Duration::from_secs(5 * 60);
/// A page has 250 entries. Nobody has more in 9 days, and an endless list must end.
const MAX_PAGES: usize = 20;

#[derive(Clone)]
pub struct Client {
    id: String,
    secret: String,
}

/// The client of this build. A debug build also takes it when it runs.
pub fn client() -> Option<Client> {
    let read = |built: Option<&str>, name: &str| {
        let now = if cfg!(debug_assertions) { std::env::var(name).ok() } else { None };
        now.or(built.map(str::to_string)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    };
    let id = read(option_env!("MARGIN_GOOGLE_CLIENT_ID"), "MARGIN_GOOGLE_CLIENT_ID")?;
    Some(Client { id, secret: read(option_env!("MARGIN_GOOGLE_CLIENT_SECRET"), "MARGIN_GOOGLE_CLIENT_SECRET").unwrap_or_default() })
}

/// Google checked the app, so its warning page does not show. The release build says so.
pub fn is_checked() -> bool {
    option_env!("MARGIN_GOOGLE_CHECKED") == Some("1")
}

// ---------------------------------------------------------------- the sign-in

/// Why a sign-in ended with no account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No answer in time: the person closed the browser.
    Closed,
    Cancelled,
    Denied,
    Partial,
    Blocked,
    Offline,
    Already(String),
    /// Reset or Remove came first.
    Gone,
    /// The person signed in as (this account), and the row is for (that one).
    Another(String, String),
    NotKept,
    Other,
}

impl Refusal {
    pub fn text(&self) -> String {
        match self {
            Refusal::Closed => "The sign-in did not finish. Try again.".into(),
            Refusal::Cancelled => String::new(),
            Refusal::Gone => settings::CHANGED.into(),
            Refusal::Denied => "Google gave no access, because you did not allow it.".into(),
            Refusal::Partial => concat!(app_name!(), " needs both permissions to see your meetings. Try again and tick both.").into(),
            Refusal::Blocked => Problem::Blocked.text().into(),
            Refusal::Offline => concat!(app_name!(), " could not reach Google. Check your connection, and try again.").into(),
            Refusal::Already(account) => format!("{account} is already here."),
            Refusal::Another(got, wanted) => format!("You signed in as {got}. Sign in as {wanted}."),
            Refusal::NotKept if cfg!(windows) => concat!(app_name!(), " could not keep the sign-in in the Credential Manager. Try again.").into(),
            Refusal::NotKept => concat!(app_name!(), " could not keep the sign-in in the Keychain. Try again.").into(),
            Refusal::Other => "Google did not accept the sign-in. Try again.".into(),
        }
    }
}

/// The sign-in that waits now. A new one, or Cancel, ends it.
static CURRENT: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

fn take_turn() -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    if let Some(old) = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).replace(stop.clone()) {
        old.store(true, Ordering::SeqCst);
    }
    stop
}

pub fn cancel() {
    if let Some(old) = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).take() {
        old.store(true, Ordering::SeqCst);
    }
}

/// The address on this computer that gets the answer of the browser.
struct Door {
    server: Arc<tiny_http::Server>,
    address: String,
    state: String,
    verifier: String,
}

impl Door {
    fn open() -> Result<Door, Refusal> {
        let server = tiny_http::Server::http("127.0.0.1:0").map_err(|_| Refusal::Other)?;
        let port = server.server_addr().to_ip().ok_or(Refusal::Other)?.port();
        Ok(Door { server: Arc::new(server), address: format!("http://127.0.0.1:{port}"), state: secret_text()?, verifier: secret_text()? })
    }

    /// The page of Google. `account` fills in the address for "Sign in again".
    fn page(&self, client: &Client, account: Option<&str>) -> Url {
        let mut url = Url::parse(AUTH).expect("a fixed address");
        let challenge = challenge_of(&self.verifier);
        url.query_pairs_mut()
            .append_pair("client_id", &client.id)
            .append_pair("redirect_uri", &self.address)
            .append_pair("response_type", "code")
            .append_pair("scope", &SCOPES.join(" "))
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &self.state)
            // Ask which account each time, and show both permissions also to a person who
            // ticked only one before.
            .append_pair("prompt", "select_account consent");
        if let Some(account) = account {
            url.query_pairs_mut().append_pair("login_hint", account);
        }
        url
    }

    /// Wait for the code. A request with another `state` is not the answer to this question, so
    /// it gets nothing and the wait goes on.
    fn wait(&self, stop: &AtomicBool, patience: Duration) -> Result<String, Refusal> {
        let until = Instant::now() + patience;
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err(Refusal::Cancelled);
            }
            if Instant::now() >= until {
                return Err(Refusal::Closed);
            }
            let Ok(Some(request)) = self.server.recv_timeout(Duration::from_millis(200)) else { continue };
            let url = Url::parse(&format!("{}{}", self.address, request.url())).ok();
            let get = |name: &str| url.as_ref()?.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
            if get("state").as_deref() != Some(&self.state) {
                answer(request, 400, "This page is not part of a sign-in.");
                continue;
            }
            match (get("code"), get("error")) {
                (_, Some(error)) => {
                    answer(request, 200, concat!(app_name!(), " got no access. You can close this page."));
                    return Err(refusal_of(&error));
                }
                (Some(code), None) => {
                    answer(request, 200, concat!("You can close this page and go back to ", app_name!(), "."));
                    self.close_politely();
                    return Ok(code);
                }
                (None, None) => answer(request, 400, "This page is not part of a sign-in."),
            }
        }
    }

    /// A browser can load the page twice. The second time it still gets a page, and the code in
    /// it is not used.
    fn close_politely(&self) {
        let server = self.server.clone();
        std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until {
                if let Ok(Some(request)) = server.recv_timeout(Duration::from_millis(200)) {
                    answer(request, 200, concat!("You can close this page and go back to ", app_name!(), "."));
                }
            }
        });
    }
}

fn answer(request: tiny_http::Request, status: u16, text: &str) {
    let name = crate::appname::APP_NAME;
    let page = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\"><title>{name}</title>\
         <body style=\"font:16px/1.5 system-ui;display:grid;place-content:center;min-height:90vh;margin:0 24px\"><h1 style=\"font-size:22px;margin:0 0 4px\">{name}</h1><p style=\"margin:0\">{text}</p>"
    );
    let mut response = tiny_http::Response::from_string(page).with_status_code(status);
    // The address of this page has the code in it.
    for (name, value) in [("Content-Type", "text/html; charset=utf-8"), ("Referrer-Policy", "no-referrer"), ("Cache-Control", "no-store"), ("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'")] {
        response.add_header(tiny_http::Header::from_bytes(name, value).expect("a fixed header"));
    }
    let _ = request.respond(response);
}

/// The words of Google for a company that does not allow the app.
fn is_blocked(error: &str) -> bool {
    ["admin_policy_enforced", "org_internal", "access_not_configured", "app_not_configured_for_user", "disabled_client"].contains(&error)
}

fn refusal_of(error: &str) -> Refusal {
    match error {
        "access_denied" => Refusal::Denied,
        e if is_blocked(e) => Refusal::Blocked,
        _ => Refusal::Other,
    }
}

/// 43 letters from 32 random bytes.
fn secret_text() -> Result<String, Refusal> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| Refusal::Other)?;
    Ok(base64url(&bytes))
}

fn base64url(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for part in bytes.chunks(3) {
        let bits = part.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - part.len()));
        for i in 0..=part.len() {
            out.push(LETTERS[(bits >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

fn challenge_of(verifier: &str) -> String {
    let hex = minutes_core::policy_fs::content_sha256_hex(verifier.as_bytes());
    let bytes: Vec<u8> = (0..hex.len()).step_by(2).filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect();
    base64url(&bytes)
}

/// What the token endpoint answers.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
    scope: String,
    error: String,
}

fn json<T: DeserializeOwned + Default>(reply: &Reply) -> T {
    serde_json::from_slice(&reply.body).unwrap_or_default()
}

fn ask_tokens(wire: Wire, client: &Client, form: &[(&str, &str)]) -> Result<Tokens, NetTrouble> {
    let mut all = vec![("client_id", client.id.as_str())];
    if !client.secret.is_empty() {
        all.push(("client_secret", &client.secret));
    }
    all.extend_from_slice(form);
    let reply = wire.send(TOKEN, &Ask { form: Some(&all), ..Ask::default() }, LIMITS)?;
    let mut tokens: Tokens = json(&reply);
    if reply.status != 200 && tokens.error.is_empty() {
        tokens.error = if reply.status == 429 || reply.status >= 500 { "busy".into() } else { "unknown".into() };
    }
    Ok(tokens)
}

/// Sign in, and add the account. With `again`, the account of that source signs in again.
/// `open` shows a page in the browser. It blocks until the person is done, for 5 minutes at most.
pub fn sign_in(wire: Wire, client: &Client, again: Option<&str>, open: impl FnOnce(&str), patience: Duration) -> Result<(), Refusal> {
    let stop = take_turn();
    let wanted = again.and_then(|id| sources::load().get(id).cloned());
    if again.is_some() && wanted.is_none() {
        return Err(Refusal::Other);
    }
    let round = settings::round();
    let door = Door::open()?;
    let page = door.page(client, wanted.as_ref().map(|s| s.label.as_str()));
    open(&wire.address(&page));
    let code = door.wait(&stop, patience)?;

    let offline = |t: NetTrouble| if t == NetTrouble::Offline { Refusal::Offline } else { Refusal::Other };
    let form = [("code", code.as_str()), ("code_verifier", &door.verifier), ("grant_type", "authorization_code"), ("redirect_uri", &door.address)];
    let tokens = ask_tokens(wire, client, &form).map_err(offline)?;
    if !tokens.error.is_empty() {
        return Err(if tokens.error == "busy" { Refusal::Offline } else { refusal_of(&tokens.error) });
    }
    if tokens.refresh_token.is_empty() || tokens.refresh_token.len() > secrets::MAX_BYTES {
        return Err(Refusal::Other);
    }
    let key = Secret::new(tokens.refresh_token.as_str());
    let granted: Vec<&str> = tokens.scope.split_whitespace().collect();
    // Margin never tells Google to end an access. Google would end it for every computer and
    // every row of the account. The key that Margin does not keep is of no use to anybody.
    if SCOPES.iter().any(|s| !granted.contains(s)) {
        return Err(Refusal::Partial);
    }

    let calendars = calendars(wire, &tokens.access_token).map_err(|p| match p.0 {
        Problem::Blocked => Refusal::Blocked,
        Problem::Offline | Problem::Busy => Refusal::Offline,
        _ => Refusal::Other,
    })?;
    let account = calendars.iter().find(|c| c.primary).map(|c| c.id.to_lowercase()).ok_or(Refusal::Other)?;
    let known = sources::load().sources.into_iter().find(|s| s.kind == Kind::Google && s.label == account);
    if stop.load(Ordering::SeqCst) {
        return Err(Refusal::Cancelled);
    }
    let id = match (&wanted, &known) {
        (Some(wanted), _) if wanted.label != account => return Err(Refusal::Another(account, wanted.label.clone())),
        (None, Some(_)) => return Err(Refusal::Already(account)),
        (Some(wanted), _) => wanted.id.clone(),
        (None, None) => settings::new_id(&sources::load()),
    };
    let one = settings::changing();
    if !settings::may_save(round, wanted.as_ref().map(|s| s.id.as_str())) {
        return Err(Refusal::Gone);
    }
    if secrets::save(&id, &key).is_err() {
        return Err(Refusal::NotKept);
    }
    keep_access(&id, &tokens);
    let listed: Vec<Calendar> = calendars.iter().map(Listed::calendar).collect();
    let saved = sources::edit(|s| {
        if let Ok(old) = s.get_mut(&id) {
            old.update_calendars(listed);
        } else {
            s.sources.push(Source { id: id.clone(), kind: Kind::Google, provider: "Google".into(), label: account, on: true, calendars: listed });
        }
        Ok(())
    });
    if saved.is_err() {
        let _ = secrets::forget(&id);
        return Err(Refusal::Other);
    }
    drop(one);
    refresh::ask_now(wire, &id);
    Ok(())
}

pub fn sign_in_of_the_app(client: &Client, again: Option<&str>, open: impl FnOnce(&str)) -> Result<(), Refusal> {
    sign_in(Wire::of_the_app(), client, again, open, PATIENCE)
}

/// Google's page of the apps that can read an account. Only there can the user end the access
/// of Margin on every computer.
pub const CONNECTIONS: &str = "https://myaccount.google.com/connections";

// ---------------------------------------------------------------- the key for an hour

fn access() -> &'static Mutex<HashMap<String, (Secret, Instant)>> {
    static ACCESS: OnceLock<Mutex<HashMap<String, (Secret, Instant)>>> = OnceLock::new();
    ACCESS.get_or_init(Default::default)
}

fn keep_access(id: &str, tokens: &Tokens) {
    // A minute less, so that it does not end during a request.
    let ends = Instant::now() + Duration::from_secs(tokens.expires_in.clamp(60, 24 * 3600) as u64 - 60);
    access().lock().unwrap_or_else(|e| e.into_inner()).insert(id.into(), (Secret::new(tokens.access_token.as_str()), ends));
}

pub fn forget_access(id: &str) {
    access().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
}

fn access_for(wire: Wire, client: &Client, id: &str) -> Result<Secret, Failed> {
    if let Some((key, ends)) = access().lock().unwrap_or_else(|e| e.into_inner()).get(id) {
        if *ends > Instant::now() {
            return Ok(key.clone());
        }
    }
    let round = settings::round();
    let refresh = secrets::load(id).map_err(|t| (if t == secrets::Trouble::Missing { Problem::SignIn } else { Problem::Locked }, None))?;
    let tokens = ask_tokens(wire, client, &[("refresh_token", refresh.expose()), ("grant_type", "refresh_token")]).map_err(|_| (Problem::Offline, None))?;
    match tokens.error.as_str() {
        "" if !tokens.access_token.is_empty() => {}
        // Revoked, or not used for a long time.
        "invalid_grant" => return Err((Problem::SignIn, None)),
        e if is_blocked(e) => return Err((Problem::Blocked, None)),
        _ => return Err((Problem::Busy, None)),
    }
    let _one = settings::changing();
    if !settings::may_save(round, Some(id)) {
        return Err((Problem::SignIn, None));
    }
    if !tokens.refresh_token.is_empty() && tokens.refresh_token.len() <= secrets::MAX_BYTES {
        let _ = secrets::save(id, &Secret::new(tokens.refresh_token.as_str()));
    }
    keep_access(id, &tokens);
    Ok(Secret::new(tokens.access_token))
}

// ---------------------------------------------------------------- calendars and events

/// One page of a list, or `None` for "nothing changed".
fn page<T: DeserializeOwned + Default>(wire: Wire, key: &str, url: &Url, etag: Option<&str>) -> Result<Option<(T, Option<String>)>, Failed> {
    let reply = wire.send(url.as_str(), &Ask { bearer: Some(key), etag, ..Ask::default() }, LIMITS).map_err(|_| (Problem::Offline, None))?;
    match reply.status {
        200 => serde_json::from_slice(&reply.body).map(|page| Some((page, reply.etag))).map_err(|_| (Problem::Busy, None)),
        304 => Ok(None),
        401 => Err((Problem::SignIn, None)),
        403 => Err((problem_of_403(&reply), reply.retry_after)),
        404 | 410 => Err((Problem::Gone, None)),
        _ => Err((Problem::Busy, reply.retry_after)),
    }
}

/// Google gives 403 for too many requests and for no permission. The body says which.
fn problem_of_403(reply: &Reply) -> Problem {
    let body: serde_json::Value = serde_json::from_slice(&reply.body).unwrap_or_default();
    let errors = body["error"]["errors"].as_array().cloned().unwrap_or_default();
    let details = body["error"]["details"].as_array().cloned().unwrap_or_default();
    let reasons: Vec<&str> = errors.iter().chain(&details).filter_map(|e| e["reason"].as_str()).collect();
    let has = |list: &[&str]| reasons.iter().any(|r| list.contains(r));
    match () {
        () if has(&["insufficientPermissions", "ACCESS_TOKEN_SCOPE_INSUFFICIENT", "authError"]) => Problem::SignIn,
        () if has(&["domainPolicy", "admin_policy_enforced"]) => Problem::Blocked,
        () => Problem::Busy,
    }
}

fn address(path: &[&str], query: &[(&str, &str)]) -> Url {
    let mut url = Url::parse(API).expect("a fixed address");
    url.path_segments_mut().expect("a fixed address").extend(path);
    url.query_pairs_mut().extend_pairs(query);
    url
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Listed {
    id: String,
    summary: String,
    summary_override: String,
    primary: bool,
    access_role: String,
    deleted: bool,
}

impl Listed {
    /// The own calendars have a tick. A calendar of a colleague or a holiday calendar has none,
    /// or Margin would offer to record the meetings of other people.
    fn calendar(&self) -> Calendar {
        let name = [&self.summary_override, &self.summary, &self.id].into_iter().map(|n| clean(n, 120)).find(|n| !n.is_empty()).unwrap_or_default();
        Calendar { id: self.id.clone(), name, on: self.primary || self.access_role == "owner", folder: Default::default(), gone: None }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Page<T> {
    items: Vec<T>,
    next_page_token: String,
}

fn calendars(wire: Wire, key: &str) -> Result<Vec<Listed>, Failed> {
    let mut all: Vec<Listed> = Vec::new();
    let mut next = String::new();
    for _ in 0..MAX_PAGES {
        let mut query = vec![("maxResults", "250"), ("fields", "nextPageToken,items(id,summary,summaryOverride,primary,accessRole,deleted)")];
        if !next.is_empty() {
            query.push(("pageToken", &next));
        }
        let (got, _): (Page<Listed>, _) = page(wire, key, &address(&["users", "me", "calendarList"], &query), None)?.ok_or((Problem::Busy, None))?;
        all.extend(got.items.into_iter().filter(|c| !c.id.is_empty() && !c.deleted));
        next = got.next_page_token;
        if next.is_empty() {
            break;
        }
    }
    // The main calendar first, then by name.
    all.sort_by_key(|c| (!c.primary, c.calendar().name.to_lowercase()));
    Ok(all)
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Entry {
    status: String,
    summary: String,
    #[serde(rename = "iCalUID")]
    uid: String,
    start: When,
    end: When,
    location: String,
    /// Only to find the link of a call in. It goes no further.
    description: String,
    hangout_link: String,
    conference_data: Conference,
    transparency: String,
    event_type: String,
    attendees: Vec<Guest>,
    organizer: Guest,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct When {
    /// An event for a whole day has a `date` in place of this.
    date_time: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Conference {
    entry_points: Vec<Entrance>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Entrance {
    entry_point_type: String,
    uri: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Guest {
    email: String,
    display_name: String,
    #[serde(rename = "self")]
    me: bool,
    resource: bool,
    response_status: String,
}

const EVENT_FIELDS: &str = "nextPageToken,items(status,summary,iCalUID,start/dateTime,end/dateTime,location,description,hangoutLink,conferenceData/entryPoints(entryPointType,uri),transparency,eventType,attendees(email,displayName,self,resource,responseStatus),organizer/email)";

fn moment(when: &When) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(&when.date_time).ok().map(|t| t.timestamp())
}

/// None for a whole day, a cancelled event, one that the person declined, and a time that is no
/// meeting, such as focus time.
fn event_of(entry: Entry, calendar: &CalendarId) -> Option<Event> {
    let (start, end) = (moment(&entry.start)?, moment(&entry.end)?);
    let declined = entry.attendees.iter().any(|g| g.me && g.response_status == "declined");
    let meeting = matches!(entry.event_type.as_str(), "" | "default");
    if entry.status == "cancelled" || declined || !meeting || end - start >= 24 * 3600 {
        return None;
    }
    let video = entry.conference_data.entry_points.iter().find(|e| e.entry_point_type == "video").map(|e| e.uri.clone());
    let link = video.or(Some(entry.hangout_link)).filter(|u| crate::calendar_watch::https_url(u).is_some()).and_then(clean_link);
    let url = link.or_else(|| call_link(&[&entry.location, &entry.description]));
    let people = entry.attendees.iter().filter(|g| !g.resource).map(|g| Person { name: clean(&g.display_name, 120), email: clean_address(&g.email) });
    Some(Event {
        uid: clean(&entry.uid, 500),
        title: clean(&entry.summary, 300),
        start,
        end: end.max(start + 60),
        online: url.is_some() || names_a_call(&entry.location),
        url,
        free: entry.transparency == "transparent",
        waiting: entry.attendees.iter().any(|g| g.me && g.response_status == "needsAction"),
        people: people.filter(|p| !(p.name.is_empty() && p.email.is_empty())).take(200).collect(),
        organizer: Some(clean_address(&entry.organizer.email)).filter(|o| !o.is_empty()),
        calendars: vec![calendar.clone()],
    })
}

/// What one calendar has.
struct Found {
    events: Vec<Event>,
    /// The mark for the next time.
    mark: Option<String>,
    /// Every page is in `events`.
    all: bool,
}

/// The events of one calendar. `None`: nothing changed.
fn events_of(wire: Wire, key: &str, id: &CalendarId, days: &std::ops::Range<i64>, etag: Option<&str>) -> Result<Option<Found>, Failed> {
    let time = |t: i64| chrono::DateTime::from_timestamp(t, 0).unwrap_or_default().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let (from, until) = (time(days.start), time(days.end));
    let (mut all, mut next, mut mark) = (Vec::new(), String::new(), None);
    for n in 0..MAX_PAGES {
        // Google repeats an event itself (`singleEvents`). The two times are whole days, so the
        // address stays the same for a day and the mark works.
        let mut query = vec![("singleEvents", "true"), ("maxResults", "250"), ("timeMin", from.as_str()), ("timeMax", &until), ("fields", EVENT_FIELDS)];
        if !next.is_empty() {
            query.push(("pageToken", &next));
        }
        let url = address(&["calendars", &id.calendar, "events"], &query);
        let Some((got, tag)) = page::<Page<Entry>>(wire, key, &url, etag.filter(|_| n == 0))? else { return Ok(None) };
        all.extend(got.items.into_iter().filter_map(|e| event_of(e, id)));
        next = got.next_page_token;
        // The mark is for one page. A calendar with more pages is always read again.
        mark = tag.filter(|_| n == 0 && next.is_empty());
        if next.is_empty() {
            break;
        }
    }
    Ok(Some(Found { events: all, mark, all: next.is_empty() }))
}

/// Ask Google for the calendars of an account, and for the events of those with a tick.
pub fn ask_account(wire: Wire, client: &Client, source: &Source, old: &Cache, now: i64) -> Result<Fresh, Failed> {
    let key = access_for(wire, client, &source.id)?;
    match ask_with(wire, &key, source, old, now) {
        // The key for an hour ended early. Get a new one, once.
        Err((Problem::SignIn, _)) => {
            forget_access(&source.id);
            ask_with(wire, &access_for(wire, client, &source.id)?, source, old, now)
        }
        other => other,
    }
}

fn ask_with(wire: Wire, key: &Secret, source: &Source, old: &Cache, now: i64) -> Result<Fresh, Failed> {
    let days = refresh::days(now);
    // Without the whole answer of the last time, "nothing changed" says nothing.
    let same_day = old.first_day == days.start && old.complete;
    let mut updated = source.clone();
    updated.update_calendars(calendars(wire, key.expose())?.iter().map(Listed::calendar).collect());
    let mut cache = Cache { updated: Some(now), first_day: days.start, complete: true, ..Cache::default() };
    for calendar in updated.listed().filter(|c| c.on) {
        let id = CalendarId { source: source.id.clone(), calendar: calendar.id.clone() };
        let mark = old.marks.get(&calendar.id).filter(|_| same_day);
        match events_of(wire, key.expose(), &id, &days, mark.map(String::as_str)) {
            Ok(Some(found)) => {
                cache.events.extend(found.events);
                cache.marks.extend(found.mark.map(|t| (calendar.id.clone(), t)));
                cache.complete &= found.all;
            }
            Ok(None) => {
                cache.events.extend(old.events.iter().filter(|e| e.calendars.contains(&id)).cloned());
                cache.marks.extend(mark.map(|t| (calendar.id.clone(), t.clone())));
            }
            // One calendar that is gone does not hide the others. Its meetings are unknown.
            Err((Problem::Gone, _)) => cache.complete = false,
            Err(other) => return Err(other),
        }
    }
    Ok(Fresh { cache, name: None, calendars: Some(updated.calendars) })
}

#[cfg(test)]
#[path = "google_tests.rs"]
mod tests;
