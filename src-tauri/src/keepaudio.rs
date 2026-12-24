//! "Keep audio" for recordings that the user added (DECISIONS.md D108). Core's cleanup does
//! the work for the recordings that Margin makes, and it has gaps for added ones:
//!
//! - It knows WAV and MOV only. An m4a that Margin stored beside a meeting would stay for
//!   ever, also when Settings says 7 days.
//! - It counts from the date of the recording. A recording of last month would lose its
//!   audio in the second that its transcript is ready.
//! - It does not look at the jobs. A Note that becomes a meeting needs its audio again.
//!
//! What is not certain stays:
//!
//! - The days count from the date only when a job record says that Margin made the recording.
//!   For every other meeting they count from the date and from the time of the audio file, and
//!   the later one decides. That also covers a meeting that the user renamed or moved, another
//!   meetings folder, and a Reset that kept the meetings: then no record says where the audio
//!   came from.
//! - The audio of a job that is not complete stays.
//! - Beside an added meeting, only the file that the list says Margin stored goes. Another
//!   file with that name is not Margin's to delete.
//! - When the list cannot be read, nothing goes.

use crate::{added, library};
use chrono::{DateTime, Local};
use minutes_core::jobs::{self, JobState};
use minutes_core::retention::{RetentionAction, RetentionAudioClass, RetentionPlan};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

/// Held while a cleanup runs, and while a Note becomes a job again. Else the cleanup could
/// read the jobs just before that job, and delete its audio just after.
pub fn gate() -> MutexGuard<'static, ()> {
    static GATE: Mutex<()> = Mutex::new(());
    GATE.lock().unwrap_or_else(|e| e.into_inner())
}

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

/// What the job records and the list of added recordings say about the meetings.
#[derive(Default)]
pub struct Records {
    /// The meetings of added recordings, with the extension of the audio that Margin stored.
    added: HashMap<PathBuf, String>,
    /// The meetings that Margin recorded itself.
    made_here: HashSet<PathBuf>,
    /// The meetings and the audio files of jobs that are not complete.
    busy: HashSet<PathBuf>,
}

impl Records {
    /// None when the list of added recordings cannot be read.
    pub fn load() -> Option<Self> {
        let ledger = added::desk().list().read().ok()?;
        let mut records = Records::default();
        for job in jobs::display_jobs(None, true) {
            let meeting = job.output_path.as_deref().map(real);
            if job.state != JobState::Complete {
                records.busy.insert(real(&job.audio_path));
                records.busy.extend(meeting.clone());
            }
            let Some(meeting) = meeting else { continue };
            if let Some(entry) = ledger.for_job(&job.id) {
                records.added.insert(meeting, entry.stored_as());
            } else if job.recording_finished_at.is_some() {
                // Only a recording that Margin made has a moment of Stop.
                records.made_here.insert(meeting);
            }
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
        let (file, meeting) = (meeting, real(meeting));
        let made_here = self.made_here.contains(&meeting) && !self.added.contains_key(&meeting);
        let foreign = self.added.get(&meeting).is_some_and(|ext| audio != file.with_extension(ext));
        self.busy.contains(&real(audio)) || self.busy.contains(&meeting) || foreign || !(made_here || is_old_file(audio, days, now))
    }

    /// The added recordings that core's plan does not see and that are too old now.
    pub fn due(&self, days: u32, restricted_days: u32) -> Vec<PathBuf> {
        self.due_in(library::list().into_iter().map(|m| (PathBuf::from(m.path), m.date)), days, restricted_days, SystemTime::now())
    }

    fn due_in(&self, meetings: impl Iterator<Item = (PathBuf, Option<String>)>, days: u32, restricted_days: u32, now: SystemTime) -> Vec<PathBuf> {
        meetings.filter_map(|(meeting, date)| {
            let audio = meeting.with_extension(self.added.get(&real(&meeting)).filter(|ext| *ext != "wav")?);
            let date: DateTime<Local> = DateTime::parse_from_rfc3339(&date?).ok()?.into();
            let days = if has(&meeting, "sensitivity", |v| is(v, "restricted")) { restricted_days } else { days };
            let old = audio.is_file() && is_over(date.into(), days, now) && !self.is_spared(&audio, &meeting, days, now);
            let pinned = || has(&meeting, "audio_retention", |v| is(v, "pinned")) || has(&meeting, "keep_audio", |v| v.as_bool() == Some(true));
            (old && !pinned()).then_some(audio)
        })
        .collect()
    }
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
    use crate::audiofile::tests::temp_dir;

    #[test]
    fn a_new_file_time_keeps_what_margin_did_not_record() {
        let dir = real(temp_dir("keep-audio-new"));
        // Both files were written now, as after a copy or a sync of the meetings folder.
        let [made, given, unknown, stems, foreign] = ["made.wav", "given.wav", "unknown.wav", "stems.voice.wav", "given.m4a"].map(|n| dir.join(n));
        for path in [&made, &given, &unknown, &stems, &foreign] {
            std::fs::write(path, b"x").unwrap();
        }
        let md = |name: &str| dir.join(name);
        let records = Records {
            added: HashMap::from([(md("given.md"), "wav".into())]),
            made_here: HashSet::from([md("made.md"), md("stems.md")]),
            busy: HashSet::new(),
        };
        let spared = |audio: &Path, meeting: &str, later: u64| records.is_spared(audio, &md(meeting), 7, SystemTime::now() + Duration::from_secs(later * 86_400));
        assert!(!spared(&made, "made.md", 0) && !spared(&stems, "stems.md", 0), "a recording of Margin goes on its day");
        assert!(spared(&given, "given.md", 0) && !spared(&given, "given.md", 9));
        assert!(spared(&unknown, "unknown.md", 0) && !spared(&unknown, "unknown.md", 9), "no record: count from the file");
        assert!(spared(&foreign, "given.md", 9), "Margin stored a WAV there");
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
        let added = meetings.iter().map(|(md, _)| (real(md), "m4a".to_string())).collect();
        let records = Records { added, ..Default::default() };
        let names: Vec<_> = records.due_in(meetings.into_iter(), 7, 1, now).iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["old.m4a", "restricted.m4a"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
