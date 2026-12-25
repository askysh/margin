//! Suggest recording when a call starts, and keep a silent call recording alive
//! (DECISIONS.md D119). The rules are here, the same for both systems. Only the reading of
//! the system differs: micwatch.rs on Windows and micwatch_mac.rs on macOS say which call
//! programs and browsers have a microphone open now.
//!
//! A list of open programs does not say that a call runs. Zoom and Teams stay open all day,
//! and a call in a browser has no program of its own. An open microphone says it.
//!
//! One thread of Margin does all of it. It asks the system every few seconds and registers
//! no callback. It reads names and states. It opens no audio stream, so it gets no sound.
//!
//! The same answer keeps a silent call recording alive. Core keeps one only when it was told
//! that the recording is a call and that a call app is open, and Margin records a call
//! without the first of those (`auto_call_intent` is off). So Margin resets core's silence
//! timers itself.

use crate::{corecfg, events, prefs, recorder::recorder, recorder::Kind};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[cfg(windows)]
use crate::micwatch as system;
#[cfg(target_os = "macos")]
use crate::micwatch_mac as system;

/// How often the thread looks.
const SCAN: Duration = Duration::from_secs(5);
/// A microphone that is open for one look only is a test sound or a page that checks it.
const LOOKS_BEFORE_ASK: u32 = 2;
/// A call is over when its program had no open microphone for this long. A program can close
/// the microphone and open it again: when the person changes the device, and in some
/// programs when the person mutes. While Margin records the call, sound on the call side
/// also says that the call goes on.
const CALL_OVER: Duration = Duration::from_secs(2 * 60);
/// How often a silent call recording gets its silence timers reset. The shortest limit
/// in Settings is 5 minutes.
const KEEP_EVERY: Duration = Duration::from_secs(60);
/// The longest silence that Margin keeps a call recording through. A browser tab or a call
/// window that stays open after the call holds the microphone, and nobody in a call is
/// silent for an hour. After this, core's own limit counts again.
const KEEP_SILENT_AT_MOST: Duration = Duration::from_secs(60 * 60);

/// A program that Margin asks about.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum User {
    App(String),
    Browser,
}

impl User {
    pub fn name(&self) -> &str {
        match self {
            User::App(name) => name,
            User::Browser => "browser",
        }
    }
}

/// What one look at the system finds.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// How much the look read: the active microphones on Windows, the processes that use
    /// sound on macOS. Only the developer CLI shows it.
    pub read: usize,
    /// The programs that Margin asks about, each one time.
    pub users: Vec<User>,
}

/// When a call recording last had sound. The recorder tells it the size and the level of the
/// two sides, one time each second.
pub struct Sound {
    /// Core's limit for silence, as a level from 0 to 100.
    limit: u32,
    sizes: [Option<u64>; 2],
    any: Instant,
    call: Option<Instant>,
}

impl Sound {
    pub fn new(start: Instant, limit: u32) -> Sound {
        Sound { limit, sizes: [None; 2], any: start, call: None }
    }

    /// `sides`: the microphone, then the call side. A side that is lost (D117) keeps its last
    /// second in the file. That second is not new sound, or a loud one would keep the recording
    /// for ever. So only a file that grew counts.
    pub fn listen(&mut self, at: Instant, sides: [(Option<u64>, Option<u32>); 2]) {
        for (side, (size, level)) in sides.into_iter().enumerate() {
            let grew = size > self.sizes[side];
            self.sizes[side] = size;
            if grew && level.is_some_and(|level| level > self.limit) {
                self.any = at;
                if side == 1 {
                    self.call = Some(at);
                }
            }
        }
    }

    /// For how long neither side had sound, and whether the call side had some in the last
    /// `within`.
    pub fn now(&self, at: Instant, within: Duration) -> (Duration, bool) {
        (at.duration_since(self.any), self.call.is_some_and(|call| at.duration_since(call) <= within))
    }
}

/// What Margin does at the moment of a look.
#[derive(Debug, Clone, Copy)]
struct Moment {
    at: Instant,
    recording: Option<Kind>,
    /// For how long the recording had no sound on either side.
    quiet_for: Duration,
    /// The call side had sound since the last look.
    call_sound: bool,
}

/// What to do after a look.
#[derive(Debug, Default, PartialEq, Eq)]
struct Decision {
    /// Reset core's silence timers.
    keep: bool,
    /// The program to ask about, one time for each call.
    ask: Option<User>,
}

/// Which calls Margin saw, so that it asks one time for each.
#[derive(Default)]
struct Watcher {
    heard: HashMap<User, Heard>,
    /// When the silence timers were last reset.
    kept: Option<Instant>,
}

struct Heard {
    looks: u32,
    last: Instant,
    asked: bool,
}

impl Watcher {
    /// One look: `users` have a microphone open now. A call that goes on while Margin
    /// records needs no question, also after Stop.
    fn look(&mut self, now: Moment, users: &[User]) -> Decision {
        let Moment { at, recording, quiet_for, call_sound } = now;
        let call = recording == Some(Kind::Call);
        if !call {
            self.kept = None;
        }
        self.heard.retain(|_, heard| at.duration_since(heard.last) < CALL_OVER);
        for (user, heard) in &mut self.heard {
            if !users.contains(user) {
                heard.looks = 0;
            }
            if call && call_sound {
                heard.last = at;
            }
        }
        for user in users {
            let heard = self.heard.entry(user.clone()).or_insert(Heard { looks: 0, last: at, asked: false });
            heard.looks = heard.looks.saturating_add(1);
            heard.last = at;
            heard.asked |= recording.is_some();
        }
        let keep = call
            && !self.heard.is_empty()
            && quiet_for < KEEP_SILENT_AT_MOST
            && self.kept.is_none_or(|kept| at.duration_since(kept) >= KEEP_EVERY);
        if keep {
            self.kept = Some(at);
        }
        Decision { keep, ask: self.question(users) }
    }

    /// A call that Margin asked about, or recorded, goes on.
    fn in_call(&self) -> bool {
        self.heard.values().any(|heard| heard.asked)
    }

    /// The program to ask about, when there is one.
    fn question(&mut self, users: &[User]) -> Option<User> {
        let due = |user: &&User| self.heard.get(*user).is_some_and(|h| !h.asked && h.looks >= LOOKS_BEFORE_ASK);
        // A call program says more than a browser does.
        let pick = users.iter().filter(due).min_by_key(|user| matches!(user, User::Browser))?.clone();
        // One question for all that use a microphone now.
        for user in users {
            if let Some(heard) = self.heard.get_mut(user) {
                heard.asked = true;
            }
        }
        Some(pick)
    }
}

/// Watch the microphones for as long as Margin runs.
pub fn spawn() {
    #[cfg(any(windows, target_os = "macos"))]
    std::thread::Builder::new().name("margin-call-detect".into()).spawn(watch).expect("spawn call detector");
}

#[cfg(any(windows, target_os = "macos"))]
fn watch() {
    let mut watcher = Watcher::default();
    let mut reader = system::Reader::default();
    let mut looked = Instant::now();
    let mut asked = false;
    loop {
        std::thread::sleep(SCAN);
        let recording = recorder().kind();
        let cfg = corecfg::load();
        // Settings → Recording → "Suggest recording when a call starts".
        let suggest = cfg.call_detection.enabled && prefs::load().onboarding_complete;
        if !suggest && recording != Some(Kind::Call) {
            watcher = Watcher::default();
            if std::mem::take(&mut asked) {
                events::emit("call-detected", None::<String>);
            }
            continue;
        }
        let users = match users_now(&cfg.call_detection.apps, &mut reader) {
            Ok(users) => users,
            Err(error) => {
                tracing::debug!(%error, "the system gave no list of the programs with a microphone");
                continue;
            }
        };
        let at = Instant::now();
        let (quiet_for, call_sound) = recorder().sound(at.duration_since(looked));
        looked = at;
        let decision = watcher.look(Moment { at, recording, quiet_for, call_sound }, &users);
        if decision.keep {
            if let Err(error) = minutes_core::capture::write_extend_sentinel() {
                tracing::warn!(%error, "could not keep the silent call recording alive");
                watcher.kept = None;
            }
        }
        // The banner ends with its call.
        if asked && !watcher.in_call() {
            asked = false;
            events::emit("call-detected", None::<String>);
        }
        if let Some(user) = decision.ask.filter(|_| suggest) {
            tracing::info!(program = user.name(), "a program started to use the microphone");
            // One question for one meeting. The calendar knows its title and its folder.
            if crate::calendar_watch::offers_now() {
                tracing::info!("the calendar offers this meeting, so the call suggestion stays quiet");
                continue;
            }
            // A Start can come while the calendars are read.
            if recorder().is_recording() {
                continue;
            }
            asked = true;
            announce(&user);
        }
    }
}

/// The programs with an open microphone now.
#[cfg(any(windows, target_os = "macos"))]
fn users_now(more: &[String], reader: &mut system::Reader) -> Result<Vec<User>, String> {
    // Debug builds only: a file stands for the system, one program on each line, so the
    // end-to-end pass needs no open microphone. A file that is not there lists nothing.
    if let Some(file) = std::env::var_os("MARGIN_SIMULATE_CALLS").filter(|_| cfg!(debug_assertions)) {
        let listed = std::fs::read_to_string(file).unwrap_or_default();
        let mut users = Vec::new();
        for user in listed.lines().filter_map(|line| system::simulated(line.trim(), more)) {
            if !users.contains(&user) {
                users.push(user);
            }
        }
        return Ok(users);
    }
    system::look(more, reader).map(|found| found.users)
}

/// The banner in the window, and the notification with its Record button.
#[cfg(any(windows, target_os = "macos"))]
fn announce(user: &User) {
    let (title, body) = match user {
        User::App(name) => {
            events::emit("call-detected", Some(name));
            (format!("{name} looks active"), concat!("Record this call in ", app_name!(), "?"))
        }
        // A browser also opens the microphone for pages that are no call.
        User::Browser => {
            events::emit("browser-mic", ());
            ("Your browser is using the microphone".to_string(), concat!("Record it in ", app_name!(), "?"))
        }
    };
    // Shown only when the window isn't in front, where the banner is.
    events::notify(events::Notice {
        title,
        body: body.into(),
        meeting: None,
        call_app: Some(user.name().into()),
        job: None,
        calendar: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> User {
        User::App(name.into())
    }

    /// The looks at a fake list of programs, `after` seconds from the start.
    struct Call {
        watcher: Watcher,
        start: Instant,
    }

    impl Call {
        fn new() -> Call {
            Call { watcher: Watcher::default(), start: Instant::now() }
        }

        fn at(&mut self, after: u64, recording: Option<Kind>, users: &[User], quiet: u64, call_sound: bool) -> Decision {
            let at = self.start + Duration::from_secs(after);
            self.watcher.look(Moment { at, recording, quiet_for: Duration::from_secs(quiet), call_sound }, users)
        }

        /// A look with no recording: what Margin asks about.
        fn look(&mut self, after: u64, users: &[User]) -> Option<User> {
            self.at(after, None, users, 0, false).ask
        }

        /// A look during a silent call recording.
        fn silent(&mut self, after: u64, users: &[User]) -> Decision {
            self.at(after, Some(Kind::Call), users, after, false)
        }
    }

    const OVER: u64 = CALL_OVER.as_secs();

    #[test]
    fn it_asks_on_the_second_look_and_one_time_for_each_call() {
        let zoom = [app("Zoom")];
        let mut call = Call::new();
        assert_eq!(call.look(0, &zoom), None);
        assert_eq!(call.look(5, &zoom), Some(app("Zoom")));
        assert_eq!(call.look(10, &zoom), None);
        // A short gap is the same call.
        assert_eq!(call.look(15, &[]), None);
        assert_eq!(call.look(20, &zoom), None);
        assert_eq!(call.look(25, &zoom), None);
        // A long gap ends it.
        assert_eq!(call.look(30 + OVER, &zoom), None);
        assert_eq!(call.look(35 + OVER, &zoom), Some(app("Zoom")));
    }

    #[test]
    fn one_look_is_not_a_call() {
        let zoom = [app("Zoom")];
        let mut call = Call::new();
        assert_eq!(call.look(0, &zoom), None);
        assert_eq!(call.look(5, &[]), None);
        assert_eq!(call.look(10, &zoom), None);
        assert_eq!(call.look(15, &zoom), Some(app("Zoom")));
    }

    #[test]
    fn a_program_that_closes_the_microphone_on_mute_is_not_asked_about_again() {
        let zoom = [app("Zoom")];
        let mut call = Call::new();
        call.look(0, &zoom);
        assert_eq!(call.look(5, &zoom), Some(app("Zoom")));
        // Muted for a minute and a half, then unmuted.
        assert_eq!(call.look(50, &[]), None);
        assert_eq!(call.look(100, &zoom), None);
        assert_eq!(call.look(105, &zoom), None);
    }

    #[test]
    fn a_call_that_margin_records_gets_no_question_after_stop() {
        let zoom = [app("Zoom")];
        let mut call = Call::new();
        assert_eq!(call.at(0, Some(Kind::InPerson), &zoom, 0, false).ask, None);
        assert_eq!(call.at(5, Some(Kind::Call), &zoom, 0, false).ask, None);
        assert_eq!(call.look(10, &zoom), None);
        assert_eq!(call.look(15, &zoom), None);
    }

    #[test]
    fn sound_on_the_call_side_keeps_a_recorded_call_on() {
        let zoom = [app("Zoom")];
        let mut call = Call::new();
        call.at(0, Some(Kind::Call), &zoom, 0, true);
        // The person mutes and only listens for ten minutes, and the program closes the
        // microphone.
        for after in (5..=600).step_by(5) {
            call.at(after, Some(Kind::Call), &[], 0, true);
        }
        // Stop, and the person unmutes. It is the same call.
        assert_eq!(call.look(605, &zoom), None);
        assert_eq!(call.look(610, &zoom), None);
    }

    #[test]
    fn a_call_program_comes_before_a_browser_and_one_question_covers_both() {
        let both = [User::Browser, app("Zoom")];
        let mut call = Call::new();
        assert_eq!(call.look(0, &both), None);
        assert_eq!(call.look(5, &both), Some(app("Zoom")));
        assert_eq!(call.look(10, &both), None);
        assert_eq!(call.look(15, &[User::Browser]), None);
    }

    #[test]
    fn a_silent_call_recording_is_kept_once_a_minute_while_a_program_has_the_microphone() {
        let zoom = [app("Zoom")];
        let mut call = Call::new();
        assert!(call.silent(0, &zoom).keep);
        assert!(!call.silent(5, &zoom).keep);
        assert!(!call.silent(55, &zoom).keep);
        assert!(call.silent(60, &zoom).keep);
        assert!(call.silent(120, &[User::Browser]).keep);
    }

    #[test]
    fn a_side_that_is_lost_gives_no_new_sound() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let within = Duration::from_secs(5);
        let mut sound = Sound::new(start, 3);
        sound.listen(at(1), [(Some(100), Some(0)), (Some(100), Some(40))]);
        assert_eq!(sound.now(at(1), within), (Duration::ZERO, true));
        // The call output is lost. Its file ends with a loud second.
        for second in 2..=600 {
            sound.listen(at(second), [(Some(100 * second), Some(2)), (Some(100), Some(40))]);
        }
        assert_eq!(sound.now(at(600), within), (Duration::from_secs(599), false));
        // The person speaks, and later the call output comes back.
        sound.listen(at(601), [(Some(70_000), Some(30)), (Some(100), Some(40))]);
        assert_eq!(sound.now(at(601), within), (Duration::ZERO, false));
        sound.listen(at(602), [(Some(70_000), Some(30)), (Some(200), Some(40))]);
        assert_eq!(sound.now(at(602), within), (Duration::ZERO, true));
    }

    #[test]
    fn a_question_ends_with_its_call() {
        let zoom = [app("Zoom")];
        let mut call = Call::new();
        call.look(0, &zoom);
        assert!(!call.watcher.in_call(), "one look is not a call");
        call.look(5, &zoom);
        assert!(call.watcher.in_call());
        call.look(60, &[]);
        assert!(call.watcher.in_call(), "a short gap");
        call.look(5 + OVER, &[]);
        assert!(!call.watcher.in_call());
    }

    #[test]
    fn only_a_call_recording_is_kept() {
        let zoom = [app("Zoom")];
        let mut call = Call::new();
        assert!(!call.at(0, None, &zoom, 0, false).keep);
        assert!(!call.at(60, Some(Kind::InPerson), &zoom, 60, false).keep);
        assert!(!call.silent(1000, &[]).keep, "no program has the microphone");
    }

    #[test]
    fn a_recording_stops_being_kept_when_the_call_is_over() {
        let zoom = [app("Zoom")];
        let mut call = Call::new();
        assert!(call.silent(0, &zoom).keep);
        // The microphone was closed a moment ago.
        assert!(call.silent(60, &[]).keep);
        assert!(!call.silent(OVER, &[]).keep);
    }

    #[test]
    fn a_tab_that_holds_the_microphone_does_not_keep_a_silent_recording_for_ever() {
        let browser = [User::Browser];
        let hour = KEEP_SILENT_AT_MOST.as_secs();
        let mut call = Call::new();
        assert!(call.silent(hour - 60, &browser).keep);
        assert!(!call.silent(hour, &browser).keep);
        assert!(!call.silent(hour + 600, &browser).keep);
        // Sound again: the recording is kept again.
        assert!(call.at(hour + 660, Some(Kind::Call), &browser, 0, false).keep);
    }
}
