//! "Keep audio" for recordings that the user added (DECISIONS.md D108). Core's cleanup does
//! the work for the recordings that Margin makes, and it has gaps for added ones:
//!
//! - It knows WAV and MOV only. An m4a that Margin stored beside a meeting would stay for
//!   ever, also when Settings says 7 days.
//! - It counts from the date of the recording. A recording of last month would lose its
//!   audio in the second that its transcript is ready.
//! - It does not look at the jobs. A Note that becomes a meeting needs its audio again.
//!
//! What is not certain stays. Only the file that a job record names goes: the audio that
//! core put beside the meeting when the job was complete, with its two stems. So these stay:
//!
//! - The file of another program, also with the name of the meeting. A `.mov` is always one.
//! - The audio of a meeting that the user renamed or moved in another program, of another
//!   meetings folder, and of the time before a Reset. No record names it. A move between
//!   folders in Margin changes the record too (moves.rs).
//! - The audio of a job that is not complete.
//! - Everything, while the list of added recordings cannot be read.
//!
//! The days count from the date of the meeting only when the record has a moment of Stop, so
//! Margin made the recording. Else the later of that date and the time of the file decides.

use crate::{added, audiofile, library};
use chrono::{DateTime, Local};
use minutes_core::jobs::{self, JobState};
use minutes_core::retention::{RetentionAction, RetentionAudioClass, RetentionPlan};
use std::collections::{HashMap, HashSet};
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

/// One spelling for each file, because a folder can be a link.
fn real(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// What the job records say about the audio in the meetings folder.
#[derive(Default)]
pub struct Records {
    /// The audio of the complete jobs. True when Margin recorded it itself.
    stored: HashMap<PathBuf, bool>,
    /// The meetings and the audio files of jobs that are not complete.
    busy: HashSet<PathBuf>,
}

impl Records {
    /// None when the list of added recordings cannot be read.
    pub fn load() -> Option<Self> {
        added::desk().list().read().ok()?;
        let mut records = Records::default();
        for job in jobs::display_jobs(None, true) {
            if job.state != JobState::Complete {
                records.busy.insert(real(&job.audio_path));
                records.busy.extend(job.output_path.as_deref().map(real));
                continue;
            }
            let made_here = crate::processing::made_here(&job);
            records.stored.entry(real(&job.audio_path)).and_modify(|all| *all &= made_here).or_insert(made_here);
        }
        Some(records)
    }

    /// Take out of core's plan what must stay.
    pub fn spare(&self, plan: &mut RetentionPlan, days: u32, restricted_days: u32) {
        let now = SystemTime::now();
        plan.items.retain(|i| {
            let days = if i.class == RetentionAudioClass::Restricted { restricted_days } else { days };
            let meeting = i.markdown_path.clone().unwrap_or_else(|| i.path.with_extension("md"));
            i.action != RetentionAction::DeleteCandidate || !self.is_spared(&i.path, &meeting, days, now)
        });
    }

    fn is_spared(&self, audio: &Path, meeting: &Path, days: u32, now: SystemTime) -> bool {
        let name = audio.to_string_lossy();
        // The two sides of a call lie beside the mix, which the record names.
        let mix = [".voice.wav", ".system.wav"].iter().find_map(|end| name.strip_suffix(end)).map_or(audio.to_path_buf(), |base| PathBuf::from(format!("{base}.wav")));
        let Some(made_here) = self.stored.get(&real(&mix)) else { return true };
        let video = audio.extension().is_some_and(|x| x.eq_ignore_ascii_case("mov"));
        video || self.busy.contains(&real(&mix)) || self.busy.contains(&real(meeting)) || !(*made_here || is_old_file(audio, days, now))
    }

    /// The stored recordings that core's plan does not see and that are too old now.
    pub fn due(&self, days: u32, restricted_days: u32) -> Vec<PathBuf> {
        self.due_in(library::list().into_iter().map(|m| (PathBuf::from(m.path), m.date)), days, restricted_days, SystemTime::now())
    }

    fn due_in(&self, meetings: impl Iterator<Item = (PathBuf, Option<String>)>, days: u32, restricted_days: u32, now: SystemTime) -> Vec<PathBuf> {
        meetings.filter_map(|(meeting, date)| {
            let others = audiofile::STORED.iter().filter(|ext| **ext != "wav").map(|ext| meeting.with_extension(ext));
            let audio = others.into_iter().find(|p| p.is_file() && self.stored.contains_key(&real(p)))?;
            let date: DateTime<Local> = DateTime::parse_from_rfc3339(&date?).ok()?.into();
            let days = if has(&meeting, "sensitivity", |v| is(v, "restricted")) { restricted_days } else { days };
            let old = is_over(date.into(), days, now) && !self.is_spared(&audio, &meeting, days, now);
            (old && !is_pinned(&meeting)).then_some(audio)
        })
        .collect()
    }
}

fn is(value: &serde_yaml::Value, word: &str) -> bool {
    value.as_str().is_some_and(|v| v.eq_ignore_ascii_case(word))
}

/// The meeting keeps its audio for ever, by the two properties that core's cleanup knows. A
/// file that cannot be read now, or whose properties do not parse, can have one of them, so it
/// counts as pinned.
pub(crate) fn is_pinned(meeting: &Path) -> bool {
    let Ok(content) = crate::fsutil::read_meeting(meeting) else { return true };
    let (fm, _) = minutes_core::markdown::split_frontmatter(&content);
    let Ok(fm) = serde_yaml::from_str::<serde_yaml::Value>(fm) else { return true };
    fm.get("audio_retention").is_some_and(|v| is(v, "pinned")) || fm.get("keep_audio").and_then(|v| v.as_bool()) == Some(true)
}

/// A property of the meeting file that core's cleanup respects too.
fn has(meeting: &Path, key: &str, test: impl Fn(&serde_yaml::Value) -> bool) -> bool {
    let Ok(content) = crate::fsutil::read_meeting(meeting) else { return false };
    let (fm, _) = minutes_core::markdown::split_frontmatter(&content);
    let fm: serde_yaml::Value = serde_yaml::from_str(fm).unwrap_or_default();
    fm.get(key).is_some_and(test)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiofile::tests::temp_dir;

    #[test]
    fn a_meeting_that_cannot_be_read_counts_as_pinned() {
        let dir = temp_dir("keepaudio-pinned");
        let md = dir.join("m.md");
        let pinned = |properties: &str| {
            std::fs::write(&md, format!("---\n{properties}\n---\n\n## Transcript\n")).unwrap();
            is_pinned(&md)
        };
        assert!(pinned("keep_audio: true") && pinned("audio_retention: Pinned"));
        assert!(!pinned("title: Standup") && !pinned("keep_audio: false"));
        assert!(pinned("title: [open"), "properties that do not parse");
        assert!(is_pinned(&dir.join("gone.md")), "a file that cannot be read");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_file_that_a_record_names_goes() {
        let dir = real(temp_dir("keep-audio-new"));
        // Both files were written now, as after a copy or a sync of the meetings folder.
        let [made, stem, given, unknown, foreign, video] = ["made.wav", "made.voice.wav", "given.wav", "unknown.wav", "given.m4a", "made.mov"].map(|n| dir.join(n));
        for path in [&made, &stem, &given, &unknown, &foreign, &video] {
            std::fs::write(path, b"x").unwrap();
        }
        let records = Records { stored: HashMap::from([(made.clone(), true), (given.clone(), false), (video.clone(), true)]), busy: HashSet::new() };
        let spared = |audio: &Path, later: u64| records.is_spared(audio, &audio.with_extension("md"), 7, SystemTime::now() + Duration::from_secs(later * 86_400));
        assert!(!spared(&made, 0) && !spared(&stem, 0), "a recording of Margin goes on its day");
        assert!(spared(&given, 0) && !spared(&given, 9));
        assert!(spared(&unknown, 900) && spared(&foreign, 900) && spared(&video, 900));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_added_recording_goes_after_its_days_in_margin_and_not_before() {
        let dir = temp_dir("keep-audio");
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
        let stored = meetings.iter().map(|(md, _)| (real(md.with_extension("m4a")), false)).collect();
        let records = Records { stored, ..Default::default() };
        let names: Vec<_> = records.due_in(meetings.into_iter(), 7, 1, now).iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["old.m4a", "restricted.m4a"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
