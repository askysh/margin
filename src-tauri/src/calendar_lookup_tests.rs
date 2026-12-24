use super::*;
use minutes_core::transcript_checkpoint as checkpoint;
use chrono::TimeZone;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

/// Margin asks with `--margin events`, and gets `answer-<n>` for the n-th question. Core asks with
/// numbers, and gets the event of the job.
const FAKE: &str = r#"#!/bin/sh
dir=${0%/*}
echo "$*" >> "$dir/calls"
if [ "$1" != "--margin" ]; then
  [ -f "$dir/job-event" ] && exec cat "$dir/job-event"
  exit 0
fi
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

fn start() -> DateTime<Local> {
    Local.with_ymd_and_hms(2026, 1, 2, 9, 30, 15).unwrap()
}

fn event(title: &str, minutes_until: i64, people: &[&str]) -> String {
    let from = start().timestamp() - 15 + minutes_until * 60;
    let people: Vec<_> = people.iter().map(|p| if p.contains('@') { serde_json::json!({ "name": "", "email": p }) } else { serde_json::json!({ "name": p, "email": "" }) }).collect();
    serde_json::json!({ "uid": title, "title": title, "start": from as f64, "end": (from + 1800) as f64, "calendar": "Work", "free": false, "people": people }).to_string()
}

impl Sandbox {
    /// `answers[n]` is what the calendar answers to question `n`. The last one repeats.
    fn new(name: &str, calendar: bool, answers: &[&[String]]) -> Self {
        let dir = std::env::temp_dir().join(format!("margin-calendar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("margin/state")).unwrap();
        for (file, text) in [("calendar-events", FAKE), ("pgrep", "#!/bin/sh\nexit 1\n"), ("osascript", "#!/bin/sh\nexit 1\n")] {
            std::fs::write(dir.join(file), text).unwrap();
            std::fs::set_permissions(dir.join(file), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (n, events) in answers.iter().enumerate() {
            std::fs::write(dir.join(format!("answer-{n}")), events.join("\n")).unwrap();
        }
        std::fs::write(dir.join("answer-last"), answers.last().unwrap().join("\n")).unwrap();
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), dir.join("margin-test")).unwrap();
        let sandbox = Self { dir, at: start() };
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
        let result: serde_json::Value = serde_json::from_str(&self.run("pieces", title)).unwrap();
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

    /// How often the calendar was read.
    fn reads(&self) -> usize {
        std::fs::read_to_string(self.dir.join("count")).map_or(0, |n| n.trim().parse().unwrap())
    }
}

/// Core's own function, with a calendar that holds what the fake helper prints.
fn hints_of_core(title: Option<&str>, at: DateTime<Local>, cfg: &mut Config) -> DecodeHints {
    cfg.calendar.enabled = true;
    cfg.calendar.require_attendees_or_url = false;
    crate::corecfg::save(cfg).unwrap();
    checkpoint::decode_hints_for_queued_meeting_at(title, None, at, cfg)
}

/// Names and titles that core changes, drops or splits, and plain ones.
const NAMES: &[&str] = &[
    "Maya Chen", "maya.chen@example.com", "daniel_okafor@example.com", "Dr. Rao", "J.R. Smith", "Mat / Matthew", "@sam", "Speaker 2", "speaker_3 (Lena Fischer)", "SPEAKER 4 / Priya", "Speaker 5 ()",
    "Speakerine Dupont", "O'Neil", "Zoë Müller", "अर्जुन मेहता", "x", "li", "Li", "sales@example.com", "a@b", "\"Quoted\"", ".", "_", "unknown", "Unknown Speaker", "Owner Person", "owner@example.net", "Guest 1",
    "speakér 2", "@", "maya chen",
];
const TITLES: &[&str] = &[
    "Launch plan", "Maya & Daniel / 1:1", "Sync with Priya, Lena", "Busy", "out of office", "", "  Weekly   review ", "Q3 — numbers", "plan", "Hiring with ", "a/b/c/d/e/f/g/h Long Enough Words, More Words, Again Words",
];

#[test]
#[ignore = "the tests of this module run it, each in its own sandbox"]
fn child() {
    let Ok(what) = std::env::var("CALENDAR_TEST_DO") else { return };
    let at = Local.timestamp_opt(std::env::var("CALENDAR_TEST_AT").unwrap().parse().unwrap(), 0).unwrap();
    let title = std::env::var("CALENDAR_TEST_TITLE").ok();
    let title = title.as_deref();
    let mut cfg = crate::corecfg::load();
    let result = match what.as_str() {
        "pieces" => {
            let lookup = Lookup::new(at, None);
            // The hints are made again when the settings change. The event stays.
            let (first, again) = (lookup.hints(title, &cfg), lookup.hints(title, &cfg));
            assert_eq!((&first.0, &first.1.attendees), (&again.0, &again.1.attendees));
            serde_json::json!({ "hints": format!("{:?}", first.0), "event": first.1 }).to_string()
        }
        "final" => format!("{:?}", hints_of_core(title, at, &mut cfg)),
        "compare" => compare(at, &mut cfg),
        "words" => {
            let words = ["Kubernetes", "Priya Raman", "Margin"].map(|w| format!("[[entries]]\nkind = \"term\"\ncanonical = \"{w}\"\n")).join("\n");
            std::fs::write(minutes_core::vocabulary::default_path(), words).unwrap();
            minutes_core::vocabulary::load().unwrap().entries.len().to_string()
        }
        _ => {
            cfg.identity.name = None;
            crate::corecfg::save(&mut cfg).unwrap();
            crate::calendar::settings::set_on(what == "calendar-on").unwrap();
            if what == "calendar-on" {
                crate::calendar::sources::edit(|s| { s.sources = vec![crate::calendar::sources::Source::system()]; Ok(()) }).unwrap();
            }
            "saved".into()
        }
    };
    println!("\nRESULT {result}");
}

/// Makes the hints of many events twice, with `hints_of` and with core.
fn compare(at: DateTime<Local>, cfg: &mut Config) -> String {
    let dir = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    let mut names = NAMES.iter().cycle();
    let mut cases = 0;
    let mut with_names = 0;
    for round in 0..90 {
        let people: Vec<String> = names.by_ref().take(round % 11).map(|n| n.to_string()).collect();
        let event = given(TITLES[round % TITLES.len()], "2026-01-02 09:30", 0, people);
        let title = [None, Some("Maya, plan with Sam"), Some("")][round % 3];
        cfg.identity.name = [None, Some("Owner Person".to_string()), Some("Maya Chen".to_string()), Some(" ".to_string())][round % 4].clone();
        cfg.identity.aliases = if round % 5 == 0 { vec!["O. Person".into(), "owner / me".into(), " ".into()] } else { vec![] };
        cfg.identity.emails = vec!["owner@example.net".into()];
        // Core uses an event only when it shares a word with a typed title.
        let title = title.filter(|t| t.trim().is_empty() || share_a_word(t, &event.title));
        std::fs::write(dir.join("job-event"), serde_json::to_string(&event).unwrap()).unwrap();
        let own = hints_of(&event, title, cfg, minutes_core::vocabulary::load().ok());
        let core = hints_of_core(title, at, cfg);
        assert_eq!(own, core, "{event:?} {title:?} {:?}", cfg.identity);
        cases += 1;
        with_names += usize::from(!own.is_empty());
    }
    assert!(with_names > 60, "{with_names}");
    cases.to_string()
}

/// The copy of core's rule against core itself. When a new core changes the rule, this fails.
#[test]
fn the_hints_are_those_of_core_for_every_kind_of_name_and_title() {
    let s = Sandbox::new("compare", true, &[&[]]);
    assert_eq!(s.run("compare", None), "90");
    // The words that the person wants spelled right come after the names, and at most 8 go in.
    assert_eq!(s.run("words", None), "3");
    assert!(s.pieces(None).0.contains("Kubernetes"));
    assert_eq!(s.run("compare", None), "90");
}

/// Makes the pieces, changes the calendar and runs the final pass. Returns the hints.
fn assert_accepted(name: &str, title: Option<&str>, answers: &[&[String]]) -> String {
    let s = Sandbox::new(name, true, answers);
    let (pieces, event) = s.pieces(title);
    assert_eq!(pieces, s.final_pass(title, &event), "{name}");
    pieces
}

/// The refusal of December 2026: the calendar gives the attendees in another order each
/// time. Core hashes the hints (`core_hashes_the_inputs_that_the_settings_key_covers`), so
/// other hints mean that core refuses every piece.
#[test]
fn attendees_in_another_order_give_the_pieces_and_the_final_pass_the_same_hints() {
    let six = ["Maya Chen", "Daniel Okafor", "Sam Patel", "Lena Fischer", "Priya Raman", "Guest"];
    let mut shuffled = six;
    shuffled.reverse();
    let hints = assert_accepted("order", None, &[&[event("Launch plan", 0, &six)], &[event("Launch plan", 0, &shuffled)]]);
    for word in six.iter().chain(&["Launch plan"]) {
        assert!(hints.contains(word), "{hints}");
    }
}

#[test]
fn a_calendar_that_changes_during_the_meeting_does_not_change_the_hints() {
    let two = [event("Weekly review", 0, &["Maya Chen", "Daniel Okafor"])];
    let three = [event("Weekly review", 0, &["Sam Patel", "Maya Chen", "Daniel Okafor"])];
    let renamed = [event("Budget", 0, &["Maya Chen", "Daniel Okafor"])];
    let hints = assert_accepted("attendee-added", None, &[&two, &three]);
    assert!(!hints.contains("Sam Patel"), "{hints}");
    for later in [&renamed[..], &[]] {
        let hints = assert_accepted("event-changed", None, &[&two, later]);
        assert!(hints.contains("Weekly review"), "{hints}");
    }
    // A recording that started before its event was in the calendar.
    let hints = assert_accepted("event-only-at-stop", None, &[&[], &two]);
    assert!(!hints.contains("Weekly review"), "{hints}");
}

#[test]
fn two_copies_of_one_event_are_one_event() {
    let (work, home) = (event("One to one", 0, &["Maya Chen"]), event("One to one", 0, &["sam.patel@example.com"]));
    let hints = assert_accepted("two-copies", None, &[&[work, home]]);
    assert!(hints.contains("Maya Chen") && hints.contains("Sam Patel"), "{hints}");
}

/// The closest event for a recording with no title, and the one that shares a word for a
/// recording with a title. A later title never comes here: the job is queued with the title
/// of the first piece (D96).
#[test]
fn a_title_chooses_the_event() {
    let events = [event("Design review", 0, &["Maya Chen"]), event("Hiring", 30, &["Daniel Okafor"])];
    for (title, name) in [(None, Some("Maya Chen")), (Some("Hiring plan"), Some("Daniel Okafor")), (Some("Lunch"), None)] {
        let hints = assert_accepted("title", title, &[&events]);
        assert_eq!(["Maya Chen", "Daniel Okafor"].into_iter().find(|n| hints.contains(n)), name, "{hints}");
    }
}

#[test]
fn a_slow_calendar_is_asked_again() {
    let late = [event("Weekly review", 0, &["Maya Chen"])];
    let s = Sandbox::new("slow", true, &[&late]);
    std::fs::write(s.dir.join("slow-0"), "").unwrap();
    let (hints, event) = s.pieces(None);
    assert!(hints.contains("Maya Chen"), "{hints}");
    assert_eq!((s.reads(), event.attendees), (2, vec!["Maya Chen".to_string()]));
}

#[test]
fn with_the_calendar_off_nothing_is_read_and_the_job_says_no_event() {
    let s = Sandbox::new("off", false, &[&[event("Weekly review", 0, &["Maya Chen"])]]);
    let (hints, event) = s.pieces(Some("Plan"));
    assert!(!s.dir.join("calls").exists(), "the helper ran");
    assert_eq!((event.title.as_str(), event.attendees.len()), ("", 0));
    assert_eq!(hints, s.final_pass(Some("Plan"), &event));
}

/// The event of an offer is the event of the meeting, whatever else is in the calendar.
#[test]
fn the_offer_that_the_person_clicked_is_the_event() {
    let at = start();
    let one = |title: &str| Event { title: title.into(), start: at.timestamp(), end: at.timestamp() + 1800, people: vec![calendar::Person { name: "Maya Chen".into(), email: "maya@example.com".into() }], ..Event::default() };
    let lookup = Lookup { at, offer: Some(one("Hiring")), answer: OnceLock::from((vec![one("Design review"), one("Hiring")], true)) };
    let job = lookup.job_event(Some("Another title"));
    assert_eq!((job.title.as_str(), job.attendees.as_slice(), job.url.is_none()), ("Hiring", &["Maya Chen".to_string()][..], true));
    let seen = lookup.seen(&job);
    assert_eq!((seen.event.unwrap().title.as_str(), seen.offered, seen.others.len()), ("Hiring", true, 1));
    // By hand: the closest one, and the other one is a doubt for the folder.
    let lookup = Lookup { offer: None, ..lookup };
    let seen = lookup.seen(&lookup.job_event(None));
    assert_eq!((seen.event.unwrap().title.as_str(), seen.offered, seen.others.len()), ("Design review", false, 1));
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
