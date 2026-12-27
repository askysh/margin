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
        self.pieces_of("pieces", title)
    }

    fn pieces_of(&self, what: &str, title: Option<&str>) -> (String, CalendarEvent) {
        let result: serde_json::Value = serde_json::from_str(&self.run(what, title)).unwrap();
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
        "pieces" | "by-hand" => {
            // A click on Margin's message for the first meeting, or a start by hand.
            let count = PathBuf::from(std::env::var_os("HOME").unwrap()).join("count");
            let nearest = || {
                let _ = std::fs::remove_file(&count);
                calendar::events_near(at.timestamp()).into_iter().next()
            };
            // A busy computer can be slower than the time limit of the helper.
            let offer = (what == "pieces").then(|| (0..5).find_map(|_| nearest())).flatten();
            let lookup = Lookup::new(at, offer);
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
        // Core's lookup uses an event only when it shares a word with a typed title. The final
        // pass of a job does not look, so this is only for the comparison.
        let title = title.filter(|t| t.trim().is_empty() || ["maya", "plan"].iter().any(|w| event.title.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|e| e == *w)));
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
}

#[test]
fn two_copies_of_one_event_are_one_event() {
    let (work, home) = (event("One to one", 0, &["Maya Chen"]), event("One to one", 0, &["sam.patel@example.com"]));
    let hints = assert_accepted("two-copies", None, &[&[work, home]]);
    assert!(hints.contains("Maya Chen") && hints.contains("Sam Patel"), "{hints}");
}

/// A start by hand at the time of a meeting: core gets no title and no person, in the pieces and
/// in the final pass, with a title and without one.
#[test]
fn a_start_by_hand_gives_core_an_empty_event() {
    let s = Sandbox::new("by-hand", true, &[&[event("Weekly review", 0, &["Maya Chen"])]]);
    let (untitled, titled) = (s.pieces_of("by-hand", None), s.pieces_of("by-hand", Some("Weekly plan")));
    for (title, (hints, event)) in [(None, untitled), (Some("Weekly plan"), titled)] {
        assert_eq!((event.title.as_str(), event.start.as_str(), event.attendees.len()), ("", "", 0));
        assert!(!hints.contains("Maya") && !hints.contains("review"), "{hints}");
        assert_eq!(hints, s.final_pass(title, &event));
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

/// The event of an offer is the event of the meeting, whatever else is in the calendar. After a
/// start by hand, the answer of the user changes the folder and nothing for core.
#[test]
fn the_offer_or_the_answer_of_the_user_is_the_event() {
    let at = start();
    let one = |title: &str| Event { title: title.into(), start: at.timestamp(), end: at.timestamp() + 1800, people: vec![calendar::Person { name: "Maya Chen".into(), email: "maya@example.com".into() }], ..Event::default() };
    let lookup = Lookup { at, offer: Some(one("Hiring")), early: None, answer: OnceLock::from((vec![one("Design review"), one("Hiring")], true)) };
    let mut cfg = Config::default();
    cfg.transcription.model = "small".into();
    let job = lookup.job_event(&cfg);
    assert!(lookup.untitled_offer(&job).is_none());
    assert_eq!((job.title.as_str(), job.attendees.as_slice(), job.url.is_none()), ("Hiring", &["Maya Chen".to_string()][..], true));
    // Fast gets no title in its hints, from no source. The file gets it later.
    cfg.transcription.model = "base".into();
    let fast = lookup.job_event(&cfg);
    assert_eq!((fast.title.as_str(), &fast.attendees), ("", &job.attendees));
    assert_eq!(lookup.untitled_offer(&fast).unwrap().title, "Hiring");
    assert!(!format!("{:?}", lookup.hints(Some("Hiring"), &cfg).0).contains("Hiring"));
    let seen = lookup.seen(None);
    assert_eq!((seen.event.unwrap().title.as_str(), seen.chosen, lookup.choices().len()), ("Hiring", true, 0));

    let lookup = Lookup { offer: None, ..lookup };
    assert_eq!((lookup.seen(None).event, lookup.seen(None).chosen), (None, false));
    assert_eq!(lookup.choices().iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Design review", "Hiring"]);
    let picked = lookup.seen(lookup.choices().first());
    assert_eq!((picked.event.unwrap().title.as_str(), picked.chosen), ("Design review", true));
    assert_eq!(lookup.job_event(&cfg).title, "", "core gets nothing");
}

/// *Record call* on the start page, an hour before the meeting (D123). The recording is by hand
/// until the user says yes, and the question comes only when it ran until the meeting.
#[test]
fn a_click_long_before_the_event_gives_the_title_only_and_asks_later() {
    let at = start();
    let hour = 3600;
    let event = Event { title: "Hiring".into(), start: at.timestamp() + hour, end: at.timestamp() + 2 * hour, online: true, ..Event::default() };
    let early = |complete| Lookup { answer: OnceLock::from((vec![event.clone()], complete)), ..Lookup::new(at, Some(event.clone())) };
    let lookup = early(true);
    assert_eq!((lookup.job_event(&Config::default()).title.as_str(), lookup.seen(None).event, lookup.choices().len()), ("", None, 0));
    assert!(lookup.choices_at_stop(at.timestamp() + hour / 2).0.is_empty(), "it was over before the meeting");
    for stopped in [at.timestamp() + hour - 60, at.timestamp() + hour + 600, at.timestamp() + 3 * hour] {
        let (asked, about) = lookup.choices_at_stop(stopped);
        assert_eq!(asked.len(), 1);
        assert!(merge::at_time(&asked[0], about));
    }
    assert!(early(false).choices_at_stop(at.timestamp() + hour).0.is_empty(), "a calendar gave no answer");
    // Within 10 minutes of the start the click is of the event, and after its end of nothing.
    let click = |start: i64| Lookup::new(at, Some(Event { start: at.timestamp() + start, end: at.timestamp() + start + 1800, ..event.clone() }));
    assert!(click(600).offer.is_some() && click(-600).offer.is_some());
    assert!(click(-1800).offer.is_none() && click(-1800).early.is_none());
}

/// "Is this Weekly review?" comes only when the answer can be right.
#[test]
fn a_question_needs_a_sure_meeting_at_that_time() {
    let at = start();
    let one = |title: &str, minutes: i64| Event { title: title.into(), start: at.timestamp() + minutes * 60, end: at.timestamp() + minutes * 60 + 1800, online: true, ..Event::default() };
    let ask = |events: Vec<Event>, complete| Lookup { at, offer: None, early: None, answer: OnceLock::from((events, complete)) }.choices().into_iter().map(|e| e.title).collect::<Vec<_>>();
    assert_eq!(ask(vec![one("Now", 0)], true), ["Now"]);
    assert!(ask(vec![one("Now", 0)], false).is_empty(), "a calendar gave no answer");
    assert_eq!(ask(vec![one("Soon", 10), one("Later", 11), one("Over", -30)], true), ["Soon"]);
    let waiting = |title: &str| Event { waiting: true, ..one(title, 0) };
    let free = |title: &str| Event { free: true, ..one(title, 0) };
    assert!(ask(vec![waiting("Invite"), free("Away")], true).is_empty(), "never the only one");
    assert_eq!(ask(vec![waiting("Invite"), free("Away"), one("Now", 0)], true), ["Now", "Invite", "Away"]);
    assert!(ask(vec![Event { online: false, ..one("Focus", 0) }, one("", 0)], true).is_empty(), "a block of time, and a meeting with no name");
    assert_eq!(ask((0..9).map(|n| one(&n.to_string(), 0)).collect(), true).len(), 3);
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
