//! The notice on a meeting whose audio was not recorded in full (D99). Core writes what it
//! found into the `recording_health` frontmatter. Core's own texts name "Minutes" and speak
//! to a developer, so this module writes Margin's words from the fields: the kind and the
//! source of each warning, and the state of the remote audio.
//!
//! The notice says what was missing and what the transcript holds. It is `None` when the
//! file has no health block, or when the block says nothing a person can act on.

use crate::missingaudio::{Part, Side};
use minutes_core::diarize::{CaptureSource, FailureKind};
use minutes_core::health::{LIVE_REMOTE_SILENCE_CODE, NATIVE_CALL_CAPTURE_WARNING_CODE, NATIVE_CALL_INVALID_STEM_CODE, NATIVE_CALL_MICROPHONE_RECOVERY_CODE, NATIVE_CALL_SYSTEM_RECOVERY_CODE};
use minutes_core::markdown::{RecordingHealth, RemoteAudioStatus};

/// Core counts sound only. A person who listens to a whole call is silent too, so the texts do
/// not say that a side "was not recorded" (D138).
const MIC_ONLY: &str = "No sound came from the other side of this call. The transcript has your microphone only.";
const OTHER_SIDE_ONLY: &str = "No sound came from your microphone. The transcript has the other side of this call only.";
const GAPS: &str = "Some of the audio stopped coming in during this recording. The transcript may have gaps.";

/// The notice beside the missing parts of the meeting (missingaudio.rs). They say when, so the
/// general one says nothing more. For a side that they name, only what the transcript holds is
/// left: "No sound came" is not true for a side that is missing for a part of the time.
pub fn beside(notice: String, missing: &[Part]) -> Option<String> {
    let names = |side: Side| missing.iter().any(|p| p.side == side && !p.maybe);
    match notice.as_str() {
        GAPS if !missing.is_empty() => None,
        MIC_ONLY if names(Side::Them) => Some("The transcript has your microphone only.".into()),
        OTHER_SIDE_ONLY if names(Side::You) => Some("The transcript has the other side of this call only.".into()),
        _ => Some(notice),
    }
}

/// The notice for the `recording_health` of a meeting file, read from its frontmatter.
pub fn of(frontmatter: &serde_yaml::Value) -> Option<String> {
    let health: RecordingHealth = serde_yaml::from_value(frontmatter.get("recording_health")?.clone()).ok()?;
    notice(&health)
}

fn notice(health: &RecordingHealth) -> Option<String> {
    match health.remote_audio {
        Some(RemoteAudioStatus::Missing) => return Some(MIC_ONLY.into()),
        Some(RemoteAudioStatus::Partial) => {
            return Some("Part of the other side of this call was not recorded. Some of their words are missing from the transcript.".into())
        }
        None => {}
    }
    if let Some(text) = health.capture_warnings.iter().find_map(|w| warning_text(&w.kind, w.source)) {
        return Some(text);
    }
    // A health block without a usable warning, with a stem that held almost no sound while
    // the other held speech. Core's own limit for "not active" is 2 percent.
    match (health.voice_stem_active_ratio, health.system_stem_active_ratio) {
        (Some(voice), Some(system)) if system < 0.02 && voice >= 0.05 => Some(concat!(app_name!(), " heard almost nothing from the other side of this call. The transcript may have only your side.").into()),
        _ => None,
    }
}

fn warning_text(kind: &FailureKind, source: CaptureSource) -> Option<String> {
    let text = match kind {
        FailureKind::Other { code } => return other_text(code, source),
        // The sound was not there. What the transcript holds follows from the source.
        FailureKind::Silent | FailureKind::Missing | FailureKind::PermissionDenied | FailureKind::BackendUnavailable | FailureKind::MisconfiguredRoute | FailureKind::RouteUnavailable | FailureKind::UnsupportedFormat => {
            match source {
                CaptureSource::System => MIC_ONLY.to_string(),
                CaptureSource::Voice => OTHER_SIDE_ONLY.to_string(),
                CaptureSource::Both | CaptureSource::Backend => "No sound was recorded. The transcript may be empty or incomplete.".to_string(),
            }
        }
        FailureKind::Sparse => match source {
            CaptureSource::System => concat!(app_name!(), " heard very little of the other side of this call. Some of their words may be missing from the transcript.").to_string(),
            CaptureSource::Voice => concat!(app_name!(), " heard very little from your microphone. Some of your words may be missing from the transcript.").to_string(),
            CaptureSource::Both | CaptureSource::Backend => concat!(app_name!(), " heard very little in this recording. The transcript may be incomplete.").to_string(),
        },
        FailureKind::StreamError | FailureKind::SourceStarved => match source {
            CaptureSource::System => "The sound of the other side of this call stopped coming in for a while. Some of their words may be missing from the transcript.".to_string(),
            CaptureSource::Voice => "The sound of your microphone stopped coming in for a while. Some of your words may be missing from the transcript.".to_string(),
            CaptureSource::Both | CaptureSource::Backend => GAPS.to_string(),
        },
    };
    Some(text)
}

/// The codes that core sets itself. A code that this module does not know says nothing to
/// the person, so it gives no notice.
fn other_text(code: &str, source: CaptureSource) -> Option<String> {
    match code {
        NATIVE_CALL_SYSTEM_RECOVERY_CODE => Some(MIC_ONLY.into()),
        NATIVE_CALL_MICROPHONE_RECOVERY_CODE => Some(OTHER_SIDE_ONLY.into()),
        NATIVE_CALL_INVALID_STEM_CODE => Some(match source {
            CaptureSource::System => "The recording of the other side of this call was damaged and was not used. The transcript has your microphone only.".into(),
            CaptureSource::Voice => "The recording of your microphone was damaged and was not used. The transcript has the other side of this call only.".into(),
            CaptureSource::Both | CaptureSource::Backend => GAPS.into(),
        }),
        NATIVE_CALL_CAPTURE_WARNING_CODE => Some(GAPS.into()),
        // The live check ran in core's own app. It also sets `remote_audio`, which comes first.
        code if code == LIVE_REMOTE_SILENCE_CODE => Some("The other side of this call was silent for a long time. Some of their words may be missing from the transcript.".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frontmatter(health: &str) -> serde_yaml::Value {
        serde_yaml::from_str(&format!("title: T\ntype: meeting\n{health}")).unwrap()
    }

    #[test]
    fn a_meeting_without_a_health_block_has_no_notice() {
        assert_eq!(of(&frontmatter("")), None);
        assert_eq!(of(&serde_yaml::Value::Null), None);
    }

    #[test]
    fn beside_the_missing_parts_the_notice_says_only_what_they_do_not() {
        let part = |side, maybe| Part { side, from_secs: 8, to_secs: 24, maybe };
        let beside = |notice: &str, missing: &[Part]| super::beside(notice.into(), missing);
        assert_eq!(beside(GAPS, &[part(Side::You, false)]), None);
        assert_eq!(beside(OTHER_SIDE_ONLY, &[part(Side::You, false)]).as_deref(), Some("The transcript has the other side of this call only."));
        assert_eq!(beside(MIC_ONLY, &[part(Side::Them, false)]).as_deref(), Some("The transcript has your microphone only."));
        // The parts do not name that side, or are not sure of it.
        for (notice, missing) in [(GAPS, vec![]), (OTHER_SIDE_ONLY, vec![part(Side::Them, false)]), (MIC_ONLY, vec![part(Side::Them, true)])] {
            assert_eq!(beside(notice, &missing).as_deref(), Some(notice));
        }
    }

    #[test]
    fn a_silent_system_stem_says_that_no_sound_came_from_the_other_side() {
        // The shape of core's own frontmatter test (markdown.rs, recording_health_populated).
        let fm = frontmatter(
            "recording_health:\n  voice_stem_active_ratio: 0.31\n  system_stem_active_ratio: 0.0\n  system_dominant_ratio: 0.12\n  capture_warnings:\n    - kind: silent\n      source: system\n      message: System audio was silent during capture.\n      diagnostic_confidence: inferred\n  diarization_path: ml-bleed-degraded\n",
        );
        let text = of(&fm).unwrap();
        assert_eq!(text, MIC_ONLY);
        assert!(!text.contains("not recorded"), "silence is no proof of a fault (D138)");
        assert!(!text.contains("Minutes"));
    }

    #[test]
    fn the_remote_audio_field_comes_first() {
        let missing = frontmatter("recording_health:\n  remote_audio: missing\n");
        assert_eq!(of(&missing).as_deref(), Some(MIC_ONLY));
        let partial = frontmatter("recording_health:\n  remote_audio: partial\n  capture_warnings:\n    - kind: silent\n      source: system\n      message: m\n      diagnostic_confidence: inferred\n");
        assert!(of(&partial).unwrap().starts_with("Part of the other side"));
    }

    #[test]
    fn the_codes_that_core_writes_for_a_call_are_found_in_its_own_yaml() {
        use minutes_core::health::{recording_health_for_native_call_stem_recovery, record_live_remote_silence};
        let wrap = |health: &RecordingHealth| frontmatter(&format!("recording_health:\n{}", indent(&serde_yaml::to_string(health).unwrap())));
        let only_mic = recording_health_for_native_call_stem_recovery(CaptureSource::Voice);
        assert_eq!(of(&wrap(&only_mic)).as_deref(), Some(MIC_ONLY));
        let only_system = recording_health_for_native_call_stem_recovery(CaptureSource::System);
        assert_eq!(of(&wrap(&only_system)).as_deref(), Some(OTHER_SIDE_ONLY));
        let mut live = RecordingHealth::default();
        record_live_remote_silence(&mut live, RemoteAudioStatus::Partial);
        assert!(of(&wrap(&live)).unwrap().starts_with("Part of the other side"));
        let both = recording_health_for_native_call_stem_recovery(CaptureSource::Both);
        assert_eq!(of(&wrap(&both)).as_deref(), Some(GAPS));
    }

    fn indent(yaml: &str) -> String {
        yaml.lines().map(|l| format!("  {l}\n")).collect()
    }

    #[test]
    fn every_kind_and_source_gives_a_text_without_the_name_of_the_core_app() {
        let kinds = [
            FailureKind::Silent,
            FailureKind::Sparse,
            FailureKind::Missing,
            FailureKind::BackendUnavailable,
            FailureKind::StreamError,
            FailureKind::SourceStarved,
            FailureKind::UnsupportedFormat,
            FailureKind::MisconfiguredRoute,
            FailureKind::PermissionDenied,
            FailureKind::RouteUnavailable,
        ];
        for kind in &kinds {
            for source in [CaptureSource::Voice, CaptureSource::System, CaptureSource::Both, CaptureSource::Backend] {
                let text = warning_text(kind, source).unwrap_or_else(|| panic!("{kind:?} {source:?}"));
                assert!(!text.contains("Minutes") && text.ends_with('.'), "{text}");
            }
        }
    }

    #[test]
    fn a_code_that_core_adds_for_its_own_use_gives_no_notice() {
        let fm = frontmatter("recording_health:\n  capture_warnings:\n    - kind: !other\n        code: probe-failed\n      source: system\n      message: m\n      diagnostic_confidence: high\n");
        assert_eq!(of(&fm), None);
    }

    #[test]
    fn a_stem_with_almost_no_sound_is_found_without_a_warning() {
        let fm = frontmatter("recording_health:\n  voice_stem_active_ratio: 0.4\n  system_stem_active_ratio: 0.005\n");
        assert!(of(&fm).unwrap().starts_with(concat!(app_name!(), " heard almost nothing")));
        let quiet = frontmatter("recording_health:\n  voice_stem_active_ratio: 0.01\n  system_stem_active_ratio: 0.005\n");
        assert_eq!(of(&quiet), None);
    }
}
