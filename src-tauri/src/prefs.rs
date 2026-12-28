//! Margin's own small preferences file. Kept separate from minutes-core's config.toml.

use crate::paths;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub onboarding_complete: bool,
    /// "call" | "in-person": what the big Record button does.
    pub default_kind: Option<String>,
    /// Sounds on start, stop, ready and failure. Stored inverted so a missing key is on.
    pub mute_cues: bool,
    /// The global start/stop shortcut (`RECORD_SHORTCUT`). Off unless you turn it on.
    pub record_shortcut: bool,
    /// Check for updates and download them. Stored inverted so a missing key is on.
    pub no_auto_update: bool,
    /// Transcribe during the meeting (rolling.rs). Stored inverted so a missing key is on.
    pub no_rolling_transcription: bool,
    /// The recording chip (chip.rs). Stored inverted so a missing key is on.
    pub no_recording_chip: bool,
    /// Where the chip sits on the right edge: the middle of the chip as a fraction of the
    /// visible screen height, from the top. None means the default place.
    pub chip_place: Option<f64>,
    /// Leave Margin's windows out of screen sharing and screenshots (screenshare.rs). Off
    /// unless you turn it on (D54). Core's `privacy.hide_from_screen_share` copies it.
    pub hide_from_screen_share: bool,
    /// The live transcript: an Apple Speech locale (applespeech.rs), or None for core's
    /// Whisper live transcript (D56).
    pub live_transcript: Option<String>,
    /// Windows: run Whisper on the CPU, for a PC where the graphics driver gives a wrong
    /// transcript or stops the app (win.rs `whisper_on_cpu`). Stored inverted so a missing
    /// key means the graphics card is used.
    pub no_gpu: bool,
    /// Ollama summaries: let the model think before it answers. Off unless you turn it on,
    /// so a missing key sends `"think": false` through ollama_proxy.rs.
    pub ollama_thinking: bool,
    /// Do not snap the meeting window when its content changes (screens.rs, D207). Only a
    /// saved `false` turns it on: it was on by default before D222, and that choice stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_screen_auto_capture: Option<bool>,
    /// Move meeting audio out of the meetings folder into `<Margin>/audio` once the meeting
    /// is ready (localaudio.rs, D213). Off unless you turn it on.
    pub local_audio: bool,
    /// Search by meaning (meaning.rs, D215). Off unless you turn it on.
    pub meaning_search: bool,
    /// Phone recordings (inbox.rs): the folder that the user chose, and the switch. The
    /// folder stays when the switch goes off, so Settings can offer it again.
    pub phone_folder: Option<String>,
    pub phone_inbox: bool,
    /// The text size of the main window in percent (D126). None is 100.
    pub text_size: Option<u32>,
}

/// The text sizes of Settings → General. src/textSize.ts has the same list.
pub const TEXT_SIZES: [u32; 5] = [90, 100, 110, 125, 150];

/// `size` when it is a choice, else 100.
pub fn text_size_or_standard(size: u32) -> u32 {
    if TEXT_SIZES.contains(&size) {
        size
    } else {
        100
    }
}

/// The preferences the UI can change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPrefs {
    pub sound_cues: bool,
    pub record_shortcut: bool,
    #[serde(default = "yes")]
    pub auto_update: bool,
    /// Hide the window and show the recording chip while Margin records.
    #[serde(default = "yes")]
    pub recording_chip: bool,
    /// "whisper", or the Apple Speech locale of the live transcript (D56).
    #[serde(default = "whisper")]
    pub live_transcript: String,
    /// Windows: Whisper runs on the graphics card. Off sends it to the CPU.
    #[serde(default = "yes")]
    pub use_gpu: bool,
    /// Snap the meeting window during a call when its content changes (D207). Off unless turned on.
    #[serde(default)]
    pub screen_auto_capture: bool,
    /// The text size in percent, one of `TEXT_SIZES`.
    #[serde(default = "standard")]
    pub text_size: u32,
}

fn standard() -> u32 {
    100
}

fn whisper() -> String {
    crate::applespeech::WHISPER.into()
}

fn yes() -> bool {
    true
}

impl Prefs {
    pub fn recording_chip(&self) -> bool {
        !self.no_recording_chip
    }

    pub fn screen_auto_capture(&self) -> bool {
        self.no_screen_auto_capture == Some(false)
    }

    /// The zoom of the main window: 1.0 is the standard text size.
    pub fn zoom(&self) -> f64 {
        f64::from(text_size_or_standard(self.text_size.unwrap_or(100))) / 100.0
    }

    pub fn app(&self) -> AppPrefs {
        AppPrefs {
            sound_cues: !self.mute_cues,
            record_shortcut: self.record_shortcut,
            auto_update: !self.no_auto_update,
            recording_chip: !self.no_recording_chip,
            live_transcript: self.live_transcript.clone().unwrap_or_else(whisper),
            use_gpu: !self.no_gpu,
            screen_auto_capture: self.screen_auto_capture(),
            text_size: text_size_or_standard(self.text_size.unwrap_or(100)),
        }
    }
}

pub fn load() -> Prefs {
    std::fs::read(paths::prefs_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(prefs: &Prefs) -> Result<(), String> {
    let path = paths::prefs_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_vec_pretty(prefs).map_err(|e| e.to_string())?;
    crate::fsutil::write_atomic(&path, &json, None).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_screenshots_are_on_only_after_a_choice() {
        let on = |json: &str| serde_json::from_str::<Prefs>(json).unwrap().screen_auto_capture();
        assert!(!Prefs::default().screen_auto_capture(), "no file yet");
        assert!(!on("{}") && !on(r#"{"onboarding_complete":true}"#), "a file without the setting");
        assert!(!on(r#"{"no_screen_auto_capture":true}"#));
        assert!(on(r#"{"no_screen_auto_capture":false}"#), "saved as on by an earlier version");
        // A save of another setting does not turn it on.
        let saved = serde_json::to_string(&Prefs { mute_cues: true, ..Default::default() }).unwrap();
        assert!(!on(&saved), "{saved}");
        let old_page: AppPrefs = serde_json::from_str(r#"{"sound_cues":true,"record_shortcut":false}"#).unwrap();
        assert!(!old_page.screen_auto_capture);
    }

    #[test]
    fn a_text_size_that_is_no_choice_is_100() {
        for (stored, size) in [(None, 100), (Some(90), 90), (Some(150), 150), (Some(500), 100), (Some(0), 100)] {
            let p = Prefs { text_size: stored, ..Default::default() };
            assert_eq!(p.app().text_size, size, "{stored:?}");
            assert_eq!(p.zoom(), f64::from(size) / 100.0);
        }
        // The window's page of an older build sends no size.
        let app: AppPrefs = serde_json::from_str(r#"{"sound_cues":true,"record_shortcut":false}"#).unwrap();
        assert_eq!(app.text_size, 100);
    }
}
