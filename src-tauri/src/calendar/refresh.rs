//! Keeps the events of the calendar links up to date (D118).
//!
//! One thread asks each provider every 5 minutes, after the computer wakes, and when Settings
//! opens. After an error it waits longer. While the switch is off it asks nobody.
//!
//! The events of the next 7 days are in `state/calendars/<source>.json`, so an offer works with
//! no network. The file says when the provider answered last, and what is wrong since.

use crate::appname::APP_NAME;
use super::ics::{self, Zone};
use super::net::{self, Ask, Wire};
use super::secrets::{self, Secret};
use super::sources::{self, Calendar, Kind, Source};
use super::{google, CalendarId, Event};
use crate::events as app_events;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

const DAY: i64 = 24 * 60 * 60;
/// How often Margin asks a provider.
const EVERY: i64 = 5 * 60;
/// The longest wait after errors.
const LONGEST: i64 = 60 * 60;
/// How often the thread looks at the clock. A longer gap means that the computer slept.
const TICK: Duration = Duration::from_secs(30);

/// What is wrong with a source. The words for it are in `text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Problem {
    /// No network, or the provider does not answer.
    Offline,
    /// The provider asks for fewer requests.
    Busy,
    /// The provider does not know this link any more.
    Gone,
    /// The answer is not a calendar, for example a page that asks to sign in.
    NotACalendar,
    Address,
    TooLarge,
    /// The Keychain or the Credential Manager does not give the link or the key.
    Locked,
    /// An account gives no access any more.
    SignIn,
    /// The company of the account does not allow the app.
    Blocked,
}

impl Problem {
    /// The provider said something final. A new try gives the same answer.
    fn ended(self) -> bool {
        matches!(self, Problem::Gone | Problem::NotACalendar | Problem::Address | Problem::TooLarge | Problem::SignIn | Problem::Blocked)
    }

    pub fn text(self) -> &'static str {
        match self {
            Problem::Offline | Problem::Busy => concat!(app_name!(), " cannot reach this calendar now. It tries again soon."),
            Problem::Gone | Problem::NotACalendar => "This link no longer works. Copy it again from your calendar.",
            Problem::Address => concat!("This link leads to an address that ", app_name!(), " does not open. Copy it again from your calendar."),
            Problem::TooLarge => concat!("This calendar is too large for ", app_name!(), "."),
            Problem::Locked if cfg!(windows) => concat!(app_name!(), " cannot open this calendar, because the Credential Manager does not answer."),
            Problem::Locked => concat!(app_name!(), " cannot open this calendar, because the Keychain is locked or said no."),
            Problem::SignIn => concat!(app_name!(), " has no access to this account any more. Sign in again."),
            Problem::Blocked => "Your company does not allow this app. Ask your admin, or add a calendar link.",
        }
    }
}

/// What Margin keeps about one source on the disk.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cache {
    /// The last good answer, in seconds since 1970.
    pub updated: Option<i64>,
    pub problem: Option<Problem>,
    /// Errors since the last good answer.
    pub failures: u32,
    /// The notification about this problem went out.
    pub told: bool,
    /// The first day of `events`. On another day the file is read again.
    pub first_day: i64,
    pub etag: Option<String>,
    pub modified: Option<String>,
    pub digest: String,
    /// Every event of these days is in `events`. False after an event that Margin could not
    /// read, a feed over a limit, or a calendar of an account that did not answer.
    pub complete: bool,
    /// For an account: the mark of each calendar, for "nothing changed".
    pub marks: BTreeMap<String, String>,
    pub events: Vec<Event>,
}

/// Yesterday, today and the next 7 days. Yesterday, because a meeting that ran past midnight
/// still needs its event.
pub fn days(now: i64) -> Range<i64> {
    let first = now - now.rem_euclid(DAY) - DAY;
    first..first + 9 * DAY
}

// ---------------------------------------------------------------- the files

fn dir() -> PathBuf {
    crate::paths::state_dir().join("calendars")
}

fn file(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

/// Held for each change of a file, so that an answer that comes late cannot bring back the
/// events of a source that the person removed.
fn files() -> MutexGuard<'static, ()> {
    static FILES: Mutex<()> = Mutex::new(());
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn cache(id: &str) -> Cache {
    std::fs::read(file(id)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Save, when the source is still there and the switch is still on.
fn store(id: &str, cache: &Cache) {
    let _one = files();
    let now = sources::load();
    if now.on && now.get(id).is_some() {
        write(id, cache);
    }
}

fn write(id: &str, cache: &Cache) {
    let written = std::fs::create_dir_all(dir()).map_err(|e| e.to_string()).and_then(|()| {
        let json = serde_json::to_vec(cache).map_err(|e| e.to_string())?;
        crate::fsutil::write_atomic(&file(id), &json, Some(0o600)).map_err(|e| e.to_string())
    });
    if let Err(error) = written {
        tracing::warn!(%error, "could not save the events of a calendar");
    }
}

/// Delete the events of a source. Call it after the source is gone from the settings.
pub fn forget(id: &str) {
    let _one = files();
    let _ = std::fs::remove_file(file(id));
    due().remove(id);
}

/// Delete the events of all sources: the switch went off, or a Reset.
pub fn forget_all() {
    let _one = files();
    let _ = std::fs::remove_dir_all(dir());
    due().clear();
}

/// The events of the sources that Margin asks over the network.
pub fn stored_events(sources: &sources::Sources) -> Vec<Event> {
    let asked = sources.sources.iter().filter(|s| s.kind != Kind::System);
    asked.flat_map(|s| cache(&s.id).events).collect()
}

/// An answer that is older says nothing about now.
const RECENT: i64 = 60 * 60;

/// Every calendar gave its whole answer a short time ago, and nothing is wrong since. Else a
/// meeting can be missing, and nobody knows which. `now` is in seconds since 1970.
pub fn all_know(sources: &sources::Sources, now: i64) -> bool {
    let on = || sources.sources.iter().filter(|s| s.on);
    let knows = |c: Cache| c.complete && c.problem.is_none() && c.updated.is_some_and(|at| (now - RECENT..=now + RECENT).contains(&at));
    // A calendar with a tick that is missing from the list since a short time. After a day it is
    // gone for good.
    let missing = on().flat_map(|s| &s.calendars).any(|c| c.on && c.gone.is_some_and(|since| now - since < DAY));
    !missing && on().filter(|s| s.kind != Kind::System).all(|s| knows(cache(&s.id)))
}

// ---------------------------------------------------------------- one question

/// A good answer.
#[derive(Debug, PartialEq)]
pub struct Fresh {
    pub cache: Cache,
    /// The name of the calendar behind a link. None when nothing changed.
    pub name: Option<String>,
    /// The calendars of an account, with the ticks and folders of the person.
    pub calendars: Option<Vec<Calendar>>,
}

/// Why there is none, and how many seconds the provider asks to wait.
pub type Failed = (Problem, Option<u64>);

/// Ask for the file behind a link. `old` is what Margin has from the last time.
pub fn ask_link(wire: Wire, id: &str, link: &Secret, old: &Cache, now: i64) -> Result<Fresh, Failed> {
    let days = days(now);
    let same_day = old.first_day == days.start && old.updated.is_some();
    // On a new day Margin needs the whole file, because the 7 days moved.
    let ask = Ask { etag: old.etag.as_deref().filter(|_| same_day), modified: old.modified.as_deref().filter(|_| same_day), ..Ask::default() };
    let reply = wire.send(link.expose(), &ask, net::FEED).map_err(|t| {
        let problem = match t {
            net::Trouble::Offline => Problem::Offline,
            net::Trouble::Address => Problem::Address,
            net::Trouble::Redirects => Problem::Gone,
            net::Trouble::TooLarge => Problem::TooLarge,
        };
        (problem, None)
    })?;
    match reply.status {
        200 => {}
        304 if same_day => return Ok(Fresh { cache: Cache { updated: Some(now), problem: None, failures: 0, told: false, ..old.clone() }, name: None, calendars: None }),
        429 | 500..=599 => return Err((Problem::Busy, reply.retry_after)),
        _ => return Err((Problem::Gone, None)),
    }
    let digest = minutes_core::policy_fs::content_sha256_hex(&reply.body);
    let known = Cache {
        updated: Some(now),
        first_day: days.start,
        etag: reply.etag.filter(|t| !shows_link(t, link)),
        modified: reply.modified.filter(|t| !shows_link(t, link)),
        digest: digest.clone(),
        ..Cache::default()
    };
    if same_day && digest == old.digest {
        return Ok(Fresh { cache: Cache { events: old.events.clone(), complete: old.complete, ..known }, name: None, calendars: None });
    }
    let feed = ics::read(&reply.body, days, owner_of(link).as_deref(), &Zone::System).map_err(|_| (Problem::NotACalendar, None))?;
    if !feed.complete() {
        tracing::info!(broken = feed.broken, cut = feed.cut, "some events of a calendar could not be read");
    }
    let known = Cache { complete: feed.complete(), ..known };
    let calendar = CalendarId { source: id.into(), calendar: LINK_CALENDAR.into() };
    let events = feed.events.into_iter().map(|e| without_link(Event { calendars: vec![calendar.clone()], ..e }, link)).collect();
    let name = Some(feed.name.filter(|n| !shows_link(n, link)).unwrap_or_default());
    Ok(Fresh { cache: Cache { events, ..known }, name, calendars: None })
}

/// The id of the one calendar that a link has.
pub const LINK_CALENDAR: &str = "0";

/// Google puts the address of the owner in the link: `/calendar/ical/maya%40example.com/…`.
fn owner_of(link: &Secret) -> Option<String> {
    let url = tauri::Url::parse(link.expose()).ok()?;
    let part = url.path_segments()?.find(|p| p.contains("%40") || p.contains('@'))?.replace("%40", "@").to_lowercase();
    (!part.ends_with("calendar.google.com")).then_some(part)
}

/// True when a text holds the secret part of the link. A feed can name its own address.
fn shows_link(text: &str, link: &Secret) -> bool {
    let Ok(url) = tauri::Url::parse(link.expose()) else { return true };
    let text = text.to_lowercase();
    let parts = url.path_segments().into_iter().flatten().chain(url.query().into_iter().flat_map(|q| q.split(['&', '='])));
    parts.filter(|p| p.len() >= 12 && !p.contains("%40")).any(|p| text.contains(&p.to_lowercase()))
}

fn without_link(mut e: Event, link: &Secret) -> Event {
    let hide = |text: &mut String| {
        if shows_link(text, link) {
            text.clear();
        }
    };
    hide(&mut e.uid);
    hide(&mut e.title);
    for p in &mut e.people {
        hide(&mut p.name);
        hide(&mut p.email);
    }
    e.people.retain(|p| !(p.name.is_empty() && p.email.is_empty()));
    e.organizer = e.organizer.filter(|o| !shows_link(o, link));
    e.url = e.url.filter(|u| !shows_link(u, link));
    e
}

// ---------------------------------------------------------------- the clock

/// When a source is asked next, in seconds since 1970.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Due {
    at: i64,
    /// The provider asked for fewer requests, so Settings and a wake do not bring it forward.
    hold: bool,
}

fn due() -> MutexGuard<'static, HashMap<String, Due>> {
    static DUE: OnceLock<Mutex<HashMap<String, Due>>> = OnceLock::new();
    DUE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// 5 minutes after a good answer. After an error 10, 20, 40 and then 60 minutes.
fn wait_after(failures: u32, asked_to_wait: Option<u64>) -> i64 {
    let own = if failures == 0 { EVERY } else { (EVERY << failures.min(6)).min(LONGEST) };
    own.max(asked_to_wait.unwrap_or(0).min(DAY as u64) as i64)
}

/// The sources to ask now. `all` is after a wake, and when Settings opens.
fn to_ask<'a>(sources: &'a sources::Sources, due: &HashMap<String, Due>, now: i64, all: bool) -> Vec<&'a Source> {
    if !sources.on {
        return vec![];
    }
    // A time far ahead comes from a clock that was wrong.
    let is_due = |id: &str| due.get(id).is_none_or(|d| d.at <= now || d.at > now + DAY || (all && !d.hold));
    sources.sources.iter().filter(|s| s.on && s.kind != Kind::System && is_due(&s.id)).collect()
}

static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Ask every provider now, on the thread of this module.
pub fn soon() {
    *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    WAKE.1.notify_all();
}

/// Ask the sources whose time has come, one after the other.
fn round(wire: Wire, all: bool) {
    let sources = sources::load();
    // `ask` changes the times, so this must not hold their lock during the loop.
    let times = due().clone();
    for source in to_ask(&sources, &times, now(), all) {
        // The user can switch it off, or remove a source, while this round runs.
        let still = sources::load();
        if still.on && still.get(&source.id).is_some_and(|s| s.on) {
            ask(wire, source, now());
        }
    }
}

pub fn spawn() {
    let run = || {
        let mut last = now();
        loop {
            let asked = {
                let guard = WAKE.0.lock().unwrap_or_else(|e| e.into_inner());
                let (mut guard, _) = WAKE.1.wait_timeout_while(guard, TICK, |asked| !*asked).unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *guard)
            };
            let slept = now() - last > 3 * TICK.as_secs() as i64;
            round(Wire::of_the_app(), asked || slept);
            last = now();
        }
    };
    std::thread::Builder::new().name("margin-calendar-refresh".into()).spawn(run).expect("spawn calendar refresh");
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Ask one source, keep the answer, and say what changed.
fn ask(wire: Wire, source: &Source, at: i64) {
    let old = cache(&source.id);
    let answer = match source.kind {
        Kind::System => return,
        Kind::Link => match secrets::load(&source.id) {
            Ok(link) => ask_link(wire, &source.id, &link, &old, at),
            Err(_) => Err((Problem::Locked, None)),
        },
        Kind::Google => match google::client() {
            Some(client) => google::ask_account(wire, &client, source, &old, at),
            // A build with no client id. The events that are here still count.
            None => Err((Problem::Busy, None)),
        },
    };
    if let Ok(Fresh { calendars: Some(now), .. }) = &answer {
        let _ = sources::edit(|s| Ok(s.get_mut(&source.id)?.update_calendars(now.clone())));
    }
    let (mut new, wait, news) = settle(old, answer);
    // With no answer for days, what is over still goes.
    new.events.retain(|e| e.end > at - DAY);
    due().insert(source.id.clone(), Due { at: at + wait, hold: new.problem == Some(Problem::Busy) });
    if let Some(problem) = new.problem {
        tracing::info!(source = %source.id, ?problem, failures = new.failures, "a calendar did not answer");
    }
    store(&source.id, &new);
    if news {
        app_events::notify(app_events::Notice {
            title: if source.kind == Kind::Google { "Sign in to Google again" } else { "A calendar link stopped working" }.into(),
            body: format!("{APP_NAME} gets no new meetings from “{}”. Look at Calendar in Settings.", source.label),
            meeting: None,
            call_app: None,
            job: None,
            calendar: None,
        });
    }
    super::changed();
}

/// Ask one source now, on this thread: an account that just signed in.
pub fn ask_now(wire: Wire, id: &str) {
    if let Some(source) = sources::load().get(id) {
        ask(wire, source, now());
    }
}

/// What to keep after an answer, how long to wait, and whether to tell the person. The person
/// hears once that a source ended. For a link that is after the second try, because one wrong
/// answer is no news. An account that ended says so clearly.
fn settle(old: Cache, answer: Result<Fresh, Failed>) -> (Cache, i64, bool) {
    match answer {
        Ok(fresh) => (fresh.cache, wait_after(0, None), false),
        Err((problem, asked)) => {
            let failures = old.failures + 1;
            let sure = failures >= 2 || matches!(problem, Problem::SignIn | Problem::Blocked);
            let news = problem.ended() && sure && !old.told;
            // The events stay. They are still right for some days.
            let cache = Cache { problem: Some(problem), failures, told: old.told || news, ..old };
            (cache, wait_after(failures, asked), news)
        }
    }
}

/// Keep the first answer of a link that the person just added.
pub fn keep(id: &str, cache: &Cache) {
    store(id, cache);
    due().insert(id.into(), Due { at: now() + EVERY, hold: false });
}

#[cfg(test)]
#[path = "refresh_tests.rs"]
mod tests;
