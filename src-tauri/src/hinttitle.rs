//! Fast gets no meeting title as a decode hint (D105).
//!
//! Core gives Whisper the title in a sentence before the audio. The smallest model, Fast
//! (`base`), can write that sentence as speech and leave out what people said. On one call it
//! wrote 31 words of the other side with the title in the hints, and 98 without. Balanced
//! wrote 101 with the title, so it keeps it. Best keeps it too, and was not measured. Core
//! v0.35 has a fix (upstream #1430). When Margin has that core, measure again and remove this
//! module.
//!
//! The pieces and the final pass must have the same hints, or core refuses the pieces. For the
//! pieces, `calendar_lookup.rs` asks `for_hints`. For the final pass, `settle` writes the title
//! for decoding into the job record. Core has a field for that, apart from the title that names
//! the meeting. So the meeting and its file keep their title, also in a retry.
//!
//! The words in Settings and the people of a calendar event stay in the hints with every model.
//! Core takes them from the vocabulary file and from the job's event, and the meeting needs
//! that event. An event has a title too: `calendar_lookup.rs` leaves it out for Fast, and the
//! title goes into the file when the meeting is ready.

use minutes_core::config::Config;
use minutes_core::jobs::{self, DecodeInputs, ProcessingJob};

pub fn drops_title(cfg: &Config) -> bool {
    cfg.transcription.model == "base"
}

/// The title that the decode hints may use.
pub fn for_hints<'a>(title: Option<&'a str>, cfg: &Config) -> Option<&'a str> {
    title.filter(|_| !drops_title(cfg))
}

/// Takes the title out of the hints of a queued job, before the worker starts. The job has an
/// event, also when it is an empty one, so core looks for no event with this title.
pub fn settle(job_id: &str, cfg: &Config) {
    if !drops_title(cfg) {
        return;
    }
    // When this fails, core refuses the pieces and transcribes the audio again. Nothing is lost.
    if let Err(error) = jobs::update_job_state(job_id, decode_without_title) {
        tracing::warn!(%error, "could not take the title out of the decode hints");
    }
}

/// The same for a job that is not in the queue yet.
pub fn settle_new(job: &mut ProcessingJob, cfg: &Config) {
    if drops_title(cfg) {
        decode_without_title(job);
    }
}

fn decode_without_title(job: &mut ProcessingJob) {
    job.decode_inputs = Some(DecodeInputs { title: None });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(model: &str) -> Config {
        let mut cfg = Config::default();
        cfg.transcription.model = model.into();
        cfg
    }

    #[test]
    fn only_fast_loses_the_title() {
        assert_eq!(for_hints(Some("Launch plan"), &with("base")), None);
        for model in ["small", "large-v3-turbo"] {
            assert_eq!(for_hints(Some("Launch plan"), &with(model)), Some("Launch plan"));
        }
        assert_eq!(for_hints(None, &with("small")), None);
    }

    #[test]
    fn the_job_keeps_its_title_and_core_decodes_without_it() {
        let mut job: ProcessingJob = serde_json::from_value(serde_json::json!({
            "id": "j", "mode": "meeting", "content_type": "meeting", "title": "Launch plan",
            "audio_path": "/a.wav", "state": "queued", "created_at": "2026-11-10T12:24:05+05:30"
        }))
        .unwrap();
        assert_eq!(job.decode_title(), Some("Launch plan"), "core's own rule");
        decode_without_title(&mut job);
        // A retry reads the record again.
        let job: ProcessingJob = serde_json::from_value(serde_json::to_value(&job).unwrap()).unwrap();
        assert_eq!((job.title.as_deref(), job.decode_title()), (Some("Launch plan"), None));
        // The final pass makes its hints from that field. The pinned source is the check.
        let source = crate::coresrc::core_source("jobs.rs");
        assert!(source.contains("decode_title: Some(job.decode_title().map(str::to_owned)),"), "core changed what the final pass decodes with. Recheck hinttitle.rs.");
    }
}
