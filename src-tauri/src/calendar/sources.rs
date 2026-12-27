//! `calendars.json`: the sources that the person added, their calendars, and where the meetings
//! of each calendar go (D118). It never holds a link or a key. Those are in `secrets.rs`.

use super::CalendarId;
use crate::paths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

/// The id of the one source that is the calendars of this Mac.
pub const SYSTEM: &str = "system";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// The calendars of this Mac, through EventKit.
    System,
    /// A private calendar link.
    Link,
    /// A Google account that signed in. Its label is the address of the account.
    Google,
}

/// "Put meetings in", for one calendar.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Choice {
    /// By who is invited: the rules of the folders (D107).
    #[default]
    Invites,
    /// Never in a folder.
    None,
    Folder(String),
}

impl From<String> for Choice {
    /// Text that means nothing is "No folder": a doubt never opens a folder.
    fn from(text: String) -> Self {
        match text.split_once(':') {
            Some(("folder", id)) if !id.is_empty() => Choice::Folder(id.into()),
            _ if text == "invites" => Choice::Invites,
            _ => Choice::None,
        }
    }
}

impl From<Choice> for String {
    fn from(choice: Choice) -> String {
        match choice {
            Choice::Invites => "invites".into(),
            Choice::None => "none".into(),
            Choice::Folder(id) => format!("folder:{id}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Calendar {
    pub id: String,
    pub name: String,
    pub on: bool,
    #[serde(default)]
    pub folder: Choice,
    /// When the provider first left this calendar out of its list, in seconds since 1970. A
    /// short list can come from an account that still syncs, so the choices stay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub kind: Kind,
    /// "Google", "Outlook" and so on.
    pub provider: String,
    pub label: String,
    pub on: bool,
    #[serde(default)]
    pub calendars: Vec<Calendar>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sources {
    /// "Start notes from my calendar". While it is off, Margin asks no provider for anything.
    pub on: bool,
    pub sources: Vec<Source>,
}

impl Sources {
    pub fn get(&self, id: &str) -> Option<&Source> {
        self.sources.iter().find(|s| s.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Result<&mut Source, String> {
        self.sources.iter_mut().find(|s| s.id == id).ok_or_else(|| "That calendar is gone.".to_string())
    }

    fn calendar(&self, id: &CalendarId) -> Option<&Calendar> {
        self.get(&id.source)?.calendars.iter().find(|c| c.id == id.calendar)
    }

    /// Where the meetings of a calendar go. A calendar that Margin has not listed yet has no
    /// choice, so the invited people decide.
    pub fn choice(&self, id: &CalendarId) -> Choice {
        self.calendar(id).map(|c| c.folder.clone()).unwrap_or_default()
    }

    /// The person wants the events of this calendar.
    pub fn shows(&self, id: &CalendarId) -> bool {
        self.on && self.get(&id.source).is_some_and(|s| s.on) && self.calendar(id).is_none_or(|c| c.on)
    }

    pub fn system_on(&self) -> bool {
        self.on && self.get(SYSTEM).is_some_and(|s| s.on)
    }

    /// Some calendar decides the folder itself.
    pub fn any_choice(&self) -> bool {
        self.sources.iter().flat_map(|s| &s.calendars).any(|c| c.folder != Choice::Invites)
    }
}

impl Source {
    pub fn system() -> Source {
        Source { id: SYSTEM.into(), kind: Kind::System, provider: "macOS".into(), label: "Calendars on this Mac".into(), on: true, calendars: vec![] }
    }

    /// The calendars that the provider has now.
    pub fn listed(&self) -> impl Iterator<Item = &Calendar> {
        self.calendars.iter().filter(|c| c.gone.is_none())
    }

    /// Take the list that the provider gives now. A tick and a folder stay with their calendar,
    /// also when it is missing from this list.
    pub fn update_calendars(&mut self, now: Vec<Calendar>) -> bool {
        let at = super::refresh::now();
        let missing: Vec<Calendar> = self.calendars.iter().filter(|old| !now.iter().any(|c| c.id == old.id)).map(|old| Calendar { gone: old.gone.or(Some(at)), ..old.clone() }).collect();
        let listed = now.into_iter().map(|new| match self.calendars.iter().find(|c| c.id == new.id) {
            Some(old) => Calendar { name: new.name, gone: None, ..old.clone() },
            None => new,
        });
        let merged: Vec<Calendar> = listed.chain(missing).collect();
        let changed = merged != self.calendars;
        self.calendars = merged;
        changed
    }
}

fn path() -> PathBuf {
    paths::app_root().join("calendars.json")
}

pub fn load() -> Sources {
    match std::fs::read(path()) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            tracing::error!("calendars.json is not readable; the calendar is off");
            let _ = std::fs::copy(path(), path().with_extension("json.unreadable"));
            Sources::default()
        }),
        // Before D118 there was one switch, in the config of core, for the calendars of the Mac.
        Err(_) => from_before(crate::corecfg::exists() && crate::corecfg::load().calendar.enabled),
    }
}

fn from_before(on: bool) -> Sources {
    let on = on && cfg!(target_os = "macos");
    Sources { on, sources: if on { vec![Source::system()] } else { vec![] } }
}

/// Load, change and save as one step.
pub fn edit<T>(change: impl FnOnce(&mut Sources) -> Result<T, String>) -> Result<T, String> {
    static EDIT: Mutex<()> = Mutex::new(());
    let _one = (EDIT.lock().unwrap_or_else(|e| e.into_inner()), crate::locks::wait("calendars"));
    let mut sources = load();
    let before = sources.clone();
    let out = change(&mut sources)?;
    if sources != before || !path().exists() {
        let json = serde_json::to_vec_pretty(&sources).map_err(|e| e.to_string())?;
        crate::fsutil::write_atomic(&path(), &json, Some(0o600)).map_err(|e| format!("Couldn't save your calendars: {e}"))?;
    }
    Ok(out)
}

/// Reset.
pub fn delete_file() {
    let _ = std::fs::remove_file(path());
    let _ = std::fs::remove_file(path().with_extension("json.unreadable"));
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn calendar(id: &str, folder: Choice) -> Calendar {
        Calendar { id: id.into(), name: id.into(), on: true, folder, gone: None }
    }

    impl Sources {
        pub fn with(id: &str, calendars: Vec<Calendar>) -> Sources {
            Sources { on: true, sources: vec![Source { id: id.into(), kind: Kind::Link, provider: "Google".into(), label: "L".into(), on: true, calendars }] }
        }
    }

    #[test]
    fn a_choice_in_the_file_that_means_nothing_opens_no_folder() {
        let read = |text: &str| serde_json::from_str::<Choice>(&format!("\"{text}\"")).unwrap();
        assert_eq!((read("invites"), read("none"), read("folder:f1")), (Choice::Invites, Choice::None, Choice::Folder("f1".into())));
        assert_eq!((read("folder:"), read("f1"), read("")), (Choice::None, Choice::None, Choice::None));
        assert_eq!(serde_json::to_string(&Choice::Folder("f1".into())).unwrap(), "\"folder:f1\"");
    }

    #[test]
    fn a_calendar_shows_when_the_switch_its_source_and_its_tick_are_on() {
        let id = |c: &str| CalendarId { source: "s".into(), calendar: c.into() };
        let mut s = Sources::with("s", vec![calendar("a", Choice::Invites), Calendar { on: false, ..calendar("b", Choice::Invites) }]);
        assert!(s.shows(&id("a")) && s.shows(&id("new")) && !s.shows(&id("b")));
        assert!(!s.shows(&CalendarId { source: "removed".into(), calendar: "a".into() }));
        s.sources[0].on = false;
        assert!(!s.shows(&id("a")));
        s.sources[0].on = true;
        s.on = false;
        assert!(!s.shows(&id("a")));
    }

    #[test]
    fn a_new_list_of_calendars_keeps_the_choices() {
        let mut source = Sources::with("s", vec![Calendar { on: false, ..calendar("a", Choice::Folder("w".into())) }, calendar("old", Choice::None)]).sources.remove(0);
        let renamed = Calendar { name: "Renamed".into(), ..calendar("a", Choice::Invites) };
        assert!(source.update_calendars(vec![renamed.clone(), calendar("new", Choice::Invites)]));
        assert_eq!(source.calendars[0], Calendar { id: "a".into(), name: "Renamed".into(), on: false, folder: Choice::Folder("w".into()), gone: None });
        assert_eq!(source.listed().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["a", "new"]);
        assert!(source.calendars[2].gone.is_some() && source.calendars[2].folder == Choice::None, "a calendar that is missing keeps its choice");
        assert!(!source.update_calendars(vec![renamed, calendar("new", Choice::Invites)]));
    }

    #[test]
    fn the_old_switch_becomes_the_first_source() {
        assert_eq!(from_before(false), Sources::default());
        let on = from_before(true);
        assert_eq!((on.on, on.system_on()), (cfg!(target_os = "macos"), cfg!(target_os = "macos")));
    }
}
