//! Reads an iCalendar file (a calendar link) and gives the events of a few days (D118).
//!
//! `calcard` reads the properties, the names of the time zones and the repeat rules. The rest
//! is here, because a real feed breaks a strict reader:
//!
//! - The file can hold ten years of events, and one of them can be broken. So `Lines` cuts the
//!   file in events first. An old event never reaches the parser, and a broken one is skipped.
//! - `calcard` compares UNTIL (a UTC time) with a local time, and finds an exception by its
//!   SEQUENCE. Both give wrong days for real feeds. So this file expands a rule in local time,
//!   and applies the exceptions itself, by UID and by the moment that they replace.
//!
//! Nothing here can stop the app: each event is read with a panic guard, and each count and
//! length has a limit.

use super::{call_link, clean, clean_address, clean_link, names_a_call, Event, Person};
use calcard::common::timezone::Tz;
use calcard::common::{DateTimeResult, PartialDateTime};
use calcard::icalendar::{
    ICalendar, ICalendarComponent, ICalendarComponentType, ICalendarEntry, ICalendarFrequency, ICalendarParameterName, ICalendarParticipationStatus, ICalendarParameterValue,
    ICalendarProperty, ICalendarRecurrenceRule, ICalendarStatus, ICalendarTransparency, ICalendarUserTypes, ICalendarValue,
};
use calcard::{Entry, Parser};
use chrono::{DateTime, Datelike, Duration, NaiveDateTime, Offset, TimeZone, Timelike};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration as Span, Instant};

const DAY: i64 = 24 * 60 * 60;
/// An event with a start and no end.
const NO_END: i64 = 30 * 60;
/// The most events of one feed that Margin reads, after the old ones are out.
const MAX_EVENTS: usize = 5_000;
/// The most events that the rules of one feed may make.
const MAX_FOUND: usize = 5_000;
/// The most changes of one time zone. A real one has two in a year.
const MAX_CHANGES: usize = 500;
const MAX_ZONES: usize = 200;
/// How long the reader works on one feed. A large real one takes less than a second.
const TIME_LIMIT: Span = Span::from_secs(10);
/// How long it works on rules that give nothing. A real feed has almost none, because a rule
/// that ended is out before. A hostile one can have thousands, and each one searches far.
const TIME_FOR_NOTHING: Span = Span::from_millis(100);
/// A real rule that gives nothing takes far less than this.
const SLOW: Span = Span::from_millis(5);
/// A rule with a COUNT that began earlier is over.
const OLDEST_COUNT: i64 = 20 * 365;
/// The most text of a description. Only the link of the call matters in it.
const MAX_DESCRIPTION: usize = 20_000;
/// The most text of one event. A description with a pasted picture is longer than this.
const MAX_EVENT_BYTES: usize = 256 * 1024;
/// The most repeats of one rule that has a COUNT. Every day for 27 years.
const MAX_REPEATS: usize = 10_000;
const MAX_PEOPLE: usize = 200;

/// What a feed says about the days that Margin asked for.
#[derive(Debug, Default, PartialEq)]
pub struct Feed {
    /// The name that the calendar has at its provider.
    pub name: Option<String>,
    pub events: Vec<Event>,
    /// Events that could not be read.
    pub broken: usize,
    /// A limit cut the feed, so events can be missing.
    pub cut: bool,
}

impl Feed {
    /// Every event of these days is in `events`.
    pub fn complete(&self) -> bool {
        self.broken == 0 && !self.cut
    }
}

/// The bytes are not a calendar. A provider sends a web page for a link that ended.
#[derive(Debug, PartialEq)]
pub struct NotACalendar;

/// The events of `days` (seconds since 1970). `me` is the address of the owner, when the link
/// or the feed says it: an invitation that this address declined is left out. `here` is the
/// time zone of this computer.
pub fn read(bytes: &[u8], days: Range<i64>, me: Option<&str>, here: &Zone) -> Result<Feed, NotACalendar> {
    let started = Instant::now();
    let cut = cut(bytes, &days)?;
    let name = cut.name.as_deref().map(|n| clean(n, 120)).filter(|n| !n.is_empty());
    let me = me.map(str::to_string).or_else(|| name.clone().filter(|n| n.contains('@') && !n.contains(' ')));
    let zones = Zones::new(&cut, here);
    let mut broken = cut.broken;
    let mut groups: HashMap<String, Group> = HashMap::new();
    for (n, text) in cut.events.iter().enumerate() {
        let read = guarded(|| parse(text).and_then(|c| Item::from(&c, &zones, me.as_deref())));
        match read {
            Some(Some(item)) => {
                // An event with no UID belongs to no other event.
                let key = if item.uid.is_empty() { format!("\n{n}") } else { item.uid.clone() };
                groups.entry(key).or_default().add(item);
            }
            _ => broken += 1,
        }
    }
    let mut events = Vec::new();
    let mut short = cut.short || zones.odd;
    let mut nothing = Span::ZERO;
    for group in groups.into_values() {
        if started.elapsed() > TIME_LIMIT || nothing > TIME_FOR_NOTHING || events.len() >= MAX_FOUND {
            short = true;
            break;
        }
        let from = Instant::now();
        match guarded(|| group.expand(&days)) {
            Some(found) if found.is_empty() => nothing += Some(from.elapsed()).filter(|t| *t > SLOW).unwrap_or_default(),
            Some(found) => events.extend(found),
            None => broken += 1,
        }
    }
    if events.len() > MAX_FOUND {
        events.truncate(MAX_FOUND);
        short = true;
    }
    events.sort_by(|a, b| (a.start, a.end, &a.title, &a.uid).cmp(&(b.start, b.end, &b.title, &b.uid)));
    Ok(Feed { name, events, broken, cut: short })
}

/// `None` when the code panicked. The parser is a library, and the text comes from outside.
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

// ---------------------------------------------------------------- the text

/// The parts of a file that matter for some days.
#[derive(Default)]
struct Cut {
    name: Option<String>,
    zone: Option<String>,
    zones: Vec<String>,
    events: Vec<String>,
    broken: usize,
    /// There was more than the limits allow.
    short: bool,
}

/// One line of the file, with its folded parts joined. The join is on bytes, because some
/// programs fold in the middle of a letter.
struct Lines<'a> {
    rest: &'a [u8],
}

impl Iterator for Lines<'_> {
    type Item = String;
    fn next(&mut self) -> Option<String> {
        if self.rest.is_empty() {
            return None;
        }
        let mut line: Vec<u8> = Vec::new();
        loop {
            let end = self.rest.iter().position(|b| *b == b'\n').unwrap_or(self.rest.len());
            let part = &self.rest[..end];
            let part = part.strip_suffix(b"\r").unwrap_or(part);
            if line.len() < MAX_EVENT_BYTES {
                line.extend_from_slice(part);
            }
            self.rest = self.rest.get(end + 1..).unwrap_or_default();
            match self.rest.first() {
                Some(b' ' | b'\t') => self.rest = &self.rest[1..],
                _ => return Some(String::from_utf8_lossy(&line).into_owned()),
            }
        }
    }
}

/// `DTSTART;TZID=Asia/Kolkata:20260105T090000` → (`DTSTART`, `20260105T090000`).
fn property(line: &str) -> (String, &str) {
    let name = line.split([':', ';']).next().unwrap_or_default().trim().to_ascii_uppercase();
    let value = value_of(line).unwrap_or_default();
    (name, value)
}

/// The text after the first colon that is not inside quotes.
fn value_of(line: &str) -> Option<&str> {
    let mut quoted = false;
    let at = line.char_indices().find(|(_, c)| {
        quoted ^= *c == '"';
        *c == ':' && !quoted
    })?;
    Some(&line[at.0 + 1..])
}

/// Properties that Margin never reads. They can be large, or hold things that it must not keep.
const UNREAD: &[&str] = &["ATTACH", "X-ALT-DESC", "COMMENT", "CATEGORIES", "IMAGE"];

fn cut(bytes: &[u8], days: &Range<i64>) -> Result<Cut, NotACalendar> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut lines = Lines { rest: bytes }.filter(|l| !l.trim().is_empty()).peekable();
    let first = lines.peek().ok_or(NotACalendar)?;
    if !first.trim().eq_ignore_ascii_case("BEGIN:VCALENDAR") {
        return Err(NotACalendar);
    }
    let mut out = Cut::default();
    // The component that is being read: its name, its lines, and what the dates say.
    let mut open: Option<Block> = None;
    for line in lines {
        let (name, value) = property(&line);
        let value = value.trim();
        match &mut open {
            None if name == "BEGIN" && (value.eq_ignore_ascii_case("VEVENT") || value.eq_ignore_ascii_case("VTIMEZONE")) => {
                open = Some(Block::new(value.to_ascii_uppercase(), &line));
            }
            None => match name.as_str() {
                "X-WR-CALNAME" | "NAME" if out.name.is_none() => out.name = Some(unescape(value)),
                "X-WR-TIMEZONE" => out.zone = Some(value.to_string()),
                _ => {}
            },
            Some(block) => {
                // A new event inside an event: the first one has no end.
                if name == "BEGIN" && value.eq_ignore_ascii_case(&block.kind) {
                    out.broken += 1;
                    open = Some(Block::new(value.to_ascii_uppercase(), &line));
                    continue;
                }
                block.push(&name, value, &line);
                if name == "END" && value.eq_ignore_ascii_case(&block.kind) {
                    let Some(block) = open.take() else { continue };
                    if block.kind == "VTIMEZONE" {
                        if out.zones.len() < MAX_ZONES && block.text.len() <= MAX_EVENT_BYTES {
                            out.zones.push(block.text);
                        } else {
                            out.short = true;
                        }
                    } else if block.text.len() > MAX_EVENT_BYTES {
                        out.broken += 1;
                    } else if block.matters(days) {
                        if out.events.len() < MAX_EVENTS {
                            out.events.push(block.text);
                        } else {
                            out.short = true;
                        }
                    }
                }
            }
        }
    }
    out.broken += usize::from(open.is_some_and(|b| b.kind == "VEVENT"));
    Ok(out)
}

struct Block {
    kind: String,
    text: String,
    /// How deep inside a part, such as an alarm.
    inner: usize,
    dates: Vec<i64>,
    /// The last day on which a rule can give something.
    repeats_until: Option<i64>,
}

impl Block {
    fn new(kind: String, line: &str) -> Self {
        Block { kind, text: format!("{line}\r\n"), inner: 0, dates: vec![], repeats_until: None }
    }

    fn push(&mut self, name: &str, value: &str, line: &str) {
        if self.kind == "VEVENT" {
            // An alarm has nothing for Margin, and it has a DURATION of its own.
            match name {
                "BEGIN" => self.inner += 1,
                "END" if self.inner > 0 => {
                    self.inner -= 1;
                    return;
                }
                _ => {}
            }
            if self.inner > 0 || UNREAD.contains(&name) {
                return;
            }
            match name {
                "DTSTART" | "RECURRENCE-ID" => self.dates.extend(rough_day(value)),
                "RRULE" => self.repeats_until = self.repeats_until.max(Some(until_day(value).unwrap_or(i64::MAX))),
                "RDATE" => self.repeats_until = Some(i64::MAX),
                _ => {}
            }
        }
        if self.text.len() <= MAX_EVENT_BYTES {
            let end = if name == "DESCRIPTION" { line.floor_char_boundary(MAX_DESCRIPTION) } else { line.len() };
            self.text.push_str(&line[..end]);
            self.text.push_str("\r\n");
        }
    }

    /// False for an event that is over or far away. Two days on each side cover the zones.
    fn matters(&self, days: &Range<i64>) -> bool {
        let near = (days.start - 2 * DAY)..(days.end + 2 * DAY);
        // A block with no date at all is broken. The parser then says so.
        self.dates.is_empty() || self.dates.iter().any(|d| near.contains(d)) || (self.repeats_until.is_some_and(|last| last >= near.start) && self.dates.iter().any(|d| *d < near.end))
    }
}

/// The day of `20260105T090000`, in seconds since 1970, with no time zone.
fn rough_day(value: &str) -> Option<i64> {
    let number = |r: Range<usize>| value.get(r)?.parse::<u32>().ok();
    let date = chrono::NaiveDate::from_ymd_opt(number(0..4)? as i32, number(4..6)?, number(6..8)?)?;
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp())
}

/// The last day of a rule, from its UNTIL.
fn until_day(rule: &str) -> Option<i64> {
    rule.split(';').find_map(|part| part.trim().get(..6).filter(|k| k.eq_ignore_ascii_case("UNTIL=")).and_then(|_| rough_day(&part.trim()[6..])))
}

fn unescape(text: &str) -> String {
    text.replace("\\n", " ").replace("\\N", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

fn parse(text: &str) -> Option<ICalendarComponent> {
    match Parser::new(text).entry() {
        Entry::ICalendar(calendar) => calendar.components.into_iter().next(),
        _ => None,
    }
}

// ---------------------------------------------------------------- time zones

/// How a local time becomes a moment.
#[derive(Clone)]
pub enum Zone {
    /// The time zone of this computer.
    System,
    Named(Tz),
    /// A zone that has only its own rules in the file: each change, as (local time, offset).
    /// Every event of the zone shares the list.
    Rules(Arc<[(NaiveDateTime, i32)]>),
}

impl Zone {
    /// A time that the clock skips in spring is moved by the skip, and a time that comes twice
    /// in autumn is the first one (RFC 5545, 3.3.5).
    fn moment(&self, local: NaiveDateTime) -> Option<i64> {
        fn with<Z: TimeZone>(zone: &Z, local: NaiveDateTime) -> Option<i64> {
            if let Some(at) = zone.from_local_datetime(&local).earliest() {
                return Some(at.timestamp());
            }
            let before = zone.from_local_datetime(&(local - Duration::hours(3))).earliest()?;
            Some(local.and_utc().timestamp() - i64::from(before.offset().fix().local_minus_utc()))
        }
        match self {
            Zone::System => with(&chrono::Local, local),
            Zone::Named(tz) => with(tz, local),
            Zone::Rules(changes) => {
                let offset = changes.iter().rev().find(|(from, _)| *from <= local).or(changes.first())?.1;
                Some(local.and_utc().timestamp() - i64::from(offset))
            }
        }
    }

    fn local(&self, moment: i64) -> Option<NaiveDateTime> {
        let utc = DateTime::from_timestamp(moment, 0)?;
        Some(match self {
            Zone::System => utc.with_timezone(&chrono::Local).naive_local(),
            Zone::Named(tz) => tz.from_utc_datetime(&utc.naive_utc()).naive_local(),
            Zone::Rules(changes) => {
                let offset = changes.iter().rev().find(|(from, offset)| from.and_utc().timestamp() - i64::from(*offset) <= moment).or(changes.first())?.1;
                utc.naive_utc() + Duration::seconds(offset.into())
            }
        })
    }
}

struct Zones {
    own: HashMap<String, Zone>,
    here: Zone,
    /// For a zone name that means nothing: the zone of the whole calendar.
    calendar: Zone,
    /// A zone of the file made no sense, so the times in it are a guess.
    odd: bool,
}

impl Zones {
    fn new(cut: &Cut, here: &Zone) -> Self {
        let read: Vec<OwnZone> = cut.zones.iter().map(|text| guarded(|| own_zone(text)).unwrap_or(OwnZone::Odd)).collect();
        let odd = read.iter().any(|z| matches!(z, OwnZone::Odd));
        let own = read.into_iter().filter_map(|z| if let OwnZone::Found(id, zone) = z { Some((id, zone)) } else { None }).collect();
        let calendar = cut.zone.as_deref().and_then(named).unwrap_or_else(|| here.clone());
        Zones { own, here: here.clone(), calendar, odd }
    }

    fn find(&self, id: Option<&str>) -> Zone {
        match id {
            // A time with no zone is the time on the wall of whoever reads it.
            None => self.here.clone(),
            Some(id) => named(id).or_else(|| self.own.get(id).cloned()).unwrap_or_else(|| self.calendar.clone()),
        }
    }
}

/// `Asia/Kolkata`, or a name of Windows such as `India Standard Time`.
fn named(id: &str) -> Option<Zone> {
    let id = id.trim().trim_matches('"');
    Tz::from_str(id).ok().filter(|tz| !tz.is_floating()).map(Zone::Named)
}

/// What a VTIMEZONE of the file gives.
enum OwnZone {
    Found(String, Zone),
    /// The name is enough.
    Known,
    /// Its rules make no sense, or there are too many.
    Odd,
}

/// A VTIMEZONE whose name says nothing, such as "Customized Time Zone" of Outlook.
fn own_zone(text: &str) -> OwnZone {
    let Entry::ICalendar(calendar) = Parser::new(text).entry() else { return OwnZone::Odd };
    let id = calendar.components.first().and_then(|z| Some(z.property(&ICalendarProperty::Tzid)?.values.first()?.as_text()?.to_string()));
    let Some(id) = id else { return OwnZone::Odd };
    if named(&id).is_some() {
        return OwnZone::Known;
    }
    if let Some((_, tz)) = calendar.components[0].timezone() {
        return OwnZone::Found(id, Zone::Named(tz));
    }
    changes_of(&calendar).map_or(OwnZone::Odd, |changes| OwnZone::Found(id, Zone::Rules(changes.into())))
}

fn changes_of(calendar: &ICalendar) -> Option<Vec<(NaiveDateTime, i32)>> {
    let mut changes = Vec::new();
    for part in calendar.components.iter().filter(|c| matches!(c.component_type, ICalendarComponentType::Standard | ICalendarComponentType::Daylight)) {
        let offset = offset_of(part.property(&ICalendarProperty::Tzoffsetto)?)?;
        let from = date_of(part, &ICalendarProperty::Dtstart)?.date_time;
        changes.push((from, offset));
        if let Some(rule) = rule_of(part) {
            // No clock changes each day.
            if !matches!(rule.freq, ICalendarFrequency::Yearly | ICalendarFrequency::Monthly) {
                return None;
            }
            // Outlook starts its rules in 1601. Only the changes of these years matter.
            let year = chrono::Utc::now().year();
            let from = from.with_year(from.year().max(year - 3)).unwrap_or(from);
            let until = chrono::NaiveDate::from_ymd_opt(year + 2, 12, 31)?.and_hms_opt(0, 0, 0)?;
            changes.extend(repeats(from, &rule, until, None).into_iter().map(|at| (at, offset)));
        }
        if changes.len() > MAX_CHANGES {
            return None;
        }
    }
    changes.sort();
    (!changes.is_empty()).then_some(changes)
}

fn offset_of(entry: &ICalendarEntry) -> Option<i32> {
    let value = entry.values.first()?.as_partial_date_time()?;
    let seconds = i32::from(value.tz_hour?) * 3600 + i32::from(value.tz_minute.unwrap_or(0)) * 60;
    Some(if value.tz_minus { -seconds } else { seconds })
}

// ---------------------------------------------------------------- one VEVENT

fn date_of(c: &ICalendarComponent, name: &ICalendarProperty) -> Option<DateTimeResult> {
    c.property(name)?.values.first()?.as_partial_date_time()?.to_date_time()
}

fn rule_of(c: &ICalendarComponent) -> Option<ICalendarRecurrenceRule> {
    c.properties(&ICalendarProperty::Rrule).flat_map(|e| &e.values).find_map(|v| match v {
        ICalendarValue::RecurrenceRule(rule) => Some((**rule).clone()),
        _ => None,
    })
}

/// A date of a property: a moment, or a whole day.
#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    At(i64),
    Day(chrono::NaiveDate),
}

struct Item {
    uid: String,
    sequence: i64,
    /// True for a cancelled or declined event, and for a whole day. It gives no event, and an
    /// exception that is `out` still removes the day that it replaces.
    out: bool,
    event: Event,
    /// The local start, for the rule.
    local: NaiveDateTime,
    zone: Zone,
    rule: Option<ICalendarRecurrenceRule>,
    extra: Vec<When>,
    except: Vec<When>,
    replaces: Option<When>,
    /// The exception also moves every later repeat.
    and_later: bool,
}

impl Item {
    fn from(c: &ICalendarComponent, zones: &Zones, me: Option<&str>) -> Option<Item> {
        let started = c.property(&ICalendarProperty::Dtstart).or_else(|| c.property(&ICalendarProperty::RecurrenceId))?;
        let partial = started.values.first()?.as_partial_date_time()?;
        let start = partial.to_date_time()?;
        let zone = match start.offset {
            Some(offset) if offset.local_minus_utc() == 0 => Zone::Named(Tz::UTC),
            Some(offset) => Zone::Named(Tz::Fixed(offset)),
            None => zones.find(started.tz_id()),
        };
        let at = zone.moment(start.date_time)?;
        let end = match (date_of(c, &ICalendarProperty::Dtend), length_of(c)) {
            (Some(end), _) => {
                let id = c.property(&ICalendarProperty::Dtend).and_then(|e| e.tz_id());
                match end.offset {
                    Some(offset) => end.date_time.and_utc().timestamp() - i64::from(offset.local_minus_utc()),
                    None if id.is_some() => zones.find(id).moment(end.date_time)?,
                    None => zone.moment(end.date_time)?,
                }
            }
            (None, Some(length)) => at + length,
            (None, None) => at + NO_END,
        };
        // An end before the start is a mistake of the feed. The meeting still starts.
        let end = if end > at { end } else { at + NO_END };

        let title = text(c, &ICalendarProperty::Summary).map(|t| clean(&t, 300)).unwrap_or_default();
        let whole_day = !partial_has_time(partial) || other(c, "X-MICROSOFT-CDO-ALLDAYEVENT").is_some_and(|v| v.eq_ignore_ascii_case("TRUE")) || end - at >= DAY;
        let cancelled = c.status() == Some(&ICalendarStatus::Cancelled) || ["canceled:", "cancelled:"].iter().any(|p| title.to_lowercase().starts_with(p));
        let (people, answer) = people_of(c, me);
        let place = text(c, &ICalendarProperty::Location).unwrap_or_default();
        let link = ["X-GOOGLE-CONFERENCE", "X-MICROSOFT-SKYPETEAMSMEETINGURL"].iter().find_map(|n| other(c, n)).filter(|u| crate::calendar_watch::https_url(u).is_some()).and_then(clean_link);
        let link = link.or_else(|| call_link(&[&place, &text(c, &ICalendarProperty::Url).unwrap_or_default(), &text(c, &ICalendarProperty::Description).unwrap_or_default()]));
        let dates = |name: &ICalendarProperty| -> Vec<When> {
            c.properties(name)
                .flat_map(|entry| entry.values.iter().map(move |v| (entry, v)))
                .filter_map(|(entry, v)| match v {
                    ICalendarValue::PartialDateTime(p) => when(p, entry.tz_id(), &zone, zones),
                    ICalendarValue::Period(calcard::icalendar::ICalendarPeriod::Range { start, .. } | calcard::icalendar::ICalendarPeriod::Duration { start, .. }) => when(start, entry.tz_id(), &zone, zones),
                    _ => None,
                })
                .take(MAX_REPEATS)
                .collect()
        };
        let replaces = c.property(&ICalendarProperty::RecurrenceId).and_then(|entry| when(entry.values.first()?.as_partial_date_time()?, entry.tz_id(), &zone, zones));
        let and_later = c.property(&ICalendarProperty::RecurrenceId).is_some_and(|e| e.has_parameter(&ICalendarParameterName::Range));
        let uid = clean(c.uid().unwrap_or_default(), 500);
        Some(Item {
            sequence: c.property(&ICalendarProperty::Sequence).and_then(|e| e.values.first()?.as_integer()).unwrap_or(0),
            out: whole_day || cancelled || answer == Answer::No,
            event: Event {
                uid: uid.clone(),
                title,
                start: at,
                end,
                online: link.is_some() || names_a_call(&place),
                url: link,
                free: c.transparency() == Some(&ICalendarTransparency::Transparent) || other(c, "X-MICROSOFT-CDO-BUSYSTATUS").is_some_and(|v| v.eq_ignore_ascii_case("FREE")),
                waiting: answer == Answer::Waiting,
                people,
                organizer: c.property(&ICalendarProperty::Organizer).and_then(address_of),
                calendars: vec![],
            },
            uid,
            local: start.date_time,
            zone: zone.clone(),
            rule: rule_of(c),
            extra: dates(&ICalendarProperty::Rdate),
            except: dates(&ICalendarProperty::Exdate),
            replaces,
            and_later,
        })
    }

    /// The same meeting at another moment.
    fn at(&self, start: i64) -> Event {
        Event { start, end: start + (self.event.end - self.event.start), ..self.event.clone() }
    }
}

fn partial_has_time(p: &PartialDateTime) -> bool {
    p.hour.is_some()
}

fn when(p: &PartialDateTime, zone_id: Option<&str>, own: &Zone, zones: &Zones) -> Option<When> {
    let value = p.to_date_time()?;
    if !partial_has_time(p) {
        return Some(When::Day(value.date_time.date()));
    }
    Some(When::At(match (value.offset, zone_id) {
        (Some(offset), _) => value.date_time.and_utc().timestamp() - i64::from(offset.local_minus_utc()),
        (None, Some(_)) => zones.find(zone_id).moment(value.date_time)?,
        (None, None) => own.moment(value.date_time)?,
    }))
}

fn length_of(c: &ICalendarComponent) -> Option<i64> {
    match c.property(&ICalendarProperty::Duration)?.values.first()? {
        ICalendarValue::Duration(d) => Some(d.as_seconds()).filter(|s| (1..=366 * DAY).contains(s)),
        _ => None,
    }
}

fn text(c: &ICalendarComponent, name: &ICalendarProperty) -> Option<String> {
    c.property(name)?.values.first()?.as_text().map(str::to_string)
}

/// A property that the standard does not know.
fn other(c: &ICalendarComponent, name: &str) -> Option<String> {
    let entry = c.entries.iter().find(|e| matches!(&e.name, ICalendarProperty::Other(n) if n.eq_ignore_ascii_case(name)))?;
    entry.values.first()?.clone().into_text().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

fn address_of(entry: &ICalendarEntry) -> Option<String> {
    let from_value = entry.calendar_address().map(str::trim).filter(|a| a.contains('@'));
    let from_param = entry.parameter(&ICalendarParameterName::Email).and_then(|p| p.as_text()).filter(|a| a.contains('@'));
    from_value.or(from_param).map(clean_address).filter(|a| !a.is_empty())
}

/// What the owner of the calendar said to an invitation.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Answer {
    No,
    Waiting,
    /// Yes, maybe, no invitation, or the feed does not say who the owner is.
    Other,
}

/// The invited people, without the rooms, and the answer of `me`.
fn people_of(c: &ICalendarComponent, me: Option<&str>) -> (Vec<Person>, Answer) {
    let mut answer = Answer::Other;
    let mut people = Vec::new();
    for entry in c.properties(&ICalendarProperty::Attendee).take(MAX_PEOPLE) {
        let room = matches!(entry.parameter(&ICalendarParameterName::Cutype), Some(ICalendarParameterValue::Cutype(ICalendarUserTypes::Room | ICalendarUserTypes::Resource)));
        if room {
            continue;
        }
        let email = address_of(entry).unwrap_or_default();
        let name = entry.parameter(&ICalendarParameterName::Cn).and_then(|p| p.as_text()).map(|n| clean(n, 120)).unwrap_or_default();
        if me.is_some_and(|me| !email.is_empty() && email.eq_ignore_ascii_case(me)) {
            // The standard says that no PARTSTAT means NEEDS-ACTION.
            answer = match entry.parameter(&ICalendarParameterName::Partstat) {
                Some(ICalendarParameterValue::Partstat(ICalendarParticipationStatus::Declined)) => Answer::No,
                Some(ICalendarParameterValue::Partstat(ICalendarParticipationStatus::NeedsAction)) | None => Answer::Waiting,
                _ => Answer::Other,
            };
        }
        if !(name.is_empty() && email.is_empty()) {
            people.push(Person { name, email });
        }
    }
    (people, answer)
}

// ---------------------------------------------------------------- repeats

/// All items with one UID.
#[derive(Default)]
struct Group {
    main: Vec<Item>,
    exceptions: Vec<Item>,
}

impl Group {
    fn add(&mut self, item: Item) {
        if item.replaces.is_some() {
            return self.exceptions.push(item);
        }
        // Two versions of one event: the higher SEQUENCE is the newer one. Some feeds give all
        // events one UID and no SEQUENCE, so equal numbers keep both.
        if self.main.iter().any(|m| m.sequence > item.sequence) {
            return;
        }
        self.main.retain(|m| m.sequence == item.sequence);
        self.main.push(item);
    }

    fn expand(mut self, days: &Range<i64>) -> Vec<Event> {
        let mut out = Vec::new();
        self.exceptions.sort_by_key(|e| e.sequence);
        for item in &self.main {
            for start in item.starts(days) {
                let start_day = item.zone.local(start).map(|l| l.date());
                let is = |w: &When| match w {
                    When::At(at) => *at == start,
                    When::Day(day) => Some(*day) == start_day,
                };
                if item.except.iter().any(is) || self.exceptions.iter().any(|e| e.replaces.as_ref().is_some_and(is)) {
                    continue;
                }
                // The newest "this and all later ones" before this repeat.
                let moved = self.exceptions.iter().filter(|e| e.and_later).filter_map(|e| match e.replaces {
                    Some(When::At(at)) if at < start => Some((at, e)),
                    _ => None,
                });
                match moved.max_by_key(|(at, _)| *at) {
                    Some((_, later)) if later.out => {}
                    Some((at, later)) => out.push(later.at(start + later.event.start - at)),
                    None if item.out => {}
                    None => out.push(item.at(start)),
                }
            }
        }
        // A newer exception for the same repeat wins.
        let mut seen: Vec<When> = Vec::new();
        for e in self.exceptions.iter().rev() {
            let Some(replaces) = e.replaces else { continue };
            if seen.contains(&replaces) {
                continue;
            }
            seen.push(replaces);
            if !e.out {
                out.push(e.event.clone());
            }
        }
        out.retain(|e| e.end > days.start && e.start < days.end);
        out
    }
}

impl Item {
    /// The starts that can matter for these days, each once.
    fn starts(&self, days: &Range<i64>) -> Vec<i64> {
        // A repeat keeps its time on the wall, so the rule runs in local time.
        let until = self.zone.local(days.end).unwrap_or(self.local) + Duration::days(1);
        let mut starts: Vec<i64> = vec![self.event.start];
        if let Some(rule) = &self.rule {
            let own_until = rule.until.as_ref().and_then(|u| {
                let value = u.to_date_time()?;
                Some(match value.offset {
                    Some(offset) => self.zone.local(value.date_time.and_utc().timestamp() - i64::from(offset.local_minus_utc()))?,
                    None if partial_has_time(u) => value.date_time,
                    None => value.date_time + Duration::seconds(DAY - 1),
                })
            });
            let near = self.zone.local(days.start).map(|l| l - Duration::days(2));
            let until = own_until.map_or(until, |own| own.min(until));
            starts.extend(repeats(self.local, rule, until, near).into_iter().filter_map(|at| self.zone.moment(at)));
        }
        starts.extend(self.extra.iter().filter_map(|w| match w {
            When::At(at) => Some(*at),
            When::Day(day) => self.zone.moment(day.and_time(self.local.time())),
        }));
        let mut seen = HashSet::new();
        starts.retain(|s| *s < days.end && *s > days.start - 2 * DAY && seen.insert(*s));
        starts
    }
}

/// The repeats of a rule from `start` to `until`, in local time. `near` is where the caller
/// starts to care: a rule with no COUNT jumps there and does not count ten years of days.
fn repeats(start: NaiveDateTime, rule: &ICalendarRecurrenceRule, until: NaiveDateTime, near: Option<NaiveDateTime>) -> Vec<NaiveDateTime> {
    // No meeting repeats each minute.
    if matches!(rule.freq, ICalendarFrequency::Minutely | ICalendarFrequency::Secondly) || until < start {
        return vec![];
    }
    // A rule with a COUNT must run from its first day.
    if rule.count.is_some() && near.is_some_and(|near| (near - start).num_days() > OLDEST_COUNT) || never(rule) {
        return vec![];
    }
    let mut start = start;
    let interval = i64::from(rule.interval.unwrap_or(1).max(1));
    let step = match rule.freq {
        ICalendarFrequency::Hourly | ICalendarFrequency::Daily => Some(interval),
        ICalendarFrequency::Weekly => Some(interval * 7),
        _ => None,
    };
    if let (Some(step), Some(near), None) = (step, near, rule.count) {
        let behind = (near - start).num_days();
        if behind > step {
            // A whole number of steps keeps the weekday and the rhythm.
            start += Duration::days(behind / step * step);
        }
    }
    let rule = ICalendarRecurrenceRule { until: Some(floating(until)), ..rule.clone() };
    let mut event = ICalendarComponent::new(ICalendarComponentType::VEvent);
    event.entries.push(ICalendarEntry::new(ICalendarProperty::Dtstart).with_value(ICalendarValue::PartialDateTime(Box::new(floating(start)))));
    event.entries.push(ICalendarEntry::new(ICalendarProperty::Rrule).with_value(ICalendarValue::RecurrenceRule(Box::new(rule))));
    let calendar = ICalendar { components: vec![event] };
    calendar.expand_dates(Tz::Floating, MAX_REPEATS).events.into_iter().map(|e| e.start.naive_local()).collect()
}

/// A day that no year has, such as 30 February.
fn never(rule: &ICalendarRecurrenceRule) -> bool {
    let longest = |month: u8| match month {
        2 => 29,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let days: Vec<i8> = rule.bymonthday.clone();
    !days.is_empty() && !rule.bymonth.is_empty() && rule.bymonth.iter().all(|m| days.iter().all(|d| d.unsigned_abs() > longest(m.month())))
}

fn floating(at: NaiveDateTime) -> PartialDateTime {
    PartialDateTime {
        year: Some(at.year() as u16),
        month: Some(at.month() as u8),
        day: Some(at.day() as u8),
        hour: Some(at.hour() as u8),
        minute: Some(at.minute() as u8),
        second: Some(at.second() as u8),
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "ics_tests.rs"]
mod tests;
