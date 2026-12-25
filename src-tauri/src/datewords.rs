//! The dates that a person types in the search box: "yesterday", "monday", "last week",
//! "dec 15", "15/12", "december", alone or with words (DECISIONS.md D120).
//!
//! This module only reads the words. `library.rs` decides what a date does to a search. A
//! date is in the past or today, because Margin has meetings that happened. So "dec 30" in
//! December 2026 before the 30th means 30 December 2025. Numbers are day first.

use chrono::{Datelike, Duration, NaiveDate};

/// The date that a query names, and the rest of the query.
#[derive(Debug, Clone, PartialEq)]
pub struct DateQuery {
    /// The first and the last day, both in the range.
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// The words that are not part of the date, in the order typed.
    pub rest: Vec<String>,
    /// The words of the date, in the order typed.
    pub words: Vec<String>,
    /// The date is one word that is also an ordinary word, "may" or "march". Then the search
    /// finds the word too.
    pub also_word: bool,
}

const WEEKDAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
const MONTHS: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
const ORDINARY: [&str; 2] = ["may", "march"];

/// The date in `query`, seen on `today`. None when it has no date. Only the first date
/// counts, and the words of any other stay words.
pub fn parse(query: &str, today: NaiveDate) -> Option<DateQuery> {
    let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
    // A comma or a full stop after a word is punctuation, as in "dec 15," or "dec. 15".
    let plain: Vec<&str> = words.iter().map(|w| w.trim_end_matches([',', '.'])).collect();
    let (start, len, from, to) = (0..plain.len()).find_map(|i| at(&plain[i..], today).map(|(len, from, to)| (i, len, from, to)))?;
    let date_words = plain[start..start + len].iter().map(|w| w.to_string()).collect();
    let rest = words.iter().enumerate().filter(|(i, _)| *i < start || *i >= start + len).map(|(_, w)| w.clone()).collect();
    Some(DateQuery { from, to, rest, also_word: len == 1 && ORDINARY.contains(&plain[start]), words: date_words })
}

/// A date that starts at the first word: the number of words, and its range.
fn at(words: &[&str], today: NaiveDate) -> Option<(usize, NaiveDate, NaiveDate)> {
    let first = *words.first()?;
    let next = words.get(1).copied();
    let day = |d: NaiveDate| (d, d);
    let one = |(from, to): (NaiveDate, NaiveDate)| Some((1, from, to));
    let two = |(from, to): (NaiveDate, NaiveDate)| Some((2, from, to));

    if first == "today" {
        return one(day(today));
    }
    if first == "yesterday" {
        return one(day(today - Duration::days(1)));
    }
    if let Some(weekday) = WEEKDAYS.iter().position(|w| *w == first) {
        return one(day(latest_weekday(today, weekday as u32)));
    }
    if first == "this" || first == "last" {
        let last = first == "last";
        if let Some(weekday) = next.and_then(|n| WEEKDAYS.iter().position(|w| *w == n)).filter(|_| last) {
            return two(day(latest_weekday(today - Duration::days(1), weekday as u32)));
        }
        let monday = today - Duration::days(today.weekday().num_days_from_monday().into());
        return match next? {
            "week" if last => two((monday - Duration::days(7), monday - Duration::days(1))),
            "week" => two((monday, today)),
            "month" if last => {
                let end = today.with_day(1)? - Duration::days(1);
                two((end.with_day(1)?, end))
            }
            "month" => two((today.with_day(1)?, today)),
            _ => None,
        };
    }
    // "dec 15", "december 15th", "dec 15 2025".
    if let (Some(month), Some(number)) = (month_of(first), next.and_then(day_number)) {
        let year = words.get(2).and_then(|w| year_of(w));
        let date = dated(number, month, year, today)?;
        return Some((if year.is_some() { 3 } else { 2 }, date, date));
    }
    // "15 dec", "15th december 2025".
    if let (Some(number), Some(month)) = (day_number(first), next.and_then(month_of)) {
        let year = words.get(2).and_then(|w| year_of(w));
        let date = dated(number, month, year, today)?;
        return Some((if year.is_some() { 3 } else { 2 }, date, date));
    }
    // A full month name alone, or with a year. A short name alone is too often something else.
    if let Some(month) = MONTHS.iter().position(|m| *m == first) {
        let month = month as u32 + 1;
        if let Some(year) = next.and_then(year_of) {
            let (from, to) = whole_month(year, month)?;
            return Some((2, from, to));
        }
        let year = if NaiveDate::from_ymd_opt(today.year(), month, 1)? > today { today.year() - 1 } else { today.year() };
        let (from, to) = whole_month(year, month)?;
        return one((from, to));
    }
    numbers(first, today).and_then(|d| one(day(d)))
}

/// The newest day with this weekday (0 is Monday), `today` included.
fn latest_weekday(today: NaiveDate, weekday: u32) -> NaiveDate {
    let back = (today.weekday().num_days_from_monday() + 7 - weekday) % 7;
    today - Duration::days(back.into())
}

/// A month by its name or its first three letters, and "sept".
fn month_of(word: &str) -> Option<u32> {
    MONTHS.iter().position(|m| *m == word || m[..3] == *word || (word == "sept" && *m == "september")).map(|i| i as u32 + 1)
}

/// "15", "15th", "1st", "2nd", "3rd".
fn day_number(word: &str) -> Option<u32> {
    let digits = ["st", "nd", "rd", "th"].iter().find_map(|s| word.strip_suffix(*s)).unwrap_or(word);
    number(digits).filter(|n| digits.len() <= 2 && (1..=31).contains(n))
}

/// A word of digits only.
fn number(word: &str) -> Option<u32> {
    word.parse().ok().filter(|_| word.bytes().all(|b| b.is_ascii_digit()))
}

fn year_of(word: &str) -> Option<i32> {
    let year = i32::try_from(number(word).filter(|_| word.len() == 4)?).ok()?;
    (2000..=2100).contains(&year).then_some(year)
}

/// The day, in the given year, or in the newest year in which it is not in the future.
fn dated(day: u32, month: u32, year: Option<i32>, today: NaiveDate) -> Option<NaiveDate> {
    if let Some(year) = year {
        return NaiveDate::from_ymd_opt(year, month, day);
    }
    // 29 February can be some years back.
    (0..8).filter_map(|back| NaiveDate::from_ymd_opt(today.year() - back, month, day)).find(|d| *d <= today)
}

fn whole_month(year: i32, month: u32) -> Option<(NaiveDate, NaiveDate)> {
    let from = NaiveDate::from_ymd_opt(year, month, 1)?;
    let next = if month == 12 { NaiveDate::from_ymd_opt(year + 1, 1, 1)? } else { NaiveDate::from_ymd_opt(year, month + 1, 1)? };
    Some((from, next - Duration::days(1)))
}

/// "15/12", "15/12/2025", "15/12/25" (day first) and "2025-12-15".
fn numbers(word: &str, today: NaiveDate) -> Option<NaiveDate> {
    let iso: Vec<&str> = word.split('-').collect();
    if let [y, m, d] = iso[..] {
        let year = year_of(y)?;
        return NaiveDate::from_ymd_opt(year, number(m)?, number(d)?);
    }
    let parts: Vec<&str> = word.split('/').collect();
    let (day, month, year) = match parts[..] {
        [d, m] => (d, m, None),
        [d, m, y] => (d, m, Some(match y.len() {
            2 => 2000 + i32::try_from(number(y)?).ok()?,
            _ => year_of(y)?,
        })),
        _ => return None,
    };
    if day.len() > 2 || month.len() > 2 {
        return None;
    }
    dated(number(day)?, number(month)?, year, today)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    /// Thursday.
    fn today() -> NaiveDate {
        d(2026, 12, 24)
    }

    fn range(query: &str) -> Option<(NaiveDate, NaiveDate, String)> {
        parse(query, today()).map(|q| (q.from, q.to, q.rest.join(" ")))
    }

    #[track_caller]
    fn is_day(query: &str, date: NaiveDate) {
        assert_eq!(range(query), Some((date, date, String::new())), "{query}");
    }

    #[test]
    fn today_and_yesterday() {
        is_day("today", d(2026, 12, 24));
        is_day("Yesterday", d(2026, 12, 23));
    }

    #[test]
    fn a_weekday_is_the_newest_one_and_last_means_before_today() {
        is_day("monday", d(2026, 12, 21));
        is_day("thursday", d(2026, 12, 24));
        is_day("friday", d(2026, 12, 18));
        is_day("last thursday", d(2026, 12, 17));
        is_day("last monday", d(2026, 12, 21));
    }

    #[test]
    fn weeks_and_months_around_now() {
        assert_eq!(range("this week"), Some((d(2026, 12, 21), today(), String::new())));
        assert_eq!(range("last week"), Some((d(2026, 12, 14), d(2026, 12, 20), String::new())));
        assert_eq!(range("this month"), Some((d(2026, 12, 1), today(), String::new())));
        assert_eq!(range("last month"), Some((d(2026, 11, 1), d(2026, 11, 30), String::new())));
        // In January, the month before is in the year before.
        let jan = parse("last month", d(2027, 1, 5)).unwrap();
        assert_eq!((jan.from, jan.to), (d(2026, 12, 1), d(2026, 12, 31)));
    }

    #[test]
    fn a_day_of_a_month_in_both_orders() {
        for query in ["dec 15", "15 dec", "Dec 15th", "15th December", "december 15", "dec. 15", "dec 15,"] {
            is_day(query, d(2026, 12, 15));
        }
        is_day("dec 15 2025", d(2025, 12, 15));
        is_day("15 dec 2025", d(2025, 12, 15));
        is_day("1st sept", d(2026, 9, 1));
        is_day("3 may", d(2026, 5, 3));
    }

    #[test]
    fn a_day_that_is_still_to_come_is_in_the_year_before() {
        is_day("dec 30", d(2025, 12, 30));
        is_day("25/12", d(2025, 12, 25));
        is_day("29 feb", d(2024, 2, 29));
    }

    #[test]
    fn numbers_are_day_first() {
        is_day("15/12", d(2026, 12, 15));
        is_day("1/2", d(2026, 2, 1));
        is_day("15/12/2025", d(2025, 12, 15));
        is_day("15/12/25", d(2025, 12, 15));
        is_day("2025-12-15", d(2025, 12, 15));
        for no in ["12/15", "31/2", "15/13", "1/2/3/4", "15.12", "v1/2a"] {
            assert_eq!(range(no), None, "{no}");
        }
    }

    #[test]
    fn a_month_name_alone_is_the_newest_such_month() {
        assert_eq!(range("december"), Some((d(2026, 12, 1), d(2026, 12, 31), String::new())));
        assert_eq!(range("january"), Some((d(2026, 1, 1), d(2026, 1, 31), String::new())));
        assert_eq!(range("december 2025"), Some((d(2025, 12, 1), d(2025, 12, 31), String::new())));
        // A short name alone is not a date: "dec", "mar" and "jan" are often something else.
        for no in ["dec", "mar", "jan", "sep"] {
            assert_eq!(range(no), None, "{no}");
        }
    }

    #[test]
    fn a_date_with_words_keeps_the_words() {
        assert_eq!(range("pricing last week"), Some((d(2026, 12, 14), d(2026, 12, 20), "pricing".into())));
        assert_eq!(range("Monday pricing Maya"), Some((d(2026, 12, 21), d(2026, 12, 21), "pricing maya".into())));
        assert_eq!(range("launch 15 dec notes"), Some((d(2026, 12, 15), d(2026, 12, 15), "launch notes".into())));
        // Only the first date counts.
        assert_eq!(range("yesterday monday").unwrap().2, "monday");
        assert_eq!(parse("pricing last week", today()).unwrap().words, ["last", "week"]);
    }

    #[test]
    fn may_and_march_alone_are_also_words() {
        assert!(parse("may", today()).unwrap().also_word);
        assert!(parse("march pricing", today()).unwrap().also_word);
        assert!(!parse("march 15", today()).unwrap().also_word);
        assert!(!parse("may 2026", today()).unwrap().also_word);
        assert!(!parse("december", today()).unwrap().also_word);
    }

    #[test]
    fn words_that_are_no_date() {
        for no in ["", "pricing", "last", "this", "week", "last year", "this one", "15", "15th", "sat", "+5/3"] {
            assert_eq!(range(no), None, "{no}");
        }
        // The verb is read as the month too, and the search finds the word.
        assert!(parse("may be", today()).unwrap().also_word);
    }
}
