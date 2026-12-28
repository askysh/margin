//! Lines that Whisper made up, removed from a finished transcript (DECISIONS.md D71, D90, D230),
//! and the no-speech mark for a meeting with nothing real left (D91).
//!
//! Whisper writes text nobody said: it reads core's vocabulary prompt back on room noise, and
//! it writes subtitle lines from its training data on silence ("Thanks for watching",
//! "Продолжение следует..."). The summary and the title then come from those lines. Margin
//! removes them once, when a meeting has just finished (processing.rs), before the summary.
//! Every removed line goes to a hidden file beside the meeting. The meeting view shows these
//! lines, and *Put back* writes one into the transcript again (D226).

use crate::library::{parse_transcript, turn_re};
use minutes_core::markdown::{split_frontmatter, Frontmatter, OutputStatus, ProcessingWarning};
use std::path::{Path, PathBuf};

/// The transcript with prompt echoes and silence hallucinations removed. Only lines of
/// `## Transcript` can go, and every other byte stays. Returns the cleaned content and the
/// lines removed. `title`: the one that Whisper had in its prompt, or None for a meeting that
/// had none. Core names such a meeting after its first words, so its title is speech.
pub fn clean_text(content: &str, title: Option<&str>) -> (String, Vec<String>) {
    let (without_echoes, mut removed) = drop_prompt_echoes(content, title.unwrap_or_default());
    let (clean, hallucinations) = drop_silence_hallucinations(&without_echoes);
    removed.extend(hallucinations);
    (clean, removed)
}

/// What a transcript line says, without its `[speaker time]` stamp.
fn spoken(line: &str) -> Option<String> {
    let rest = line.strip_prefix('[')?;
    let close = rest.find(']')?;
    Some(rest[close + 1..].trim().to_string())
}

/// Core gives Whisper the prompt "Names and terms that may appear in this audio: <title,
/// names>. Preserve spelling exactly when heard.", and on room noise Whisper reads it back
/// (benchmark 26 Nov 2026: 8 echoes in 225 s of room tone). A line goes when it holds the
/// prompt's fixed words. A line that is only the meeting title can be real speech, also twice:
/// two people can have one speaker label. So title-only lines go only when there are at least
/// two, all with the speaker label of a line that holds the fixed words (D230).
fn drop_prompt_echoes(content: &str, title: &str) -> (String, Vec<String>) {
    let title_n = normalise(title);
    let Some(start) = content.find("\n## Transcript") else { return (content.to_string(), vec![]) };
    let (head, tail) = content.split_at(start);
    let label = |line: &str| turn_re().captures(line.trim()).and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
    let title_labels: Vec<_> = tail.lines().filter(|l| spoken(l).is_some_and(|t| !title_n.is_empty() && normalise(&t) == title_n)).map(label).collect();
    let prompt_labels: Vec<_> = tail.lines().filter(|l| spoken(l).is_some_and(|t| holds_prompt(&normalise(&t)))).map(label).collect();
    let title_echoes = title_labels.len() >= 2 && title_labels.iter().all(|l| *l == title_labels[0] && prompt_labels.contains(l));
    let mut removed = Vec::new();
    let mut last_was_echo = false;
    let kept: Vec<&str> = tail
        .split_inclusive('\n')
        .filter(|l| {
            // Core writes "[...] [repeated audio removed - N identical segments collapsed]"
            // after a line it repeated. When that line was an echo, the marker goes with it.
            if is_repeat_marker(l) {
                if last_was_echo {
                    removed.push(l.trim_end().to_string());
                    return false;
                }
                return true;
            }
            let Some(text) = spoken(l.trim_end()) else {
                last_was_echo = false;
                return true;
            };
            let t = normalise(&text);
            let echo = holds_prompt(&t) || (title_echoes && t == title_n);
            if echo {
                removed.push(l.trim_end().to_string());
            }
            last_was_echo = echo;
            !echo
        })
        .collect();
    (format!("{head}{}", kept.concat()), removed)
}

fn holds_prompt(normalised: &str) -> bool {
    normalised.contains("preserve spelling exactly") || normalised.contains("names and terms that may appear")
}

fn is_repeat_marker(line: &str) -> bool {
    line.trim_start().starts_with("[...] [repeated audio removed")
}

/// Phrases Whisper writes on silence, hum and noise, because its training data held them as
/// subtitles. Multilingual on purpose: the Russian "to be continued" came from a quiet
/// microphone in an English meeting (26 Nov 2026). A line goes only when nothing is left
/// after every phrase in it is taken out.
const SILENCE_PHRASES: &[&str] = &[
    "thanks for watching", "thank you for watching", "thank you so much for watching",
    "subscribe to my channel", "see you in the next video",
    "продолжение следует", "спасибо за просмотр", "подписывайтесь на канал",
    "vielen dank fürs zuschauen",
    "merci d'avoir regardé", "merci d'avoir regarde",
    "gracias por ver el video", "suscríbete al canal",
    "obrigado por assistir", "grazie per la visione", "bedankt voor het kijken",
    "ご視聴ありがとうございました", "チャンネル登録をお願いします", "请不要忘记订阅",
    "谢谢观看", "感谢观看", "謝謝觀看", "시청해 주셔서 감사합니다",
    "اشتركوا في القناة",
];

/// Phrases of the same kind that also end a real talk, or that people say about a product. A
/// line of these alone goes only when nothing else real is in the transcript (D226).
const SAYABLE_PHRASES: &[&str] = &[
    "thanks for listening", "thank you for listening", "please subscribe", "like and subscribe",
    "please like and subscribe", "don't forget to subscribe",
    "suscríbete", "suscribete", "チャンネル登録", "sous-titres", "sous-titrage",
];

/// Subtitle credits from Whisper's training data: how the line starts, and what else is in it.
/// People talk about subtitles too, so a start that a person can say needs the second part
/// (D230). Such a line goes, however long it is.
const SUBTITLE_CREDITS: &[(&str, &str)] = &[
    ("subtitles by", "amara.org"), ("субтитры сделал", "dimatorzok"), ("субтитры создавал", "dimatorzok"),
    ("редактор субтитров", "корректор"),
    ("untertitel im auftrag des zdf", ""), ("untertitel", "amara.org"),
    ("sous-titres", "amara.org"), ("sous-titrage", "amara.org"),
    ("subtítulos", "amara.org"), ("subtitulos", "amara.org"),
    ("legendas", "amara.org"), ("sottotitoli", "amara.org"), ("ondertitels", "amara.org"),
    ("subtítulos realizados por la comunidad", ""), ("subtitulos realizados por la comunidad", ""),
    ("legendas pela comunidade", ""), ("sottotitoli creati dalla comunità", ""), ("sottotitoli creati dalla comunita", ""),
    ("ondertitels ingediend door de amara", ""), ("字幕由", "amara.org"), ("ترجمة نانسي قنقر", ""),
    ("请不吝点赞 订阅 转发 打赏支持明镜与点点栏目", ""),
];

/// Short lines that Whisper also writes on silence but that a person can say. They go only
/// when nothing else real is in the transcript. An answer ("Yes.",
/// "No.", "Okay.") is not here: a short call can hold nothing else (D230).
const WEAK_PHRASES: &[&str] = &[
    "thank you", "thanks", "thank you very much", "thank you so much", "bye", "bye bye", "goodbye", "you",
    "so", "hmm", "mm", "uh", "um", "oh", "music", "applause", "спасибо", "музыка",
];

/// What Whisper writes in brackets for silence and noise. Other words in brackets can be a sound
/// that a person made ("(laughs)") or speech, so such a line is a weak one (`is_weak_phrase`).
const SILENCE_MARKERS: &[&str] = &["blank audio", "no audio", "no speech", "silence", "silencio", "тишина", "musique", "música", "musik", "музыка", "音楽", "音乐", "음악", "موسيقى"];
const NOISE_WORDS: &[&str] = &["music", "noise", "static"];

fn is_silence_marker(in_brackets: &str) -> bool {
    let n = normalise(in_brackets);
    let words: Vec<&str> = n.split(' ').collect();
    n.is_empty() || SILENCE_MARKERS.contains(&n.as_str()) || (words.len() <= 3 && words.iter().any(|w| NOISE_WORDS.contains(w)))
}

/// Core tags a call line's text with its capture source, `[SYSTEM] text`. That tag is real
/// (a call's remote side), so a line is judged by what follows it.
fn strip_source_tag(text: &str) -> &str {
    let text = text.trim();
    ["[MICROPHONE]", "[SYSTEM]"].iter().find_map(|tag| text.strip_prefix(tag)).unwrap_or(text).trim()
}

/// Lowercase words with no punctuation, one space between them.
fn normalise(s: &str) -> String {
    s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `[BLANK_AUDIO]`, `(music)`, `♪`: markers of silence or noise, and no words.
fn is_marker_only(text: &str) -> bool {
    is_only_brackets(text, is_silence_marker)
}

/// `(laughs)`, `(wind blowing)`, `[inaudible]`: no line that Whisper heard as words.
fn is_in_brackets(text: &str) -> bool {
    is_only_brackets(text, |_| true)
}

fn is_only_brackets(text: &str, counts: impl Fn(&str) -> bool) -> bool {
    let mut rest = text.trim();
    while let Some(first) = rest.chars().next() {
        let close = match first {
            '[' => ']',
            '(' => ')',
            '♪' | '♫' | '*' | '.' | '…' => {
                rest = rest[first.len_utf8()..].trim_start();
                continue;
            }
            _ => return false,
        };
        match rest.find(close) {
            Some(i) if counts(&rest[1..i]) => rest = rest[i + 1..].trim_start(),
            _ => return false,
        }
    }
    true
}

#[derive(PartialEq)]
enum Phrases {
    /// The line has other words, or no phrase.
    No,
    /// Only `SAYABLE_PHRASES`.
    Sayable,
    /// Only phrases, and at least one that nobody says in a meeting.
    Silence,
}

fn is_subtitle_credit(normalised: &str) -> bool {
    let line = format!("{normalised} ");
    SUBTITLE_CREDITS.iter().any(|(start, also)| {
        let start = normalise(start);
        let start = if start.chars().any(is_unspaced) { start } else { format!("{start} ") };
        line.starts_with(&start) && line.contains(&normalise(also))
    })
}

fn phrases_of(text: &str) -> Phrases {
    let n = normalise(text);
    if n.is_empty() {
        return Phrases::No;
    }
    if is_subtitle_credit(&n) {
        return Phrases::Silence;
    }
    let mut phrases: Vec<(String, Phrases)> = SILENCE_PHRASES.iter().map(|p| (normalise(p), Phrases::Silence)).chain(SAYABLE_PHRASES.iter().map(|p| (normalise(p), Phrases::Sayable))).collect();
    // "thank you so much for watching" before "thank you for watching".
    phrases.sort_by_key(|(p, _)| std::cmp::Reverse(p.chars().count()));
    let mut rest = format!(" {n} ");
    let mut found = Phrases::No;
    for (phrase, kind) in phrases {
        // A phrase in a script with spaces matches whole words only. CJK has no spaces.
        let pattern = if phrase.chars().any(is_unspaced) { phrase } else { format!(" {phrase} ") };
        while let Some(at) = rest.find(&pattern) {
            rest.replace_range(at..at + pattern.len(), " ");
            if found != Phrases::Silence {
                found = if kind == Phrases::Silence { Phrases::Silence } else { Phrases::Sayable };
            }
        }
    }
    // People say "thank you for listening" inside real sentences ("Thank you for listening,
    // any questions?"), so one word left over keeps the line (D90). Whisper strings phrases
    // together ("Thank you for watching. Please subscribe."), so a line of phrases only goes.
    if spoken_words(&rest) == 0 { found } else { Phrases::No }
}

/// A letter of a script written without spaces between words (Chinese, Japanese, Thai).
fn is_unspaced(c: char) -> bool {
    c.is_alphabetic() && matches!(c as u32, 0x0E00..=0x0E7F | 0x3040..=0x30FF | 0x4E00..=0x9FFF)
}

/// Words in a text, where each letter of a script without spaces counts as a word. A whole
/// Chinese sentence would otherwise count as one word.
fn spoken_words(text: &str) -> usize {
    text.split_whitespace()
        .map(|word| {
            let unspaced = word.chars().filter(|&c| is_unspaced(c)).count();
            unspaced + usize::from(word.chars().any(|c| !is_unspaced(c)))
        })
        .sum()
}

/// Whisper describes a sound in some words. More words in brackets are a sentence.
const SOUND_MAX_WORDS: usize = 4;

fn is_weak_phrase(text: &str) -> bool {
    WEAK_PHRASES.contains(&normalise(text).as_str()) || phrases_of(text) == Phrases::Sayable || (is_in_brackets(text) && word_count(text) <= SOUND_MAX_WORDS)
}

fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

/// What core writes in place of the trailing noise it trimmed. On a silent recording all of
/// the transcript is noise, so this line is all that is left, and it is not speech.
const CORE_TRAILING_NOISE_MARKER: &str = "[Recording ended - ";

/// Whisper writes lines nobody said when the microphone hears silence or noise (D90). A
/// transcript line goes when:
/// - it is only markers (`[BLANK_AUDIO]`, `(music)`, a bare `[SYSTEM]`).
/// - it is a subtitle credit, or the whole line is silence phrases (`SILENCE_PHRASES`).
/// - it is a dangling fragment that starts with "...", a credit or a silence phrase was just
///   removed, and at most 12 words and no real line are left (a silent recording yields a
///   subtitle credit and a half sentence together).
/// - it is core's trailing-noise marker and no speech is left.
/// - it is a weak phrase (`WEAK_PHRASES`, `SAYABLE_PHRASES`) or at most four words in brackets,
///   and nothing real is left (silence often becomes a lone "Thank you"). Two speakers who say
///   different phrases are a conversation.
///
/// The language of a line is no reason to remove it: one short Russian or Arabic line in an
/// English meeting can be speech (D230).
fn drop_silence_hallucinations(content: &str) -> (String, Vec<String>) {
    let Some(start) = content.find("\n## Transcript") else { return (content.to_string(), vec![]) };
    let (head, tail) = content.split_at(start);
    let lines: Vec<&str> = tail.split_inclusive('\n').collect();
    let spoken: Vec<Option<String>> = lines.iter().map(|l| turn_re().captures(l.trim()).map(|c| strip_source_tag(&c[3]).to_string())).collect();
    let made_up: Vec<bool> = spoken.iter().map(|t| t.as_deref().is_some_and(|t| phrases_of(t) == Phrases::Silence)).collect();
    let mut dropped: Vec<bool> = spoken.iter().zip(&made_up).map(|(t, made_up)| *made_up || t.as_deref().is_some_and(is_marker_only)).collect();
    let live = |dropped: &[bool]| -> Vec<(usize, String)> {
        spoken.iter().enumerate().filter(|(i, _)| !dropped[*i]).filter_map(|(i, t)| t.clone().map(|t| (i, t))).collect()
    };
    let is_fragment = |t: &str| t.starts_with("...") || t.starts_with('…');
    let remaining = live(&dropped);
    let words: usize = remaining.iter().map(|(_, t)| word_count(t)).sum();
    if made_up.contains(&true) && words <= 12 && remaining.iter().all(|(_, t)| is_fragment(t) || is_weak_phrase(t)) {
        for (i, _) in remaining.iter().filter(|(_, t)| is_fragment(t)) {
            dropped[*i] = true;
        }
    }
    let remaining = live(&dropped);
    let label = |i: usize| turn_re().captures(lines[i].trim()).and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
    let worded: Vec<_> = remaining.iter().filter(|(_, t)| !is_in_brackets(t)).collect();
    let conversation = worded.iter().any(|(i, t)| worded.iter().any(|(j, other)| label(*i) != label(*j) && normalise(t) != normalise(other)));
    if !conversation && remaining.iter().all(|(_, t)| is_weak_phrase(t)) {
        for (i, _) in &remaining {
            dropped[*i] = true;
        }
    }
    let nothing_spoken = live(&dropped).is_empty();
    let mut removed = Vec::new();
    let mut last_dropped = false;
    let kept: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(i, l)| {
            if nothing_spoken && l.trim_start().starts_with(CORE_TRAILING_NOISE_MARKER) {
                removed.push(l.trim_end().to_string());
                return false;
            }
            let marker = is_repeat_marker(l);
            let drop = if marker { last_dropped } else { dropped[*i] };
            if marker || spoken[*i].is_some() {
                last_dropped = drop;
            }
            if drop {
                removed.push(l.trim_end().to_string());
            }
            !drop
        })
        .map(|(_, l)| *l)
        .collect();
    (format!("{head}{}", kept.concat()), removed)
}

/// `clean_text` on a meeting file, under its lock. Writes only when a line goes. The removed
/// lines are first appended to the sidecar (`scrubbed_path`), so no line is lost to a wrong
/// guess, and a `processing_warnings` entry gives their count. Returns the number of lines
/// removed. `untitled`: the meeting had no title at Stop, so its title came from its words.
pub fn clean_file(path: &Path, untitled: bool) -> Result<usize, String> {
    crate::fsutil::with_file_lock(path, || {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let title = serde_yaml::from_str::<Frontmatter>(split_frontmatter(&content).0).map(|f| f.title).unwrap_or_default();
        let (cleaned, removed) = clean_text(&content, (!untitled).then_some(title.as_str()));
        if removed.is_empty() {
            return Ok(0);
        }
        let sidecar = scrubbed_path(path);
        keep_scrubbed_lines(&sidecar, &removed).map_err(|e| format!("Couldn't keep the removed lines in {}: {e}", sidecar.display()))?;
        // The lines are kept in the sidecar either way. A frontmatter that Margin cannot edit
        // safely gets the cleaned transcript without the note.
        let noted = crate::frontmatter::edit(&cleaned, |fm| fm.processing_warnings.push(removed_warning(removed.len(), &sidecar))).unwrap_or_else(|error| {
            tracing::warn!(%error, "could not note the removed lines in the meeting");
            cleaned.clone()
        });
        crate::fsutil::write_atomic(path, noted.as_bytes(), None).map_err(|e| e.to_string())?;
        Ok(removed.len())
    })
}

fn warning(reason: &str, message: String) -> ProcessingWarning {
    ProcessingWarning { step: "transcribe".into(), reason: reason.into(), timeout_secs: None, message: Some(message) }
}

fn removed_warning(lines: usize, sidecar: &Path) -> ProcessingWarning {
    let name = sidecar.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    warning(LINES_REMOVED, format!("Margin removed {lines} transcript line(s) that Whisper makes up on silence. They are kept in {name}."))
}

const LINES_REMOVED: &str = "lines_removed";
const NO_SPEECH: &str = "no_speech";

/// `.<meeting file name>.scrubbed.txt` beside the meeting: every line the scrub removed.
pub fn scrubbed_path(meeting: &Path) -> PathBuf {
    let name = meeting.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    meeting.with_file_name(format!(".{name}.scrubbed.txt"))
}

/// Appends `lines` under a timestamp. 0600, as core writes meetings: it is meeting text.
fn keep_scrubbed_lines(sidecar: &Path, lines: &[String]) -> std::io::Result<()> {
    use std::io::Write;
    // Only Margin's own regular file: never through a symlink, never into something else.
    if let Ok(meta) = std::fs::symlink_metadata(sidecar) {
        if !meta.file_type().is_file() {
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "not a regular file"));
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // The check above and the open are two steps. O_NOFOLLOW closes the gap between them.
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(sidecar)?;
    let mut text = format!("# {} removed by Margin\n", chrono::Local::now().to_rfc3339());
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    text.push('\n');
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Words left in `## Transcript`, not counting source tags.
fn transcript_words(content: &str) -> usize {
    let (_, body) = split_frontmatter(content);
    let Some(at) = body.find("## Transcript") else { return 0 };
    parse_transcript(&body[at..]).iter().map(|t| word_count(&t.text)).sum()
}

const NO_SPEECH_TITLE: &str = "No speech recorded";

/// After the scrub (D91): when the transcript has no words left, say so in the file. The
/// status becomes `no-speech` (the meeting view explains it), a `processing_warnings` entry
/// says why, and an untitled meeting gets a plain title and loses the entities that were
/// guessed from invented words. `removed` is how many lines the scrub took out: with none, an
/// empty transcript is not this function's to judge. Returns true when the meeting has no
/// speech, whether core already knew or this call found out. A title the user chose stays.
pub fn mark_no_speech(path: &Path, untitled: bool, removed: usize) -> Result<bool, String> {
    crate::fsutil::with_file_lock(path, || {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let fm: Frontmatter = serde_yaml::from_str(split_frontmatter(&content).0).map_err(|e| e.to_string())?;
        if fm.status == Some(OutputStatus::NoSpeech) {
            return Ok(true);
        }
        if removed == 0 || transcript_words(&content) > 0 {
            return Ok(false);
        }
        let marked = crate::frontmatter::edit(&content, |fm| {
            fm.status = Some(OutputStatus::NoSpeech);
            if untitled {
                fm.title = NO_SPEECH_TITLE.to_string();
                fm.entities = Default::default();
            }
            fm.processing_warnings.push(warning(NO_SPEECH, "Only lines that Whisper makes up on silence were heard, so Margin removed them.".into()));
        })
        .map_err(|e| format!("Couldn't mark the meeting as having no speech: {e}"))?;
        crate::fsutil::write_atomic(path, marked.as_bytes(), None).map_err(|e| e.to_string())?;
        Ok(true)
    })
}

/// The transcript lines that the scrub took out of this meeting, as they were in the file.
/// Core's own markers hold no words, so they are left out.
pub fn removed_lines(meeting: &Path) -> Vec<String> {
    read_sidecar(&scrubbed_path(meeting)).iter().filter(|line| turn_re().is_match(line)).cloned().collect()
}

fn read_sidecar(sidecar: &Path) -> Vec<String> {
    if !std::fs::symlink_metadata(sidecar).is_ok_and(|meta| meta.is_file()) {
        return Vec::new();
    }
    let text = std::fs::read_to_string(sidecar).unwrap_or_default();
    text.lines().filter(|line| !line.is_empty() && !(line.starts_with("# ") && line.ends_with(" removed by Margin"))).map(String::from).collect()
}

/// Seconds of a `m:ss` or `h:mm:ss` stamp.
fn turn_secs(line: &str) -> Option<u64> {
    let stamp = turn_re().captures(line.trim())?;
    stamp[2].split(':').try_fold(0u64, |secs, part| Some(secs * 60 + part.parse::<u64>().ok()?))
}

/// `content` with `line` in its transcript, before the first later line. A line that is there
/// already is not added again.
fn with_line(content: &str, line: &str) -> Result<String, String> {
    let secs = turn_secs(line).ok_or("That line has no time.")?;
    let (_, body) = split_frontmatter(content);
    let base = content.len() - body.len();
    let span = crate::library::section_spans(body).into_iter().find(|s| s.heading == "Transcript").ok_or("This meeting has no transcript.")?;
    let (mut at, mut later, mut offset) = (None, None, base + span.content_start);
    for there in content[base + span.content_start..base + span.end].split_inclusive('\n') {
        if there.trim_end() == line {
            return Ok(content.to_string());
        }
        match turn_secs(there) {
            Some(t) if t > secs && later.is_none() => later = Some(offset),
            Some(_) => at = Some(offset + there.len()),
            None => {}
        }
        offset += there.len();
    }
    let eol = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let at = later.or(at);
    let position = at.unwrap_or(base + span.end);
    let (before, after) = content.split_at(position);
    let gap = match at {
        _ if !before.ends_with('\n') => eol,
        // The heading of an empty transcript, with no blank line after it.
        None if before[..before.len() - 1].trim_end_matches('\r').ends_with("## Transcript") => eol,
        _ => "",
    };
    let updated = format!("{before}{gap}{line}{eol}{after}");
    crate::library::only_section_changed(content, &updated, "Transcript", "a section other than Transcript would change")?;
    Ok(updated)
}

/// *Put back*: `lines` go into the transcript at their time, and out of the list of removed
/// lines. The transcript is written first, so a line is never lost. A stop between the two
/// leaves the line in both, and the next *Put back* only takes it out of the list.
///
/// A meeting that was marked as having no speech has speech now, and no summary yet.
pub fn put_back(path: &Path, lines: &[String]) -> Result<(), String> {
    crate::fsutil::with_file_lock(path, || {
        let sidecar = scrubbed_path(path);
        let mut kept = read_sidecar(&sidecar);
        for line in lines {
            let at = kept.iter().position(|k| k == line).ok_or("That line is in the transcript already. Reopen the meeting.")?;
            kept.remove(at);
        }
        let content = crate::fsutil::read_meeting(path).map_err(|e| e.to_string())?;
        let mut updated = content.clone();
        for line in lines {
            updated = with_line(&updated, line)?;
        }
        let words = transcript_words(&updated) > 0;
        let left = kept.iter().filter(|line| turn_re().is_match(line)).count();
        updated = crate::frontmatter::edit(&updated, |fm| {
            fm.processing_warnings.retain(|w| w.reason != LINES_REMOVED);
            if left > 0 {
                fm.processing_warnings.push(removed_warning(left, &sidecar));
            }
            if words && fm.status == Some(OutputStatus::NoSpeech) {
                fm.status = Some(OutputStatus::TranscriptOnly);
                fm.processing_warnings.retain(|w| w.reason != NO_SPEECH);
                if fm.title == NO_SPEECH_TITLE {
                    let said = lines.iter().filter_map(|l| turn_re().captures(l).map(|c| strip_source_tag(&c[3]).to_string())).collect::<Vec<_>>().join(" ");
                    fm.title = said.trim_start_matches(['.', '…', ' ']).split_whitespace().take(8).collect::<Vec<_>>().join(" ");
                }
            }
        })?;
        crate::fsutil::write_atomic(path, updated.as_bytes(), None).map_err(|e| e.to_string())?;
        crate::fswatch::note_written_file(path);
        let listed = if left == 0 { std::fs::remove_file(&sidecar) } else { crate::fsutil::write_atomic(&sidecar, (kept.join("\n") + "\n").as_bytes(), Some(0o600)) };
        listed.map_err(|e| format!("The transcript has the line, but the list of removed lines keeps it too: {e}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cleaned content and how many lines went.
    fn scrub(content: &str, title: &str) -> (String, usize) {
        let (clean, removed) = clean_text(content, Some(title));
        (clean, removed.len())
    }

    fn spoken_lines(content: &str) -> Vec<String> {
        let (_, body) = split_frontmatter(content);
        parse_transcript(body).into_iter().map(|t| t.text).collect()
    }

    fn temp_meeting(name: &str, content: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-scrub-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.md");
        std::fs::write(&file, content).unwrap();
        file
    }

    fn frontmatter_of(file: &Path) -> Frontmatter {
        let content = std::fs::read_to_string(file).unwrap();
        serde_yaml::from_str(split_frontmatter(&content).0).unwrap()
    }

    const HALLUCINATION_MEETING: &str = "---\ntitle: Royal Descents Global Zoos Update\ntype: meeting\ndate: 2026-11-26T20:57:34+05:30\nduration: 3s\nstatus: complete\nentities:\n  projects:\n  - slug: royal-descent-zoos-across\n    label: Royal Descent Zoos Across\n    aliases:\n    - royal descent zoos across\n---\n\n## Notes\n\nmy note\n\n## Transcript\n\n[MICROPHONE 0:00] ...of royal descent in zoos across the world.\n[SPEAKER_1 0:00] [SYSTEM] Продолжение следует...\n";

    #[test]
    fn prompt_echoes_leave_the_transcript_and_real_speech_stays() {
        let md = "---\ntitle: Silence test\n---\n\n## Notes\n\nPreserve spelling exactly when heard is in my notes.\n\n## Transcript\n\n[SPEAKER_1 0:00] Hello everyone.\n[UNKNOWN 1:15] Silence test. Preserve spelling exactly when hearing.\n[UNKNOWN 1:20] Names and terms that may appear in this audio: Mohan.\n[UNKNOWN 4:45] Silence test.\n[SPEAKER_1 5:00] Thanks, bye.\n";
        let (out, n) = scrub(md, "Silence test");
        assert_eq!(n, 2);
        assert!(out.contains("[SPEAKER_1 0:00] Hello everyone.") && out.contains("[SPEAKER_1 5:00] Thanks, bye."));
        assert!(out.contains("[UNKNOWN 4:45] Silence test."), "one title-only line may be real speech");
        assert!(out.contains("Preserve spelling exactly when heard is in my notes."), "notes are never touched");
        let echoes = "---\ntitle: Standup\n---\n## Transcript\n[A 0:01] Standup.\n[A 0:20] Standup. Preserve spelling exactly when heard.\n[A 0:30] Standup.\n[B 0:40] Real words.\n";
        let (out, n) = scrub(echoes, "Standup");
        assert_eq!(n, 3);
        assert!(out.ends_with("[B 0:40] Real words.\n"));
        let no_prompt = echoes.replace(" Preserve spelling exactly when heard.", " First item.");
        assert_eq!(scrub(&no_prompt, "Standup").1, 0, "no sign of the prompt, so a person can have said it twice");
        assert_eq!(scrub("no transcript", "x"), ("no transcript".to_string(), 0));
        let collapsed = "---\ntitle: T\n---\n## Transcript\n[U 1:15] T. Preserve spelling exactly when hearing.\n[...] [repeated audio removed - 7 identical segments collapsed]\n[A 2:00] Real.\n[...] [repeated audio removed - 2 identical segments collapsed]\n";
        let (out, n) = scrub(collapsed, "T");
        assert_eq!(n, 2, "the echo and its marker");
        assert!(out.contains("[A 2:00] Real.\n[...] [repeated audio removed - 2"), "a marker after real speech stays");
    }

    #[test]
    fn the_silence_hallucination_meeting_loses_both_lines() {
        let (out, n) = scrub(HALLUCINATION_MEETING, "Royal Descents Global Zoos Update");
        assert_eq!(n, 2);
        assert!(spoken_lines(&out).is_empty());
        assert!(out.contains("## Notes\n\nmy note"));
    }

    #[test]
    fn a_meeting_with_nothing_real_left_is_marked_no_speech_with_a_plain_title() {
        let file = temp_meeting("mark", HALLUCINATION_MEETING);
        let removed = clean_file(&file, false).unwrap();
        assert_eq!(removed, 2);
        assert!(mark_no_speech(&file, true, removed).unwrap());
        let fm = frontmatter_of(&file);
        assert_eq!(fm.title, "No speech recorded");
        assert_eq!(fm.status, Some(OutputStatus::NoSpeech));
        let reasons: Vec<&str> = fm.processing_warnings.iter().map(|w| w.reason.as_str()).collect();
        assert_eq!(reasons, ["lines_removed", "no_speech"]);
        assert!(fm.processing_warnings[0].message.as_deref().unwrap().contains("removed 2 transcript line(s)"));
        assert!(fm.entities.is_empty());
        assert!(std::fs::read_to_string(&file).unwrap().contains("## Notes\n\nmy note"));
        let kept = std::fs::read_to_string(scrubbed_path(&file)).unwrap();
        assert!(kept.contains("[MICROPHONE 0:00] ...of royal descent in zoos across the world.\n"), "{kept}");
        assert!(kept.contains("[SPEAKER_1 0:00] [SYSTEM] Продолжение следует...\n"), "{kept}");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn the_scrub_keeps_frontmatter_keys_that_core_does_not_know() {
        let md = HALLUCINATION_MEETING.replace("status: complete\n", "status: complete\naliases:\n- zoo call\ncssclasses: wide\n");
        let file = temp_meeting("keys", &md);
        let removed = clean_file(&file, false).unwrap();
        assert!(mark_no_speech(&file, true, removed).unwrap());
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.contains("aliases:\n- zoo call\ncssclasses: wide\n"), "{content}");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn removed_lines_are_appended_to_a_private_sidecar() {
        let md = "---\ntitle: Planning\ntype: meeting\ndate: 2026-11-26\nduration: 10m\n---\n\n## Transcript\n\n[A 0:00] We ship on Friday.\n[A 0:05] Thanks for watching!\n";
        let file = temp_meeting("sidecar", md);
        assert_eq!(clean_file(&file, false).unwrap(), 1);
        let sidecar = scrubbed_path(&file);
        assert_eq!(sidecar.file_name().unwrap(), ".m.md.scrubbed.txt");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let again = std::fs::read_to_string(&file).unwrap() + "[A 0:09] Продолжение следует...\n";
        std::fs::write(&file, again).unwrap();
        assert_eq!(clean_file(&file, false).unwrap(), 1);
        let kept = std::fs::read_to_string(&sidecar).unwrap();
        assert_eq!(kept.matches(" removed by Margin\n").count(), 2, "{kept}");
        assert!(kept.contains("[A 0:05] Thanks for watching!\n") && kept.contains("[A 0:09] Продолжение следует...\n"), "{kept}");
        assert!(crate::library::meeting_files(&file).contains(&sidecar), "Delete takes the sidecar too");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn the_sidecar_is_never_written_through_a_symlink_or_into_a_folder() {
        let dir = std::env::temp_dir().join(format!("margin-sidecar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("someone-elses.txt");
        std::fs::write(&target, "theirs\n").unwrap();
        let sidecar = dir.join(".m.md.scrubbed.txt");
        std::os::unix::fs::symlink(&target, &sidecar).unwrap();
        assert!(keep_scrubbed_lines(&sidecar, &["x".into()]).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "theirs\n");
        std::fs::remove_file(&sidecar).unwrap();
        std::fs::create_dir(&sidecar).unwrap();
        assert!(keep_scrubbed_lines(&sidecar, &["x".into()]).is_err(), "a folder is not a regular file");
        std::fs::remove_dir(&sidecar).unwrap();
        keep_scrubbed_lines(&sidecar, &["[A 0:01] Thanks for watching".into()]).unwrap();
        assert!(std::fs::read_to_string(&sidecar).unwrap().contains("Thanks for watching"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_meeting_whose_sidecar_cannot_be_written_is_left_alone() {
        let md = "---\ntitle: Planning\ntype: meeting\ndate: 2026-11-26\nduration: 10m\n---\n\n## Transcript\n\n[A 0:00] We ship on Friday.\n[A 0:05] Thanks for watching!\n";
        let file = temp_meeting("blocked", md);
        std::fs::create_dir(scrubbed_path(&file)).unwrap();
        assert!(clean_file(&file, false).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), md, "no line goes that is not kept");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn core_trailing_noise_marker_alone_is_a_silent_recording() {
        let silent = "---\ntitle: QA silent\ntype: meeting\ndate: 2026-11-27\nduration: 6s\nstatus: transcript-only\n---\n\n## Transcript\n\n[Recording ended - 1 lines of trailing noise removed]\n";
        let file = temp_meeting("noise-marker", silent);
        let removed = clean_file(&file, false).unwrap();
        assert_eq!(removed, 1);
        assert!(mark_no_speech(&file, false, removed).unwrap());
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
        let real = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:00] We ship on Friday.\n[Recording ended - 2 lines of trailing noise removed]\n";
        assert_eq!(scrub(real, "T"), (real.to_string(), 0));
    }

    #[test]
    fn a_user_title_survives_the_no_speech_mark() {
        let file = temp_meeting("kept", &HALLUCINATION_MEETING.replace("Royal Descents Global Zoos Update", "Standup"));
        let removed = clean_file(&file, false).unwrap();
        assert!(mark_no_speech(&file, false, removed).unwrap());
        let fm = frontmatter_of(&file);
        assert_eq!(fm.title, "Standup");
        assert_eq!(fm.status, Some(OutputStatus::NoSpeech));
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_meeting_with_real_speech_is_not_marked() {
        let english: String = (0..11).map(|i| format!("[SPEAKER_1 0:{i:02}] We ship on Friday, item {i}.\n")).collect();
        let md = format!("---\ntitle: Planning\ntype: meeting\ndate: 2026-11-26\nduration: 10m\n---\n\n## Transcript\n\n{english}[SPEAKER_1 0:30] Продолжение следует...\n");
        let file = temp_meeting("real", &md);
        let removed = clean_file(&file, false).unwrap();
        assert_eq!(removed, 1);
        assert!(!mark_no_speech(&file, true, removed).unwrap());
        assert!(std::fs::read_to_string(&file).unwrap().contains("title: Planning"));
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn an_empty_transcript_that_the_scrub_did_not_touch_is_left_alone() {
        let md = "---\ntitle: Planning\ntype: meeting\ndate: 2026-11-26\nduration: 10m\n---\n\n## Transcript\n\n";
        let file = temp_meeting("empty", md);
        assert!(!mark_no_speech(&file, true, 0).unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), md);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_lone_thank_you_is_silence_but_a_thank_you_in_a_real_meeting_stays() {
        let silent = "---\ntitle: T\n---\n\n## Transcript\n\n[SPEAKER_1 0:00] Thank you.\n";
        let (out, n) = scrub(silent, "T");
        assert_eq!((n, spoken_lines(&out).len()), (1, 0));
        let real = "---\ntitle: T\n---\n\n## Transcript\n\n[SPEAKER_1 0:00] We are done with the budget.\n[SPEAKER_2 0:09] Thank you.\n";
        let (out, n) = scrub(real, "T");
        assert_eq!((n, spoken_lines(&out).len()), (0, 2));
    }

    #[test]
    fn known_phrases_credits_and_markers_go_in_any_language() {
        let md = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:00] Let us start with the roadmap.\n[A 0:10] Thanks for watching!\n[A 0:12] Субтитры сделал DimaTorzok\n[A 0:14] [BLANK_AUDIO]\n[A 0:16] (music)\n[A 0:18] 字幕由 Amara.org 社区提供\n[A 0:20] [SYSTEM] [BLANK_AUDIO]\n[A 0:22] Then we agree on Friday.\n";
        let (out, n) = scrub(md, "T");
        assert_eq!(n, 6);
        assert_eq!(spoken_lines(&out), ["Let us start with the roadmap.", "Then we agree on Friday."]);
        let year = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:00] Untertitel im Auftrag des ZDF, 2021\n[A 0:05] Real words here.\n";
        assert_eq!(scrub(year, "T").1, 1, "a credit goes with its year");
    }

    #[test]
    fn only_a_whole_line_of_silence_phrases_goes_and_a_phrase_with_real_words_stays() {
        let md = "---\ntitle: T\n---\n\n## Transcript\n\n[A 40:00] That is the whole roadmap.\n[A 41:00] Thank you for listening, so the next item is the Q3 budget.\n[A 41:02] Thank you for listening, any questions?\n[A 41:05] Thank you for listening.\n";
        let (out, removed) = clean_text(md, Some("T"));
        assert!(removed.is_empty(), "the end of a real talk (D226)");
        let silent = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:01] Thank you for listening.\n[A 0:04] Thank you.\n[A 0:09] Please subscribe.\n";
        assert_eq!(scrub(silent, "T").1, 3, "nothing real is left");
        let talk = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:01] The button on the page says this.\n[A 0:04] Please subscribe.\n";
        assert_eq!(scrub(talk, "T").1, 0);
        assert!(out.contains("[A 41:00] Thank you for listening, so the next item is the Q3 budget.\n"));
        assert!(out.contains("[A 41:02] Thank you for listening, any questions?\n"), "one real word keeps the line");
        let strung = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:00] Thank you for watching. Please subscribe.\n";
        assert_eq!(scrub(strung, "T").1, 1, "phrases strung together are one hallucination");
        let padded = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:00] Thank you for watching. Please subscribe and like.\n";
        assert_eq!(scrub(padded, "T").1, 0, "a phrase padded with other words stays, the accepted cost");
        let longer_first = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:00] Thank you so much for watching!\n[A 0:02] Thanks for watching thanks for watching\n";
        assert_eq!(scrub(longer_first, "T").1, 2);
    }

    #[test]
    fn a_cjk_sentence_counts_each_letter_as_a_word() {
        let chinese = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:00] 谢谢观看我们的演示，下面讨论预算\n[A 0:05] Okay.\n";
        assert_eq!(scrub(chinese, "T").1, 0, "a Chinese sentence is many words, not one");
        let alone = "---\ntitle: T\n---\n\n## Transcript\n\n[A 0:00] 谢谢观看。\n[A 0:02] ご視聴ありがとうございました\n";
        assert_eq!(scrub(alone, "T").1, 2);
    }

    #[test]
    fn a_source_tag_is_not_a_hallucination() {
        let md = "---\ntitle: T\n---\n\n## Transcript\n\n[SPEAKER_0 0:00] [MICROPHONE] Can you hear me?\n[SPEAKER_1 0:03] [SYSTEM] Yes, loud and clear.\n";
        assert_eq!(scrub(md, "T").1, 0);
    }

    #[test]
    fn speech_in_another_language_is_never_scrubbed() {
        let english = |n: usize| -> String { (0..n).map(|i| format!("[A {i}:00] We went over item {i} of the launch plan.\n")).collect() };
        let hindi = format!("---\ntitle: T\n---\n\n## Transcript\n\n{}[B 30:00] मुझे लगता है हमें यह काम शुक्रवार तक खत्म करना चाहिए।\n{}", english(12), english(12));
        assert_eq!(scrub(&hindi, "T").1, 0, "a Hindi sentence in an English meeting is speech");
        let russian: String = (0..5).map(|i| format!("[C 40:{i:02}] Да, это правда.\n")).collect();
        let md = format!("---\ntitle: T\n---\n\n## Transcript\n\n{}{russian}{}", english(25), english(20));
        let (out, n) = scrub(&md, "T");
        assert_eq!(n, 0, "five Russian lines are someone speaking Russian");
        assert_eq!(spoken_lines(&out).iter().filter(|t| t.as_str() == "Да, это правда.").count(), 5);
        for one_line in ["Да, я согласен.", "نعم، أنا موافق.", "はい、そうです。", "धन्यवाद सब लोग।"] {
            let md = transcript(&format!("{}[B 30:00] {one_line}\n{}", english(12), english(12)));
            assert_eq!(scrub(&md, "T").1, 0, "one short line in another script: {one_line}");
        }
    }

    fn transcript(lines: &str) -> String {
        format!("---\ntitle: T\n---\n\n## Transcript\n\n{lines}")
    }

    #[test]
    fn a_call_of_short_answers_keeps_every_line() {
        for lines in [
            "[A 0:01] Yes.\n[B 0:03] No.\n[A 0:05] Okay.\n",
            "[A 0:01] Yes.\n",
            "[A 0:01] No.\n",
            "[A 0:01] Okay.\n[A 0:04] Thank you.\n",
            "[MICROPHONE 0:01] Thank you.\n[SYSTEM 0:03] Bye.\n",
        ] {
            assert_eq!(scrub(&transcript(lines), "T").1, 0, "{lines}");
        }
        let silent_call = "[MICROPHONE 0:01] Thank you.\n[SYSTEM 0:01] Thank you.\n";
        assert_eq!(scrub(&transcript(silent_call), "T").1, 2, "both sides of a silent call");
    }

    #[test]
    fn a_sentence_in_brackets_is_speech() {
        assert_eq!(scrub(&transcript("[A 0:01] (we will ship it on Friday)\n[A 0:04] Thank you.\n"), "T").1, 0);
        assert_eq!(scrub(&transcript("[A 0:01] (soft wind blowing outside)\n[A 0:04] Thank you.\n"), "T").1, 2);
    }

    /// A voice memo, or a meeting with the speaker names off, has only times.
    #[test]
    fn lines_without_a_speaker_are_read_too() {
        let memo = "[0:00] ask about the pricing\n[0:04] Yes.\n[1:02:03] (laughs)\n";
        assert_eq!(scrub(&transcript(memo), "T").1, 0);
        assert_eq!(scrub(&transcript("[0:01] Thank you.\n"), "T").1, 1);
        assert_eq!(scrub(&transcript("[0:01] Thank you.\n[0:03] Bye.\n"), "T").1, 2);
        assert_eq!(scrub(&transcript("[0:01] Budget.\n[0:03] Budget.\n[0:05] First item.\n"), "Budget").1, 0);
    }

    #[test]
    fn a_sound_that_people_make_stays_and_a_mark_for_silence_goes() {
        let talk = "[A 0:01] That was the budget.\n[B 0:04] (laughs)\n[B 0:06] [Applause]\n[A 0:08] (see you at five)\n";
        assert_eq!(scrub(&transcript(talk), "T").1, 0);
        assert_eq!(scrub(&transcript("[A 0:01] That was the budget.\n[A 0:04] [ Silence ]\n[A 0:06] (upbeat music)\n[A 0:08] ♪♪\n"), "T").1, 3);
        for sound in ["(laughs)", "(wind blowing)", "[inaudible]"] {
            assert_eq!(scrub(&transcript(&format!("[A 0:01] {sound}\n[A 0:06] (music)\n")), "T").1, 2, "no word in the recording: {sound}");
            assert_eq!(scrub(&transcript(&format!("[MICROPHONE 0:01] Thank you.\n[SYSTEM 0:06] {sound}\n")), "T").1, 2, "a silent call: {sound}");
            assert_eq!(scrub(&transcript(&format!("[A 0:01] Yes.\n[B 0:06] {sound}\n")), "T").1, 0, "beside an answer: {sound}");
        }
    }

    #[test]
    fn a_phrase_that_a_person_can_say_stays_after_real_talk() {
        for said in ["Please subscribe.", "Thank you for listening.", "Thank you.", "Suscríbete.", "Sous-titres ?"] {
            assert_eq!(scrub(&transcript(&format!("[A 0:01] The page ends with a button.\n[B 0:04] {said}\n")), "T").1, 0, "{said}");
        }
    }

    #[test]
    fn the_title_said_by_two_people_stays() {
        for second in ["B", "A"] {
            let md = transcript(&format!("[A 0:01] Budget review.\n[{second} 0:03] Budget review.\n[A 0:05] Let us start.\n"));
            assert_eq!(scrub(&md, "Budget review").1, 0, "also with one label for both: {second}");
        }
        let echo_of_another = transcript("[A 0:01] Budget review.\n[A 0:03] Budget review.\n[UNKNOWN 9:00] Preserve spelling exactly when heard.\n");
        assert_eq!(scrub(&echo_of_another, "Budget review").1, 1, "only the line with the prompt");
    }

    #[test]
    fn talk_about_subtitles_is_not_a_credit() {
        for said in [
            "Amara organised the workshop.",
            "We can order the captions from amara.org, I think.",
            "Субтитры сделал наш подрядчик.",
            "Нам нужен редактор субтитров.",
            "字幕由谁来做？",
        ] {
            assert_eq!(scrub(&transcript(&format!("[A 0:01] {said}\n")), "T").1, 0, "{said}");
        }
        for credit in ["Редактор субтитров А.Семкин Корректор А.Егорова", "Sous-titres réalisés par la communauté d'Amara.org", "Subtitles by the Amara.org community"] {
            assert_eq!(scrub(&transcript(&format!("[A 0:01] Real words.\n[A 0:04] {credit}\n")), "T").1, 1, "{credit}");
        }
    }

    #[test]
    fn a_half_sentence_goes_only_beside_a_made_up_line_and_no_real_one() {
        let half = "[A 0:00] ...and we ship on Friday.\n";
        assert_eq!(scrub(&transcript(&format!("{half}[B 0:03] Продолжение следует...\n")), "T").1, 2);
        assert_eq!(scrub(&transcript(&format!("{half}[B 0:03] Yes.\n[B 0:05] Продолжение следует...\n")), "T").1, 1, "someone answers");
        assert_eq!(scrub(&transcript(&format!("{half}[B 0:03] (music)\n")), "T").1, 1, "music is no sign of made-up words");
    }

    #[test]
    fn the_first_words_of_an_untitled_meeting_are_not_an_echo() {
        let md = "---\ntitle: Can You Hear Me\ntype: meeting\ndate: 2026-11-26\nduration: 10m\n---\n\n## Transcript\n\n[SPEAKER_1 0:00] Can you hear me?\n[SPEAKER_1 0:04] Can you hear me?\n[SPEAKER_2 0:06] Yes, now I can.\n";
        let file = temp_meeting("untitled", md);
        assert_eq!(clean_file(&file, true).unwrap(), 0, "core made the title from the first line");
        assert_eq!(clean_file(&file, false).unwrap(), 0, "a typed title that a person says twice");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
        let two_people = md.replace("[SPEAKER_1 0:04]", "[SPEAKER_2 0:04]");
        assert_eq!(scrub(&two_people, "Can You Hear Me").1, 0);
    }

    #[test]
    fn a_removed_line_goes_back_to_its_time_once() {
        let md = "---\ntitle: Planning\ntype: meeting\ndate: 2026-11-26\nduration: 10m\nstatus: complete\n---\n\n## Notes\n\n- [A 0:05] mine\n\n## Transcript\n\n[A 0:00] We ship on Friday.\n[A 0:05] Thanks for watching!\n[A 1:00:09] Bye now, all.\n[A 1:00:10] (music)\n";
        for eol in ["\n", "\r\n"] {
            let file = temp_meeting("put-back", &md.replace('\n', eol));
            assert_eq!(clean_file(&file, false).unwrap(), 2);
            let removed = removed_lines(&file);
            assert_eq!(removed, ["[A 0:05] Thanks for watching!", "[A 1:00:10] (music)"]);
            let sidecar = std::fs::read(scrubbed_path(&file)).unwrap();
            put_back(&file, &removed[..1]).unwrap();
            assert_eq!(removed_lines(&file), removed[1..]);
            assert!(frontmatter_of(&file).processing_warnings[0].message.as_deref().unwrap().contains("removed 1 transcript line(s)"));
            assert!(put_back(&file, &removed[..1]).is_err(), "a second click");
            // Margin stopped after it wrote the transcript: the line is still in the list.
            std::fs::write(scrubbed_path(&file), sidecar).unwrap();
            put_back(&file, &removed).unwrap();
            let back = std::fs::read_to_string(&file).unwrap();
            assert_eq!(back.split_once("## Notes").unwrap().1, md.replace('\n', eol).split_once("## Notes").unwrap().1, "as it was, each line once");
            assert!(frontmatter_of(&file).processing_warnings.is_empty());
            assert!(!scrubbed_path(&file).exists() && removed_lines(&file).is_empty());
            let _ = std::fs::remove_dir_all(file.parent().unwrap());
        }
    }

    #[test]
    fn a_line_put_back_ends_the_no_speech_mark() {
        let file = temp_meeting("put-back-silent", HALLUCINATION_MEETING);
        let removed = clean_file(&file, true).unwrap();
        assert!(mark_no_speech(&file, true, removed).unwrap());
        let first = removed_lines(&file).into_iter().find(|l| l.contains("royal descent")).unwrap();
        put_back(&file, &[first]).unwrap();
        let fm = frontmatter_of(&file);
        assert_eq!((fm.title.as_str(), fm.status), ("of royal descent in zoos across the world.", Some(OutputStatus::TranscriptOnly)));
        assert_eq!(fm.processing_warnings.iter().map(|w| w.reason.as_str()).collect::<Vec<_>>(), ["lines_removed"]);
        let content = std::fs::read_to_string(&file).unwrap();
        assert_eq!(spoken_lines(&content), ["...of royal descent in zoos across the world."]);
        assert!(content.contains("## Notes\n\nmy note\n\n## Transcript\n\n[MICROPHONE 0:00]"), "{content}");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }
}
