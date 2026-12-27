//! The voices here are tones, and the ear is a counter of waves. So a test says exactly who
//! speaks when, and no test needs a model or touches the voices of this computer.

use super::*;
use crate::audiofile::tests::temp_dir;
use std::cell::{Cell, RefCell};

const NEW: &str = "new-model";
const OLD: &str = "old-model";
/// Words for eight seconds.
const TEXT: &str = "this is a long line that somebody says in the meeting, and it goes on for some more words than that";

/// One line of a meeting: the label in the text, and the tone that sounds.
type Line = (&'static str, f32);

struct Lab {
    dir: PathBuf,
    meetings: RefCell<Vec<PathBuf>>,
}

/// Each tone is a direction of its own, so two tones have nothing in common.
fn tone(window: &[i16]) -> Vec<f32> {
    let waves = window.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() as f32;
    let place = (waves / (window.len() as f32 / 16_000.0) / 100.0).round() as usize;
    (0..12).map(|i| if i == place { 1.0 } else { 0.0 }).collect()
}

fn sound(tones: impl Iterator<Item = f32>) -> Vec<i16> {
    tones.flat_map(|hz| (0..160_000).map(move |i| ((i as f32 / 16_000.0 * hz * std::f32::consts::TAU).sin() * 8_000.0) as i16)).collect()
}

fn entry(label: &str, name: &str, how: &str) -> String {
    let (source, confidence) = how.split_once(' ').unwrap();
    format!("- speaker_label: {label}\n  name: {name}\n  confidence: {confidence}\n  source: {source}\n")
}

const USER: &str = "manual high";
const VOICE_MATCH: &str = "enrollment high";

impl Lab {
    fn new(name: &str) -> Lab {
        Lab { dir: temp_dir(&format!("voices-again-{name}")), meetings: Default::default() }
    }

    fn db(&self) -> VoiceConnection {
        voice::open_db_at(&self.dir.join("voices.db")).unwrap()
    }

    /// A voice that an earlier Margin saved.
    fn saved(&self, name: &str) {
        self.sample(name, OLD, vec![0.3; 12]);
    }

    fn sample(&self, name: &str, model: &str, embedding: Vec<f32>) {
        let made = Made { embedding, secs: 9.0, parts: 3, from: vec![] };
        voice::insert_voice_sample(&self.db(), &made.sample(&voice::person_slug(name), name, model)).unwrap();
    }

    /// A meeting with one line for each ten seconds. A later one is newer.
    fn meeting(&self, file: &str, map: &str, lines: &[Line]) -> PathBuf {
        let md = self.dir.join(format!("{file}.md"));
        self.write(&md, map, lines);
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut wav = hound::WavWriter::create(md.with_extension("wav"), spec).unwrap();
        sound(lines.iter().map(|l| l.1)).into_iter().for_each(|s| wav.write_sample(s).unwrap());
        wav.finalize().unwrap();
        self.meetings.borrow_mut().insert(0, md.clone());
        md
    }

    fn write(&self, md: &Path, map: &str, lines: &[Line]) {
        let text: String = lines.iter().enumerate().map(|(i, (who, _))| format!("[{who} {}:{:02}] {TEXT}\n", i / 6, i % 6 * 10)).collect();
        std::fs::write(md, format!("---\ntitle: T\ntype: meeting\ndate: 2026-12-01T10:00:00Z\nspeaker_map:\n{map}---\n\n## Transcript\n\n{text}")).unwrap();
    }

    fn run_with(&self, ear: Ear, turn: &dyn Fn() -> bool) -> bool {
        let listener = Listener { ear, turn, go_on: || true, scratch: Some(self.dir.join("part.wav")), failed: false };
        let mut work = Work { db: self.dir.join("voices.db"), tried: self.dir.join("tried.json"), model: NEW.into(), limit: 0.65, meetings: self.meetings.borrow().clone(), listener };
        work.run().is_ok()
    }

    fn run(&self) {
        assert!(self.run_with(&mut |w| Ok(tone(w)), &|| true));
    }

    fn standing(&self, name: &str) -> Option<Standing> {
        let people = people_with(&self.db(), NEW, &tried(&self.dir.join("tried.json"), NEW));
        assert!(people.iter().filter(|p| p.name == name).count() < 2, "one row for each person");
        people.into_iter().find(|p| p.name == name).map(|p| p.standing)
    }

    /// The tone of the new voice, in hundreds of hertz.
    fn voice_of(&self, name: &str) -> Option<usize> {
        let voice = voice::active_profile(&self.db(), &voice::person_slug(name), NEW).unwrap()?;
        voice.embedding.iter().position(|x| *x > 0.99)
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn two_people() -> (String, Vec<Line>) {
    let map = entry("SPEAKER_1", "Priya", USER) + &entry("SPEAKER_2", "Sam", USER);
    (map, [("Priya", 200.0), ("Sam", 500.0)].repeat(4))
}

#[test]
fn each_person_gets_the_voice_of_their_own_lines() {
    let lab = Lab::new("right");
    ["Priya", "Sam"].iter().for_each(|n| { lab.saved(n); });
    let (map, lines) = two_people();
    let md = lab.meeting("a", &map, &lines);
    let before = std::fs::read(&md).unwrap();
    assert_eq!(lab.standing("Priya"), Some(Standing::Waits));
    lab.run();
    assert_eq!((lab.voice_of("Priya"), lab.voice_of("Sam")), (Some(2), Some(5)));
    assert_eq!((lab.standing("Priya"), lab.standing("Sam")), (Some(Standing::Known), Some(Standing::Known)));
    // An earlier Margin still finds its voices, and the meeting is as it was.
    assert_eq!(voice::list_active_profiles(&lab.db(), OLD).unwrap().len(), 2);
    assert_eq!(std::fs::read(&md).unwrap(), before);
}

#[test]
fn a_person_with_no_saved_voice_gets_none() {
    let lab = Lab::new("consent");
    lab.saved("Priya");
    let (map, lines) = two_people();
    lab.meeting("a", &map, &lines);
    lab.run();
    assert_eq!((lab.standing("Priya"), lab.standing("Sam")), (Some(Standing::Known), None));
}

#[test]
fn a_name_that_margin_guessed_is_no_source() {
    let lab = Lab::new("guess");
    lab.saved("Priya");
    let lines = [("Priya", 700.0), ("SPEAKER_3", 300.0)].repeat(4);
    lab.meeting("matched", &entry("SPEAKER_1", "Priya", VOICE_MATCH), &lines);
    lab.meeting("one-of-each", &(entry("SPEAKER_1", "Priya", USER) + &entry("SPEAKER_3", "Priya", "llm medium")), &lines);
    lab.meeting("text-only", "", &lines);
    lab.meeting("a-side", &entry("SYSTEM", "Priya", USER), &lines);
    lab.meeting("two-names", &(entry("SPEAKER_1", "Priya", USER) + &entry("SPEAKER_1", "Sam", USER)), &lines);
    lab.run();
    assert_eq!((lab.voice_of("Priya"), lab.standing("Priya")), (None, Some(Standing::NameAgain)));
    // With one meeting where the user gave the name, only that one counts.
    lab.sample("Sam", OLD, vec![0.3; 12]);
    lab.meeting("wrong", &entry("SPEAKER_1", "Sam", VOICE_MATCH), &[("Sam", 700.0)].repeat(6));
    lab.meeting("given", &entry("SPEAKER_1", "Sam", USER), &[("Sam", 400.0)].repeat(6));
    lab.run();
    assert_eq!(lab.voice_of("Sam"), Some(4));
}

#[test]
fn a_restricted_meeting_is_no_source() {
    let lab = Lab::new("restricted");
    lab.saved("Priya");
    let (map, lines) = two_people();
    let md = lab.meeting("a", &map, &lines);
    let text = std::fs::read_to_string(&md).unwrap().replace("type: meeting\n", "type: meeting\nsensitivity: restricted\n");
    std::fs::write(&md, text).unwrap();
    lab.run();
    assert_eq!(lab.standing("Priya"), Some(Standing::NameAgain));
}

#[test]
fn parts_that_do_not_fit_together_give_no_voice() {
    let given = entry("SPEAKER_1", "Priya", USER);
    let one_meeting = Lab::new("mixed");
    one_meeting.saved("Priya");
    one_meeting.meeting("a", &given, &[("Priya", 200.0), ("Priya", 500.0)].repeat(4));
    one_meeting.run();
    assert_eq!((one_meeting.voice_of("Priya"), one_meeting.standing("Priya")), (None, Some(Standing::NameAgain)));
    // Each meeting fits in itself, and one of them has another person.
    let meetings = Lab::new("mixed-meetings");
    meetings.saved("Priya");
    meetings.meeting("a", &given, &[("Priya", 200.0)].repeat(6));
    meetings.meeting("b", &given, &[("Priya", 200.0)].repeat(6));
    meetings.meeting("c", &given, &[("Priya", 500.0)].repeat(2));
    meetings.run();
    assert_eq!((meetings.voice_of("Priya"), meetings.standing("Priya")), (None, Some(Standing::NameAgain)));
    // One line of six can be a laugh.
    let laugh = Lab::new("laugh");
    laugh.saved("Priya");
    laugh.meeting("a", &given, &[("Priya", 200.0), ("Priya", 200.0), ("Priya", 900.0), ("Priya", 200.0), ("Priya", 200.0), ("Priya", 200.0)]);
    laugh.run();
    assert_eq!(laugh.voice_of("Priya"), Some(2));
}

#[test]
fn two_people_do_not_get_the_same_voice() {
    let lab = Lab::new("same");
    ["Priya", "Sam"].iter().for_each(|n| { lab.saved(n); });
    lab.meeting("a", &entry("SPEAKER_1", "Priya", USER), &[("Priya", 200.0)].repeat(6));
    lab.meeting("b", &entry("SPEAKER_1", "Sam", USER), &[("Sam", 200.0)].repeat(6));
    lab.run();
    assert_eq!((lab.standing("Priya"), lab.standing("Sam")), (Some(Standing::Known), Some(Standing::NameAgain)));
}

#[test]
fn it_goes_on_where_it_stopped_and_tries_nobody_two_times() {
    let lab = Lab::new("resume");
    ["Asha", "Priya", "Sam"].iter().for_each(|n| { lab.saved(n); });
    let (map, lines) = two_people();
    lab.meeting("a", &map, &lines);
    let heard = Cell::new(0);
    // Asha has no meeting. Priya has four parts, and then Margin quits.
    let done = lab.run_with(&mut |w| { heard.set(heard.get() + 1); Ok(tone(w)) }, &|| heard.get() < 5);
    assert!(!done);
    assert_eq!(["Asha", "Priya", "Sam"].map(|n| lab.standing(n)), [Some(Standing::NameAgain), Some(Standing::Known), Some(Standing::Waits)]);
    heard.set(0);
    assert!(lab.run_with(&mut |w| { heard.set(heard.get() + 1); Ok(tone(w)) }, &|| true));
    assert_eq!((heard.get(), lab.voice_of("Sam")), (4, Some(5)), "only Sam was left");
    assert_eq!(voice::active_profile(&lab.db(), "priya", NEW).unwrap().unwrap().sample_count, 1);
    assert!(lab.run_with(&mut |_| panic!("nothing is left"), &|| panic!("nothing is left")));
}

#[test]
fn a_model_that_does_not_work_marks_nobody() {
    let lab = Lab::new("no-model");
    lab.saved("Priya");
    let (map, lines) = two_people();
    lab.meeting("a", &map, &lines);
    assert!(!lab.run_with(&mut |_| Err("no model".into()), &|| true));
    assert_eq!(lab.standing("Priya"), Some(Standing::Waits));
}

/// A crash in the voice model ends the whole program. It must not come back at each start.
#[test]
fn a_model_that_ends_the_program_is_not_asked_for_ever() {
    let lab = Lab::new("crash");
    ["Priya", "Sam"].iter().for_each(|n| { lab.saved(n); });
    let (map, lines) = two_people();
    lab.meeting("a", &map, &lines);
    // A Quit while it waits is no crash, however often it happens.
    for _ in 0..3 {
        let heard = Cell::new(0);
        assert!(!lab.run_with(&mut |w| { heard.set(heard.get() + 1); Ok(tone(w)) }, &|| heard.get() < 2));
    }
    let start = || {
        let mut ear = |w: &[i16]| if tone(w)[2] == 1.0 { panic!("the model crashed") } else { Ok(tone(w)) };
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lab.run_with(&mut ear, &|| true)))
    };
    assert!(start().is_err());
    assert_eq!(lab.standing("Priya"), Some(Standing::Waits), "one end of the program can be a Quit");
    assert!(start().is_err());
    assert_eq!((lab.standing("Priya"), lab.standing("Sam")), (Some(Standing::NameAgain), Some(Standing::Waits)));
    assert!(start().unwrap());
    assert_eq!((lab.standing("Priya"), lab.standing("Sam")), (Some(Standing::NameAgain), Some(Standing::Known)));
}

/// The sound of a phone recording needs space on the disk for a moment.
#[test]
fn a_file_that_cannot_be_written_now_marks_nobody() {
    let lab = Lab::new("disk");
    lab.saved("Priya");
    let (map, lines) = two_people();
    let md = lab.meeting("a", &map, &lines);
    std::fs::remove_file(md.with_extension("wav")).unwrap();
    std::fs::write(md.with_extension("m4a"), include_bytes!("../testdata/tone.m4a")).unwrap();
    // A folder with the name of the file: the system refuses to write it.
    std::fs::create_dir(lab.dir.join("part.wav")).unwrap();
    lab.run();
    assert_eq!(lab.standing("Priya"), Some(Standing::Waits));
    // Now it can be written, and there is no speech of Priya in it.
    std::fs::remove_dir(lab.dir.join("part.wav")).unwrap();
    lab.run();
    assert_eq!(lab.standing("Priya"), Some(Standing::NameAgain));
}

/// Another program can keep a file for itself.
#[cfg(windows)]
#[test]
fn audio_that_cannot_be_read_now_marks_nobody() {
    use std::os::windows::fs::OpenOptionsExt;
    let lab = Lab::new("locked");
    lab.saved("Priya");
    let (map, lines) = two_people();
    let md = lab.meeting("a", &map, &lines);
    for file in [md.with_extension("wav"), md] {
        let alone = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        lab.run();
        assert_eq!(lab.standing("Priya"), Some(Standing::Waits), "{file:?}");
        drop(alone);
    }
    lab.run();
    assert_eq!(lab.standing("Priya"), Some(Standing::Known));
}

/// The folder of the meetings can be on a disk that is not there.
#[test]
fn a_list_with_no_meeting_marks_nobody() {
    let lab = Lab::new("no-list");
    lab.saved("Priya");
    lab.run();
    assert_eq!(lab.standing("Priya"), Some(Standing::Waits));
}

#[test]
fn the_sound_that_a_crash_left_goes_at_the_next_start() {
    let lab = Lab::new("left");
    let decoder_makes = lab.dir.join(format!("{SCRATCH}.wav")).with_extension("again.part");
    for file in [lab.dir.join(format!("{SCRATCH}.wav")), decoder_makes, lab.dir.join("voices-again.json"), lab.dir.join("other.part")] {
        std::fs::write(file, "x").unwrap();
    }
    remove_old_scratch(&lab.dir);
    let mut left: Vec<_> = std::fs::read_dir(&lab.dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["other.part", "voices-again.json"]);
}

#[test]
fn a_person_with_no_kept_audio_is_named_once_more() {
    let lab = Lab::new("no-audio");
    ["Priya", "Sam"].iter().for_each(|n| { lab.saved(n); });
    let (map, lines) = two_people();
    let md = lab.meeting("a", &map, &lines);
    std::fs::remove_file(md.with_extension("wav")).unwrap();
    lab.run();
    assert_eq!((lab.standing("Priya"), lab.standing("Sam")), (Some(Standing::NameAgain), Some(Standing::NameAgain)));
    // The user names Priya in a new meeting, so there is a voice of the new model.
    lab.sample("Priya", NEW, tone(&sound([200.0].into_iter())));
    assert_eq!(lab.standing("Priya"), Some(Standing::Known));
}

#[test]
fn a_person_who_is_deleted_while_it_runs_does_not_come_back() {
    let lab = Lab::new("deleted");
    ["Priya", "Sam"].iter().for_each(|n| { lab.saved(n); });
    let (map, lines) = two_people();
    lab.meeting("a", &map, &lines);
    lab.meeting("b", &entry("SPEAKER_1", "Priya", USER), &[("Priya", 200.0)].repeat(4));
    let deleted = Cell::new(false);
    let mut ear = |w: &[i16]| {
        if !deleted.replace(true) {
            voice::delete_profile(&lab.db(), "priya").unwrap();
        }
        Ok(tone(w))
    };
    assert!(lab.run_with(&mut ear, &|| true));
    assert_eq!((lab.standing("Priya"), lab.standing("Sam")), (None, Some(Standing::Known)));
    assert!(!std::fs::read_to_string(lab.dir.join("tried.json")).unwrap_or_default().contains("priya"));
}

#[test]
fn a_name_that_is_corrected_while_it_runs_counts_as_corrected() {
    let lab = Lab::new("corrected");
    ["Priya", "Sam"].iter().for_each(|n| { lab.saved(n); });
    let lines = [("Priya", 200.0)].repeat(6);
    let md = lab.meeting("a", &entry("SPEAKER_1", "Priya", USER), &lines);
    let corrected = Cell::new(false);
    let mut ear = |w: &[i16]| {
        if !corrected.replace(true) {
            lab.write(&md, &entry("SPEAKER_1", "Maya", USER), &[("Maya", 200.0)].repeat(6));
        }
        Ok(tone(w))
    };
    assert!(lab.run_with(&mut ear, &|| true));
    assert_eq!((lab.voice_of("Priya"), lab.standing("Priya")), (None, Some(Standing::NameAgain)));
}

/// Windows sets this mark on a file that OneDrive keeps in the cloud.
#[cfg(windows)]
#[test]
fn audio_that_is_only_in_the_cloud_is_not_opened() {
    let lab = Lab::new("cloud");
    lab.saved("Priya");
    let (map, lines) = two_people();
    let wav = lab.meeting("a", &map, &lines).with_extension("wav");
    assert!(std::process::Command::new("attrib").arg("+O").arg(&wav).status().unwrap().success());
    assert!(!is_here(&wav));
    assert!(lab.run_with(&mut |_| panic!("the file was read"), &|| true));
    assert_eq!(lab.standing("Priya"), Some(Standing::NameAgain));
}

#[test]
fn a_part_is_inside_the_time_of_its_line() {
    let long = "x".repeat(240);
    let file = |lines: &str| format!("---\ntitle: T\nspeaker_map:\n{}---\n\n## Transcript\n\n{lines}", entry("SPEAKER_2", "Priya", USER));
    let got = parts(&file(&format!("[SPEAKER_0 0:00] [MICROPHONE] {long}\n[Priya 0:10] [SYSTEM] {long}\n[SPEAKER_0 0:15] [MICROPHONE] no\n[SPEAKER_2 0:20] {long}\n[Priya 0:50] short\n[Priya 1:00] {long}\n[SPEAKER_0 1:03] {long}\n")), "priya");
    // Five seconds to the next line, less the one second in which the line can start. A long
    // line gives six seconds, a short text gives nothing, and so does a gap of three seconds.
    assert_eq!(got, [Part { side: Side::Both, from: 21.0, secs: 6.0 }, Part { side: Side::Call, from: 11.0, secs: 4.0 }]);
}

#[test]
fn a_part_of_any_wav_becomes_16_khz_mono() {
    let lab = Lab::new("wav");
    let wav = lab.dir.join("a.wav");
    let spec = hound::WavSpec { channels: 2, sample_rate: 48_000, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut out = hound::WavWriter::create(&wav, spec).unwrap();
    for i in 0..48_000 * 4 {
        let hz = if i < 96_000 { 200.0 } else { 500.0 };
        let x = (i as f32 / 48_000.0 * hz * std::f32::consts::TAU).sin() * 0.4;
        out.write_sample(x).unwrap();
        out.write_sample(x).unwrap();
    }
    out.finalize().unwrap();
    let heard = |from: f64| {
        let part = read_part(&wav, from, 1.5).unwrap().unwrap();
        assert_eq!(part.len(), 24_000);
        tone(&part.iter().map(|x| (x * 32_767.0) as i16).collect::<Vec<_>>()).iter().position(|x| *x == 1.0)
    };
    assert_eq!((heard(0.2), heard(2.2)), (Some(2), Some(5)));
    assert!(read_part(&wav, 3.0, 1.5).unwrap().is_none(), "the file ends before the part does");
}

#[test]
fn silence_and_cut_off_sound_are_not_clear() {
    let voice: Vec<f32> = sound([200.0].into_iter()).iter().map(|s| f32::from(*s) / 32_768.0).collect();
    assert!(clearness(&voice[..48_000]).unwrap() > 0.9);
    let mostly_quiet: Vec<f32> = (0..48_000).map(|i| if i < 12_000 { voice[i] } else { 0.0 }).collect();
    assert_eq!(clearness(&mostly_quiet), None);
    let cut: Vec<f32> = voice[..48_000].iter().map(|s| (s * 9.0).clamp(-1.0, 1.0)).collect();
    assert_eq!(clearness(&cut), None);
}

/// A phone recording that Margin keeps as m4a. Reading ends soon after a recording starts.
#[test]
fn a_decoder_stops_when_it_is_told_to() {
    let lab = Lab::new("decoder");
    let source = lab.dir.join("a.m4a");
    std::fs::write(&source, include_bytes!("../testdata/tone.m4a")).unwrap();
    let wav = lab.dir.join("a.part.wav");
    assert!(decode::to_wav_while(&source, &wav, 60.0, || false).is_err());
    assert!(decode::to_wav_while(&source, &wav, 60.0, || true).unwrap() > 0.0);
}

/// By hand, with the real voice model and synthetic speech (docs/research/voices-again.md):
/// `MARGIN_VOICES_LAB=<meetings> MARGIN_VOICES_MODELS=<diarization models> cargo test voices_lab -- --ignored --nocapture`.
/// The meetings `m-*` are the sources, and each `test-*` has the same people again.
#[test]
#[ignore = "needs the voice model and a folder of synthetic meetings"]
fn voices_lab() {
    let folder = PathBuf::from(std::env::var_os("MARGIN_VOICES_LAB").expect("MARGIN_VOICES_LAB"));
    let mut cfg = minutes_core::config::Config::default();
    cfg.diarization.model_path = std::env::var_os("MARGIN_VOICES_MODELS").expect("MARGIN_VOICES_MODELS").into();
    let mut session = SpeakerEmbeddingSession::load(&cfg).unwrap();
    let mut heard: Vec<(String, String, Vec<f32>)> = Vec::new();
    let mut files: Vec<PathBuf> = library::meeting_files_in(&folder);
    files.sort_by_key(|p| std::cmp::Reverse(p.file_name().map(|n| n.to_owned())));
    let names = |path: &Path| -> BTreeSet<String> { library::transcript_of(&fsutil::read_meeting(path).unwrap()).1.into_iter().map(|n| n.name).collect() };
    let lab = Lab::new("lab");
    for path in &files {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        for person in names(path) {
            let mut listener = Listener { ear: &mut |w| session.extract_window(w).map_err(|e| e.to_string()), turn: &|| true, go_on: || true, scratch: Some(lab.dir.join("part.wav")), failed: false };
            let parts = parts(&fsutil::read_meeting(path).unwrap(), &voice::person_slug(&person));
            let Ok((_, voices)) = listener.hear(path, &parts) else { panic!() };
            heard.extend(voices.into_iter().map(|v| (name.clone(), person.clone(), v)));
            if name.starts_with("m-") {
                lab.saved(&person);
            }
        }
    }
    let clean: Vec<_> = heard.iter().filter(|h| h.1.starts_with("Person")).collect();
    let mut like: BTreeMap<&str, Vec<f32>> = BTreeMap::new();
    for (i, a) in clean.iter().enumerate() {
        for b in &clean[i + 1..] {
            let kind = match (a.1 == b.1, a.0 == b.0) {
                (true, true) => "same person, same meeting",
                (true, false) => "same person, other meeting",
                (false, true) => "two people, same meeting",
                (false, false) => "two people, other meeting",
            };
            like.entry(kind).or_default().push(voice::cosine_similarity(&a.2, &b.2));
        }
    }
    for (kind, mut list) in like {
        list.sort_by(f32::total_cmp);
        let at = |q: f64| list[((list.len() - 1) as f64 * q) as usize];
        println!("{kind}: n {} min {:.2} 5% {:.2} middle {:.2} 95% {:.2} max {:.2}", list.len(), at(0.0), at(0.05), at(0.5), at(0.95), at(1.0));
    }
    *lab.meetings.borrow_mut() = files.iter().filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("m-")).cloned().collect();
    let started = Instant::now();
    assert!(lab.run_with(&mut |w| session.extract_window(w).map_err(|e| e.to_string()), &|| true));
    println!("the work took {:?}", started.elapsed());
    for person in people_with(&lab.db(), NEW, &tried(&lab.dir.join("tried.json"), NEW)) {
        println!("{}: {:?}", person.name, person.standing);
    }
    // Each voice against the same people in a meeting that it does not come from.
    let voices = voice::list_active_profiles(&lab.db(), NEW).unwrap();
    let (mut right, mut wrong, mut none) = (0, 0, 0);
    for path in files.iter().filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("test-")) {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        for person in names(path) {
            let parts: Vec<&Vec<f32>> = heard.iter().filter(|h| h.0 == name && h.1 == person).map(|h| &h.2).collect();
            let there = mean(&parts);
            let best = voices.iter().map(|v| (voice::cosine_similarity(&v.embedding, &there), &v.name)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
            match best {
                (like, who) if like >= 0.65 && *who == person => right += 1,
                (like, _) if like >= 0.65 => wrong += 1,
                _ => none += 1,
            }
            println!("{name} {person}: {best:?}");
        }
    }
    println!("right {right}, wrong {wrong}, no name {none}");
}
