//! What the file name of an added recording says (DECISIONS.md D108): the title, when a
//! person wrote the name, and the time, when an app wrote it into the name.
//!
//! Why: a recorder names its files "Recording 12" or "PTT-20261224-WA0003". As a title that
//! says nothing, so the meeting gets its title from its content, as a recording with no
//! title does (D59). A name such as "Budget review" is a title that somebody chose.

use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use regex::Regex;
use std::sync::OnceLock;

/// Words that recorders, phones and messaging apps put into a file name. A name with no
/// other word was not written by a person.
const MACHINE_WORDS: &[&str] = &[
    // English
    "recording", "recordings", "record", "recorder", "rec", "audio", "aud", "voice", "voicenote", "memo", "memos", "note", "sound", "file", "track", "clip", "new", "untitled",
    "unnamed", "standard", "meeting", "call", "copy", "of", "at", "message", "msg", "ptt", "whatsapp", "telegram", "signal", "wa", "am", "pm", "my", "the", "document",
    // The words of "New Recording" and "Audio" in other languages of the phones
    "nouvel", "nouveau", "enregistrement", "neue", "aufnahme", "sprachmemo", "nueva", "nuevo", "grabación", "grabacion", "nota", "voz", "nova", "gravação", "gravacao", "áudio",
    "nuova", "registrazione", "opname", "nieuwe", "inspelning", "रिकॉर्डिंग", "नई", "ऑडियो",
    // Dates
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "january", "february", "march", "april", "june", "july", "august", "september",
    "october", "november", "december", "mon", "tue", "wed", "thu", "fri", "sat", "sun", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday",
];

/// The title in a file name without its extension, when a person wrote it.
pub fn title(stem: &str) -> Option<String> {
    static COPY: OnceLock<Regex> = OnceLock::new();
    // "Budget review (1)": the number that a browser or a sync service adds.
    let copy = COPY.get_or_init(|| Regex::new(r"\s*\(\d{1,3}\)$").unwrap());
    let stem = copy.replace(stem.trim(), "").to_string();
    // "budget_review-q3" has no spaces, so its separators stand for them.
    let text = if stem.contains(' ') { stem } else { stem.replace(['_', '-', '+'], " ") };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let by_person = text.split(|c: char| !c.is_alphanumeric() && !is_mark(c)).any(is_own_word);
    by_person.then_some(text)
}

/// A vowel sign or another mark inside a word, as in Hindi.
fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{0900}'..='\u{0903}' | '\u{093A}'..='\u{094F}' | '\'' | '’')
}

fn is_own_word(word: &str) -> bool {
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    let digits = word.chars().filter(char::is_ascii_digit).count();
    // A number, a date, a time ("10h31"), a counter ("WA0003") or a random id. A short
    // name with a number, such as "Q3", is somebody's own word.
    let is_code = digits > 0 && (letters <= 1 && word.len() > 2 || digits >= letters && word.len() > 3 || letters == 0);
    let is_id = word.len() >= 8 && digits > 0 && word.chars().all(|c| c.is_ascii_hexdigit());
    let word = word.to_lowercase();
    // "Recording5", "Voice001"
    let bare = word.trim_end_matches(|c: char| c.is_ascii_digit());
    !word.is_empty() && !is_code && !is_id && letters > 0 && word.chars().count() > 1 && !MACHINE_WORDS.contains(&bare)
}

/// The day and time in a file name, as they stand there. The time is None when the name has the
/// day only, as in "PTT-20261224-WA0003".
fn stamp(stem: &str) -> Option<(NaiveDate, Option<NaiveTime>)> {
    static FULL: OnceLock<Regex> = OnceLock::new();
    static SHORT: OnceLock<Regex> = OnceLock::new();
    let full = FULL.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[^0-9])(20\d\d)[-_.]?(\d\d)[-_.]?(\d\d)(?:(?:[-_ T,]|\sat\s)+(\d\d?)[-_.:]?(\d\d)(?:[-_.:]?(\d\d))?(?:\s*([ap]m))?)?(?:[^0-9]|$)").unwrap()
    });
    // Samsung: "Voice 241224_103122".
    let short = SHORT.get_or_init(|| Regex::new(r"(?:^|[^0-9])([23]\d)(\d\d)(\d\d)_(\d\d)(\d\d)(\d\d)(?:[^0-9]|$)").unwrap());
    let number = |c: &regex::Captures, i: usize| c.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
    if let Some(c) = full.captures(stem) {
        let day = NaiveDate::from_ymd_opt(number(&c, 1)? as i32, number(&c, 2)?, number(&c, 3)?)?;
        let half = c.get(7).map(|m| m.as_str().to_lowercase());
        let hour = number(&c, 4).map(|h| match half.as_deref() {
            Some("pm") if h < 12 => h + 12,
            Some("am") if h == 12 => 0,
            _ => h,
        });
        let time = hour.and_then(|h| NaiveTime::from_hms_opt(h, number(&c, 5)?, number(&c, 6).unwrap_or(0)));
        return Some((day, time));
    }
    let c = short.captures(stem)?;
    let day = NaiveDate::from_ymd_opt(2000 + number(&c, 1)? as i32, number(&c, 2)?, number(&c, 3)?)?;
    Some((day, Some(NaiveTime::from_hms_opt(number(&c, 4)?, number(&c, 5)?, number(&c, 6)?)?)))
}

/// How far the time in a name is from UTC, when the name says so: "Z" or "+0530" right after
/// the time, as in "20261224T103122Z". Every other name has the local time of the recorder.
fn offset(stem: &str) -> Option<FixedOffset> {
    static ZONE: OnceLock<Regex> = OnceLock::new();
    let zone = ZONE.get_or_init(|| {
        let day = r"(?:^|[^0-9])20\d\d[-_.]?\d\d[-_.]?\d\d";
        let time = r"\d\d[-_.:]?\d\d(?:[-_.:]?\d\d(?:[.,]\d{1,9})?)?";
        // An offset needs the "T" before the time. In "2026-12-24-10-31-22-1234" the last part
        // is a counter.
        Regex::new(&format!(r"{day}(?:[-_ T]{time} ?([Zz])|T{time}([+-])(\d\d)[-_.:]?(\d\d))(?:[^0-9A-Za-z]|$)")).unwrap()
    });
    let c = zone.captures(stem)?;
    if c.get(1).is_some() {
        return FixedOffset::east_opt(0);
    }
    let part = |i: usize| c[i].parse::<i32>().ok();
    let secs = part(3)? * 3600 + part(4)? * 60;
    FixedOffset::east_opt(if &c[2] == "-" { -secs } else { secs })
}

/// When the recording was made: the metadata of the file, else the name, else the time of
/// the file. The time of the file comes last, because a download or a copy can change it.
pub fn recorded_at(metadata: Option<DateTime<Local>>, stem: &str, file_time: DateTime<Local>) -> DateTime<Local> {
    let from_name = || {
        let (day, time) = stamp(stem)?;
        match time {
            Some(time) => {
                let at = NaiveDateTime::new(day, time);
                match offset(stem) {
                    Some(zone) => crate::audiofile::plausible(zone.from_local_datetime(&at).single()?.with_timezone(&Local)),
                    None => crate::audiofile::local(at),
                }
            }
            None if file_time.date_naive() == day => Some(file_time),
            // The day is known and the time is not. Noon keeps the day right.
            None => crate::audiofile::local(day.and_hms_opt(12, 0, 0)?),
        }
    };
    metadata.or_else(from_name).unwrap_or(file_time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_a_person_wrote_is_the_title() {
        for (stem, want) in [
            ("Budget review", "Budget review"),
            ("budget_review-q3", "budget review q3"),
            ("Call with Maya Chen", "Call with Maya Chen"),
            ("Daniel (2)", "Daniel"),
            ("2026-12-24 Kitchen plan", "2026-12-24 Kitchen plan"),
            ("Idea for the garden 2", "Idea for the garden 2"),
            ("बजट की बात", "बजट की बात"),
            ("Q3", "Q3"),
        ] {
            assert_eq!(title(stem).as_deref(), Some(want), "{stem}");
        }
    }

    #[test]
    fn a_name_that_a_machine_wrote_gives_no_title() {
        for stem in [
            "New Recording", "New Recording 12", "Recording_5", "Recording (3)", "Voice 001", "Voice001", "Voice 241224_103122", "REC_20261224_103122", "AUD-20261224-WA0003",
            "PTT-20261224-WA0001", "WhatsApp Audio 2026-12-24 at 10.31.22", "WhatsApp Audio 2026-12-24 at 10.31.22 PM", "audio_2026-12-24_10-31-22", "signal-2026-12-24-10-31-22-123",
            "20261224 103122-1A2B3C4D", "3f2a9c14-77b0-4c1d-9e55-0a1b2c3d4e5f", "Dec 24 at 10-31 AM", "Neue Aufnahme 4", "Nueva grabación", "नई रिकॉर्डिंग 2", "Standard recording 1", "12", "", "a",
        ] {
            assert_eq!(title(stem), None, "{stem}");
        }
    }

    #[test]
    fn the_time_in_a_name() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        let time = |h, m, s| NaiveTime::from_hms_opt(h, m, s);
        for (stem, want) in [
            ("REC_20261224_103122", Some((day, time(10, 31, 22)))),
            ("audio_2026-12-24_10-31-22", Some((day, time(10, 31, 22)))),
            ("WhatsApp Audio 2026-12-24 at 10.31.22 PM", Some((day, time(22, 31, 22)))),
            ("Voice 261224_103122", Some((day, time(10, 31, 22)))),
            ("PTT-20261224-WA0001", Some((day, None))),
            ("2026-12-24 Kitchen plan", Some((day, None))),
            ("Budget 2026", None),
            ("20261399_103122", None),
            ("+4912026122410", None),
        ] {
            assert_eq!(stamp(stem), want, "{stem}");
        }
    }

    #[test]
    fn a_name_that_names_its_zone_is_read_in_that_zone() {
        for (stem, minutes) in [
            ("20261201T103122Z", Some(0)),
            ("REC_2026-12-01T10-31-22.123Z", Some(0)),
            ("2026-12-01 10.31Z", Some(0)),
            ("20261201T103122+0530", Some(330)),
            ("20261201T103122-0800", Some(-480)),
            ("20261201_103122", None),
            ("20261201_103122 Zoom", None),
            ("20261201_103122Zoom", None),
            ("signal-2026-12-24-10-31-22-1234", None),
        ] {
            assert_eq!(offset(stem).map(|o| o.local_minus_utc() / 60), minutes, "{stem}");
        }
        let at = recorded_at(None, "20261201T103122+0530", Local::now());
        assert_eq!(at.to_utc().format("%Y-%m-%d %H:%M:%S").to_string(), "2026-12-01 05:01:22");
    }

    #[test]
    fn the_date_is_the_metadata_then_the_name_then_the_file_time() {
        let at = |d, h| Local.with_ymd_and_hms(2026, 12, d, h, 0, 0).unwrap();
        assert_eq!(recorded_at(Some(at(1, 9)), "REC_20261202_100000", at(3, 11)), at(1, 9));
        assert_eq!(recorded_at(None, "REC_20261202_100000", at(3, 11)), at(2, 10));
        assert_eq!(recorded_at(None, "Budget review", at(3, 11)), at(3, 11));
        // A name with the day only keeps the time of the file when the day is the same.
        assert_eq!(recorded_at(None, "PTT-20261203-WA0001", at(3, 11)), at(3, 11));
        assert_eq!(recorded_at(None, "PTT-20261202-WA0001", at(3, 11)), at(2, 12));
    }
}
