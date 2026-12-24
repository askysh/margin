//! "Keep audio" for recordings that the user added (DECISIONS.md D108). Core's cleanup does
//! the work for the recordings that Margin makes, and it has two gaps for added ones:
//!
//! - It knows WAV and MOV only. The m4a beside an added meeting would stay for ever, also
//!   when Settings says 7 days.
//! - It counts from the date of the recording. A recording of last month would lose its
//!   audio in the second that its transcript is ready.
//!
//! So for an added recording the days count from the date, and from the moment that the file
//! came to Margin. The later one decides.
//!
//! Only added recordings. The time of a file changes when a folder is copied or synced again,
//! and a recording that Margin made must still go on its day. An m4a that another program put
//! beside its note is not Margin's to delete.

use crate::{added, audiofile, library};
use chrono::{DateTime, Local};
use minutes_core::retention::{RetentionAction, RetentionAudioClass, RetentionPlan};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Core counts whole days, and deletes when more than `days` of them are over.
fn is_over(since: SystemTime, days: u32, now: SystemTime) -> bool {
    now.duration_since(since).unwrap_or_default() >= Duration::from_secs((u64::from(days) + 1) * 86_400)
}

/// The copy keeps the time at which Margin wrote it, also after it moves to the meeting.
fn is_old_file(path: &Path, days: u32, now: SystemTime) -> bool {
    std::fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| is_over(t, days, now))
}

/// The meeting files of the recordings that the user added.
pub fn added_meetings() -> HashSet<PathBuf> {
    let ledger = added::desk().ledger();
    ledger.job_ids().filter_map(|id| minutes_core::jobs::load_job(id)?.output_path.map(PathBuf::from)).collect()
}

/// Take out of core's plan the added recordings that came to Margin less than their days ago.
pub fn spare_new_files(plan: &mut RetentionPlan, days: u32, restricted_days: u32, added: &HashSet<PathBuf>) {
    let now = SystemTime::now();
    let days = |class: &RetentionAudioClass| if *class == RetentionAudioClass::Restricted { restricted_days } else { days };
    plan.items.retain(|i| i.action != RetentionAction::DeleteCandidate || !is_spared(&i.path, days(&i.class), added, now));
}

/// An added recording that came to Margin less than its days ago.
fn is_spared(audio: &Path, days: u32, added: &HashSet<PathBuf>, now: SystemTime) -> bool {
    added.contains(&audio.with_extension("md")) && !is_old_file(audio, days, now)
}

/// The added recordings that core's plan does not see and that are too old now.
pub fn due(days: u32, restricted_days: u32, added: &HashSet<PathBuf>) -> Vec<PathBuf> {
    let meetings = library::list().into_iter().map(|m| (PathBuf::from(m.path), m.date)).filter(|(path, _)| added.contains(path));
    due_in(meetings, days, restricted_days, SystemTime::now())
}

fn due_in(meetings: impl Iterator<Item = (PathBuf, Option<String>)>, days: u32, restricted_days: u32, now: SystemTime) -> Vec<PathBuf> {
    meetings.filter_map(|(meeting, date)| {
        let audio = audiofile::STORED.iter().filter(|ext| **ext != "wav").map(|ext| meeting.with_extension(ext)).find(|p| p.is_file())?;
        let date: DateTime<Local> = DateTime::parse_from_rfc3339(&date?).ok()?.into();
        let days = if has(&meeting, "sensitivity", |v| is(v, "restricted")) { restricted_days } else { days };
        let old = is_over(date.into(), days, now) && is_old_file(&audio, days, now);
        let pinned = || has(&meeting, "audio_retention", |v| is(v, "pinned")) || has(&meeting, "keep_audio", |v| v.as_bool() == Some(true));
        (old && !pinned()).then_some(audio)
    })
    .collect()
}

fn is(value: &serde_yaml::Value, word: &str) -> bool {
    value.as_str().is_some_and(|v| v.eq_ignore_ascii_case(word))
}

/// A property of the meeting file that core's cleanup respects too.
fn has(meeting: &Path, key: &str, test: impl Fn(&serde_yaml::Value) -> bool) -> bool {
    let Ok(content) = std::fs::read_to_string(meeting) else { return false };
    let (fm, _) = minutes_core::markdown::split_frontmatter(&content);
    let fm: serde_yaml::Value = serde_yaml::from_str(fm).unwrap_or_default();
    fm.get(key).is_some_and(test)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_file_time_keeps_an_added_recording_only() {
        let dir = audiofile::tests::temp_dir("keep-audio-new");
        // Both files were written now, as after a copy or a sync of the meetings folder.
        let (made, given) = (dir.join("made.wav"), dir.join("given.wav"));
        for path in [&made, &given] {
            std::fs::write(path, b"x").unwrap();
        }
        let added = HashSet::from([given.with_extension("md")]);
        assert!(!is_spared(&made, 7, &added, SystemTime::now()), "a recording of Margin goes on its day");
        assert!(is_spared(&given, 7, &added, SystemTime::now()));
        assert!(!is_spared(&given, 7, &added, SystemTime::now() + Duration::from_secs(9 * 86_400)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_added_recording_goes_after_its_days_in_margin_and_not_before() {
        let dir = audiofile::tests::temp_dir("keep-audio");
        let day = Duration::from_secs(86_400);
        let now = SystemTime::now();
        let make = |name: &str, recorded: u32, came: u32, extra: &str| {
            let md = dir.join(format!("{name}.md"));
            std::fs::write(&md, format!("---\ntitle: T\ntype: memo\n{extra}---\n\n## Transcript\n\nx\n")).unwrap();
            let audio = std::fs::File::create(dir.join(format!("{name}.m4a"))).unwrap();
            audio.set_modified(now - day * came - Duration::from_secs(60)).unwrap();
            (md, Some(DateTime::<Local>::from(now - day * recorded - Duration::from_secs(60)).to_rfc3339()))
        };
        let meetings = vec![
            make("old", 20, 20, ""),
            make("just-added", 40, 0, ""),
            make("week", 40, 7, ""),
            make("pinned", 40, 40, "audio_retention: pinned\n"),
            make("kept", 40, 40, "keep_audio: true\n"),
            make("restricted", 40, 3, "sensitivity: restricted\n"),
        ];
        let names: Vec<_> = due_in(meetings.into_iter(), 7, 1, now).iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["old.m4a", "restricted.m4a"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
