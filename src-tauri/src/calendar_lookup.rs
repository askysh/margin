//! One calendar event for each recording, so that core takes the rolling pieces (D105).
//!
//! With the calendar on, core puts the title and the attendees of the calendar event into the
//! decode hints, and it refuses a piece whose hints are not those of the final pass. When each
//! of the two looks up the calendar, the answers can differ: the calendar can give
//! the attendees in another order, and an event can change during the meeting.
//!
//! So `Lookup` reads the calendar once, when the rolling thread needs the first hints, and
//! chooses one event. The pieces get the hints of that event, and the job gets the event itself
//! (`rolling::Finished::event`). Core's final pass then does no lookup, also not in a retry or
//! after a restart.
//!
//! Core has no public way to make the hints from an event. Its public function looks up the
//! calendar and makes the hints from the answer. `replay` gives it the answer: the event goes to
//! a file, and the `calendar-events` helper that Margin builds prints it
//! (`calendar/calendar-replay.swift`). So the hints come from core's own code. Any failure
//! there gives the hints of no event, and then the job gets `no_event`, so the two still agree.
//!
//! With the model Fast, the title chooses the event and is not in the hints (`hinttitle.rs`).

use chrono::{DateTime, Duration, Local};
use minutes_core::calendar::{self, CalendarEvent};
use minutes_core::config::Config;
use minutes_core::transcribe::DecodeHints;
use minutes_core::transcript_checkpoint as checkpoint;
use std::cell::OnceCell;
use std::path::{Path, PathBuf};

/// The calendar as one recording saw it.
#[derive(Default)]
pub struct Lookup {
    events: OnceCell<Vec<CalendarEvent>>,
}

impl Lookup {
    /// The decode hints for a job with this title and start time, and the event that they come
    /// from. The job must get this event. It may run the helper, so call it on the rolling
    /// thread only.
    pub fn hints(&self, title: Option<&str>, recorded_at: DateTime<Local>, cfg: &Config) -> (DecodeHints, CalendarEvent) {
        let hinted = crate::hinttitle::for_hints(title, cfg);
        let without = checkpoint::decode_hints_for_queued_meeting(hinted, None, cfg);
        if !cfg!(target_os = "macos") || !cfg.calendar.enabled {
            return (without, no_event());
        }
        // The hints that show that core took no event, for this title.
        let not_chosen = checkpoint::decode_hints_for_queued_meeting(title, None, cfg);
        let events = self.events.get_or_init(|| look_up(recorded_at));
        // The closest event comes first. Core takes that one for a recording with no title.
        // With a title, core takes the closest event that shares a word with it, and uses no
        // other event. So an event that adds nothing to the hints is not the one.
        let candidates = if title.is_none() { &events[..events.len().min(1)] } else { &events[..] };
        for event in candidates {
            // Twice, because a helper that ran longer than 3 s also gives the hints of no event.
            let hints_for = |title, none: &DecodeHints| (0..2).map(|_| replay(event, title, recorded_at, cfg)).find(|hints| hints != none);
            let Some(hints) = hints_for(title, &not_chosen) else { continue };
            if hinted == title {
                return (hints, event.clone());
            }
            return match hints_for(hinted, &without) {
                Some(hints) => (hints, event.clone()),
                None => (without, no_event()),
            };
        }
        (without, no_event())
    }
}

/// What the job gets when the hints come from no event. With `None`, core would look up the
/// calendar again. An event with no title and no attendees adds nothing to the meeting.
pub fn no_event() -> CalendarEvent {
    given("", "", 0, Vec::new())
}

/// An event with the fields that core uses for a job: the job record keeps no call link and no
/// calendar name.
fn given(title: &str, start: &str, minutes_until: i64, attendees: Vec<String>) -> CalendarEvent {
    CalendarEvent { title: title.into(), start: start.into(), minutes_until, attendees, url: None, calendar: None, end: None, location: None, uid: None }
}

/// The events within 2 hours of the start, the closest first.
fn look_up(recorded_at: DateTime<Local>) -> Vec<CalendarEvent> {
    let mut events = calendar::events_overlapping(recorded_at);
    if events.is_empty() {
        // Core answers "no event" also when the helper ran longer than 3 s. Ask once more,
        // because the answer holds for the whole meeting.
        events = calendar::events_overlapping(recorded_at);
    }
    tracing::info!(events = events.len(), "calendar read for this recording");
    events.into_iter().map(|e| given(&e.title, &e.start, e.minutes_until, e.attendees)).collect()
}

/// The hints that core makes when its lookup finds only `event`.
fn replay(event: &CalendarEvent, title: Option<&str>, recorded_at: DateTime<Local>, cfg: &Config) -> DecodeHints {
    // A time that no recording has, so a job that the worker processes now never gets this
    // event. It is far from now too: core sends no time for a recording that just started.
    let key = recorded_at - Duration::days(50 * 365);
    let _file = ReplayFile::write(&crate::paths::state_dir(), key, event)
        .map_err(|error| tracing::warn!(%error, "could not give the calendar event to core"))
        .ok();
    checkpoint::decode_hints_for_queued_meeting_at(title, None, key, cfg)
}

/// The file that the helper prints. It holds names, so it goes as soon as core has the hints.
struct ReplayFile {
    dir: PathBuf,
}

impl ReplayFile {
    fn write(state: &Path, key: DateTime<Local>, event: &CalendarEvent) -> std::io::Result<Self> {
        let file = Self { dir: state.join("calendar-replay") };
        std::fs::create_dir_all(&file.dir)?;
        let mut event = event.clone();
        if event.attendees.is_empty() {
            // `calendar.require_attendees_or_url` drops an event with no people and no link.
            // `look_up` applied that rule already, when the event still had its link. Core
            // makes no hint from a blank name.
            event.attendees.push(" ".into());
        }
        let line = serde_json::to_string(&event)? + "\n";
        crate::fsutil::write_atomic(&file.dir.join(format!("{}.jsonl", key.timestamp())), line.as_bytes(), Some(0o600))?;
        Ok(file)
    }
}

impl Drop for ReplayFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Core finds the helper beside the running binary. So each test makes a folder with a link to
/// this test binary and a fake helper beside it, and runs `child` from there: one process for
/// the pieces and one for the final pass, as in the app. The hints are always core's own.
///
/// The real calendar is never read. The fake answers each lookup. It starts the helper that
/// Margin ships only to print an event from Margin's file, in a sandbox that reaches no system
/// service. `pgrep` and `osascript` are fakes too, because core asks Calendar.app when a
/// helper fails.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    const FAKE: &str = r#"#!/bin/sh
dir=${0%/*}
echo "$*" >> "$dir/calls"
if [ -n "$3" ] && [ -f "$MINUTES_HOME/calendar-replay/$3.jsonl" ]; then
  exec /usr/bin/sandbox-exec -p '(version 1)(allow default)(deny mach-lookup)' "$dir/shipped-helper" "$@"
fi
[ -f "$dir/job-event" ] && exec cat "$dir/job-event"
n=$(cat "$dir/count" 2>/dev/null || echo 0)
echo $((n + 1)) > "$dir/count"
[ -f "$dir/slow-$n" ] && sleep 4
[ -f "$dir/answer-$n" ] || n=last
cat "$dir/answer-$n"
"#;

    struct Sandbox {
        dir: PathBuf,
        at: DateTime<Local>,
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn event(title: &str, minutes_until: i64, attendees: &[&str]) -> String {
        serde_json::json!({
            "title": title, "start": "2026-01-02 09:30", "minutes_until": minutes_until, "attendees": attendees,
            "calendar": "Work", "end": "2026-01-02 10:00", "uid": title,
        })
        .to_string()
    }

    impl Sandbox {
        /// `answers[n]` is what the calendar answers to lookup `n`. The last one repeats.
        fn new(name: &str, calendar: bool, answers: &[&[String]]) -> Self {
            let dir = std::env::temp_dir().join(format!("margin-calendar-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("margin/state")).unwrap();
            let script = |file: &str, text: &str| {
                std::fs::write(dir.join(file), text).unwrap();
                std::fs::set_permissions(dir.join(file), std::fs::Permissions::from_mode(0o755)).unwrap();
            };
            script("calendar-events", FAKE);
            script("pgrep", "#!/bin/sh\nexit 1\n");
            script("osascript", "#!/bin/sh\nexit 1\n");
            for (n, events) in answers.iter().enumerate() {
                std::fs::write(dir.join(format!("answer-{n}")), events.join("\n")).unwrap();
            }
            std::fs::write(dir.join("answer-last"), answers.last().unwrap().join("\n")).unwrap();
            let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("binaries/calendar-events-{}-apple-darwin", std::env::consts::ARCH));
            assert!(shipped.is_file(), "build.rs did not make {}", shipped.display());
            std::os::unix::fs::symlink(shipped, dir.join("shipped-helper")).unwrap();
            std::os::unix::fs::symlink(std::env::current_exe().unwrap(), dir.join("margin-test")).unwrap();
            let sandbox = Self { dir, at: Local.with_ymd_and_hms(2026, 1, 2, 9, 30, 15).unwrap() };
            sandbox.run(if calendar { "calendar-on" } else { "calendar-off" }, None);
            sandbox
        }

        fn run(&self, what: &str, title: Option<&str>) -> String {
            let margin = self.dir.join("margin");
            let mut cmd = Command::new(self.dir.join("margin-test"));
            cmd.args(["--exact", "calendar_lookup::tests::child", "--ignored", "--nocapture"])
                .env("HOME", &self.dir)
                .env("MARGIN_HOME", &margin)
                .env("MINUTES_CONFIG_PATH", margin.join("config.toml"))
                .env("MINUTES_HOME", margin.join("state"))
                .env("MINUTES_DATA_DIR", margin.join("state"))
                .env("PATH", format!("{}:/usr/bin:/bin", self.dir.display()))
                .env("CALENDAR_TEST_DO", what)
                .env("CALENDAR_TEST_AT", self.at.timestamp().to_string())
                .env_remove("CALENDAR_TEST_TITLE");
            if let Some(title) = title {
                cmd.env("CALENDAR_TEST_TITLE", title);
            }
            let out = cmd.output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
            text.lines().find_map(|l| l.split_once("RESULT ")).expect("a result").1.to_string()
        }

        /// The rolling thread: the hints of the pieces, and the event for the job.
        fn pieces(&self, title: Option<&str>) -> (String, CalendarEvent) {
            self.pieces_of("pieces", title)
        }

        fn pieces_of(&self, what: &str, title: Option<&str>) -> (String, CalendarEvent) {
            let result: serde_json::Value = serde_json::from_str(&self.run(what, title)).unwrap();
            assert!(!self.dir.join("margin/state/calendar-replay").exists(), "the file with the names is still there");
            (result["hints"].as_str().unwrap().to_string(), serde_json::from_value(result["event"].clone()).unwrap())
        }

        /// Core's hints for a job that has `event`. The function that makes them is private to
        /// core, and core's lookup uses the same one, so the calendar holds only this event.
        /// The end-to-end run (scripts/e2e/calendar-rolling.mjs) checks a real job.
        fn final_pass(&self, title: Option<&str>, event: &CalendarEvent) -> String {
            std::fs::write(self.dir.join("job-event"), serde_json::to_string(event).unwrap()).unwrap();
            let hints = self.run("final", title);
            std::fs::remove_file(self.dir.join("job-event")).unwrap();
            hints
        }

        /// The final pass of Margin 0.0.12: the job has no event, and core reads the calendar.
        fn final_pass_with_no_event(&self, title: Option<&str>) -> String {
            self.run("final", title)
        }

        /// How often the calendar was read.
        fn reads(&self) -> usize {
            std::fs::read_to_string(self.dir.join("count")).map_or(0, |n| n.trim().parse().unwrap())
        }
    }

    #[test]
    #[ignore = "the tests of this module run it, each in its own sandbox"]
    fn child() {
        let Ok(what) = std::env::var("CALENDAR_TEST_DO") else { return };
        let at = Local.timestamp_opt(std::env::var("CALENDAR_TEST_AT").unwrap().parse().unwrap(), 0).unwrap();
        let title = std::env::var("CALENDAR_TEST_TITLE").ok();
        let title = title.as_deref();
        let mut cfg = crate::corecfg::load();
        let result = match what.as_str() {
            "pieces" | "pieces-fast" => {
                if what == "pieces-fast" {
                    cfg.transcription.model = "base".into();
                }
                let lookup = Lookup::default();
                // The hints are made again when the settings change. The event stays.
                let (first, again) = (lookup.hints(title, at, &cfg), lookup.hints(title, at, &cfg));
                assert_eq!((&first.0, &first.1.attendees), (&again.0, &again.1.attendees));
                serde_json::json!({ "hints": format!("{:?}", first.0), "event": first.1 }).to_string()
            }
            "final" => format!("{:?}", checkpoint::decode_hints_for_queued_meeting_at(title, None, at, &cfg)),
            "replay-no-people" => format!("{:?}", replay(&given("Launch plan", "", 0, Vec::new()), None, at, &cfg)),
            _ => {
                cfg.identity.name = None;
                cfg.calendar.enabled = what == "calendar-on";
                cfg.calendar.require_attendees_or_url = true;
                crate::corecfg::save(&mut cfg).unwrap();
                "saved".into()
            }
        };
        println!("\nRESULT {result}");
    }

    /// Makes the pieces, changes the calendar and runs the final pass. Returns the hints and
    /// whether Margin 0.0.12 would have had other hints in the final pass.
    fn assert_accepted(name: &str, title: Option<&str>, answers: &[&[String]]) -> (String, bool) {
        let s = Sandbox::new(name, true, answers);
        let (pieces, event) = s.pieces(title);
        let refused_before = pieces != s.final_pass_with_no_event(title);
        assert_eq!(pieces, s.final_pass(title, &event), "{name}");
        (pieces, refused_before)
    }

    /// The refusal of December 2026: the calendar gives the attendees in another order each
    /// time. Core hashes the hints (`core_hashes_the_inputs_that_the_settings_key_covers`), so
    /// other hints mean that core refuses every piece.
    #[test]
    fn attendees_in_another_order_give_the_pieces_and_the_final_pass_the_same_hints() {
        let six = ["Maya Chen", "Daniel Okafor", "Sam Patel", "Lena Fischer", "Priya Raman", "Guest"];
        let mut shuffled = six;
        shuffled.reverse();
        let (hints, refused_before) = assert_accepted("order", None, &[&[event("Launch plan", 0, &six)], &[event("Launch plan", 0, &shuffled)]]);
        for word in six.iter().chain(&["Launch plan"]) {
            assert!(hints.contains(word), "{hints}");
        }
        assert!(refused_before);
    }

    /// Fast: the title still chooses the event, and only the event is in the hints. The job
    /// decodes with no title then, and its hints are the same.
    #[test]
    fn with_fast_the_title_chooses_the_event_and_is_not_a_hint() {
        let events = [event("Standup", 0, &["Sam Patel"]), event("Launch plan", 5, &["Maya Chen"])];
        let s = Sandbox::new("fast", true, &[&events]);
        let (hints, chosen) = s.pieces_of("pieces-fast", Some("Launch rehearsal"));
        assert_eq!(chosen.title, "Launch plan");
        assert!(hints.contains("Maya Chen") && !hints.contains("rehearsal"), "{hints}");
        assert_eq!(hints, s.final_pass(None, &chosen));
        let (hints, chosen) = s.pieces_of("pieces-fast", Some("Budget"));
        assert_eq!((chosen.title.as_str(), hints), ("", s.final_pass(None, &chosen)));
    }

    #[test]
    fn a_calendar_that_changes_during_the_meeting_does_not_change_the_hints() {
        let two = [event("Weekly sync", 0, &["Maya Chen", "Daniel Okafor"])];
        let three = [event("Weekly sync", 0, &["Sam Patel", "Maya Chen", "Daniel Okafor"])];
        let renamed = [event("Budget", 0, &["Maya Chen", "Daniel Okafor"])];

        let (hints, refused_before) = assert_accepted("attendee-added", None, &[&two, &three]);
        assert!(!hints.contains("Sam Patel") && refused_before, "{hints}");
        let (hints, refused_before) = assert_accepted("event-renamed", None, &[&two, &renamed]);
        assert!(hints.contains("Weekly sync") && refused_before, "{hints}");
        let (hints, refused_before) = assert_accepted("event-gone", None, &[&two, &[]]);
        assert!(hints.contains("Weekly sync") && refused_before, "{hints}");
        // A recording that started before its event was in the calendar.
        let (hints, refused_before) = assert_accepted("event-only-at-stop", None, &[&[], &[], &two]);
        assert!(!hints.contains("Weekly sync") && refused_before, "{hints}");
    }

    /// Core sorts two events at the same distance by title, so their order did not matter. Two
    /// copies of one event (two accounts) have the same title, and then the order of the
    /// calendar's answer decides which copy core takes. One attendee name is enough for that.
    #[test]
    fn two_events_in_another_order_give_the_same_hints() {
        let (before, after) = (event("Design review", -15, &["Maya Chen"]), event("Hiring", 15, &["Daniel Okafor"]));
        let (_, refused_before) = assert_accepted("back-to-back", None, &[&[before.clone(), after.clone()], &[after, before]]);
        assert!(!refused_before);
        let (work, home) = (event("One to one", 0, &["Maya Chen"]), event("One to one", 0, &["maya@example.com"]));
        let (_, refused_before) = assert_accepted("two-copies", None, &[&[work.clone(), home.clone()], &[home, work]]);
        assert!(refused_before);
    }

    /// `Lookup` chooses the event that core chooses. A later title never comes here: the job is
    /// queued with the title of the first piece (D96).
    #[test]
    fn a_title_chooses_the_event_that_core_chooses() {
        let events = [event("Design review", 0, &["Maya Chen"]), event("Hiring", 30, &["Daniel Okafor"])];
        for (title, name) in [(None, Some("Maya Chen")), (Some("Hiring plan"), Some("Daniel Okafor")), (Some("Lunch"), None)] {
            let (hints, differs_from_core) = assert_accepted("title", title, &[&events]);
            assert!(!differs_from_core, "{title:?}: {hints}");
            assert_eq!(["Maya Chen", "Daniel Okafor"].into_iter().find(|n| hints.contains(n)), name, "{hints}");
        }
    }

    /// An event can have a call link and no people. Margin gives core the event with no link.
    #[test]
    fn an_event_with_no_people_still_gives_its_title() {
        let s = Sandbox::new("no-people", true, &[&[]]);
        let hints = s.run("replay-no-people", None);
        assert!(hints.contains("priority_phrases: [], contextual_phrases: [\"Launch plan\"]"), "{hints}");
    }

    #[test]
    fn a_slow_calendar_is_asked_again() {
        let late = [event("Weekly sync", 0, &["Maya Chen"])];
        let s = Sandbox::new("slow", true, &[&late]);
        std::fs::write(s.dir.join("slow-0"), "").unwrap();
        let (hints, event) = s.pieces(None);
        assert!(hints.contains("Maya Chen"), "{hints}");
        assert_eq!((s.reads(), event.attendees), (2, vec!["Maya Chen".to_string()]));
    }

    #[test]
    fn with_the_calendar_off_nothing_is_read_and_the_job_says_no_event() {
        let s = Sandbox::new("off", false, &[&[event("Weekly sync", 0, &["Maya Chen"])]]);
        let (hints, event) = s.pieces(Some("Plan"));
        assert!(!s.dir.join("calls").exists(), "the helper ran");
        assert_eq!((event.title.as_str(), event.attendees.len()), ("", 0));
        assert_eq!(hints, s.final_pass(Some("Plan"), &event));
    }

    /// Core looks up the calendar only when the job has no event, and makes the hints of the
    /// job's event with the function that its lookup uses. The pinned source is the check.
    #[test]
    fn core_takes_the_event_of_the_job_and_does_no_lookup() {
        let source = crate::coresrc::core_source("pipeline.rs").split_whitespace().collect::<Vec<_>>().join(" ");
        let lookups = source.matches("context.calendar_event.clone().or_else(|| { select_calendar_event(").count();
        assert_eq!(lookups, 2, "core changed how a job's calendar event is used. Recheck Lookup::hints (D105).");
        assert!(source.contains("let mut decode_hints = queued_meeting_decode_hints_for_event( decode_title, context.pre_context.as_deref(), matched_event.as_ref(), config, vocabulary.as_ref(), );"));
    }
}
