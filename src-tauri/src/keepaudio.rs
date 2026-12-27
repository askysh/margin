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
//! - All audio that is not beside its meeting: what a job left behind, what a failed job has,
//!   and what no job names. Core can choose these too since v0.46 (D143). What a finished job
//!   left behind is moved to its meeting first (`corecfg::audio_cleanup`).
//! - Everything, while the list of added recordings cannot be read.
//!
//! The days count from the date of the meeting only when the record has a moment of Stop, so
//! Margin made the recording. Else the later of that date and the time of the file decides.
//! In both cases they never count from before the day on which the audio came to its meeting:
//! the disk can be full at the end of a job, and a job can succeed weeks after its meeting.

use crate::{added, audiofile, library, paths};
use chrono::{DateTime, Local};
use minutes_core::config::Config;
use minutes_core::jobs::{self, JobState, ProcessingJob};
use minutes_core::retention::{RetentionAction, RetentionAudioClass, RetentionAudioItem, RetentionPlan};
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

/// The audio beside its meeting. "Keep audio" is about these files only.
///
/// Core can also choose the copy of a recording that is left in its own folder, the audio of a
/// job that failed, and audio that no job names (D143). Any of them can be the only copy that
/// is left, and nobody said that it may go.
fn is_audio_of_meeting(item: &RetentionAudioItem) -> bool {
    let beside = |meeting: &PathBuf| meeting.parent().is_some_and(|folder| item.path.parent() == Some(folder));
    item.class != RetentionAudioClass::RuntimeScratch && item.markdown_path.as_ref().is_some_and(beside)
}

/// Holds the day on which the late audio of a job came to its meeting. The name has the job,
/// because a meeting can move to another folder.
fn arrival_marker(job_id: &str) -> PathBuf {
    paths::drafts_dir().join(format!("{job_id}.arrived"))
}

/// Notes today as the day of arrival for all audio that a finished job left behind. Core tries
/// to move it after this, and a crash in between loses nothing. Audio that does not arrive gets
/// a new day at the next try. After an error, nothing may be moved.
pub fn mark_late_audio(cfg: &Config) -> std::io::Result<()> {
    let left_in = [Config::minutes_dir(), cfg.output_dir.join("failed-captures")];
    let today = Local::now().to_rfc3339();
    for job in jobs::display_jobs(None, true) {
        let audio = Path::new(&job.audio_path);
        // An interrupted move can leave only the two sides of a call.
        let sides = minutes_core::capture::stem_paths_for(audio).map(|sides| [sides.voice, sides.system]);
        let is_there = audio.is_file() || sides.is_some_and(|sides| sides.iter().any(|side| side.is_file()));
        if job.state == JobState::Complete && is_there && left_in.iter().any(|folder| audio.starts_with(folder)) {
            crate::fsutil::write_atomic(&arrival_marker(&job.id), today.as_bytes(), Some(0o600))?;
        }
    }
    Ok(())
}

/// When the audio of a complete job came to its meeting. A marker that cannot be read says now,
/// so the audio stays.
fn arrival(job: &ProcessingJob) -> Option<SystemTime> {
    let marker = arrival_marker(&job.id);
    let late = marker.exists().then(|| {
        let day = std::fs::read_to_string(marker).ok().and_then(|text| DateTime::parse_from_rfc3339(&text).ok());
        day.map_or_else(SystemTime::now, SystemTime::from)
    });
    late.max(job.finished_at.map(SystemTime::from))
}

/// The audio of a complete job.
struct Stored {
    /// Margin recorded it itself.
    made_here: bool,
    arrived: Option<SystemTime>,
}

/// What the job records say about the audio in the meetings folder.
#[derive(Default)]
pub struct Records {
    stored: HashMap<PathBuf, Stored>,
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
            let new = Stored { made_here: crate::processing::made_here(&job), arrived: arrival(&job) };
            let stored = records.stored.entry(real(&job.audio_path)).or_insert(Stored { made_here: true, arrived: None });
            stored.made_here &= new.made_here;
            stored.arrived = stored.arrived.max(new.arrived);
        }
        Some(records)
    }

    /// Take out of core's plan what must stay.
    pub fn spare(&self, plan: &mut RetentionPlan, days: u32, restricted_days: u32) {
        let now = SystemTime::now();
        plan.items.retain(|i| {
            if i.action == RetentionAction::DeleteCandidate && !is_audio_of_meeting(i) {
                return false;
            }
            let days = if i.class == RetentionAudioClass::Restricted { restricted_days } else { days };
            let meeting = i.markdown_path.clone().unwrap_or_else(|| i.path.with_extension("md"));
            i.action != RetentionAction::DeleteCandidate || !self.is_spared(&i.path, &meeting, days, now)
        });
    }

    fn is_spared(&self, audio: &Path, meeting: &Path, days: u32, now: SystemTime) -> bool {
        let name = audio.to_string_lossy();
        // The two sides of a call lie beside the mix, which the record names.
        let mix = [".voice.wav", ".system.wav"].iter().find_map(|end| name.strip_suffix(end)).map_or(audio.to_path_buf(), |base| PathBuf::from(format!("{base}.wav")));
        let Some(stored) = self.stored.get(&real(&mix)) else { return true };
        let just_came = stored.arrived.is_some_and(|day| !is_over(day, days, now));
        let video = audio.extension().is_some_and(|x| x.eq_ignore_ascii_case("mov"));
        video || just_came || self.busy.contains(&real(&mix)) || self.busy.contains(&real(meeting)) || !(stored.made_here || is_old_file(audio, days, now))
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
    fn only_the_file_that_a_record_names_goes() {
        let dir = real(temp_dir("keep-audio-new"));
        // Both files were written now, as after a copy or a sync of the meetings folder.
        let [made, stem, given, unknown, foreign, video] = ["made.wav", "made.voice.wav", "given.wav", "unknown.wav", "given.m4a", "made.mov"].map(|n| dir.join(n));
        for path in [&made, &stem, &given, &unknown, &foreign, &video] {
            std::fs::write(path, b"x").unwrap();
        }
        let stored = [(&made, true), (&given, false), (&video, true)].map(|(path, made_here)| (path.clone(), Stored { made_here, arrived: None }));
        let records = Records { stored: HashMap::from(stored), busy: HashSet::new() };
        let spared = |audio: &Path, later: u64| records.is_spared(audio, &audio.with_extension("md"), 7, SystemTime::now() + Duration::from_secs(later * 86_400));
        assert!(!spared(&made, 0) && !spared(&stem, 0), "a recording of Margin goes on its day");
        assert!(spared(&given, 0) && !spared(&given, 9));
        assert!(spared(&unknown, 900) && spared(&foreign, 900) && spared(&video, 900));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The cleanup with "Keep audio" at 7 days, in a sandbox. `make` writes audio that core
    /// chooses for its cleanup, and 0.0.15 kept it. The audio of an old meeting goes, so the
    /// cleanup did run.
    fn cleanup_keeps(test: &str, make: impl FnOnce(&Path) -> Vec<PathBuf>) {
        cleanup(test, make, |kept| assert!(kept.iter().all(|p| p.is_file()), "{kept:?}"));
    }

    fn cleanup(test: &str, make: impl FnOnce(&Path) -> Vec<PathBuf>, check: impl FnOnce(&[PathBuf])) {
        crate::calendar::sandbox::run(&format!("keepaudio::tests::{test}"), || {
            let mut cfg = crate::corecfg::load();
            cfg.retention.auto_cleanup = true;
            cfg.retention.successful_audio_days = 7;
            cfg.retention.failed_audio_days = 7;
            crate::corecfg::save(&mut cfg).unwrap();
            std::fs::create_dir_all(jobs::archive_dir()).unwrap();
            let old = a_meeting(&cfg.output_dir, "old", LONG_AGO);
            a_job("old", &old.with_extension("wav"), Some(&old), "complete");
            let kept = make(&cfg.output_dir);
            let plan = minutes_core::retention::preview_audio_retention(&cfg, Local::now());
            for path in &kept {
                let item = plan.items.iter().find(|i| i.path == *path).unwrap_or_else(|| panic!("core does not see {}", path.display()));
                assert_eq!(item.action, RetentionAction::DeleteCandidate, "core does not choose it now: {}", item.reason);
            }
            assert_eq!(crate::corecfg::audio_cleanup(&cfg), 1);
            assert!(!old.with_extension("wav").exists() && old.exists());
            check(&kept);
        });
    }

    const LONG_AGO: Duration = Duration::from_secs(400 * 86_400);

    fn old_file(path: PathBuf) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"sound").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(SystemTime::now() - LONG_AGO).unwrap();
        path
    }

    /// A meeting with its audio.
    fn a_meeting(root: &Path, name: &str, ago: Duration) -> PathBuf {
        let audio = old_file(root.join(format!("{name}.wav")));
        let date = (Local::now() - ago).to_rfc3339();
        std::fs::write(audio.with_extension("md"), format!("---\ntitle: T\ntype: meeting\ndate: {date}\nduration: 1m\n---\n\n## Transcript\n\n[0:00] x\n")).unwrap();
        audio.with_extension("md")
    }

    fn a_job(id: &str, audio: &Path, out: Option<&Path>, state: &str) {
        let at = (Local::now() - LONG_AGO).to_rfc3339();
        let job: jobs::ProcessingJob = serde_json::from_value(serde_json::json!({
            "id": id, "mode": "meeting", "content_type": "meeting", "title": "T", "audio_path": audio, "output_path": out,
            "state": state, "created_at": at, "finished_at": at, "recording_finished_at": at,
        }))
        .unwrap();
        jobs::write_job(&job).unwrap();
    }

    /// The meeting has the same audio, so core sees the first copy as one too many.
    #[test]
    fn of_two_copies_that_a_finished_job_left_the_one_beside_the_meeting_stays() {
        let test = "of_two_copies_that_a_finished_job_left_the_one_beside_the_meeting_stays";
        let make = |root: &Path| {
            let meeting = a_meeting(root, "whole", Duration::ZERO);
            let left = old_file(jobs::jobs_dir().join("left.wav"));
            a_job("left", &left, Some(&meeting), "complete");
            let records = Records::load().unwrap();
            let mut plan = minutes_core::retention::preview_audio_retention(&crate::corecfg::load(), Local::now());
            records.spare(&mut plan, 7, 7);
            let goes = |path: &Path| plan.items.iter().any(|i| i.path == path && i.action == RetentionAction::DeleteCandidate);
            assert!(!goes(&left), "the cleanup alone never takes a file that is not beside its meeting");
            vec![left]
        };
        cleanup(test, make, |left| {
            assert!(!left[0].exists());
            assert_eq!(std::fs::read(crate::corecfg::load().output_dir.join("whole.wav")).unwrap(), b"sound");
        });
    }

    /// The disk of the meetings folder was full when the job finished. Each cleanup reads all it
    /// knows from the disk, as after a restart.
    #[test]
    fn audio_that_comes_late_stays_for_the_full_time_from_that_day() {
        crate::calendar::sandbox::run("keepaudio::tests::audio_that_comes_late_stays_for_the_full_time_from_that_day", || {
            std::fs::create_dir_all(jobs::archive_dir()).unwrap();
            let mut cfg = crate::corecfg::load();
            cfg.retention.auto_cleanup = true;
            cfg.retention.successful_audio_days = 7;
            let there = ["one", "two"].map(|name| {
                let meeting = a_meeting(&cfg.output_dir, name, LONG_AGO);
                std::fs::remove_file(meeting.with_extension("wav")).unwrap();
                a_job(name, &old_file(jobs::jobs_dir().join(format!("{name}.wav"))), Some(&meeting), "complete");
                meeting.with_extension("wav")
            });
            assert_eq!(crate::corecfg::audio_cleanup(&cfg), 0, "never in the run that brings it");
            assert!(there.iter().all(|audio| audio.is_file()));
            let came = |days: i64| std::fs::write(arrival_marker("one"), (Local::now() - chrono::Duration::days(days)).to_rfc3339()).unwrap();
            came(7);
            assert_eq!(crate::corecfg::audio_cleanup(&cfg), 0, "the seventh day is not over");
            came(8);
            assert_eq!(crate::corecfg::audio_cleanup(&cfg), 1);
            assert_eq!(there.each_ref().map(|audio| audio.is_file()), [false, true]);
            std::fs::write(arrival_marker("two"), "damaged").unwrap();
            assert_eq!(crate::corecfg::audio_cleanup(&cfg), 0);
        });
    }

    /// Without the note of the day, the audio would go at once.
    #[test]
    fn audio_is_not_moved_when_its_day_cannot_be_noted() {
        crate::calendar::sandbox::run("keepaudio::tests::audio_is_not_moved_when_its_day_cannot_be_noted", || {
            std::fs::create_dir_all(jobs::archive_dir()).unwrap();
            let cfg = crate::corecfg::load();
            let meeting = a_meeting(&cfg.output_dir, "one", LONG_AGO);
            std::fs::remove_file(meeting.with_extension("wav")).unwrap();
            let left = old_file(jobs::jobs_dir().join("one.wav"));
            a_job("one", &left, Some(&meeting), "complete");
            std::fs::create_dir_all(arrival_marker("one").join("in the way")).unwrap();
            crate::corecfg::audio_cleanup(&cfg);
            assert!(left.is_file() && !meeting.with_extension("wav").exists());
        });
    }

    /// Transcription failed, and the user tried it again a year later.
    #[test]
    fn audio_of_a_job_that_ends_late_stays() {
        cleanup("audio_of_a_job_that_ends_late_stays", |root| {
            let meeting = a_meeting(root, "late", LONG_AGO);
            a_job("late", &meeting.with_extension("wav"), Some(&meeting), "complete");
            jobs::update_job_state("late", |job| job.finished_at = Some(Local::now())).unwrap();
            vec![meeting.with_extension("wav")]
        }, |late| assert!(late[0].is_file()));
    }

    #[test]
    fn the_audio_of_a_job_that_failed_stays() {
        cleanup_keeps("the_audio_of_a_job_that_failed_stays", |_| {
            let [failed, unsure] = [("failed", "failed"), ("unsure", "needs-review")].map(|(id, state)| {
                let audio = old_file(jobs::jobs_dir().join(format!("{id}.wav")));
                a_job(id, &audio, None, state);
                audio
            });
            vec![failed, unsure]
        });
    }

    #[test]
    fn audio_that_no_job_names_stays() {
        cleanup_keeps("audio_that_no_job_names_stays", |_| {
            let native = minutes_core::config::Config::minutes_dir().join("native-captures");
            let files = [jobs::jobs_dir().join("lost.wav"), native.join("call.mov"), native.join("call.voice.wav"), native.join("call.system.wav")];
            files.map(old_file).to_vec()
        });
    }

    #[test]
    fn the_audio_of_an_interrupted_recording_stays() {
        cleanup_keeps("the_audio_of_an_interrupted_recording_stays", |root| vec![old_file(root.join("failed-captures").join("cut.wav"))]);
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
        let stored = meetings.iter().map(|(md, _)| (real(md.with_extension("m4a")), Stored { made_here: false, arrived: None })).collect();
        let records = Records { stored, ..Default::default() };
        let names: Vec<_> = records.due_in(meetings.into_iter(), 7, 1, now).iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["old.m4a", "restricted.m4a"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
