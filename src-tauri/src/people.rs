//! Who is who in a transcript: which labels of the file are one person, and the name that
//! the app shows for each person (DECISIONS.md D106).
//!
//! In a call, core gives one person more than one label. A line that it matched to a voice
//! is `[SPEAKER_2 1:05] [SYSTEM] text`, and a line that it could not match is
//! `[SYSTEM 1:09] text`. This module joins such labels when Margin reads the file. It never
//! writes. The meeting view, the speaker rename, Copy and Ask all use this one rule.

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

impl Label<'_> {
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
        self.text == "UNKNOWN" && self.name.is_none()
    }

    fn tiny(&self, all_words: usize) -> bool {
        self.name.is_none() && (self.words as f64) < all_words as f64 * TINY_SHARE && self.seconds < TINY_SECONDS
    }
}

/// The people of a transcript in the order of their first line. Lines that no person can
/// have for certain come last. `map` is `speaker_map`.
pub fn speakers(turns: &[Turn], map: &[Named]) -> Vec<Speaker> {
    let labels = tally(turns, map);
    let mut groups = at_the_microphone(&labels);
    groups.extend(by_voice(&labels, Some(Side::Call)));
    groups.extend(by_voice(&labels, None));
    let mut groups = join_same_name(groups, &labels);
    // `tally` keeps the order of the first line, so the lowest index speaks first.
    groups.sort_by_key(|g| (g.unsure, g.labels.iter().min().copied()));

    // A person who is named keeps the place of the number, so a rename never gives the
    // number of one voice to another voice. "You" and the unsure lines take no number.
    let mut number = 0;
    groups
        .iter()
        .map(|g| {
            let voice = g.labels.iter().any(|&i| labels[i].voice());
            if voice && !g.owner && !g.unsure {
                number += 1;
            }
            shown(g, &labels, voice.then_some(number))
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

fn shown(group: &Group, labels: &[Label], number: Option<usize>) -> Speaker {
    let mut members = group.labels.clone();
    // The label with the name stands for the person, then the voice with the most words.
    members.sort_by_key(|&i| (!labels[i].renamed(), !labels[i].voice(), std::cmp::Reverse(labels[i].words)));
    let name = group_name(group, labels).map(String::from);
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
    labels
}

fn new_label<'a>(text: &'a str, map: &'a [Named]) -> Label<'a> {
    let raw = is_raw(text);
    let origins = if raw { vec![text] } else { map.iter().filter(|n| n.name == text).map(|n| n.label.as_str()).collect() };
    let name = if raw { map.iter().find(|n| n.label == text && n.name != text).map(|n| n.name.as_str()) } else { Some(text) };
    Label { text, side: None, words: 0, seconds: 0.0, turns: 0, origins, name }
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

/// The call side, or a meeting with no sides. Each clear voice is a person. The rest (tiny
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
        } else if label.name.is_some() {
            sides.push(Group::person(vec![i]));
        } else {
            loose.push(i);
        }
    }
    let mut people = join_same_name(voices, labels);
    // One voice in the call, and one name that the user gave to the whole other side: the
    // same person.
    let one_unnamed = people.len() == 1 && group_name(&people[0], labels).is_none();
    if side == Some(Side::Call) && one_unnamed && sides.len() == 1 {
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

/// The name of a group: one that is in the file itself wins over one from `speaker_map`.
fn group_name<'a>(group: &Group, labels: &[Label<'a>]) -> Option<&'a str> {
    let named = |renamed: bool| group.labels.iter().find(|&&i| labels[i].renamed() == renamed && labels[i].name.is_some());
    named(true).or_else(|| named(false)).and_then(|&i| labels[i].name)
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
        assert_eq!(who(&own, &[("SPEAKER_0", "Asha K"), ("MICROPHONE", "Asha")]), ["Asha = Asha SPEAKER_0"]);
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
