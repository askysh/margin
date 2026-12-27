//! Makes the saved voices again from kept audio, after an update that brings a new voice model
//! (DECISIONS.md D144).
//!
//! Why: a saved voice is a list of numbers from one voice model. The model of core v0.46 gives
//! other numbers, so it matches no voice that an earlier Margin saved. The audio of the
//! meetings is often still there, and the user already said who is who in it.
//!
//! - Only a name that the user gave counts. A meeting where Margin guessed the name of this
//!   person is no source, because a wrong guess would become a voice.
//! - The parts of one person must fit together, also from one meeting to the next. If they do
//!   not, the person gets no voice, and Settings asks for the name once more.
//! - It is work that can wait: one thread with low priority, that stops for a recording, for a
//!   meeting that is processed and on battery.
//! - The database says what is done. So after a Quit or a crash it goes on with the next
//!   person. One small file has the people with no voice, so that nobody is tried two times.
//! - A file that cannot be read now, or a full disk, says nothing about a person. They wait for
//!   the next start. A voice model that ends the whole program is a reason to give up: the
//!   small file also says for whom the model works at this moment.
//! - It reads the meetings and their audio, and it changes neither. The voices of the earlier
//!   model stay, so an earlier Margin still knows them.

use crate::library::{self, Turn};
use crate::people::{self, Named, Source};
use crate::speakers::parse_ts;
use crate::opusfile::Fault;
use crate::{corecfg, decode, events, fsutil, inbox, moves, paths, processing};
use minutes_core::diarize::SpeakerEmbeddingSession;
use minutes_core::voice::{self, TrustClass, VoiceConnection, VoiceSampleInput};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The start of Margin comes first.
const AFTER_START: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_millis(250);
/// Margin ended so many times while the model listened to this person. One time can be a Quit.
const MOST_ENDS: u32 = 2;

/// The time of a line has no part of a second. So its speech can start up to one second later,
/// and before that it can still be the person of the line before.
const LINE_STARTS_WITHIN: f64 = 1.0;
/// Nobody says more letters in a second for long. So after this time the line can be over.
const LETTERS_PER_SEC: f64 = 12.0;
const MIN_PART_SECS: f64 = 3.0;
const MAX_PART_SECS: f64 = 6.0;

/// How many of the longest lines of a meeting are read, and how many of the clearest count.
const READ_IN_MEETING: usize = 12;
const PARTS_IN_MEETING: usize = 6;
const MIN_PARTS_IN_MEETING: usize = 2;
const MEETINGS: usize = 3;
const MIN_PARTS: usize = 4;

/// Two parts are one voice from this likeness. docs/research/voices-again.md has the numbers.
const SAME_VOICE: f32 = 0.50;
/// So many of the parts must be the voice. One or two can be a laugh, or two people at once.
const MUST_FIT: f64 = 0.75;

/// A compressed recording becomes a WAV for a moment. Two hours are at most 700 MB.
const MAX_DECODED_SECS: f64 = 2.0 * 3600.0;

/// One writer of the voices at a time in this process. A voice that the user deletes must not
/// come back from work that started before.
pub fn hold() -> MutexGuard<'static, ()> {
    static VOICES: Mutex<()> = Mutex::new(());
    VOICES.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- who

/// Where a saved voice stands.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Standing {
    /// The voice is of the current model.
    Known,
    /// Margin still has to make it again.
    Waits,
    /// Margin could not make it again. The user must name the person once more.
    NameAgain,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Person {
    pub slug: String,
    pub name: String,
    pub samples: u32,
    pub standing: Standing,
}

/// The people that were tried and have no voice. It has no voice data.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Tried {
    model: String,
    name_again: BTreeSet<String>,
    /// How often the model started on a person and did not come back.
    #[serde(default)]
    started: BTreeMap<String, u32>,
}

impl Tried {
    fn gave_up(&self, slug: &str) -> bool {
        self.name_again.contains(slug) || self.started.get(slug).is_some_and(|times| *times >= MOST_ENDS)
    }
}

fn tried_path() -> PathBuf {
    paths::state_dir().join("voices-again.json")
}

fn tried(file: &Path, model: &str) -> Tried {
    let saved: Option<Tried> = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    saved.filter(|t| t.model == model).unwrap_or_else(|| Tried { model: model.into(), ..Default::default() })
}

fn keep(file: &Path, tried: &Tried) {
    let bytes = serde_json::to_vec(tried).unwrap_or_default();
    if let Err(error) = fsutil::write_atomic(file, &bytes, Some(0o600)) {
        tracing::warn!(%error, "the list of voices to name again was not saved");
    }
}

/// Before (`true`) and after (`false`) the model listens to a person.
fn note_work(file: &Path, model: &str, slug: &str, starts: bool) {
    let _hold = hold();
    let mut tried = tried(file, model);
    if starts {
        *tried.started.entry(slug.into()).or_default() += 1;
    } else {
        tried.started.remove(slug);
    }
    keep(file, &tried);
}

/// The name of the model that every saved voice must have.
pub fn voice_model() -> &'static str {
    voice::model_version(&crate::speakermodel::for_voices(minutes_core::config::Config::default()))
}

/// Every person with a saved voice, one time each.
pub fn people(conn: &VoiceConnection, model: &str) -> Vec<Person> {
    people_with(conn, model, &tried(&tried_path(), model))
}

fn people_with(conn: &VoiceConnection, model: &str, tried: &Tried) -> Vec<Person> {
    let mut out: Vec<Person> = Vec::new();
    for p in voice::list_profiles_for_display(conn).unwrap_or_default() {
        let known = p.model_version == model;
        let standing = match (known, tried.gave_up(&p.person_slug)) {
            (true, _) => Standing::Known,
            (_, true) => Standing::NameAgain,
            _ => Standing::Waits,
        };
        let person = Person { slug: p.person_slug, name: p.name, samples: p.sample_count, standing };
        match out.iter_mut().find(|o| o.slug == person.slug) {
            Some(other) if known => *other = person,
            Some(_) => {}
            None => out.push(person),
        }
    }
    out
}

/// The user deleted this voice.
pub fn forget(slug: &str) {
    let file = tried_path();
    let model = voice_model();
    let mut tried = tried(&file, model);
    if tried.name_again.remove(slug) | tried.started.remove(slug).is_some() {
        keep(&file, &tried);
    }
}

// ---------------------------------------------------------------- where

#[derive(Debug, Clone, Copy, PartialEq)]
enum Side {
    Microphone,
    Call,
    Both,
}

/// A piece of the recording in which only this person speaks, by the times of the lines.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    side: Side,
    from: f64,
    secs: f64,
}

/// Where this person speaks in a meeting, the longest part first. Empty when the meeting is not
/// a safe source for the voice of this person.
fn parts(content: &str, slug: &str) -> Vec<Part> {
    // Core never keeps voice data of a restricted meeting.
    if library::is_restricted(content) {
        return vec![];
    }
    let (turns, map) = library::transcript_of(content);
    let given: Vec<&Named> = map.iter().filter(|n| voice::person_slug(&n.name) == slug).collect();
    let by_user = given.iter().all(|n| n.source == Source::User && !map.iter().any(|m| m.label == n.label && m.name != n.name));
    if !by_user || !given.iter().any(|n| !people::is_side_or_unknown(&n.label)) {
        return vec![];
    }
    let theirs = |label: &str| voice::person_slug(label) == slug || given.iter().any(|n| n.label == label);
    let starts: Vec<f64> = turns.iter().map(|t| parse_ts(&t.ts)).collect();
    let mut parts: Vec<Part> = Vec::new();
    for (i, turn) in turns.iter().enumerate().filter(|(_, t)| t.speaker.as_deref().is_some_and(theirs)) {
        let next = starts.get(i + 1).copied().unwrap_or(f64::MAX);
        let said = turn.text.chars().count() as f64 / LETTERS_PER_SEC;
        let secs = (next - starts[i]).min(said) - LINE_STARTS_WITHIN;
        if secs >= MIN_PART_SECS {
            parts.push(Part { side: side(turn), from: starts[i] + LINE_STARTS_WITHIN, secs: secs.min(MAX_PART_SECS) });
        }
    }
    parts.sort_by(|a, b| b.secs.total_cmp(&a.secs).then(a.from.total_cmp(&b.from)));
    parts
}

fn side(turn: &Turn) -> Side {
    match turn.source.as_deref().or(turn.speaker.as_deref()) {
        Some("MICROPHONE") => Side::Microphone,
        Some("SYSTEM") => Side::Call,
        _ => Side::Both,
    }
}

// ---------------------------------------------------------------- the sound

/// Reading a file that is only in the cloud makes the service download it.
fn is_here(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && !inbox::is_only_in_cloud(&m))
}

/// The system could not read or write a file. It can work at the next start. An error with no
/// number of the system is about a damaged file, and that stays.
fn can_work_later(error: &std::io::Error) -> bool {
    error.raw_os_error().is_some()
}

/// `secs` seconds of a WAV from `from`, as mono at 16 kHz. Only this part of the file is read.
/// None when the file has no such part.
fn read_part(wav: &Path, from: f64, secs: f64) -> Result<Option<Vec<f32>>, hound::Error> {
    let mut reader = hound::WavReader::open(wav)?;
    let spec = reader.spec();
    let rate = f64::from(spec.sample_rate.max(1));
    let (at, frames) = ((from * rate) as u32, (secs * rate) as u32);
    if at.checked_add(frames).is_none_or(|end| end > reader.duration()) {
        return Ok(None);
    }
    reader.seek(at)?;
    let channels = usize::from(spec.channels.max(1));
    let count = frames as usize * channels;
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().take(count).collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let full = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
            reader.samples::<i32>().take(count).map(|s| s.map(|s| s as f32 / full)).collect::<Result<_, _>>()?
        }
    };
    let mono: Vec<f32> = samples.chunks_exact(channels).map(|f| f.iter().sum::<f32>() / channels as f32).collect();
    Ok(Some(at_16k(mono, rate)))
}

fn at_16k(mono: Vec<f32>, rate: f64) -> Vec<f32> {
    let step = rate / 16_000.0;
    if step == 1.0 || mono.is_empty() {
        return mono;
    }
    let sample = |i: usize| mono[i.min(mono.len() - 1)];
    (0..(mono.len() as f64 / step) as usize)
        .map(|n| {
            let place = n as f64 * step;
            let (i, part) = (place as usize, place.fract() as f32);
            sample(i) + (sample(i + 1) - sample(i)) * part
        })
        .collect()
}

/// How much of the part is speech, from 0 to 1. None when it is mostly quiet or too loud for
/// the recording.
fn clearness(samples: &[f32]) -> Option<f32> {
    let level = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt();
    let cut = samples.iter().filter(|s| s.abs() >= 0.99).count();
    let floor = level(samples) * 0.3;
    let frames = samples.chunks_exact(320);
    let speech = frames.clone().filter(|f| level(f) >= floor).count() as f32 / frames.len().max(1) as f32;
    (cut * 20 <= samples.len() && speech >= 0.5).then_some(speech)
}

// ---------------------------------------------------------------- one voice

/// The voice in these parts, one list for each meeting. None when they are too few, or when they
/// do not fit together. Then it is not certain whose voice it would be.
fn one_voice(meetings: &[Vec<Vec<f32>>]) -> Option<Vec<f32>> {
    let all: Vec<&Vec<f32>> = meetings.iter().flatten().collect();
    if all.len() < MIN_PARTS {
        return None;
    }
    let same = |a: &[f32], b: &[f32]| voice::cosine_similarity(a, b) >= SAME_VOICE;
    let middle = *all.iter().max_by_key(|a| all.iter().filter(|b| same(a, b)).count())?;
    let fits = |part: &&Vec<f32>| same(middle, part);
    let fitting: Vec<&Vec<f32>> = all.iter().copied().filter(fits).collect();
    let in_each = meetings.iter().all(|m| m.iter().filter(fits).count() * 2 > m.len());
    if (fitting.len() as f64) < all.len() as f64 * MUST_FIT || !in_each {
        return None;
    }
    Some(mean(&fitting))
}

fn length(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt().max(f32::EPSILON)
}

fn mean(parts: &[&Vec<f32>]) -> Vec<f32> {
    let mut sum = vec![0f32; parts.first().map_or(0, |p| p.len())];
    for part in parts {
        let length = length(part);
        sum.iter_mut().zip(part.iter()).for_each(|(s, x)| *s += x / length);
    }
    let length = length(&sum);
    sum.iter().map(|x| x / length).collect()
}

/// A voice that was made from kept audio.
#[derive(Debug)]
struct Made {
    embedding: Vec<f32>,
    secs: f64,
    parts: usize,
    /// The meetings it came from, and what was read in them.
    from: Vec<(PathBuf, Vec<Part>)>,
}

impl Made {
    /// The user can correct a name while this ran. Then the parts are not the same ones.
    fn is_still_true(&self, slug: &str) -> bool {
        self.from.iter().all(|(path, was)| fsutil::read_meeting(path).is_ok_and(|content| parts(&content, slug) == *was))
    }

    fn sample(self, slug: &str, name: &str, model: &str) -> VoiceSampleInput {
        VoiceSampleInput {
            person_slug: slug.into(),
            name: name.into(),
            embedding: self.embedding,
            model_id: model.into(),
            trust_class: TrustClass::ManuallyConfirmed,
            meeting_path: self.from.first().map(|(path, _)| path.display().to_string()),
            sidecar_speaker: None,
            capture_source: Some("margin-kept-audio".into()),
            speech_seconds: self.secs,
            segment_count: self.parts as u32,
            quality_json: None,
            similarity: None,
            top2_margin: None,
            threshold_version: None,
            sensitivity: "normal".into(),
            created_at: None,
        }
    }
}

// ---------------------------------------------------------------- the work

/// The work did not end: Margin quits, or the voice model does not work now.
struct Stopped;

enum Outcome {
    Voice(Made),
    /// No kept audio, too little of it, or parts that do not fit together.
    NoVoice,
    /// The same, but a file could not be read or written now.
    NotNow,
    /// The user changed a meeting while it was read.
    Changed,
}

/// Turns one part into the numbers of a voice.
type Ear<'a> = &'a mut dyn FnMut(&[i16]) -> Result<Vec<f32>, String>;

struct Listener<'a> {
    ear: Ear<'a>,
    /// Waits for a good moment. False ends the work.
    turn: &'a dyn Fn() -> bool,
    /// The same question for the decoder, which cannot wait: it stops.
    go_on: fn() -> bool,
    /// The WAV of a compressed recording, for a moment. None: read no compressed recording.
    scratch: Option<PathBuf>,
    /// A file could not be read or written while this person was heard.
    failed: bool,
}

impl Listener<'_> {
    fn wait(&self) -> Result<(), Stopped> {
        if (self.turn)() { Ok(()) } else { Err(Stopped) }
    }

    /// The voice of one person from these meetings, the newest first.
    fn make(&mut self, slug: &str, meetings: &[PathBuf]) -> Result<Outcome, Stopped> {
        self.failed = false;
        let mut heard: Vec<Vec<Vec<f32>>> = Vec::new();
        let mut made = Made { embedding: vec![], secs: 0.0, parts: 0, from: vec![] };
        // To decode a compressed recording is most of the work, so those come last.
        let (plain, compressed): (Vec<_>, Vec<_>) = meetings.iter().map(|p| moves::follow(p)).partition(|p| is_here(&p.with_extension("wav")));
        for path in plain.into_iter().chain(compressed) {
            self.wait()?;
            let content = match fsutil::read_meeting(&path) {
                Ok(content) => content,
                Err(error) => {
                    self.failed |= can_work_later(&error);
                    continue;
                }
            };
            let parts = parts(&content, slug);
            let (secs, voices) = self.hear(&path, &parts)?;
            if voices.len() < MIN_PARTS_IN_MEETING {
                continue;
            }
            made.secs += secs;
            made.parts += voices.len();
            made.from.push((path, parts));
            heard.push(voices);
            if heard.len() == MEETINGS {
                break;
            }
        }
        let Some(embedding) = one_voice(&heard) else {
            return Ok(if self.failed { Outcome::NotNow } else { Outcome::NoVoice });
        };
        made.embedding = embedding;
        Ok(if made.is_still_true(slug) { Outcome::Voice(made) } else { Outcome::Changed })
    }

    /// The clearest parts of one meeting: their seconds, and the numbers of each one.
    fn hear(&mut self, meeting: &Path, parts: &[Part]) -> Result<(f64, Vec<Vec<f32>>), Stopped> {
        let nothing = Ok((0.0, vec![]));
        if parts.len() < MIN_PARTS_IN_MEETING {
            return nothing;
        }
        let wav = meeting.with_extension("wav");
        let decoded = if is_here(&wav) { None } else { self.decode(meeting)? };
        let mix = match &decoded {
            Some(scratch) => scratch.0.clone(),
            None if is_here(&wav) => wav,
            None => return nothing,
        };
        // The two sides of a call lie beside the mix, and each one has less of the other side.
        let one_side = |end: &str| Some(meeting.with_extension(end)).filter(|p| is_here(p));
        let (microphone, call) = (one_side("voice.wav"), one_side("system.wav"));
        let mut clear: Vec<(f32, Vec<f32>)> = Vec::new();
        for part in parts.iter().take(READ_IN_MEETING) {
            self.wait()?;
            let track = match part.side {
                Side::Microphone => microphone.as_ref(),
                Side::Call => call.as_ref(),
                Side::Both => None,
            };
            let samples = read_part(track.unwrap_or(&mix), part.from, part.secs);
            match samples {
                Ok(samples) => clear.extend(samples.and_then(|s| Some((clearness(&s)?, s)))),
                Err(hound::Error::IoError(error)) => self.failed |= can_work_later(&error),
                Err(_) => {}
            }
        }
        clear.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (mut secs, mut voices) = (0.0, Vec::new());
        for (_, samples) in clear.iter().take(PARTS_IN_MEETING) {
            // Core gives each part the same loudness, and refuses one that is almost silent.
            let Some(window) = voice::prepare_live_utterance_window(samples) else { continue };
            self.wait()?;
            let numbers = (self.ear)(&window).map_err(|error| {
                tracing::warn!(%error, "the voice model does not work, so no voice is made again now");
                Stopped
            })?;
            if numbers.iter().all(|x| x.is_finite()) && !numbers.is_empty() {
                secs += samples.len() as f64 / 16_000.0;
                voices.push(numbers);
            }
        }
        Ok((secs, voices))
    }

    /// None when there is no compressed recording that can be read here.
    fn decode(&mut self, meeting: &Path) -> Result<Option<Scratch>, Stopped> {
        let Some(wav) = self.scratch.clone() else { return Ok(None) };
        let kinds = crate::audiofile::STORED.iter().filter(|ext| **ext != "wav");
        let Some(source) = kinds.map(|ext| meeting.with_extension(ext)).find(|p| is_here(p)) else { return Ok(None) };
        loop {
            self.wait()?;
            let scratch = Scratch(wav.clone());
            match decode::to_wav_while(&source, &scratch.0, MAX_DECODED_SECS, self.go_on) {
                Ok(_) => return Ok(Some(scratch)),
                // A recording started. Begin again after it.
                Err(_) if !(self.go_on)() => continue,
                Err(fault) => {
                    self.failed |= matches!(&fault, Fault::Io(error) if can_work_later(error));
                    return Ok(None);
                }
            }
        }
    }
}

/// A file that goes away with its user.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// All voices of the earlier model.
struct Work<'a> {
    db: PathBuf,
    tried: PathBuf,
    model: String,
    /// Another person has this voice already from this likeness: the limit of core.
    limit: f32,
    /// The newest first.
    meetings: Vec<PathBuf>,
    listener: Listener<'a>,
}

impl Work<'_> {
    fn waiting(&self) -> Vec<Person> {
        let Ok(conn) = voice::open_db_at(&self.db) else { return vec![] };
        let mut people = people_with(&conn, &self.model, &tried(&self.tried, &self.model));
        people.retain(|p| p.standing == Standing::Waits);
        people.sort_by(|a, b| a.slug.cmp(&b.slug));
        people
    }

    fn run(&mut self) -> Result<(), Stopped> {
        let first = self.waiting();
        // With no meeting at all, the folder is most likely away.
        if first.is_empty() || self.meetings.is_empty() {
            return Ok(());
        }
        let (sources, all_read) = self.sources(&first)?;
        // A person whose meeting changes all the time waits for the next start of Margin.
        let mut tries: HashMap<String, u32> = HashMap::new();
        const MOST_TRIES: u32 = 3;
        while let Some(person) = self.waiting().into_iter().find(|p| tries.get(&p.slug).is_none_or(|n| *n < MOST_TRIES)) {
            *tries.entry(person.slug.clone()).or_default() += 1;
            let meetings = sources.get(&person.slug).map(Vec::as_slice).unwrap_or_default();
            match self.listen(&person.slug, meetings)? {
                Outcome::Voice(made) => self.save(&person, made),
                Outcome::NoVoice if all_read => self.no_voice(&person.slug),
                Outcome::NoVoice | Outcome::NotNow => {
                    tracing::info!("a file could not be read, so a saved voice waits for the next start");
                    tries.insert(person.slug.clone(), MOST_TRIES);
                }
                Outcome::Changed => {}
            }
            events::emit(events::VOICES, ());
        }
        Ok(())
    }

    /// The voice of one person. A note says that the model works for them: when the model ends
    /// the program, the note is still there at the next start. The note is only there while the
    /// model works, not while this waits, because the user can quit then.
    fn listen(&mut self, slug: &str, meetings: &[PathBuf]) -> Result<Outcome, Stopped> {
        let (file, model) = (&self.tried, &self.model);
        let Listener { ear, turn, go_on, scratch, .. } = &mut self.listener;
        let mut noted = |window: &[i16]| {
            note_work(file, model, slug, true);
            let numbers = ear(window);
            note_work(file, model, slug, false);
            numbers
        };
        Listener { ear: &mut noted, turn: *turn, go_on: *go_on, scratch: scratch.clone(), failed: false }.make(slug, meetings)
    }

    /// The meetings that are a safe source for each person, and if all of them could be read.
    fn sources(&self, people: &[Person]) -> Result<(BTreeMap<String, Vec<PathBuf>>, bool), Stopped> {
        let mut out: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        let mut all_read = true;
        for path in &self.meetings {
            self.listener.wait()?;
            if !is_here(path) {
                continue;
            }
            let content = match fsutil::read_meeting(path) {
                Ok(content) => content,
                Err(error) => {
                    all_read &= !can_work_later(&error);
                    continue;
                }
            };
            for person in people.iter().filter(|p| !parts(&content, &p.slug).is_empty()) {
                out.entry(person.slug.clone()).or_default().push(path.clone());
            }
        }
        Ok((out, all_read))
    }

    /// The old voice must still be there: the user can have deleted it while this ran.
    fn save(&self, person: &Person, made: Made) {
        let hold = hold();
        if !self.waiting().iter().any(|p| p.slug == person.slug) {
            return;
        }
        let Ok(conn) = voice::open_db_at(&self.db) else { return };
        let others = voice::list_active_profiles(&conn, &self.model).unwrap_or_default();
        if others.iter().any(|o| voice::cosine_similarity(&o.embedding, &made.embedding) >= self.limit) {
            // Two people with one voice: one of the two names is wrong, or both are one person.
            drop(hold);
            return self.no_voice(&person.slug);
        }
        match voice::insert_voice_sample(&conn, &made.sample(&person.slug, &person.name, &self.model)) {
            Ok(_) => tracing::info!("a saved voice was made again from kept audio"),
            Err(error) => tracing::warn!(%error, "a voice was made again and could not be saved"),
        }
    }

    fn no_voice(&self, slug: &str) {
        let _hold = hold();
        if self.waiting().iter().any(|p| p.slug == slug) {
            let mut tried = tried(&self.tried, &self.model);
            tried.name_again.insert(slug.into());
            keep(&self.tried, &tried);
        }
    }
}

// ---------------------------------------------------------------- in the app

/// Now is a good moment.
fn may_work() -> bool {
    let busy = crate::recorder::recorder().is_recording() || minutes_core::jobs::worker_active() || processing::busy();
    // None: the system does not say. Then it is most likely a computer with no battery.
    let plugged_in = || crate::power::power_source().is_none_or(|source| source == "ac");
    let ready = || {
        let cfg = corecfg::load();
        cfg.diarization.engine != "none" && crate::speakermodel::in_use() && cfg.output_dir.is_dir()
    };
    !busy && plugged_in() && ready()
}

/// The decoder asks this for each block that it reads, so the answer is kept for a moment.
fn may_go_on() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    match *last {
        Some((at, answer)) if at.elapsed() < Duration::from_millis(500) => answer,
        _ => {
            let answer = may_work();
            *last = Some((Instant::now(), answer));
            answer
        }
    }
}

fn wait_for_a_good_moment() -> bool {
    std::thread::sleep(PAUSE);
    while !may_work() {
        std::thread::sleep(LOOK_AGAIN);
    }
    true
}

/// The voice model, loaded for the first part.
fn ear() -> impl FnMut(&[i16]) -> Result<Vec<f32>, String> {
    let mut session = None;
    move |window| {
        if session.is_none() {
            session = Some(SpeakerEmbeddingSession::load(&crate::speakermodel::for_voices(corecfg::load())).map_err(|e| e.to_string())?);
        }
        session.as_mut().map_or_else(|| Err("no voice model".into()), |s| s.extract_window(window).map_err(|e| e.to_string()))
    }
}

/// The database of core, when there is one. `voice::db_path` makes its folder.
fn database() -> Option<PathBuf> {
    // On Windows the database does not follow a sandbox (AGENTS.md). So a test of the app would
    // write the voices of its meetings into the real one.
    if cfg!(windows) && std::env::var_os("MARGIN_HOME").is_some() {
        return None;
    }
    dirs::home_dir().map(|home| home.join(".minutes").join("voices.db")).filter(|db| db.is_file())
}

/// Removes the sound that a Margin that ended in the middle of a decode left in `state/`. The
/// decoder makes a second file beside the first one, with a name that starts the same.
fn remove_old_scratch(state: &Path) {
    for entry in std::fs::read_dir(state).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(SCRATCH) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

const SCRATCH: &str = "voices-again.part";

/// Start the work in the background. With nothing to do, the thread ends.
pub fn spawn() {
    let run = || {
        std::thread::sleep(AFTER_START);
        remove_old_scratch(&paths::state_dir());
        let scratch = Some(paths::state_dir().join(format!("{SCRATCH}.wav")));
        let Some(db) = database() else { return };
        lower_priority();
        let cfg = crate::speakermodel::for_voices(corecfg::load());
        let mut ear = ear();
        let mut work = Work {
            db,
            tried: tried_path(),
            model: voice::model_version(&cfg).into(),
            limit: cfg.voice.match_threshold,
            meetings: vec![],
            listener: Listener { ear: &mut ear, turn: &wait_for_a_good_moment, go_on: may_go_on, scratch, failed: false },
        };
        if work.waiting().is_empty() || !wait_for_a_good_moment() {
            return;
        }
        work.meetings = library::list().into_iter().map(|m| m.path.into()).collect();
        // It stops only when the voice model does not work. The next start tries again.
        let _ = work.run();
    };
    if let Err(error) = std::thread::Builder::new().name("margin-voices".into()).spawn(run) {
        tracing::warn!(%error, "the saved voices are not made again");
    }
}

/// The recording and every program of the user come first, also for the disk.
#[cfg(windows)]
fn lower_priority() {
    if !crate::win::background_thread() {
        tracing::debug!("could not lower the priority of the voices thread");
    }
}

#[cfg(target_os = "macos")]
fn lower_priority() {
    // SAFETY: sets the calling thread's own QoS class. No pointers are involved.
    let rc = unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0) };
    if rc != 0 {
        tracing::debug!(rc, "could not lower the priority of the voices thread");
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn lower_priority() {}

/// The voice of a person whom the user names now in a meeting of an earlier Margin. Its voice
/// data is of the earlier model, so the voice comes from the audio of that meeting. The user
/// waits for this, so it reads only a WAV. A recording comes first: then there is no voice.
pub fn from_meeting(path: &Path, name: &str) -> Option<VoiceSampleInput> {
    let no_recording = || !crate::recorder::recorder().is_recording();
    if !no_recording() || !crate::speakermodel::in_use() {
        return None;
    }
    let slug = voice::person_slug(name);
    let mut ear = ear();
    let mut listener = Listener { ear: &mut ear, turn: &no_recording, go_on: || true, scratch: None, failed: false };
    match listener.make(&slug, &[path.to_path_buf()]) {
        Ok(Outcome::Voice(made)) => Some(made.sample(&slug, name, voice_model())),
        _ => None,
    }
}

#[cfg(test)]
#[path = "voicesagain_tests.rs"]
mod tests;
