//! What Settings → Calendar shows and changes (D118). A link goes in and never comes out: the
//! window gets the provider, the label and the state of a source.

use super::net::Wire;
use super::refresh::{self, Problem};
use super::secrets::{self, Secret};
use super::sources::{self, Calendar, Choice, Kind, Source, Sources, SYSTEM};
use super::{clean, google, system};
use crate::calendar_access::Access;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use tauri::Url;

// ---------------------------------------------------------------- one change at a time

/// Held for each step that saves or deletes a link, a key or a source. Nobody holds it during a
/// request: a provider can take 40 seconds.
pub fn changing() -> MutexGuard<'static, ()> {
    static CHANGE: Mutex<()> = Mutex::new(());
    CHANGE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Goes up with each Reset. A request that began before it must save nothing.
static ROUND: AtomicU64 = AtomicU64::new(0);

pub fn round() -> u64 {
    ROUND.load(Ordering::SeqCst)
}

/// Can an answer that comes now still be saved? `round` is from before the request, and `id` is
/// the source that must still be there. Ask it while you hold `changing`.
pub fn may_save(at: u64, id: Option<&str>) -> bool {
    let now = sources::load();
    at == round() && now.on && id.is_none_or(|id| now.get(id).is_some())
}

/// What the user reads when Remove, Reset or the switch came first.
pub const CHANGED: &str = "Nothing was added, because your calendars changed in the meantime.";

#[derive(Debug, Clone, Serialize)]
pub struct View {
    pub on: bool,
    /// This computer has calendars of its own that Margin can read.
    pub has_system: bool,
    /// This build can sign in to Google.
    pub google: bool,
    /// Google has not checked the app yet, so its warning page shows.
    pub google_warns: bool,
    pub sources: Vec<SourceView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceView {
    pub id: String,
    pub kind: Kind,
    pub provider: String,
    pub label: String,
    pub on: bool,
    /// The last good answer, in seconds since 1970. None for the calendars of the Mac.
    pub updated: Option<i64>,
    /// One plain sentence.
    pub problem: Option<&'static str>,
    /// The person must do something. Else Margin tries again itself.
    pub ended: bool,
    /// What helps: "allow", "paste" a new link, or "sign-in".
    pub fix: Option<&'static str>,
    pub calendars: Vec<Calendar>,
}

/// What the helper said last about the calendars of the Mac.
static NO_ACCESS: Mutex<bool> = Mutex::new(false);

pub fn view() -> View {
    let sources = sources::load();
    let shown = |s: &Source| {
        let cache = refresh::cache(&s.id);
        let no_access = s.kind == Kind::System && s.on && *NO_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
        let ended = no_access || cache.problem.is_some_and(|p| !matches!(p, Problem::Offline | Problem::Busy));
        SourceView {
            fix: ended.then_some(match s.kind {
                Kind::System => "allow",
                Kind::Link => "paste",
                Kind::Google => "sign-in",
            }),
            ended,
            id: s.id.clone(),
            kind: s.kind,
            provider: s.provider.clone(),
            label: s.label.clone(),
            on: s.on,
            updated: cache.updated,
            problem: if no_access { Access::Denied.message() } else { cache.problem.map(Problem::text) },
            calendars: s.listed().cloned().collect(),
        }
    };
    View { on: sources.on, has_system: cfg!(target_os = "macos"), google: google::client().is_some(), google_warns: !google::is_checked(), sources: sources.sources.iter().map(shown).collect() }
}

/// Settings opened: ask every provider, and list the calendars of the Mac again.
pub fn refresh() -> View {
    if sources::load().on {
        refresh::soon();
    }
    list_system();
    view()
}

fn list_system() {
    if !sources::load().system_on() {
        return;
    }
    let listed = system::calendars();
    *NO_ACCESS.lock().unwrap_or_else(|e| e.into_inner()) = listed == Err(system::Trouble::NoAccess);
    if let Ok(now) = listed {
        let _ = sources::edit(|s| Ok(s.get_mut(SYSTEM)?.update_calendars(now)));
    }
}

/// Core names a meeting after its event, and never reads a calendar itself: Margin gives it
/// the event (D105, D118).
pub fn tell_core(sources: &Sources) -> Result<(), String> {
    if !crate::corecfg::exists() {
        return Ok(());
    }
    let mut cfg = crate::corecfg::load();
    let c = &mut cfg.calendar;
    if (c.enabled, c.use_event_title_for_meeting_title) == (false, sources.on) {
        return Ok(());
    }
    (c.enabled, c.use_event_title_for_meeting_title, c.require_attendees_or_url) = (false, sources.on, sources.on);
    crate::corecfg::save(&mut cfg)
}

/// "Start notes from my calendar".
pub fn set_on(on: bool) -> Result<View, String> {
    sources::edit(|s| {
        s.on = on;
        Ok(())
    })?;
    tell_core(&sources::load())?;
    if on {
        refresh::soon();
        list_system();
    } else {
        // Nobody needs the events now, so they go.
        refresh::forget_all();
        super::suggest::forget_all();
    }
    Ok(view())
}

/// The calendars of this Mac. `ask` raises the prompt of macOS, and only a full yes adds them.
pub fn set_system(on: bool, ask: &dyn Fn() -> Result<Access, String>) -> Result<View, String> {
    if on {
        match ask()? {
            Access::Granted => {}
            other => return Err(other.message().unwrap_or(concat!(app_name!(), " cannot read the calendar on this computer.")).into()),
        }
    }
    sources::edit(|s| {
        match s.sources.iter_mut().find(|s| s.id == SYSTEM) {
            Some(system) => system.on = on,
            None if on => s.sources.insert(0, Source::system()),
            None => {}
        }
        Ok(())
    })?;
    list_system();
    Ok(view())
}

pub fn set_calendar(source: &str, calendar: &str, on: bool, folder: Choice) -> Result<View, String> {
    if let Choice::Folder(id) = &folder {
        crate::folders::load().folder(id)?;
    }
    sources::edit(|s| {
        let c = s.get_mut(source)?.calendars.iter_mut().find(|c| c.id == calendar).ok_or("That calendar is gone.")?;
        let newly_on = on && !c.on;
        (c.on, c.folder) = (on, folder);
        Ok(newly_on)
    })
    .map(|newly_on| {
        // Margin asks an account only for the calendars with a tick.
        if newly_on && source != SYSTEM {
            refresh::soon();
        }
    })?;
    Ok(view())
}

// ---------------------------------------------------------------- links

/// The link in the form that Margin asks for. `webcal` is `https` for a calendar program.
fn link_from(text: &str) -> Result<(Secret, Url), String> {
    let text = text.trim().trim_matches(['<', '>', '"', '\'']);
    if text.is_empty() {
        return Err("Paste a calendar link.".into());
    }
    let web = ["webcal://", "webcals://"].iter().find_map(|w| text.get(..w.len()).filter(|t| t.eq_ignore_ascii_case(w)).map(|_| format!("https://{}", &text[w.len()..])));
    let url = Url::parse(web.as_deref().unwrap_or(text)).ok().and_then(|u| super::net::checked(u).ok());
    let url = url.ok_or(concat!("This is not a calendar link that ", app_name!(), " can use. It starts with https:// or webcal://."))?;
    if url.as_str().len() > secrets::MAX_BYTES {
        return Err("This link is too long.".into());
    }
    Ok((Secret::new(url.as_str()), url))
}

fn provider_of(url: &Url) -> &'static str {
    let host = url.host_str().unwrap_or_default().to_lowercase();
    let is = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    match () {
        () if is("google.com") => "Google",
        () if is("office365.com") || is("office.com") || is("live.com") || is("outlook.com") || is("office365.us") => "Outlook",
        () if is("icloud.com") => "iCloud",
        () if is("yahoo.com") => "Yahoo",
        () if is("proton.me") => "Proton",
        () if is("fastmail.com") => "Fastmail",
        () if is("zoho.com") || is("zoho.in") || is("zoho.eu") => "Zoho",
        () => "Calendar link",
    }
}

fn refused(problem: Problem) -> String {
    match problem {
        Problem::Offline | Problem::Busy => concat!(app_name!(), " could not reach this calendar. Check your connection, and try again."),
        Problem::Gone => "This link does not work. Copy it again from your calendar.",
        Problem::NotACalendar => "This link leads to a web page and not to a calendar. Copy the private link, which often ends in .ics.",
        other => other.text(),
    }
    .into()
}

fn not_kept() -> String {
    if cfg!(windows) { concat!(app_name!(), " could not keep the link in the Credential Manager. Try again.") } else { concat!(app_name!(), " could not keep the link in the Keychain. Try again.") }.into()
}

/// Ask for the calendar first, so a wrong link is never saved. The link goes to the Keychain
/// before the settings file names the source.
pub fn add_link(wire: Wire, link: &str, name: &str) -> Result<View, String> {
    let (link, url) = link_from(link)?;
    let now = sources::load();
    if !now.on {
        return Err("Switch on Start notes from my calendar first.".into());
    }
    if links(&now).any(|(_, known)| known == link) {
        return Err("This calendar is already here.".into());
    }
    let id = new_id(&now);
    let round = round();
    let fresh = refresh::ask_link(wire, &id, &link, &Default::default(), refresh::now()).map_err(|(p, _)| refused(p))?;
    let provider = provider_of(&url);
    let own = clean(name, 60);
    let given = fresh.name.unwrap_or_default();
    let label = [own, given, if provider == "Calendar link" { "Calendar".into() } else { format!("{provider} calendar") }].into_iter().find(|l| !l.is_empty()).unwrap_or_default();
    let _one = changing();
    if !may_save(round, None) {
        return Err(CHANGED.into());
    }
    if links(&sources::load()).any(|(_, known)| known == link) {
        return Err("This calendar is already here.".into());
    }
    secrets::save(&id, &link).map_err(|_| not_kept())?;
    let calendar = Calendar { id: refresh::LINK_CALENDAR.into(), name: label.clone(), on: true, folder: Choice::Invites, gone: None };
    let source = Source { id: id.clone(), kind: Kind::Link, provider: provider.into(), label, on: true, calendars: vec![calendar] };
    let added = sources::edit(|s| {
        s.sources.push(source);
        Ok(())
    });
    if let Err(error) = added {
        let _ = secrets::forget(&id);
        return Err(error);
    }
    refresh::keep(&id, &fresh.cache);
    Ok(view())
}

/// A new link for a source whose link ended. Its ticks and its folder stay.
pub fn replace_link(wire: Wire, id: &str, link: &str) -> Result<View, String> {
    let (link, url) = link_from(link)?;
    let now = sources::load();
    now.get(id).filter(|s| s.kind == Kind::Link).ok_or("That calendar is gone.")?;
    if links(&now).any(|(other, known)| other != id && known == link) {
        return Err("This calendar is already here.".into());
    }
    let round = round();
    let fresh = refresh::ask_link(wire, id, &link, &Default::default(), refresh::now()).map_err(|(p, _)| refused(p))?;
    let _one = changing();
    if !may_save(round, Some(id)) {
        return Err(CHANGED.into());
    }
    secrets::save(id, &link).map_err(|_| not_kept())?;
    sources::edit(|s| {
        s.get_mut(id)?.provider = provider_of(&url).into();
        Ok(())
    })?;
    refresh::keep(id, &fresh.cache);
    Ok(view())
}

fn links(sources: &Sources) -> impl Iterator<Item = (&str, Secret)> {
    sources.sources.iter().filter(|s| s.kind == Kind::Link).filter_map(|s| Some((s.id.as_str(), secrets::load(&s.id).ok()?)))
}

/// Ids are random, so a new source never gets the events or the link of an old one.
pub fn new_id(sources: &Sources) -> String {
    loop {
        let id = format!("c{:016x}", super::random());
        if sources.get(&id).is_none() {
            return id;
        }
    }
}

/// Take a source out of this computer: the link or the key first, so it is gone also when a later
/// step fails. Margin does not tell Google, because Google would end the access on the other
/// computers of the user too. The window has a link to the page where the user can do that.
pub fn remove(id: &str) -> Result<View, String> {
    if id == SYSTEM {
        return Err("Switch the calendars of this Mac off instead.".into());
    }
    let one = changing();
    let not_gone = if cfg!(windows) { concat!(app_name!(), " could not delete this from the Credential Manager. Try again.") } else { concat!(app_name!(), " could not delete this from the Keychain. Try again.") };
    secrets::forget(id).map_err(|_| not_gone)?;
    google::forget_access(id);
    sources::edit(|s| {
        s.sources.retain(|s| s.id != id);
        Ok(())
    })?;
    refresh::forget(id);
    super::suggest::forget_source(id);
    drop(one);
    Ok(view())
}

/// Sign in to Google. `again` is the id of the source to repair. It waits for the browser.
pub fn sign_in(again: Option<&str>, open: impl FnOnce(&str)) -> Result<View, String> {
    if !sources::load().on {
        return Err("Switch on Start notes from my calendar first.".into());
    }
    let client = google::client().ok_or(concat!("This version of ", app_name!(), " cannot sign in to Google. Add a calendar link instead."))?;
    match google::sign_in_of_the_app(&client, again, open) {
        // Cancel is not an error.
        Ok(()) | Err(google::Refusal::Cancelled) => Ok(view()),
        Err(why) => Err(why.text()),
    }
}

/// Reset: the links, the keys, the events and the settings. The answer is what the user must do
/// when the Keychain keeps an entry.
pub fn reset() -> Option<&'static str> {
    google::cancel();
    let _one = changing();
    ROUND.fetch_add(1, Ordering::SeqCst);
    let ids: Vec<String> = sources::load().sources.into_iter().map(|s| s.id).collect();
    let kept = secrets::forget_all().is_err();
    // The file goes first. An answer that comes now finds no source and is not saved.
    sources::delete_file();
    refresh::forget_all();
    super::suggest::forget_all();
    ids.iter().for_each(|id| google::forget_access(id));
    if kept {
        tracing::error!("Reset could not delete a calendar entry from the store of the system");
    }
    kept.then_some(if cfg!(windows) {
        "Your calendar links are still in the Credential Manager, because Windows did not delete them. Open it, look for com.akashmishra.margin.calendar, and delete what is there."
    } else {
        "Your calendar links are still in the Keychain, because macOS did not delete them. Open Keychain Access, look for com.akashmishra.margin.calendar, and delete what is there."
    })
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
