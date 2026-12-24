//! Who is who in a transcript: which labels of the file are one person, and the name that
//! the app shows for each person (DECISIONS.md D106).
//!
//! In a call, core gives one person more than one label. A line that it matched to a voice
//! is `[SPEAKER_2 1:05] [SYSTEM] text`, and a line that it could not match is
//! `[SYSTEM 1:09] text`. This module joins such labels when Margin reads the file. It never
//! writes. The meeting view, the speaker rename, Copy and Ask all use this one rule.
//!
//! This module is about the speakers of a transcript. `src/people.ts` is about another thing:
//! it makes a readable name from a calendar attendee's address.
//!
//! Two things make it careful. A "call" with almost nothing on the call side is a meeting in
//! one room, so the microphone is not one person there. A name that is only a guess shows on
//! the label that it was guessed for, and on no other.

use crate::library::Turn;
use crate::speakers::parse_ts;
use serde::Serialize;

/// A voice that no one named and that is under both limits is tiny: the speaker model often
/// makes one from a cough, a laugh or two people at the same time.
const TINY_SHARE: f64 = 0.02;
const TINY_SECONDS: f64 = 20.0;

/// A second voice at the microphone is a second person only from this part of the
/// microphone's words. Below it, it is more likely the owner again, or the other side
/// coming back through the speakers.
const SECOND_PERSON_AT_MICROPHONE: f64 = 0.20;

/// With less than this part of all words on the call side, the recording is a meeting in one
/// room that was made with "Record call".
const CALL_SIDE_OF_A_ROOM: f64 = 0.01;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Speaker {
    /// The label that stands for this person. It is the first of `labels`.
    pub label: String,
    /// Every label in the file that is this person.
    pub labels: Vec<String>,
    /// The name of the person, from the transcript or from `speaker_map`. None when no one
    /// is named yet.
    pub name: Option<String>,
    /// What the app shows: the name, "You", "Them", "Speaker 2" or "Unknown speaker".
    pub display: String,
    /// True for lines that Margin cannot give to one person. They are not one more person.
    pub unsure: bool,
    /// The microphone's own person. It keeps this when the person gets a name, so the page
    /// can keep your colour on your lines (D112).
    pub you: bool,
    /// The place of this person's voice among the voices of the file, from 0. The page
    /// takes the colour from it (D112). None for you and for the lines of no certain person.
    pub place: Option<usize>,
    pub turns: usize,
}

/// One entry of `speaker_map`.
#[derive(Debug, Clone)]
pub struct Named {
    pub label: String,
    pub name: String,
    pub source: Source,
}

/// How sure the file is about a name in `speaker_map`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    /// The user gave it: `manual` with high confidence, or an entry that someone wrote by
    /// hand with neither.
    User,
    /// Core put the name from the user's settings on the microphone voice of a call
    /// (`deterministic` on `SPEAKER_0`).
    OwnVoice,
    /// A guess, for example from a language model.
    Guess,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Side {
    Microphone,
    Call,
}

/// What the transcript and `speaker_map` say about one label.
struct Label<'a> {
    text: &'a str,
    side: Option<Side>,
    words: usize,
    seconds: f64,
    turns: usize,
    /// The labels that core gave to these lines, before a rename.
    origins: Vec<&'a str>,
    /// The label itself after a rename, else a name from `speaker_map`.
    name: Option<&'a str>,
    /// How sure `speaker_map` is about that name. A name in the file itself is the user's.
    source: Source,
}

/// Labels that are one person, as indices into the labels.
struct Group {
    labels: Vec<usize>,
    /// The microphone's own person, "You".
    owner: bool,
    unsure: bool,
}

impl Group {
    fn person(labels: Vec<usize>) -> Self {
        Group { labels, owner: false, unsure: false }
    }
}

/// Labels that core writes before anyone is named.
pub fn is_raw(label: &str) -> bool {
    is_side_or_unknown(label) || label.strip_prefix("SPEAKER_").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Labels that name a side of the call, or nobody. They are not a voice.
pub fn is_side_or_unknown(label: &str) -> bool {
    matches!(label, "MICROPHONE" | "SYSTEM" | "UNKNOWN")
}

impl<'a> Label<'a> {
    /// The name, when it is sure enough to go to other labels and to join them.
    fn sure_name(&self) -> Option<&'a str> {
        self.name.filter(|_| !self.guessed())
    }

    /// `source` is settled by `tally`, which knows the side of each label.
    fn guessed(&self) -> bool {
        self.name.is_some() && self.source != Source::User
    }

    /// Someone renamed these lines, so the file itself has the name.
    fn renamed(&self) -> bool {
        !is_raw(self.text)
    }

    /// Core matched these lines to a voice. A name that is only in the text counts too.
    fn voice(&self) -> bool {
        self.origins.is_empty() || self.origins.iter().any(|o| !is_side_or_unknown(o) && !self.call_with_no_voice(o))
    }

    /// On the call side, `SPEAKER_1` says no more than `SYSTEM`. Core starts the voices of
    /// the call at `SPEAKER_2`, and keeps `SPEAKER_1` for loud call audio in which its
    /// speaker model found no one.
    fn call_with_no_voice(&self, origin: &str) -> bool {
        origin == "SPEAKER_1" && self.side == Some(Side::Call)
    }

    fn unknown(&self) -> bool {
        self.text == "UNKNOWN" && self.sure_name().is_none()
    }

    fn tiny(&self, all_words: usize) -> bool {
        self.name.is_none() && (self.words as f64) < all_words as f64 * TINY_SHARE && self.seconds < TINY_SECONDS
    }
}

/// The people of a transcript in the order of their first line. Lines that no person can
/// have for certain come last. `map` is `speaker_map`.
pub fn speakers(turns: &[Turn], map: &[Named]) -> Vec<Speaker> {
    let labels = tally(turns, map);
    let mut groups = if in_one_room(&labels) {
        let mut heard = by_voice(&labels, Some(Side::Microphone));
        heard.extend(by_voice(&labels, Some(Side::Call)));
        mark_stray_lines(&mut heard, &labels);
        heard
    } else {
        let mut heard = at_the_microphone(&labels);
        heard.extend(by_voice(&labels, Some(Side::Call)));
        heard
    };
    groups.extend(by_voice(&labels, None));
    let mut groups = keep_guesses_apart(join_same_name(groups, &labels), &labels);
    // `tally` keeps the order of the first line, so the lowest index speaks first.
    groups.sort_by_key(|g| (g.unsure, g.labels.iter().min().copied()));

    let places = places(&groups, &labels, map);

    // A person who is named keeps the place of the number, so a rename never gives the
    // number of one voice to another voice. "You" and the unsure lines take no number.
    let mut number = 0;
    groups
        .iter()
        .zip(places)
        .map(|(g, place)| {
            let voice = g.labels.iter().any(|&i| labels[i].voice());
            if voice && !g.owner && !g.unsure {
                number += 1;
            }
            shown(g, &labels, voice.then_some(number), place)
        })
        .collect()
}

/// The one voice under `picked`, for the voice memory. A saved voice must come from one
/// person, so None when the labels have no clear voice, or more than one.
pub fn one_voice<'a>(turns: &[Turn], map: &[Named], picked: &'a [String]) -> Option<&'a str> {
    if let [only] = picked {
        return Some(only);
    }
    let labels = tally(turns, map);
    let words = all_words(&labels);
    let mut clear = labels.iter().filter(|l| picked.iter().any(|p| p == l.text) && l.voice() && !l.tiny(words));
    match (clear.next(), clear.next()) {
        (Some(one), None) => picked.iter().find(|p| *p == one.text).map(String::as_str),
        _ => None,
    }
}

/// The number in `SPEAKER_n`.
fn voice_number(label: &str) -> Option<u32> {
    label.strip_prefix("SPEAKER_")?.parse().ok()
}

/// Where each person stands among the voices of the file, for the colour. A rename writes
/// a name over a label and keeps the label in `speaker_map`. So the voices of the file stay
/// the same when someone gets a name, also when two people get one name. A person with
/// more than one voice has the place of the first. A person with no voice number comes
/// after all voices. Lines with only a side, or `UNKNOWN`, have no number and take no place.
fn places(groups: &[Group], labels: &[Label], map: &[Named]) -> Vec<Option<usize>> {
    // In a call, `SPEAKER_0` is you and `SPEAKER_1` is call audio with no voice.
    let call = labels.iter().any(|l| l.side == Some(Side::Call)) && !in_one_room(labels);
    let counts = |n: &u32| !call || *n > 1;
    let in_text = labels.iter().filter_map(|l| voice_number(l.text));
    let voices: std::collections::BTreeSet<u32> = in_text.chain(map.iter().filter_map(|n| voice_number(&n.label))).filter(counts).collect();
    let mut after = voices.len();
    groups
        .iter()
        .map(|g| {
            if g.owner || g.unsure {
                return None;
            }
            let first = g.labels.iter().flat_map(|&i| &labels[i].origins).filter_map(|o| voice_number(o)).filter(counts).min();
            Some(match first {
                Some(n) => voices.range(..n).count(),
                None => {
                    after += 1;
                    after - 1
                }
            })
        })
        .collect()
}

fn shown(group: &Group, labels: &[Label], number: Option<usize>, place: Option<usize>) -> Speaker {
    let mut members = group.labels.clone();
    // The label with the name stands for the person, then the voice with the most words.
    members.sort_by_key(|&i| (!labels[i].renamed(), !labels[i].voice(), std::cmp::Reverse(labels[i].words)));
    // A guess is alone in its group (`keep_guesses_apart`), or the group has a sure name.
    let guess = match group.labels[..] {
        [only] => labels[only].name,
        _ => None,
    };
    let name = group_name(group, labels).or(guess).map(String::from);
    let on_call = members.iter().any(|&i| labels[i].side == Some(Side::Call));
    let display = match (&name, number) {
        (Some(name), _) => name.clone(),
        _ if group.owner => "You".into(),
        (_, Some(n)) if !group.unsure => format!("Speaker {n}"),
        _ if on_call => "Them".into(),
        _ => "Unknown speaker".into(),
    };
    Speaker {
        label: labels[members[0]].text.to_string(),
        labels: members.iter().map(|&i| labels[i].text.to_string()).collect(),
        name,
        display,
        unsure: group.unsure,
        you: group.owner,
        place,
        turns: members.iter().map(|&i| labels[i].turns).sum(),
    }
}

fn all_words(labels: &[Label]) -> usize {
    labels.iter().map(|l| l.words).sum()
}

/// One entry for each label, in the order of its first line.
fn tally<'a>(turns: &'a [Turn], map: &'a [Named]) -> Vec<Label<'a>> {
    let mut labels: Vec<Label> = Vec::new();
    let mut at: std::collections::HashMap<&str, usize> = Default::default();
    // Words of each label that are tagged with the microphone and with the call.
    let mut tagged: Vec<(usize, usize)> = Vec::new();
    let starts: Vec<f64> = turns.iter().map(|t| parse_ts(&t.ts)).collect();
    for (i, turn) in turns.iter().enumerate() {
        let Some(text) = turn.speaker.as_deref() else { continue };
        let k = *at.entry(text).or_insert_with(|| {
            labels.push(new_label(text, map));
            tagged.push((0, 0));
            labels.len() - 1
        });
        let words = turn.text.split_whitespace().count();
        labels[k].words += words;
        labels[k].turns += 1;
        // A line lasts until the next one, but not longer than its text takes to say.
        let gap = starts.get(i + 1).map_or(f64::MAX, |next| next - starts[i]);
        labels[k].seconds += gap.clamp(0.5, 1.0 + turn.text.chars().count() as f64 / 10.0);
        match turn.source.as_deref() {
            Some("MICROPHONE") => tagged[k].0 += words.max(1),
            Some("SYSTEM") => tagged[k].1 += words.max(1),
            _ => {}
        }
    }
    for (label, (microphone, call)) in labels.iter_mut().zip(tagged) {
        label.side = if microphone + call > 0 {
            Some(if microphone >= call { Side::Microphone } else { Side::Call })
        } else if label.origins.contains(&"MICROPHONE") {
            Some(Side::Microphone)
        } else if label.origins.contains(&"SYSTEM") {
            Some(Side::Call)
        } else {
            None
        };
    }
    // Core's name for the microphone voice is as good as the rule that the microphone is the
    // owner. In a room that rule does not hold.
    let room = in_one_room(&labels);
    for label in labels.iter_mut().filter(|l| l.source == Source::OwnVoice) {
        label.source = if !room && label.side == Some(Side::Microphone) { Source::User } else { Source::Guess };
    }
    labels
}

fn in_one_room(labels: &[Label]) -> bool {
    let call: usize = labels.iter().filter(|l| l.side == Some(Side::Call)).map(|l| l.words).sum();
    labels.iter().any(|l| l.side == Some(Side::Microphone)) && (call as f64) < all_words(labels) as f64 * CALL_SIDE_OF_A_ROOM
}

fn new_label<'a>(text: &'a str, map: &'a [Named]) -> Label<'a> {
    let raw = is_raw(text);
    let origins = if raw { vec![text] } else { map.iter().filter(|n| n.name == text).map(|n| n.label.as_str()).collect() };
    let entry = map.iter().find(|n| raw && n.label == text && n.name != text);
    let name = if raw { entry.map(|n| n.name.as_str()) } else { Some(text) };
    let source = entry.map_or(Source::User, |n| n.source);
    Label { text, side: None, words: 0, seconds: 0.0, turns: 0, origins, name, source }
}

/// The microphone side is one person, "You". A second person is there only when someone
/// named the voice, or when an unnamed voice has a large part of the words.
fn at_the_microphone(labels: &[Label]) -> Vec<Group> {
    let here: Vec<usize> = (0..labels.len()).filter(|&i| labels[i].side == Some(Side::Microphone)).collect();
    if here.is_empty() {
        return vec![];
    }
    let words: usize = here.iter().map(|&i| labels[i].words).sum();
    let all = all_words(labels);
    let large = |i: usize| labels[i].words as f64 >= words as f64 * SECOND_PERSON_AT_MICROPHONE && !labels[i].tiny(all);
    let voices = || here.iter().copied().filter(|&i| labels[i].voice());
    // Core gives `SPEAKER_0` to the owner's side. It loses only to a much larger voice.
    let own = voices().find(|&i| labels[i].origins.contains(&"SPEAKER_0"));
    let largest = voices().filter(|&i| large(i)).max_by_key(|&i| labels[i].words);
    let voice = own.filter(|&i| large(i)).or(largest).or(own);
    // A rename of the whole side ("Who was speaking on your mic?") names the owner.
    let side = here.iter().copied().find(|&i| labels[i].renamed() && !labels[i].voice());
    let voice = voice.filter(|&i| side.is_none() || !labels[i].renamed());

    let mut owner = Group { labels: vec![], owner: true, unsure: false };
    let mut others = Vec::new();
    for i in here {
        let joins = Some(i) == voice || Some(i) == side || (labels[i].name.is_none() && (!labels[i].voice() || !large(i)));
        if joins {
            owner.labels.push(i);
        } else {
            others.push(Group::person(vec![i]));
        }
    }
    if !owner.labels.is_empty() {
        others.push(owner);
    }
    others
}

/// The call side, a meeting with no sides, or the microphone of a room. Each clear voice is a person. The rest (tiny
/// voices, and lines with only a side) goes to the one person there, when there is only
/// one. With more people, Margin does not know whose lines they are, and says so.
fn by_voice(labels: &[Label], side: Option<Side>) -> Vec<Group> {
    let all = all_words(labels);
    let mut voices = Vec::new();
    let mut sides = Vec::new();
    let mut loose = Vec::new();
    let mut unknown = Vec::new();
    for (i, label) in labels.iter().enumerate().filter(|(_, l)| l.side == side) {
        if label.unknown() {
            unknown.push(i);
        } else if label.voice() && !label.tiny(all) {
            voices.push(Group::person(vec![i]));
        } else if label.sure_name().is_some() {
            sides.push(Group::person(vec![i]));
        } else {
            loose.push(i);
        }
    }
    let mut people = join_same_name(voices, labels);
    // One voice on a side, and one name that the user gave to all lines of that side: the
    // same person. In a room, the user's name also wins over a guess for the voice.
    let one_unnamed = people.len() == 1
        && match side {
            Some(Side::Call) => people[0].labels.iter().all(|&i| labels[i].name.is_none()),
            Some(Side::Microphone) => group_name(&people[0], labels).is_none(),
            None => false,
        };
    if one_unnamed && sides.len() == 1 {
        people[0].labels.append(&mut sides[0].labels);
    } else {
        people.append(&mut sides);
    }
    let tiny_voices = loose.iter().filter(|&&i| labels[i].voice()).count();
    if people.is_empty() && tiny_voices == 1 {
        people.push(Group::person(std::mem::take(&mut loose)));
    }
    if let [person] = &mut people[..] {
        person.labels.append(&mut loose);
    }
    let unsure = !people.is_empty() || tiny_voices > 1 || !unknown.is_empty();
    loose.extend(unknown);
    if !loose.is_empty() {
        people.push(Group { labels: loose, owner: false, unsure });
    }
    people
}

/// In a room, a few lines on the call side are not one more person, and neither are lines
/// with no voice. They show as the unsure lines do, unless someone named them.
fn mark_stray_lines(groups: &mut [Group], labels: &[Label]) {
    let all = all_words(labels);
    for group in groups {
        let person = group.labels.iter().any(|&i| {
            let l = &labels[i];
            l.sure_name().is_some() || (l.voice() && (l.side == Some(Side::Microphone) || !l.tiny(all)))
        });
        group.unsure |= !person;
    }
}

/// A guess shows on the label that it was made for. When the group of that label has no sure
/// name, the label stands alone, and the other lines of the group stay "You", "Them" or
/// "Unknown speaker".
fn keep_guesses_apart(groups: Vec<Group>, labels: &[Label]) -> Vec<Group> {
    let all = all_words(labels);
    let mut out = Vec::new();
    for group in groups {
        if group_name(&group, labels).is_some() || !group.labels.iter().any(|&i| labels[i].guessed()) {
            out.push(group);
            continue;
        }
        let (guessed, rest): (Vec<usize>, Vec<usize>) = group.labels.iter().partition(|&&i| labels[i].guessed());
        // `owner` stays on both, so a confirmed guess never moves the number of another voice.
        out.extend(guessed.into_iter().map(|i| Group { labels: vec![i], owner: group.owner, unsure: false }));
        if !rest.is_empty() {
            let person = group.owner || rest.iter().any(|&i| labels[i].voice() && !labels[i].tiny(all));
            out.push(Group { labels: rest, owner: group.owner, unsure: group.unsure || !person });
        }
    }
    out
}

/// Two labels with the same name are the same person, on one side or on both.
fn join_same_name(groups: Vec<Group>, labels: &[Label]) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for group in groups {
        let name = group_name(&group, labels);
        match out.iter_mut().find(|g| name.is_some() && !g.unsure && group_name(g, labels) == name) {
            Some(person) => {
                person.labels.extend(group.labels);
                person.owner |= group.owner;
            }
            None => out.push(group),
        }
    }
    out
}

/// The sure name of a group: one that is in the file itself wins over one from `speaker_map`.
fn group_name<'a>(group: &Group, labels: &[Label<'a>]) -> Option<&'a str> {
    let named = |renamed: bool| group.labels.iter().find(|&&i| labels[i].renamed() == renamed && labels[i].sure_name().is_some());
    named(true).or_else(|| named(false)).and_then(|&i| labels[i].sure_name())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = "we should look at the plan for the next month and agree on the dates before we tell the team about it";

    /// Made-up lines, 10 s apart. `label` is as in the file: "SPEAKER_2 SYSTEM" is a voice
    /// with its side, "SYSTEM" is a line with only a side.
    fn call(lines: &[(&str, usize, &str)]) -> Vec<Turn> {
        let mut turns = Vec::new();
        for (label, times, text) in lines {
            let (speaker, source) = match label.rsplit_once(' ') {
                Some((speaker, source @ ("MICROPHONE" | "SYSTEM"))) => (speaker, Some(source.to_string())),
                _ => (*label, None),
            };
            for _ in 0..*times {
                let at = turns.len() * 10;
                turns.push(Turn { speaker: Some(speaker.into()), ts: format!("{}:{:02}", at / 60, at % 60), text: text.to_string(), source: source.clone() });
            }
        }
        turns
    }

    /// `speaker_map` with names that the user gave.
    fn map(entries: &[(&str, &str)]) -> Vec<Named> {
        entries.iter().map(|(l, n)| named(l, n, Source::User)).collect()
    }

    fn named(label: &str, name: &str, source: Source) -> Named {
        Named { label: label.into(), name: name.into(), source }
    }

    /// "Speaker 1 = SPEAKER_2 SYSTEM", with "?" after the lines of no certain person.
    fn who(turns: &[Turn], names: &[(&str, &str)]) -> Vec<String> {
        speakers(turns, &map(names)).iter().map(|s| format!("{}{} = {}", s.display, if s.unsure { "?" } else { "" }, s.labels.join(" "))).collect()
    }

    #[test]
    fn a_call_of_two_people_has_two_names() {
        let turns = call(&[
            ("SPEAKER_0 MICROPHONE", 20, LONG),
            ("SPEAKER_2 SYSTEM", 20, LONG),
            ("MICROPHONE", 10, LONG),
            ("SYSTEM", 10, LONG),
            ("SPEAKER_1 SYSTEM", 15, LONG),
        ]);
        assert_eq!(who(&turns, &[]), ["You = SPEAKER_0 MICROPHONE", "Speaker 1 = SPEAKER_2 SPEAKER_1 SYSTEM"]);
        assert_eq!(speakers(&turns, &[]).iter().map(|s| s.turns).sum::<usize>(), 75);
    }

    #[test]
    fn you_stay_you_after_your_lines_get_a_name() {
        let you = |turns: &[Turn], names: &[(&str, &str)]| -> Vec<bool> { speakers(turns, &map(names)).iter().map(|s| s.you).collect() };
        let turns = call(&[("SPEAKER_0 MICROPHONE", 20, LONG), ("SPEAKER_2 SYSTEM", 20, LONG)]);
        assert_eq!(you(&turns, &[]), [true, false]);
        let named = call(&[("Maya MICROPHONE", 20, LONG), ("SPEAKER_2 SYSTEM", 20, LONG)]);
        assert_eq!(you(&named, &[("SPEAKER_0", "Maya")]), [true, false]);
        // A meeting with no sides has no microphone person.
        assert_eq!(you(&call(&[("SPEAKER_0", 20, LONG), ("SPEAKER_1", 20, LONG)]), &[]), [false, false]);
    }

    #[test]
    fn a_name_moves_no_colour_and_unsure_lines_take_none() {
        let places = |turns: &[Turn], names: &[(&str, &str)]| -> Vec<(String, Option<usize>)> { speakers(turns, &map(names)).into_iter().map(|s| (s.display, s.place)).collect() };
        let at = |list: &[(&str, Option<usize>)]| -> Vec<(String, Option<usize>)> { list.iter().map(|(n, p)| (n.to_string(), *p)).collect() };
        let lines = |a: &'static str, b: &'static str, rest: &'static str| call(&[("SPEAKER_0 MICROPHONE", 20, LONG), (rest, 5, LONG), (a, 20, LONG), (b, 20, LONG), ("SPEAKER_4 SYSTEM", 20, LONG)]);

        // The lines with only a side speak first, and still the colours start at the first voice.
        let raw = lines("SPEAKER_2 SYSTEM", "SPEAKER_3 SYSTEM", "SYSTEM");
        assert_eq!(places(&raw, &[]), at(&[("You", None), ("Speaker 1", Some(0)), ("Speaker 2", Some(1)), ("Speaker 3", Some(2)), ("Them", None)]));

        let one = lines("Maya SYSTEM", "SPEAKER_3 SYSTEM", "SYSTEM");
        assert_eq!(places(&one, &[("SPEAKER_2", "Maya")]), at(&[("You", None), ("Maya", Some(0)), ("Speaker 2", Some(1)), ("Speaker 3", Some(2)), ("Them", None)]));

        // Two voices with one name are one person. The third voice keeps its colour, although
        // its number counts one person less (D106).
        let joined = lines("Maya SYSTEM", "Maya SYSTEM", "SYSTEM");
        assert_eq!(places(&joined, &[("SPEAKER_2", "Maya"), ("SPEAKER_3", "Maya")]), at(&[("You", None), ("Maya", Some(0)), ("Speaker 2", Some(2)), ("Them", None)]));

        // The unsure lines get a name. They have no voice, so they come after all voices.
        let side = lines("SPEAKER_2 SYSTEM", "SPEAKER_3 SYSTEM", "Ravi SYSTEM");
        assert_eq!(places(&side, &[("SYSTEM", "Ravi")]), at(&[("You", None), ("Ravi", Some(3)), ("Speaker 1", Some(0)), ("Speaker 2", Some(1)), ("Speaker 3", Some(2))]));
    }

    #[test]
    fn a_call_with_no_voice_on_the_other_side_shows_them() {
        let turns = call(&[("SPEAKER_0 MICROPHONE", 5, LONG), ("SPEAKER_1 SYSTEM", 5, LONG), ("SYSTEM", 5, LONG)]);
        assert_eq!(who(&turns, &[]), ["You = SPEAKER_0", "Them = SPEAKER_1 SYSTEM"]);
        assert_eq!(who(&call(&[("SYSTEM", 2, LONG), ("MICROPHONE", 2, LONG)]), &[]), ["Them = SYSTEM", "You = MICROPHONE"]);
    }

    #[test]
    fn tiny_voices_join_the_one_real_remote_person() {
        let turns = call(&[
            ("SPEAKER_0 MICROPHONE", 60, LONG),
            ("SPEAKER_3 SYSTEM", 1, "yes"),
            ("SPEAKER_2 SYSTEM", 60, LONG),
            ("SPEAKER_4 SYSTEM", 2, "hm okay"),
            ("SPEAKER_5 SYSTEM", 1, "right"),
        ]);
        assert_eq!(who(&turns, &[]), ["You = SPEAKER_0", "Speaker 1 = SPEAKER_2 SPEAKER_4 SPEAKER_3 SPEAKER_5"]);
    }

    #[test]
    fn a_quiet_person_is_not_tiny() {
        // Under 2 % of the words, but about 40 s of speech.
        let turns = call(&[("SPEAKER_0 MICROPHONE", 200, LONG), ("SPEAKER_2 SYSTEM", 200, LONG), ("SPEAKER_3 SYSTEM", 4, LONG)]);
        assert_eq!(who(&turns, &[]), ["You = SPEAKER_0", "Speaker 1 = SPEAKER_2", "Speaker 2 = SPEAKER_3"]);
    }

    #[test]
    fn three_remote_people_stay_three_and_the_rest_is_them() {
        let turns = call(&[
            ("SYSTEM", 8, LONG),
            ("SPEAKER_2 SYSTEM", 20, LONG),
            ("SPEAKER_0 MICROPHONE", 20, LONG),
            ("SPEAKER_4 SYSTEM", 20, LONG),
            ("SPEAKER_1 SYSTEM", 8, LONG),
            ("SPEAKER_5 SYSTEM", 1, "yes"),
            ("SPEAKER_3 SYSTEM", 20, LONG),
        ]);
        assert_eq!(
            who(&turns, &[]),
            ["Speaker 1 = SPEAKER_2", "You = SPEAKER_0", "Speaker 2 = SPEAKER_4", "Speaker 3 = SPEAKER_3", "Them? = SPEAKER_5 SYSTEM SPEAKER_1"]
        );
    }

    #[test]
    fn two_people_at_one_microphone() {
        let guest = |n| call(&[("SPEAKER_0 MICROPHONE", 20, LONG), ("MICROPHONE", 5, LONG), ("SPEAKER_3 MICROPHONE", n, LONG), ("SPEAKER_2 SYSTEM", 20, LONG)]);
        assert_eq!(who(&guest(10), &[]), ["You = SPEAKER_0 MICROPHONE", "Speaker 1 = SPEAKER_3", "Speaker 2 = SPEAKER_2"]);
        // A small part of the microphone's words is not enough for a second person.
        assert_eq!(who(&guest(3), &[]), ["You = SPEAKER_0 SPEAKER_3 MICROPHONE", "Speaker 1 = SPEAKER_2"]);
        // A name is.
        let mut named = guest(3);
        named.iter_mut().filter(|t| t.speaker.as_deref() == Some("SPEAKER_3")).for_each(|t| t.speaker = Some("Guest".into()));
        assert_eq!(who(&named, &[("SPEAKER_3", "Guest")]), ["You = SPEAKER_0 MICROPHONE", "Guest = Guest", "Speaker 2 = SPEAKER_2"]);
    }

    #[test]
    fn in_person_has_no_sides() {
        let two = call(&[("SPEAKER_1", 20, LONG), ("SPEAKER_0", 20, LONG)]);
        assert_eq!(who(&two, &[]), ["Speaker 1 = SPEAKER_1", "Speaker 2 = SPEAKER_0"]);
        let mut six: Vec<(&str, usize, &str)> = ["SPEAKER_0", "SPEAKER_1", "SPEAKER_2", "SPEAKER_3", "SPEAKER_4", "SPEAKER_5"].iter().map(|l| (*l, 12, LONG)).collect();
        six.insert(1, ("SPEAKER_9", 1, "ah"));
        let shown: Vec<String> = speakers(&call(&six), &[]).into_iter().map(|s| s.display).collect();
        assert_eq!(shown, ["Speaker 1", "Speaker 2", "Speaker 3", "Speaker 4", "Speaker 5", "Speaker 6", "Unknown speaker"]);
    }

    #[test]
    fn unknown_lines_are_no_person_and_leave_no_hole_in_the_numbers() {
        let turns = call(&[("SPEAKER_0", 5, LONG), ("UNKNOWN", 5, LONG), ("SPEAKER_2", 5, LONG)]);
        assert_eq!(who(&turns, &[]), ["Speaker 1 = SPEAKER_0", "Speaker 2 = SPEAKER_2", "Unknown speaker? = UNKNOWN"]);
        // Not even when one person is left: core says that it did not match.
        assert_eq!(who(&turns[..10], &[]), ["Speaker 1 = SPEAKER_0", "Unknown speaker? = UNKNOWN"]);
    }

    #[test]
    fn names_that_were_set_before_win() {
        // Renamed one label at a time by an older Margin, so the other label stayed.
        let one_to_one = call(&[("Asha MICROPHONE", 9, LONG), ("MICROPHONE", 5, LONG), ("Ravi", 5, LONG), ("SPEAKER_2 SYSTEM", 9, LONG)]);
        assert_eq!(who(&one_to_one, &[("SPEAKER_0", "Asha"), ("SYSTEM", "Ravi")]), ["Asha = Asha MICROPHONE", "Ravi = Ravi SPEAKER_2"]);
        // The user's name for the microphone wins over core's guess for its voice.
        let own = call(&[("Asha", 5, LONG), ("SPEAKER_0 MICROPHONE", 9, LONG)]);
        let guessed = [named("SPEAKER_0", "Asha K", Source::Guess), named("MICROPHONE", "Asha", Source::User)];
        assert_eq!(shown_with(&own, &guessed), ["Asha = Asha SPEAKER_0"]);
        // With other people on a call, the microphone is one person, whatever its voice is called.
        let mut on_call = own.clone();
        on_call.extend(call(&[("SPEAKER_2 SYSTEM", 3, LONG)]));
        assert_eq!(who(&on_call, &[("SPEAKER_0", "Asha K"), ("MICROPHONE", "Asha")])[0], "Asha = Asha SPEAKER_0");
        // A name in speaker_map only. Two names are never one person, and a tiny voice with
        // a name stays.
        let named = call(&[("SPEAKER_2 SYSTEM", 90, LONG), ("Mina SYSTEM", 1, "yes"), ("SYSTEM", 5, LONG)]);
        assert_eq!(who(&named, &[("SPEAKER_2", "Ravi"), ("SPEAKER_3", "Mina")]), ["Ravi = SPEAKER_2", "Mina = Mina", "Them? = SYSTEM"]);
        // The same name on two voices is one person.
        let twice = call(&[("SPEAKER_2 SYSTEM", 9, LONG), ("SPEAKER_3 SYSTEM", 9, LONG)]);
        assert_eq!(who(&twice, &[("SPEAKER_2", "Ravi"), ("SPEAKER_3", "Ravi")]), ["Ravi = SPEAKER_2 SPEAKER_3"]);
    }

    #[test]
    fn a_rename_never_gives_a_number_to_another_voice() {
        let before = call(&[("SPEAKER_0", 5, LONG), ("SPEAKER_1", 5, LONG)]);
        let mut after = before.clone();
        after.iter_mut().filter(|t| t.speaker.as_deref() == Some("SPEAKER_0")).for_each(|t| t.speaker = Some("Asha".into()));
        assert_eq!(who(&before, &[]), ["Speaker 1 = SPEAKER_0", "Speaker 2 = SPEAKER_1"]);
        assert_eq!(who(&after, &[("SPEAKER_0", "Asha")]), ["Asha = Asha", "Speaker 2 = SPEAKER_1"]);
    }

    #[test]
    fn a_saved_voice_comes_from_one_voice() {
        let labels = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let turns = call(&[("SPEAKER_2 SYSTEM", 60, LONG), ("SPEAKER_3 SYSTEM", 60, LONG), ("SPEAKER_4 SYSTEM", 1, "yes"), ("SYSTEM", 5, LONG)]);
        assert_eq!(one_voice(&turns, &[], &labels(&["SYSTEM", "SPEAKER_4", "SPEAKER_2"])), Some("SPEAKER_2"));
        assert_eq!(one_voice(&turns, &[], &labels(&["SPEAKER_2", "SPEAKER_3"])), None);
        assert_eq!(one_voice(&turns, &[], &labels(&["SYSTEM", "SPEAKER_4"])), None);
        assert_eq!(one_voice(&turns, &[], &labels(&["SPEAKER_4"])), Some("SPEAKER_4"));
    }

    #[test]
    fn no_lines_and_lines_with_no_label() {
        assert!(speakers(&[], &[]).is_empty());
        let bare = Turn { speaker: None, ts: "0:00".into(), text: "hi".into(), source: None };
        assert!(speakers(&[bare], &[]).is_empty());
    }

    /// "Record call" for a meeting in one room: everyone is at the microphone.
    fn room(call_lines: usize) -> Vec<Turn> {
        call(&[
            ("SPEAKER_0 MICROPHONE", 20, LONG),
            ("SPEAKER_3 MICROPHONE", 3, LONG),
            ("SPEAKER_4 MICROPHONE", 3, LONG),
            ("MICROPHONE", 4, LONG),
            ("SYSTEM", call_lines, "hm"),
        ])
    }

    #[test]
    fn a_room_recorded_as_a_call_has_no_you() {
        let people = ["Speaker 1 = SPEAKER_0", "Speaker 2 = SPEAKER_3", "Speaker 3 = SPEAKER_4"];
        assert_eq!(who(&room(0), &[]), [people[0], people[1], people[2], "Unknown speaker? = MICROPHONE"]);
        assert_eq!(who(&room(2), &[]), [people[0], people[1], people[2], "Unknown speaker? = MICROPHONE", "Them? = SYSTEM"]);
        // A name that the user gave still wins, on a voice and on the lines with only a side.
        let mut named = room(2);
        named.iter_mut().filter(|t| t.speaker.as_deref() == Some("SPEAKER_3")).for_each(|t| t.speaker = Some("Maya Chen".into()));
        assert_eq!(who(&named, &[("SPEAKER_3", "Maya Chen")])[1], "Maya Chen = Maya Chen");
        named.iter_mut().filter(|t| t.speaker.as_deref() == Some("MICROPHONE")).for_each(|t| t.speaker = Some("Daniel Okafor".into()));
        assert_eq!(who(&named, &[("SPEAKER_3", "Maya Chen"), ("MICROPHONE", "Daniel Okafor")])[3], "Daniel Okafor = Daniel Okafor");
    }

    #[test]
    fn a_room_with_one_voice_or_none_does_not_show_you() {
        let one = call(&[("SPEAKER_0 MICROPHONE", 9, LONG), ("MICROPHONE", 3, LONG)]);
        assert_eq!(who(&one, &[]), ["Speaker 1 = SPEAKER_0 MICROPHONE"]);
        assert_eq!(who(&call(&[("MICROPHONE", 3, LONG)]), &[]), ["Unknown speaker? = MICROPHONE"]);
    }

    #[test]
    fn the_call_side_must_have_under_one_percent_for_a_room() {
        const NINE: &str = "a b c d e f g h i";
        let turns = |here: usize| call(&[("SPEAKER_0 MICROPHONE", here - 1, NINE), ("SPEAKER_3 MICROPHONE", 1, NINE), ("SYSTEM", 1, "yes")]);
        // 1 word of 91 and of 100: a call, so the microphone side is "You".
        for here in [10, 11] {
            assert_eq!(who(&turns(here), &[]), ["You = SPEAKER_0 SPEAKER_3", "Them = SYSTEM"]);
        }
        // 1 word of 109.
        assert_eq!(who(&turns(12), &[]), ["Speaker 1 = SPEAKER_0", "Speaker 2 = SPEAKER_3", "Them? = SYSTEM"]);
    }

    /// One person on each side, and the other side also has lines with no voice.
    fn one_to_one() -> Vec<Turn> {
        call(&[
            ("SPEAKER_0 MICROPHONE", 20, LONG),
            ("SPEAKER_2 SYSTEM", 20, LONG),
            ("MICROPHONE", 5, LONG),
            ("SYSTEM", 5, LONG),
            ("SPEAKER_1 SYSTEM", 5, LONG),
        ])
    }

    fn shown_with(turns: &[Turn], names: &[Named]) -> Vec<String> {
        speakers(turns, names).iter().map(|s| format!("{}{} = {}", s.display, if s.unsure { "?" } else { "" }, s.labels.join(" "))).collect()
    }

    #[test]
    fn a_guessed_name_stays_on_its_voice() {
        let guess = [named("SPEAKER_2", "Daniel Okafor", Source::Guess)];
        assert_eq!(shown_with(&one_to_one(), &guess), ["You = SPEAKER_0 MICROPHONE", "Daniel Okafor = SPEAKER_2", "Them? = SYSTEM SPEAKER_1"]);
        // The name that the user confirmed goes to every line of the person.
        let confirmed = [named("SPEAKER_2", "Daniel Okafor", Source::User)];
        assert_eq!(shown_with(&one_to_one(), &confirmed), ["You = SPEAKER_0 MICROPHONE", "Daniel Okafor = SPEAKER_2 SYSTEM SPEAKER_1"]);
    }

    #[test]
    fn a_guessed_name_on_the_microphone_voice_leaves_you_on_the_other_lines() {
        let guess = [named("SPEAKER_0", "Maya Chen", Source::Guess)];
        assert_eq!(shown_with(&one_to_one(), &guess), ["Maya Chen = SPEAKER_0", "Speaker 1 = SPEAKER_2 SYSTEM SPEAKER_1", "You = MICROPHONE"]);
    }

    #[test]
    fn a_guessed_name_causes_no_merge() {
        let two = call(&[("SPEAKER_2 SYSTEM", 9, LONG), ("SPEAKER_3 SYSTEM", 9, LONG)]);
        let guess = |label| named(label, "Daniel Okafor", Source::Guess);
        let apart = ["Daniel Okafor = SPEAKER_2", "Daniel Okafor = SPEAKER_3"];
        assert_eq!(shown_with(&two, &[guess("SPEAKER_2"), guess("SPEAKER_3")]), apart);
        assert_eq!(shown_with(&two, &[named("SPEAKER_2", "Daniel Okafor", Source::User), guess("SPEAKER_3")]), apart);
        // A tiny voice next to a guessed one does not become a person of its own.
        let tiny = call(&[("SPEAKER_2 SYSTEM", 90, LONG), ("SPEAKER_3 SYSTEM", 1, "yes")]);
        assert_eq!(shown_with(&tiny, &[guess("SPEAKER_2")]), ["Daniel Okafor = SPEAKER_2", "Them? = SPEAKER_3"]);
        // A guess for a side of the call stays on those lines.
        let side = call(&[("SPEAKER_2 SYSTEM", 9, LONG), ("SYSTEM", 3, LONG)]);
        assert_eq!(shown_with(&side, &[guess("SYSTEM")]), ["Speaker 1 = SPEAKER_2", "Daniel Okafor = SYSTEM"]);
    }

    #[test]
    fn the_owners_own_name_from_core_is_sure_in_a_call_only() {
        let own = [named("SPEAKER_0", "Maya Chen", Source::OwnVoice)];
        assert_eq!(shown_with(&one_to_one(), &own), ["Maya Chen = SPEAKER_0 MICROPHONE", "Speaker 1 = SPEAKER_2 SYSTEM SPEAKER_1"]);
        // In a room, the microphone voice can be anyone, so the name is a guess.
        let room = call(&[("SPEAKER_0 MICROPHONE", 20, LONG), ("MICROPHONE", 4, LONG)]);
        assert_eq!(shown_with(&room, &own), ["Maya Chen = SPEAKER_0", "Unknown speaker? = MICROPHONE"]);
    }

    #[test]
    fn a_guessed_name_in_a_room_stays_on_its_voice() {
        let guess = [named("SPEAKER_3", "Daniel Okafor", Source::Guess)];
        assert_eq!(
            shown_with(&room(2), &guess),
            ["Speaker 1 = SPEAKER_0", "Daniel Okafor = SPEAKER_3", "Speaker 3 = SPEAKER_4", "Unknown speaker? = MICROPHONE", "Them? = SYSTEM"]
        );
        // Also with one voice, where a confirmed name would take every line.
        let one = call(&[("SPEAKER_0 MICROPHONE", 9, LONG), ("MICROPHONE", 3, LONG)]);
        assert_eq!(shown_with(&one, &[named("SPEAKER_0", "Daniel Okafor", Source::Guess)]), ["Daniel Okafor = SPEAKER_0", "Unknown speaker? = MICROPHONE"]);
    }

    #[test]
    fn a_very_long_transcript_is_quick() {
        let parts = ["SPEAKER_0 MICROPHONE", "SPEAKER_2 SYSTEM", "MICROPHONE", "SYSTEM", "SPEAKER_3 SYSTEM"];
        let lines: Vec<(&str, usize, &str)> = (0..100_000).map(|i| (parts[i % parts.len()], 1, LONG)).collect();
        let turns = call(&lines);
        let start = std::time::Instant::now();
        assert_eq!(speakers(&turns, &[]).len(), 4);
        // About 11 days of speech. The limit is loose, for a busy build machine.
        assert!(start.elapsed() < std::time::Duration::from_secs(3), "{:?}", start.elapsed());
    }
}
