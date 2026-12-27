//! Rename a person everywhere in a meeting, and optionally remember their voice
//! (DECISIONS.md D7).
//!
//! Order matters. Every file write happens first, then the overlay confirmation, because
//! upstream binds that confirmation to the file's sha256.

use crate::people::{self, Named};
use crate::voicesagain::Person;
use crate::library;
use minutes_core::diarize::{AttributionSource, Confidence, SpeakerAttribution};
use minutes_core::markdown::split_frontmatter;
use minutes_core::voice::{self, TrustClass, VoiceSampleInput};
use regex::Regex;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct RenameResult {
    pub voice_saved: bool,
    pub note: Option<String>,
}

/// Rename one person. `labels` are the labels of the file that the app shows as this person
/// (people.rs, D106), so every one of them gets the name.
pub fn rename(path: &Path, labels: &[String], new_name: &str, remember_voice: bool) -> Result<RenameResult, String> {
    library::ensure_inside_output(path)?;
    let new_name = new_name.trim();
    if labels.iter().all(|l| l == new_name) {
        return Ok(RenameResult { voice_saved: false, note: None });
    }
    let before = crate::fsutil::with_file_lock(path, || rename_locked(path, labels, new_name))?;
    // Voice memory: outside the lock, because it can read the audio of the meeting.
    if !remember_voice {
        return Ok(RenameResult { voice_saved: false, note: None });
    }
    let note = remember(path, &before, labels, new_name)?;
    Ok(RenameResult { voice_saved: note.is_none(), note: note.map(String::from) })
}

/// The name in the file and in core's overlay. Returns the file as it was before.
fn rename_locked(path: &Path, labels: &[String], new_name: &str) -> Result<String, String> {
    // 1. The file.
    let before = rename_in_file(path, labels, new_name)?;

    // 2. The upstream overlay rows, so the CLI and MCP see the confirmation too.
    let (_, map) = library::transcript_of(&before);
    for label in labels {
        for raw in origins(&map, label) {
            if let Err(error) = minutes_core::overlays::write_speaker_confirmation(path, &raw, new_name, Some(label), None) {
                tracing::warn!(%error, "overlay confirmation not written");
            }
        }
    }
    Ok(before)
}

const NO_VOICE_DATA: &str = "Renamed. This meeting has no voice data for that speaker, so the voice wasn't saved.";
const EARLIER_MARGIN: &str = concat!(
    "Renamed. This meeting is from an earlier version of ",
    app_name!(),
    ", and it gave no clear voice from the audio. So the voice wasn't saved. Name this person once more in a new meeting."
);

const NEW_MODEL_COMES: &str = concat!(
    "Renamed. ",
    app_name!(),
    " still downloads its new speaker model, so the voice wasn't saved. Name this person once more when the note about it is gone from Settings → Transcription."
);

/// Save the sample of one voice, never of two that share the name. Returns why it was not saved.
fn remember(path: &Path, before: &str, labels: &[String], new_name: &str) -> Result<Option<&'static str>, String> {
    let (turns, map) = library::transcript_of(before);
    let Some(label) = people::one_voice(&turns, &map, labels) else {
        return Ok(Some("Renamed. These lines don't come from one clear voice, so no voice was saved."));
    };
    let model = crate::voicesagain::voice_model();
    let sample = match voice::load_meeting_embeddings_sidecar(path) {
        None => return Ok(Some(NO_VOICE_DATA)),
        // A voice of the old model would not fit the voices that Margin makes soon.
        Some(_) if !crate::speakermodel::in_use() => return Ok(Some(NEW_MODEL_COMES)),
        Some(data) => match voice_data(data, model) {
            Some(mut voices) => {
                let Some((raw_label, embedding)) = origins(&map, label).into_iter().find_map(|raw| voices.remove(&raw).map(|e| (raw, e))) else {
                    return Ok(Some(NO_VOICE_DATA));
                };
                sample_of(path, before, label, new_name, raw_label, embedding, model)
            }
            // The numbers of another model say nothing to this one. So the audio must (D144).
            None => match crate::voicesagain::from_meeting(path, new_name) {
                Some(sample) => sample,
                None => return Ok(Some(EARLIER_MARGIN)),
            },
        },
    };
    let _hold = crate::voicesagain::hold();
    let conn = voice::open_db().map_err(|e| e.to_string())?;
    voice::insert_voice_sample(&conn, &sample).map_err(|e| format!("Renamed, but the voice couldn't be saved: {e}"))?;
    Ok(None)
}

/// The voices of a meeting, when they are of `model`. The file beside the meeting names its
/// model since core v0.46. An older one has no name, and is of an earlier model.
fn voice_data(data: voice::MeetingEmbeddingsSidecar, model: &str) -> Option<HashMap<String, Vec<f32>>> {
    (data.model_id.as_deref() == Some(model)).then_some(data.embeddings)
}

fn sample_of(path: &Path, before: &str, label: &str, name: &str, raw_label: String, embedding: Vec<f32>, model: &str) -> VoiceSampleInput {
    let (speech_seconds, segment_count) = speech_stats(before, label);
    VoiceSampleInput {
        person_slug: voice::person_slug(name),
        name: name.to_string(),
        embedding,
        model_id: model.to_string(),
        trust_class: TrustClass::ManuallyConfirmed,
        meeting_path: Some(path.display().to_string()),
        sidecar_speaker: Some(raw_label),
        capture_source: Some("margin-rename".into()),
        speech_seconds,
        segment_count,
        quality_json: None,
        similarity: None,
        top2_margin: None,
        threshold_version: None,
        sensitivity: "normal".into(),
        created_at: None,
    }
}

/// Write the name into the meeting file, and return the file as it was before.
fn rename_in_file(path: &Path, labels: &[String], new_name: &str) -> Result<String, String> {
    let content = crate::fsutil::read_meeting(path).map_err(|e| e.to_string())?;
    let updated = renamed(&content, labels, new_name)?;
    if updated != content {
        crate::fsutil::write_atomic(path, updated.as_bytes(), None).map_err(|e| e.to_string())?;
    }
    Ok(content)
}

/// The diarization labels (SPEAKER_n, or a side of the call) behind a label of the
/// transcript. Voice embeddings are keyed by them. After a rename, `speaker_map` has them.
fn origins(map: &[Named], label: &str) -> Vec<String> {
    let known: Vec<String> = map.iter().filter(|n| n.name == label || n.label == label).map(|n| n.label.clone()).collect();
    if known.is_empty() { vec![label.to_string()] } else { known }
}

/// The meeting file with `new_name` in place of each label: the transcript, whole-word
/// mentions outside the user's notes, and the frontmatter. All of it is built in memory for
/// one write, so a failure in the header cannot leave a half-done rename.
fn renamed(content: &str, labels: &[String], new_name: &str) -> Result<String, String> {
    if new_name.is_empty() {
        return Err("Enter a name.".into());
    }
    if new_name.contains(['[', ']', '\n']) {
        return Err("Names can't contain brackets or line breaks.".into());
    }
    let (fm_text, _) = split_frontmatter(content);
    let map = library::speaker_map(&serde_yaml::from_str(fm_text).unwrap_or(serde_yaml::Value::Null));
    let mut raw_labels: Vec<String> = Vec::new();
    for raw in labels.iter().flat_map(|l| origins(&map, l)) {
        if !raw_labels.contains(&raw) {
            raw_labels.push(raw);
        }
    }
    let renamed_body = rename_in_body(content, labels, new_name);
    let is_label = |s: &str| labels.iter().any(|l| l == s);
    crate::frontmatter::edit(&renamed_body, |fm| {
        for raw in &raw_labels {
            match fm.speaker_map.iter_mut().find(|a| a.speaker_label == *raw) {
                Some(entry) => {
                    entry.name = new_name.to_string();
                    entry.confidence = Confidence::High;
                    entry.source = AttributionSource::Manual;
                }
                None => fm.speaker_map.push(SpeakerAttribution {
                    speaker_label: raw.clone(),
                    name: new_name.to_string(),
                    confidence: Confidence::High,
                    source: AttributionSource::Manual,
                }),
            }
        }
        // The clear voice stands first in `labels`. Keep it first here too: a later rename
        // of the name takes the voice sample from the first entry that has one.
        let place = |a: &SpeakerAttribution| raw_labels.iter().position(|raw| *raw == a.speaker_label);
        let slots: Vec<usize> = (0..fm.speaker_map.len()).filter(|&i| place(&fm.speaker_map[i]).is_some()).collect();
        let mut entries: Vec<_> = slots.iter().map(|&i| fm.speaker_map[i].clone()).collect();
        entries.sort_by_key(|a| place(a));
        for (slot, entry) in slots.into_iter().zip(entries) {
            fm.speaker_map[slot] = entry;
        }
        fm.attendees.retain(|a| !is_label(a));
        if !fm.attendees.iter().any(|a| a == new_name) {
            fm.attendees.push(new_name.to_string());
        }
        // Summaries assign action items and commitments to labels too.
        let is_owner = |s: &str| is_label(s.trim_start_matches('@'));
        for item in fm.action_items.iter_mut().filter(|i| is_owner(&i.assignee)) {
            item.assignee = new_name.to_string();
        }
        for intent in fm.intents.iter_mut() {
            if intent.who.as_deref().is_some_and(is_owner) {
                intent.who = Some(new_name.to_string());
            }
        }
        if fm.people.iter().any(|p| is_label(p)) {
            fm.people.retain(|p| !is_label(p));
            if !fm.people.iter().any(|p| p == new_name) {
                fm.people.push(new_name.to_string());
            }
        }
    })
    .map_err(|e| format!("Could not update the meeting header: {e}"))
}

/// Finds the labels in the text of a summary. MICROPHONE, SYSTEM and UNKNOWN are also
/// normal words ("the SYSTEM is down"), so they count only as an owner, `@SYSTEM`.
fn mentions(labels: &[String]) -> Option<Regex> {
    let (sides, names): (Vec<&String>, Vec<&String>) = labels.iter().partition(|l| people::is_side_or_unknown(l));
    let any = |list: &[&String]| list.iter().map(|l| regex::escape(l)).collect::<Vec<_>>().join("|");
    let mut parts = Vec::new();
    if !names.is_empty() {
        parts.push(format!(r"\b(?:{})\b", any(&names)));
    }
    if !sides.is_empty() {
        parts.push(format!(r"(?P<at>@)(?:{})\b", any(&sides)));
    }
    (!parts.is_empty()).then(|| Regex::new(&parts.join("|")).unwrap())
}

fn rename_in_body(content: &str, labels: &[String], new_name: &str) -> String {
    let (_, body) = split_frontmatter(content);
    let head = &content[..content.len() - body.len()];
    let words = mentions(labels);
    // The same sections as the meeting view and the notes save see (`library::section_spans`).
    let spans = library::section_spans(body);
    let mut out = String::from(head);
    let mut at = 0;
    for span in &spans {
        // Text before the first heading is not in a section: word-replace it as before.
        replace_words(&body[at..span.start], words.as_ref(), new_name, &mut out);
        out.push_str(&body[span.start..span.content_start]);
        let text = &body[span.content_start..span.end];
        match span.heading.as_str() {
            "Transcript" => {
                for line in text.split_inclusive('\n') {
                    match label_in(line).filter(|r| labels.iter().any(|l| *l == line[r.clone()])) {
                        Some(r) => {
                            out.push_str(&line[..r.start]);
                            out.push_str(new_name);
                            out.push_str(&line[r.end..]);
                        }
                        None => out.push_str(line),
                    }
                }
            }
            // The user's own words stay as typed.
            "Notes" => out.push_str(text),
            _ => replace_words(text, words.as_ref(), new_name, &mut out),
        }
        at = span.end;
    }
    replace_words(&body[at..], words.as_ref(), new_name, &mut out);
    out
}

/// Where the label is in a transcript line, read the way the meeting view reads it.
fn label_in(line: &str) -> Option<std::ops::Range<usize>> {
    let text = line.trim();
    let start = line.len() - line.trim_start().len();
    let label = library::turn_re().captures(text)?.get(1)?;
    Some(start + label.start()..start + label.end())
}

fn replace_words(text: &str, words: Option<&Regex>, new_name: &str, out: &mut String) {
    let Some(words) = words else { return out.push_str(text) };
    for line in text.split_inclusive('\n') {
        out.push_str(&words.replace_all(line, |c: &regex::Captures| {
            let at = c.name("at").map_or("", |m| m.as_str());
            format!("{at}{new_name}")
        }));
    }
}

/// Rough seconds of speech for a label: time from each of its turns to the next turn.
fn speech_stats(content: &str, label: &str) -> (f64, u32) {
    let re = Regex::new(r"^\[(?:(.+?) )?(\d+:\d{2}(?::\d{2})?)\]").unwrap();
    let turns: Vec<(Option<String>, f64)> = content
        .lines()
        .filter_map(|l| {
            let c = re.captures(l)?;
            Some((c.get(1).map(|m| m.as_str().to_string()), parse_ts(&c[2])))
        })
        .collect();
    let mut seconds = 0.0;
    let mut count = 0;
    for (i, (speaker, ts)) in turns.iter().enumerate() {
        if speaker.as_deref() == Some(label) {
            count += 1;
            let next = turns.get(i + 1).map(|t| t.1).unwrap_or(ts + 5.0);
            seconds += (next - ts).clamp(0.5, 30.0);
        }
    }
    (seconds, count)
}

pub fn parse_ts(ts: &str) -> f64 {
    ts.split(':').fold(0.0, |acc, part| acc * 60.0 + part.parse::<f64>().unwrap_or(0.0))
}

/// Every person with a saved voice, also the voices of an earlier model (D144).
pub fn list_voices() -> Vec<Person> {
    let Ok(conn) = voice::open_db() else { return vec![] };
    crate::voicesagain::people(&conn, crate::voicesagain::voice_model())
}

pub fn forget_voice(slug: &str) -> Result<(), String> {
    let _hold = crate::voicesagain::hold();
    let conn = voice::open_db().map_err(|e| e.to_string())?;
    voice::delete_profile(&conn, slug).map_err(|e| e.to_string())?;
    crate::voicesagain::forget(slug);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(list: &[&str]) -> Vec<String> {
        list.iter().map(|l| l.to_string()).collect()
    }

    /// A made-up call: one person on each side, with every kind of label.
    const CALL: &str = "---\ntitle: \"T: one\"\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\naliases: [x]\nattendees:\n- SPEAKER_2\nspeaker_map:\n- speaker_label: SPEAKER_2\n  name: SPEAKER_2\n  confidence: low\n  source: llm\naction_items:\n- assignee: SYSTEM\n  task: send the deck\n  status: open\n- assignee: SPEAKER_0\n  task: book the room\n  status: open\n# a comment\n---\n\n## Summary\n\nSPEAKER_2 asks why the SYSTEM is slow. SPEAKER_20 agrees.\n\n## Action Items\n\n- [ ] @SYSTEM: send the deck\n\n## Notes\n\n- ask SPEAKER_2\n\n## Transcript\n\n[SPEAKER_0 0:00] [MICROPHONE] hello SPEAKER_2\n[SPEAKER_2 0:05] [SYSTEM] hi  there \n[SYSTEM 0:09] the SYSTEM is slow\n[MICROPHONE 0:12] yes\n[SPEAKER_1 0:14] [SYSTEM] \u{0939}\u{093e}\u{0901}\n[SYSTEM Admin 0:20] not a side\n";

    #[test]
    fn a_rename_after_a_merge_names_every_label_and_keeps_the_other_bytes() {
        let dir = std::env::temp_dir().join(format!("margin-rename-merge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, eol) in [("lf.md", "\n"), ("crlf.md", "\r\n")] {
            let path = dir.join(name);
            let file = CALL.replace('\n', eol);
            std::fs::write(&path, &file).unwrap();
            let shown = |content: &str| {
                let (turns, map) = library::transcript_of(content);
                people::speakers(&turns, &map)
            };
            let them = shown(&file).into_iter().find(|s| s.labels.contains(&"SPEAKER_2".to_string())).unwrap();
            assert_eq!(them.display, "Speaker 1");
            assert_eq!(them.labels, ["SPEAKER_2", "SYSTEM", "SPEAKER_1"]);
            assert_eq!(rename_in_file(&path, &them.labels, "Priya").unwrap(), file);

            // Byte for byte: only the labels, the owner of one action item and the
            // attendee change, and `speaker_map` gets one entry for each label.
            let entry = |raw: &str, name: &str, how: &str, by: &str| format!("- speaker_label: {raw}\n  name: {name}\n  confidence: {how}\n  source: {by}\n");
            let expected = CALL
                .replace("attendees:\n- SPEAKER_2", "attendees:\n- Priya")
                .replace(
                    &entry("SPEAKER_2", "SPEAKER_2", "low", "llm"),
                    &["SPEAKER_2", "SYSTEM", "SPEAKER_1"].map(|raw| entry(raw, "Priya", "high", "manual")).concat(),
                )
                .replace("assignee: SYSTEM", "assignee: Priya")
                .replace("SPEAKER_2 asks", "Priya asks")
                .replace("@SYSTEM:", "@Priya:")
                .replace("[SPEAKER_2 0:05]", "[Priya 0:05]")
                .replace("[SYSTEM 0:09]", "[Priya 0:09]")
                .replace("[SPEAKER_1 0:14]", "[Priya 0:14]")
                .replace('\n', eol);
            let after = std::fs::read(&path).unwrap();
            assert_eq!(String::from_utf8(after).unwrap(), expected);

            // One person still, and a second rename follows all of it.
            let priya = shown(&expected).into_iter().find(|s| s.display == "Priya").unwrap();
            assert_eq!((priya.labels.clone(), priya.turns), (labels(&["Priya"]), 3));
            rename_in_file(&path, &priya.labels, "Priya N").unwrap();
            let again = std::fs::read_to_string(&path).unwrap();
            assert_eq!(again.replace("Priya N", "Priya"), expected);
            assert!(!again.replace("Priya N", "").contains("Priya"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_clear_voice_comes_first_in_the_speaker_map() {
        let entry = |raw: &str| format!("- speaker_label: {raw}\n  name: {raw}\n  confidence: low\n  source: llm\n");
        let file = format!("---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\nspeaker_map:\n{}{}---\n\n## Transcript\n\n[SPEAKER_2 0:00] hi\n", entry("SPEAKER_4"), entry("SPEAKER_2"));
        let out = renamed(&file, &labels(&["SPEAKER_2", "SPEAKER_4"]), "Priya").unwrap();
        let (_, map) = library::transcript_of(&out);
        assert_eq!(origins(&map, "Priya"), ["SPEAKER_2", "SPEAKER_4"]);
    }

    #[test]
    fn a_name_that_starts_with_the_label_stays() {
        let file = "---\ntitle: T\n---\n\n## Transcript\n\n[Asha 0:00] hi\n[Asha Rao 0:05] yes\n";
        assert_eq!(rename_in_body(file, &labels(&["Asha"]), "Mina"), file.replace("[Asha 0:00]", "[Mina 0:00]"));
    }

    #[test]
    fn a_renamed_voice_keeps_its_origin_for_the_voice_memory() {
        let map = [("SPEAKER_2", "Priya"), ("SYSTEM", "Priya"), ("SPEAKER_0", "Asha")].map(|(l, n)| Named { label: l.into(), name: n.into(), source: people::Source::User });
        assert_eq!(origins(&map, "Priya"), ["SPEAKER_2", "SYSTEM"]);
        assert_eq!(origins(&map, "SPEAKER_0"), ["SPEAKER_0"]);
        assert_eq!(origins(&map, "SPEAKER_7"), ["SPEAKER_7"]);
    }

    #[test]
    fn renames_everywhere_but_notes() {
        let file = "---\ntitle: T\n---\n\n## Summary\n\nSPEAKER_1 owns pricing.\n\n## Notes\n\n- ask SPEAKER_1\n\n## Transcript\n\n[SPEAKER_1 0:00] hi\n[SPEAKER_10 0:05] no\n";
        let out = rename_in_body(file, &labels(&["SPEAKER_1"]), "Priya");
        assert!(out.contains("Priya owns pricing."));
        assert!(out.contains("- ask SPEAKER_1"));
        assert!(out.contains("[Priya 0:00] hi"));
        assert!(out.contains("[SPEAKER_10 0:05] no"));
    }

    #[test]
    fn an_open_fence_in_an_ai_section_does_not_hide_the_other_sections() {
        let file = "---\ntitle: T\n---\n\n## Summary\n\n```\nSPEAKER_1 cut off\n\n## Notes\n\n- ask SPEAKER_1\n\n## Transcript\n\n[SPEAKER_1 0:00] hi\n";
        let out = rename_in_body(file, &labels(&["SPEAKER_1"]), "Priya");
        assert!(out.contains("Priya cut off"));
        assert!(out.contains("- ask SPEAKER_1"));
        assert!(out.contains("[Priya 0:00] hi"));
        // The same sections as the library sees: nothing but the label changes.
        assert_eq!(out.replace("Priya", "SPEAKER_1"), file);
    }

    #[test]
    fn a_rename_and_the_header_edit_keep_unknown_keys_and_crlf() {
        let lf = "---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\naliases: [x]\nspeaker_map:\n- speaker_label: SPEAKER_1\n  name: SPEAKER_1\n  confidence: low\n  source: llm\n---\n\n## Transcript\n\n[SPEAKER_1 0:00] hi\n";
        for eol in ["\n", "\r\n"] {
            let file = lf.replace('\n', eol);
            let body = rename_in_body(&file, &labels(&["SPEAKER_1"]), "Priya");
            let out = crate::frontmatter::edit(&body, |fm| fm.speaker_map[0].name = "Priya".into()).unwrap();
            assert!(out.contains(&format!("aliases: [x]{eol}")));
            assert!(out.contains(&format!("name: Priya{eol}")));
            assert!(out.contains(&format!("[Priya 0:00] hi{eol}")));
            assert_eq!(out.replace("Priya", "SPEAKER_1").replace(&format!("source: manual{eol}"), &format!("source: llm{eol}")).replace("confidence: high", "confidence: low"), file);
        }
    }

    /// Core v0.34 wrote no model name, and the numbers have the same length.
    #[test]
    fn voice_data_of_another_model_is_not_used() {
        let dir = crate::audiofile::tests::temp_dir("voice-data");
        let meeting = dir.join("m.md");
        let voices = HashMap::from([("SPEAKER_2".to_string(), vec![0.5f32; 512])]);
        let read = || voice_data(voice::load_meeting_embeddings_sidecar(&meeting).unwrap(), "now");
        voice::save_meeting_embeddings(&meeting, &voices);
        assert_eq!(read(), None);
        voice::save_meeting_embeddings_for_model(&meeting, "before", &voices);
        assert_eq!(read(), None);
        voice::save_meeting_embeddings_for_model(&meeting, "now", &voices);
        assert_eq!(read(), Some(voices));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn speech_stats_counts_turns() {
        let file = "[A 0:00] x\n[B 0:10] y\n[A 0:20] z\n";
        let (secs, n) = speech_stats(file, "A");
        assert_eq!(n, 2);
        assert!((secs - 15.0).abs() < 0.01);
        let long = "[A 99:50] x\n[B 100:00] y\n[A 100:10] z\n";
        let (secs, n) = speech_stats(long, "A");
        assert_eq!(n, 2);
        assert!((secs - 15.0).abs() < 0.01);
    }
}
