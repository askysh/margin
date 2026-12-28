//! The places where folders (D107), added recordings and Notes (D108), lost audio (D117) and
//! Reset meet. Each part has tests of its own, and none of them has the other parts. The real
//! binary runs in a sandbox, with a stand-in for `claude`.
//!
//! No speech model is there, so a job of the real worker fails. A test then writes the record
//! that core writes when the job is complete.

mod attack;
use attack::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn sandbox(name: &str) -> Sandbox {
    Sandbox::new(&format!("seam-{name}"), "claude_attack.rs")
}

fn note(title: &str, word: &str, extra: &str) -> String {
    meeting(title, word, "", false).replace("type: meeting\n", &format!("type: memo\n{extra}"))
}

/// Put a record in the archive as core does: a new file with another name, then a rename.
fn record(s: &Sandbox, id: &str, fields: Value) {
    let archive = s.base.join("margin/state/jobs/archive");
    std::fs::create_dir_all(&archive).unwrap();
    let mut job = json!({ "id": id, "mode": "meeting", "content_type": "meeting", "title": null, "state": "complete", "created_at": chrono::Local::now().to_rfc3339() });
    job.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    let new = archive.join(format!("{id}.new"));
    std::fs::write(&new, job.to_string()).unwrap();
    std::fs::rename(new, archive.join(format!("{id}.json"))).unwrap();
}

fn job(s: &Sandbox, id: &str) -> Value {
    let text = std::fs::read(s.base.join(format!("margin/state/jobs/archive/{id}.json"))).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

/// A Note with its audio and its record.
fn a_note(s: &Sandbox, id: &str, at: &str, text: &str) -> String {
    let path = s.put(at, text);
    let audio = Path::new(&path).with_extension("wav");
    std::fs::write(&audio, format!("audio of {id}")).unwrap();
    record(s, id, json!({ "mode": "quick-thought", "content_type": "memo", "audio_path": audio, "output_path": path }));
    path
}

/// Ask for the meeting of a Note, and wait until the worker gave up on it.
fn ask_for_meeting(s: &Sandbox, note: &str) -> String {
    let id = s.margin.call("note_to_meeting", json!({ "path": note }))["job_id"].as_str().unwrap().to_string();
    wait_for("the end of the worker", || (job(s, &id)["state"] == "failed").then_some(()));
    id
}

/// Core made the meeting: its file is in the meetings folder, and its audio beside it.
fn core_ends(s: &Sandbox, id: &str, file: &str, text: &str) {
    let path = s.put(file, text);
    let audio = Path::new(&path).with_extension("wav");
    std::fs::write(&audio, "copied audio").unwrap();
    let old = job(s, id);
    record(s, id, json!({ "output_path": path, "audio_path": audio, "calendar_event": old["calendar_event"], "finished_at": chrono::Local::now().to_rfc3339() }));
}

fn draft(s: &Sandbox, name: &str) -> Option<String> {
    std::fs::read_to_string(s.base.join("margin/drafts").join(name)).ok()
}

/// A move first takes each new name with an empty file, and moves the `.md` last. So a `.md`
/// with text means that the other files are there.
fn appears(s: &Sandbox, at: &str) -> String {
    let path = s.root().join(at);
    wait_for(at, || std::fs::metadata(&path).is_ok_and(|m| m.len() > 0).then_some(()));
    path.display().to_string()
}

#[test]
fn a_meeting_from_a_note_goes_to_the_folder_of_the_note() {
    let s = sandbox("note");
    let (work, home) = s.two_folders();
    let idea = a_note(&s, "n1", "Work/idea.md", &note("Idea", WORK_WORD, ""));
    let before = std::fs::read(&idea).unwrap();
    let id = ask_for_meeting(&s, &idea);
    assert_eq!(id, "from-n1");
    assert_eq!(draft(&s, "from-n1.folder"), Some(work));
    // Core must not look for an event of its own (added.rs).
    assert_eq!(job(&s, &id)["calendar_event"]["title"], "", "{}", job(&s, &id));

    // The Note moves while its meeting is not ready. The audio goes too, and the record follows.
    let moved = s.margin.move_to(&idea, &home).unwrap();
    assert_eq!(draft(&s, "from-n1.folder"), Some(home));
    assert_eq!(PathBuf::from(job(&s, "n1")["audio_path"].as_str().unwrap()), Path::new(&moved).with_extension("wav"));
    assert_eq!(std::fs::read(&moved).unwrap(), before, "nothing changes the Note");

    core_ends(&s, &id, "2026-11-10-idea.md", &meeting("Idea", HOME_WORD, "", false));
    let made = appears(&s, "Personal/2026-11-10-idea.md");
    assert!(Path::new(&made).with_extension("wav").is_file() && !s.root().join("2026-11-10-idea.wav").exists());
    wait_for("the summary", || s.calls().iter().any(|c| c.finished()).then_some(()));
    s.never_saw(WORK, HOME_WORD);

    // The two know each other, also after each of them moved.
    let to = s.margin.move_to(&made, "hidden").unwrap();
    let back = s.margin.move_to(&moved, "").unwrap();
    assert_eq!(s.margin.call("read_meeting", json!({ "path": to }))["made_from"]["path"], json!(back));
    assert_eq!(s.margin.call("read_meeting", json!({ "path": back }))["made_into"]["path"], json!(to));
    // A second click finds the meeting that is there.
    assert_eq!(s.margin.call("note_to_meeting", json!({ "path": idea }))["path"], json!(to));
}

#[test]
fn a_note_that_no_account_reads_makes_a_meeting_that_no_account_reads() {
    let s = sandbox("closed");
    let (_, home) = s.two_folders();
    let loose = a_note(&s, "n1", "loose.md", &note("Loose", LOOSE_WORD, ""));
    let secret = a_note(&s, "n2", "secret.md", &note("Secret", LOOSE_WORD, ""));
    let secret = s.margin.move_to(&secret, "hidden").unwrap();
    // The user marked this one, and core does not know the mark.
    let marked = a_note(&s, "n3", "Personal/marked.md", &note("Marked", LOOSE_WORD, "sensitivity: restricted\n"));
    for (path, folder) in [(&loose, ""), (&secret, "hidden"), (&marked, home.as_str())] {
        let id = ask_for_meeting(&s, path);
        assert_eq!(draft(&s, &format!("{id}.folder")).as_deref(), Some(folder));
    }
    core_ends(&s, "from-n1", "a.md", &meeting("Loose", LOOSE_WORD, "", false));
    core_ends(&s, "from-n2", "b.md", &meeting("Secret", LOOSE_WORD, "", false));
    core_ends(&s, "from-n3", "c.md", &meeting("Marked", LOOSE_WORD, "", false));
    appears(&s, "Hidden/b.md");
    let c = appears(&s, "Personal/c.md");
    wait_for("the marker", || draft(&s, "from-n1.folder").is_none().then_some(()));
    assert!(s.root().join("a.md").is_file());
    assert!(std::fs::read_to_string(&c).unwrap().contains("sensitivity: restricted"));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(s.margin.try_call("summarize_meeting", json!({ "path": c })).is_err());
    assert!(s.margin.ask(Some(&c), None).is_err());
    for account in [WORK, HOME, DEFAULT] {
        s.never_saw(account, LOOSE_WORD);
    }
}

/// Without folders, Ask reads the whole meetings folder. The meeting of a restricted Note has
/// no mark while core writes it.
#[test]
fn ask_waits_for_the_mark_of_a_new_meeting() {
    let s = sandbox("mark");
    let marked = a_note(&s, "n1", "marked.md", &note("Marked", LOOSE_WORD, "sensitivity: restricted\n"));
    let other = s.put("other.md", &meeting("Other", WORK_WORD, "", false));
    let id = ask_for_meeting(&s, &marked);
    std::fs::remove_file(&marked).unwrap();
    s.margin.ask(Some(&other), None).unwrap();
    // Core wrote the file, and a retry waits.
    let path = s.put("c.md", &meeting("Marked", LOOSE_WORD, "", false));
    record(&s, &id, json!({ "state": "failed", "error": "stopped", "audio_path": "/gone.wav", "output_path": path }));
    wait_for("the mark", || std::fs::read_to_string(&path).unwrap().contains("sensitivity: restricted").then_some(()));
    assert!(s.margin.ask(Some(&other), None).unwrap_err().contains("restricted"));
    s.never_saw(DEFAULT, LOOSE_WORD);
}

/// "Keep audio" deletes only the file that a record names.
#[test]
fn the_audio_of_a_meeting_that_moved_goes_on_its_day() {
    let s = sandbox("days");
    let (work, home) = s.two_folders();
    let a_month = std::time::SystemTime::now() - Duration::from_secs(30 * 86_400);
    let mut ends = Vec::new();
    for (id, ext, stop) in [("made", "wav", json!("2026-11-10T11:00:00Z")), ("added", "mp3", Value::Null)] {
        let path = s.put(&format!("{id}.md"), &meeting(id, WORK_WORD, "", false));
        let files = if ext == "wav" { vec![format!("{id}.wav"), format!("{id}.voice.wav"), format!("{id}.system.wav")] } else { vec![format!("{id}.mp3")] };
        for name in files {
            let file = std::fs::File::create(s.root().join(&name)).unwrap();
            std::io::Write::write_all(&mut &file, b"RIFF").unwrap();
            file.set_modified(a_month).unwrap();
        }
        let hidden_copy = s.put(&format!(".{id}.md.before-retry.1784000001.bak"), "the text before a retry");
        record(&s, id, json!({ "audio_path": s.root().join(format!("{id}.{ext}")), "output_path": path, "recording_finished_at": stop }));
        let first = s.margin.move_to(&path, &work).unwrap();
        assert!(!Path::new(&hidden_copy).exists() && s.root().join(format!("Work/.{id}.md.before-retry.1784000001.bak")).is_file());
        ends.push((id, ext, s.margin.move_to(&first, &home).unwrap()));
    }
    // Also when the folder gets another name.
    s.margin.call("rename_folder", json!({ "id": home, "name": "Private" }));
    for (id, ext, _) in &ends {
        let audio = s.root().join(format!("Private/{id}.{ext}"));
        assert!(audio.is_file());
        assert_eq!(PathBuf::from(job(&s, id)["audio_path"].as_str().unwrap()), audio);
    }
    // A file of another program with the name of a meeting stays.
    std::fs::write(s.root().join("Private/other.wav"), "RIFF").unwrap();
    s.put("Private/other.md", &meeting("other", HOME_WORD, "", false));
    let mut settings = s.margin.call("boot", json!({}))["settings"].clone();
    settings["keep_audio_days"] = json!(7);
    s.margin.call("save_settings", json!({ "settings": settings }));
    let left: Vec<String> = std::fs::read_dir(s.root().join("Private")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.') && !n.ends_with(".md")).collect();
    assert_eq!(left, ["other.wav"]);
}

/// The file that keeps what is missing from a meeting (missingaudio.rs).
fn missing_file(s: &Sandbox, meeting: &str) -> PathBuf {
    let path = Path::new(meeting).canonicalize().unwrap();
    let name = path.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    s.base.join(format!("margin/state/missing-audio/{name:016x}.json"))
}

/// Silence alone is no fault of a microphone (D138). Only a loss that core named is one, and
/// never in a file that the user added.
#[test]
fn only_a_recording_of_margin_says_that_a_side_is_missing() {
    let s = sandbox("missing");
    let (work, _) = s.two_folders();
    let silent = |path: &Path| {
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        (0..16_000 * 20).for_each(|i| w.write_sample(if (80_000..240_000).contains(&i) { 0i16 } else { 90 }).unwrap());
        w.finalize().unwrap();
    };
    for (id, stop) in [("made", json!("2026-11-10T11:00:00Z")), ("quiet", json!("2026-11-10T11:00:00Z")), ("added", Value::Null)] {
        let path = s.put(&format!("{id}.md"), &meeting(id, WORK_WORD, "", false));
        let audio = Path::new(&path).with_extension("wav");
        silent(&audio);
        record(&s, id, json!({ "audio_path": audio, "output_path": path, "recording_finished_at": stop }));
        let missing = |path: &str| s.margin.call("read_meeting", json!({ "path": path }))["missing"].clone();
        if id != "quiet" {
            let date = s.margin.call("read_meeting", json!({ "path": path }))["date"].clone();
            let file = missing_file(&s, &path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            let lost = json!([{ "from": 5_500, "to": 14_500, "maybe": false, "mine": true }]);
            std::fs::write(file, json!({ "date": date, "audio": [], "call_lost": lost, "parts": [] }).to_string()).unwrap();
        }
        let want = if id == "made" { json!([{ "side": "sound", "from_secs": 5, "to_secs": 15 }]) } else { json!([]) };
        assert_eq!(missing(&path), want);
        // What was found stays with the meeting when it moves and its audio is deleted.
        let moved = s.margin.move_to(&path, &work).unwrap();
        std::fs::remove_file(Path::new(&moved).with_extension("wav")).unwrap();
        assert_eq!(missing(&moved), want);
    }
}

/// A draft that was typed in Margin, and notes that were typed in Obsidian while a job ran.
#[test]
fn notes_from_margin_and_from_another_editor_both_stay() {
    let s = sandbox("notes");
    let notes = |path: &str| std::fs::read_to_string(path).unwrap().split("## Notes\n\n").nth(1).unwrap().split("\n\n## ").next().unwrap().to_string();
    for (id, state) in [("j1", "complete"), ("j2", "failed")] {
        let path = s.put(&format!("{id}.md"), &meeting(id, "from the file", "", false));
        std::fs::write(s.base.join("margin/drafts").join(format!("{id}.md")), "- typed in Margin").unwrap();
        record(&s, id, json!({ "state": state, "audio_path": "/gone.wav", "output_path": path, "user_notes": "sent with Stop" }));
        let both = "- from the file\n- typed in Margin";
        wait_for("both notes", || (notes(&path) == both).then_some(()));
        // A retry writes the file again, so the draft of a failed job has both too.
        wait_for("the draft", || (draft(&s, &format!("{id}.md")).as_deref() == (state == "failed").then_some(both.trim())).then_some(()));
    }
}

/// Every file below `dir`, as "path from dir" and its text.
fn files(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                stack.push(entry.path());
            } else {
                let name = entry.path().strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
                out.insert(name, String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap_or_default()).into_owned());
            }
        }
    }
    out
}

/// A calendar provider on this computer, with one calendar. Answers with its address.
fn a_feed() -> String {
    use std::io::{BufRead, BufReader, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = server.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for mut stream in server.incoming().flatten() {
            let head = BufReader::new(stream.try_clone().unwrap());
            head.lines().map_while(Result::ok).take_while(|l| !l.is_empty()).for_each(drop);
            let body = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\nX-WR-CALNAME:Team calendar\r\nEND:VCALENDAR\r\n";
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/calendar\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    at
}

/// A Note and its meeting know each other through Margin's records. The Trash takes the names
/// out of them, and a file that comes back is known again (D108, D122).
#[test]
fn a_note_that_comes_back_from_the_trash_still_knows_its_meeting() {
    let s = sandbox("restore");
    let text = note("Pangolin plan", LOOSE_WORD, "");
    let idea = a_note(&s, "n1", "pangolin-plan.md", &text);
    let id = ask_for_meeting(&s, &idea);
    core_ends(&s, &id, "the-meeting.md", &meeting("The meeting", WORK_WORD, "", false));
    let made = s.root().join("the-meeting.md").display().to_string();
    let from = |path: &str| s.margin.call("read_meeting", json!({ "path": path }))["made_from"]["path"].clone();
    wait_for("the link", || (from(&made) == json!(idea)).then_some(()));

    s.margin.call("trash_meeting", json!({ "path": idea }));
    assert!(!Path::new(&idea).exists());
    assert_eq!(from(&made), Value::Null);
    let named: Vec<String> = files(&s.base.join("margin")).into_iter().filter(|(at, text)| !at.starts_with("trash/") && format!("{at} {text}").to_lowercase().contains("pangolin")).map(|(at, _)| at).collect();
    assert_eq!(named, Vec::<String>::new(), "these still name the Note");

    // The user puts it back, as from the Trash of the system.
    std::fs::write(&idea, &text).unwrap();
    assert_eq!(from(&made), json!(idea));
    assert_eq!(s.margin.call("read_meeting", json!({ "path": idea }))["made_into"]["path"], json!(made));
    assert_eq!(s.margin.call("note_to_meeting", json!({ "path": idea }))["path"], json!(made), "a second meeting from one Note");
}

/// One list of what each part of Margin keeps, and what a Reset leaves of it.
#[test]
fn a_reset_leaves_what_it_must_and_nothing_else() {
    for delete_meetings in [false, true] {
        let mut s = sandbox(if delete_meetings { "reset-all" } else { "reset-keep" });
        let _ = s.margin.server.kill();
        let _ = s.margin.server.wait();
        s.margin = Margin::start_with(&s.base, &[("MARGIN_CALENDAR_FAKE", &a_feed())]);
        let margin = s.base.join("margin");
        let (work, _) = s.two_folders();
        s.margin.call("set_folder_rules", json!({ "id": work, "rules": ["@example.com"] }));
        // A calendar link, which is in the stand-in for the Keychain, and the text size.
        let link = json!({ "link": "https://calendar.example.com/private-0123456789/basic.ics", "name": "" });
        s.margin.call("set_calendar_on", json!({ "on": true }));
        s.margin.call("add_calendar_link", link.clone());
        assert!(s.margin.try_call("add_calendar_link", link.clone()).is_err(), "the same link two times");
        let mut prefs = s.margin.call("boot", json!({}))["prefs"].clone();
        let size = prefs["text_size"].clone();
        prefs["text_size"] = json!(125);
        s.margin.call("save_app_prefs", json!({ "prefs": prefs }));
        assert_eq!(s.margin.call("boot", json!({}))["prefs"]["text_size"], 125);
        // The meetings, with each file that belongs to one.
        let in_work = s.put("Work/w.md", &meeting("Plan", WORK_WORD, "", false));
        for file in ["Work/w.wav", "Work/w.voice.wav", "Work/w.system.wav", "Work/.w.embeddings", "Work/.w.md.pre-resummarize.1.bak", "Work/.w.md.before-retry.2.bak", "Work/.w.md.margin-tmp-1-1", "loose.m4a", "Hidden/h.ogg", "failed-captures/f.wav", "failed-captures/f.mp3"] {
            s.put(file, file);
        }
        s.put("failed-captures/screens-20261228-101500/103215.png", "picture");
        s.put("failed-captures/job-20261228101500123-4711-0.md", "# Budget\n\n## Notes\n\n- typed\n");
        s.put("failed-captures/interrupted recording.md", "# Interrupted recording\n\n## Notes\n\n- typed\n");
        s.put("loose.md", &meeting("Loose", LOOSE_WORD, "", false));
        s.put("Hidden/h.md", &meeting("Hidden", LOOSE_WORD, "", false));
        s.put("notes of the user.md", "# Not a meeting");
        s.margin.ask(Some(&in_work), None).unwrap();
        // What Margin keeps for itself.
        for file in [
            "drafts/current.md", "drafts/j.md", "drafts/j.title", "drafts/j.untitled", "drafts/j.live.json", "drafts/j.folder", "drafts/j.restricted", "drafts/j.lost.json", "drafts/j.event",
            "state/moved.json", "state/missing-audio/a.json", "state/added/added.json", "state/added/inbox.json", "state/added/1.part", "state/added-copy.json", "state/added-damaged-1.json",
            "state/job-facts/j.json", "state/calendars/s.json", "state/offered.json", "state/meeting-questions.json", "state/chat/c.json", "state/live-transcript.jsonl", "state/vocabulary.toml", "state/jobs/failed.wav", "state/jobs/failed.m4a", "state/models/ggml-tiny.bin",
        ] {
            let path = margin.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, file).unwrap();
        }
        // Lock files. A process can hold each one.
        for file in ["state/added.lock", "state/model.lock", "state/model.want", "locks/gate"] {
            std::fs::create_dir_all(margin.join(file).parent().unwrap()).unwrap();
            std::fs::OpenOptions::new().create(true).append(true).open(margin.join(file)).unwrap();
        }
        let locks = |all: &BTreeMap<String, String>| all.keys().filter(|n| n.starts_with("locks/") || n.ends_with(".lock") || n.ends_with(".want")).cloned().collect::<Vec<_>>();
        std::fs::create_dir_all(margin.join("mcp-dead")).unwrap();
        std::fs::write(margin.join("mcp-dead/0123456789abcdef0123456789abcdef"), "").unwrap();
        let before = files(&margin);

        let options = json!({ "delete_meetings": delete_meetings, "delete_models": false, "forget_voices": false });
        let report = s.margin.call("reset_app", json!({ "options": options }));
        assert_eq!(report["calendars_left"], Value::Null);
        let after = files(&margin);

        // The link is gone, so it can be added again.
        let calendars = s.margin.call("calendar_state", json!({}));
        assert!(calendars["on"] == json!(false) && calendars["sources"] == json!([]), "{calendars}");
        assert_eq!(s.margin.call("boot", json!({}))["prefs"]["text_size"], size);

        // The locks, the ids that ended and the models stay in both.
        assert_eq!(locks(&after), locks(&before));
        assert!(after.contains_key("mcp-dead/0123456789abcdef0123456789abcdef"));
        assert!(after.contains_key("state/models/ggml-tiny.bin"));
        let stays = |name: &str| ["locks/", "mcp-dead/", "state/models/", "state/logs/", "trash/"].iter().any(|d| name.starts_with(d)) || locks(&after).iter().any(|l| l == name);
        // Core makes this empty mark again when Margin next looks at the jobs.
        let rest: Vec<&String> = after.keys().filter(|n| !stays(n) && *n != "state/jobs/.archive-initialized-v1").collect();
        let meetings = files(&s.root());
        if delete_meetings {
            assert_eq!(rest, Vec::<&String>::new());
            assert_eq!(meetings.keys().collect::<Vec<_>>(), ["notes of the user.md"]);
            // The Trash has them all, also the audio of a job that failed.
            let trash = files(&margin.join("trash"));
            for file in ["w.md", "w.system.wav", ".w.embeddings", ".w.md.pre-resummarize.1.bak", ".w.md.before-retry.2.bak", ".w.md.margin-tmp-1-1", "loose.m4a", "h.ogg", "f.mp3", "failed.m4a", "screens-20261228-101500/103215.png", "job-20261228101500123-4711-0.md", "interrupted recording.md"] {
                assert!(trash.keys().any(|t| t.ends_with(file)), "{file} is not in the Trash: {:?}", trash.keys());
            }
        } else {
            // The folders stay, with no account, and the wall stays on.
            assert_eq!(rest, ["folders.json", "state/wall"]);
            let folders: Value = serde_json::from_str(&after["folders.json"]).unwrap();
            assert_eq!(folders["folders"].as_array().unwrap().len(), 2);
            assert!(!after["folders.json"].contains("example.com") && !after["folders.json"].contains(".claude"), "{}", after["folders.json"]);
            assert_eq!(meetings["Work/w.system.wav"], "Work/w.system.wav");
            assert!(meetings.contains_key("Hidden/h.ogg") && meetings.contains_key("Work/.w.md.before-retry.2.bak"));
            assert!(meetings.contains_key("failed-captures/failed.wav") && meetings.contains_key("failed-captures/failed.m4a"));
        }
    }
}

/// The app, a worker, `--mcp`, `--dev` and the roles of a Claude run are one binary. Only the
/// app takes the lock of the app, so the others start beside it.
#[test]
fn the_other_starts_of_the_binary_are_no_window() {
    let s = sandbox("starts");
    let start = |args: &[&str]| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_margin"));
        environment(&mut command, &s.base);
        let mut child = command.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        // A window would stay open. Each of these ends by itself.
        let start = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(20) {
                child.kill().unwrap();
                panic!("{args:?} did not end");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // Something holds the lock of the app for the whole test.
    let lock = s.base.join("margin/locks/app");
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let held = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&lock).unwrap();
    held.lock().unwrap();
    for args in [&["--mcp", "--connection", "0123456789abcdef0123456789abcdef"][..], &["--mcp"], &["--claude-job"], &["--claude-relay"], &["--process-queue-worker"], &["--dev", "paths"]] {
        start(args);
        // A start of the app asks the one that runs to show its window.
        assert!(!s.base.join("margin/locks/show").exists(), "{args:?} started the app");
    }
    s.only_the_stand_in_ran();
}
