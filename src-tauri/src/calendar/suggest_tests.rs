use super::*;
use crate::calendar::sources::{tests::calendar, Choice as To};
use crate::calendar::{sandbox, CalendarId, Person};

fn event(title: &str, start: i64, source: &str) -> Event {
    Event {
        uid: title.into(),
        title: title.into(),
        start,
        end: start + 1800,
        people: vec![Person { name: "Maya Chen".into(), email: "maya@example.com".into() }, Person { name: String::new(), email: "daniel@example.net".into() }],
        calendars: vec![CalendarId { source: source.into(), calendar: "0".into() }],
        ..Event::default()
    }
}

/// A folder Work, a calendar `s` that goes there, and a meeting file as core writes it after a
/// start by hand.
fn setup() -> (PathBuf, String, i64) {
    let work = folders::create("Work", "blue").unwrap().id;
    sources::edit(|s| {
        *s = sources::Sources::with("s", vec![calendar("0", To::Folder(work.clone()))]);
        s.sources.extend(sources::Sources::with("t", vec![calendar("0", To::Folder(work.clone()))]).sources);
        Ok(())
    })
    .unwrap();
    let at = refresh::now();
    let dir = library::output_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("2026-01-05-numbers.md");
    let date = chrono::DateTime::from_timestamp(at, 0).unwrap().to_rfc3339();
    std::fs::write(&file, format!("---\ntitle: Numbers for the quarter\ntype: meeting\ndate: {date}\nduration: 5m 0s\nmy_key: stays\n---\n\n## Transcript\n\n[SPEAKER_1 0:00] Hello.\n")).unwrap();
    (file, work, at)
}

fn open(choices: Vec<Event>, at: i64) -> Pending {
    Pending { choices, at, ..Pending::default() }
}

#[test]
fn a_yes_gives_the_title_the_people_and_the_folder() {
    sandbox::run("calendar::suggest::tests::a_yes_gives_the_title_the_people_and_the_folder", || {
        let (file, work, at) = setup();
        remember("job", &open(vec![event("Weekly review", at, "s")], at));
        // The way of the app: core is done, and nobody clicked.
        assert_eq!(crate::placement::place("job", &file), file, "it stays in Not sorted");
        assert!(!pending_file("job").exists());
        let before = std::fs::read_to_string(&file).unwrap();
        assert!(!before.contains("Weekly") && !before.contains("Maya"));

        let asked = about(&file).unwrap();
        assert_eq!(asked.meetings.iter().map(|m| (m.title.as_str(), m.folder.as_ref().map(|f| f.name.as_str()))).collect::<Vec<_>>(), [("Weekly review", Some("Work"))]);
        let shown = serde_json::to_string(&asked).unwrap();
        assert!(!shown.contains("example.com") && !shown.contains("Maya"), "{shown}");

        let id = asked.meetings[0].id.clone();
        assert_eq!(answer(&file, &id, None).unwrap_err(), "The folder of this calendar changed. Look at the question again.");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "a refused yes changes nothing");
        answer(&file, &id, Some(&work)).unwrap();
        let moved = moves::follow(&file);
        assert!(moved.parent().unwrap().ends_with("Work"), "{}", moved.display());
        let text = std::fs::read_to_string(&moved).unwrap();
        for line in ["title: Weekly review", "- Maya Chen", "- daniel@example.net", "calendar_event: Weekly review", "my_key: stays", "[SPEAKER_1 0:00] Hello."] {
            assert!(text.contains(line), "{line} in {text}");
        }
        assert_eq!(about(&moved), None, "one answer ends the question");
        assert!(answer(&moved, &id, Some(&work)).is_err() && !super::file().exists());
    });
}

#[test]
fn a_question_ends_with_a_dismissal_a_move_a_removed_calendar_and_after_a_week() {
    sandbox::run("calendar::suggest::tests::a_question_ends_with_a_dismissal_a_move_a_removed_calendar_and_after_a_week", || {
        let (file, work, at) = setup();
        let put = |at| ask(&file, open(vec![event("Weekly review", at, "s"), event("Hiring", at, "t")], at));
        put(at);
        assert_eq!(about(&file).unwrap().meetings.len(), 2, "both are choices");
        dismiss(&file);
        assert_eq!(about(&file), None);

        put(at);
        forget_source("s");
        assert_eq!(about(&file).unwrap().meetings.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Hiring"]);
        forget_source("t");
        assert!(about(&file).is_none() && !super::file().exists(), "no address stays on the disk");

        put(at - WEEK);
        assert_eq!(about(&file), None);

        put(at);
        moves::move_meetings(&[file.display().to_string()], &moves::Target::To(Place::Folder(work))).unwrap();
        assert_eq!(about(&file), None, "the user sorted it");
        put(at);
        crate::calendar::settings::set_on(false).unwrap();
        assert!(!super::file().exists());
        // The meeting became ready after the switch went off, or after the calendar was removed.
        put(at);
        assert!(!super::file().exists());
        crate::calendar::settings::set_on(true).unwrap();
        crate::calendar::settings::remove("s").unwrap();
        put(at);
        assert!(!std::fs::read_to_string(super::file()).unwrap().contains("Weekly review"));
    });
}

/// A title that the user typed is the user's. A yes keeps it.
#[test]
fn a_yes_keeps_a_title_that_the_user_typed() {
    sandbox::run("calendar::suggest::tests::a_yes_keeps_a_title_that_the_user_typed", || {
        let (file, work, at) = setup();
        ask(&file, open(vec![event("Weekly review", at, "s")], at));
        crate::commands::ops::set_meeting_title(file.display().to_string(), "My own title".into()).unwrap();
        let id = about(&file).unwrap().meetings[0].id.clone();
        answer(&file, &id, Some(&work)).unwrap();
        let text = std::fs::read_to_string(moves::follow(&file)).unwrap();
        assert!(text.contains("title: My own title") && text.contains("calendar_event: Weekly review"), "{text}");
    });
}

/// The yes came during the recording. Core knew nothing of it, so the people go in now.
#[test]
fn a_yes_during_the_recording_sorts_the_meeting_when_it_is_ready() {
    sandbox::run("calendar::suggest::tests::a_yes_during_the_recording_sorts_the_meeting_when_it_is_ready", || {
        let (file, _, at) = setup();
        let event = event("Weekly review", at, "s");
        remember("job", &Pending { seen: Seen::new(Some(&event), true, true, at), picked: Some(event.clone()), named: true, at, ..Pending::default() });
        let placed = crate::placement::place("job", &file);
        assert!(placed.parent().unwrap().ends_with("Work"));
        let text = std::fs::read_to_string(&placed).unwrap();
        assert!(text.contains("- Maya Chen") && text.contains("calendar_event: Weekly review"), "{text}");
        assert_eq!(about(&placed), None);
        // With no click, a meeting goes nowhere.
        let file = file.with_file_name("other.md");
        std::fs::copy(&placed, &file).unwrap();
        remember("other", &Pending { seen: Seen::new(Some(&event), false, true, at), at, ..Pending::default() });
        assert_eq!(crate::placement::place("other", &file), file);
        assert!(file.exists());
        assert_eq!(take("a job with no file"), Pending::default());
    });
}
