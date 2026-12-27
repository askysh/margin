//! The warning before core stops a silent recording, on Windows (D142).
//!
//! Core decides when a recording was silent for too long (*Stop after silence*). It warns
//! about one minute before it stops. On macOS core shows that warning itself. On Windows it
//! only prints it, and Margin has no console, so nobody sees it.
//!
//! Core also gives each warning to `tracing`, and it runs in Margin's process. So a tracing
//! layer sees the warning at the moment that core decides it, and Margin needs no clock of
//! its own. The layer runs on the capture thread. It only leaves the warning here, and the
//! recorder's ticker shows it, so the recording never waits for a notification.
//!
//! On macOS the layer hears nothing, or the person would get the warning two times.

use crate::appname::APP_NAME;
use std::sync::{Arc, Mutex, OnceLock};
use tracing_subscriber::filter::{FilterFn, LevelFilter};

/// The module of core that records. The live transcript has another one.
const CAPTURE_TARGET: &str = "minutes_core::capture";

/// Core's warning is these two parts, with the minutes of silence between them.
const WARNING_START: &str = "No audio for ";
const WARNING_END: &str = " minutes. Auto-stopping in 1 minute unless audio resumes.";

/// The minutes of silence of a warning that is not shown yet.
type Waiting = Arc<Mutex<Option<u64>>>;

/// The minutes of silence, when this message of core is the warning before a stop.
fn silent_minutes(message: &str) -> Option<u64> {
    message.strip_prefix(WARNING_START)?.strip_suffix(WARNING_END)?.parse().ok()
}

/// Whether the layer hears the messages of `target`. Core shows the warning on macOS itself.
fn hears(windows: bool, target: &str) -> bool {
    windows && target == CAPTURE_TARGET
}

/// The title and the text of the notification.
pub fn notice(silent_minutes: u64) -> (String, String) {
    let span = if silent_minutes == 1 { "1 minute".to_string() } else { format!("{silent_minutes} minutes") };
    (
        format!("{APP_NAME} stops recording in 1 minute"),
        format!("There was no sound for {span}. To keep recording, check that your microphone is on and say something. If not, the recording stops and is saved."),
    )
}

/// A tracing layer for the app. It keeps core's warning and nothing else.
pub struct SilenceLayer {
    waiting: Waiting,
}

/// Reads the text of an event.
#[derive(Default)]
struct Message(String);

impl tracing::field::Visit for Message {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for SilenceLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
        let mut message = Message::default();
        event.record(&mut message);
        if let Some(minutes) = silent_minutes(&message.0) {
            *self.waiting.lock().unwrap_or_else(|e| e.into_inner()) = Some(minutes);
        }
    }
}

/// What the layer and the recorder share. The app has one capture at a time.
fn shared() -> Waiting {
    static WAITING: OnceLock<Waiting> = OnceLock::new();
    WAITING.get_or_init(Arc::default).clone()
}

/// The layer that `main.rs` adds to the subscriber of the app, with its own filter. So
/// `MARGIN_LOG` cannot hide the warning.
pub fn app_layer() -> (SilenceLayer, FilterFn) {
    // Without the hint, each debug message of each library would reach this filter.
    let only_core: fn(&tracing::Metadata<'_>) -> bool = |meta| hears(cfg!(windows), meta.target());
    let filter = FilterFn::new(only_core).with_max_level_hint(LevelFilter::WARN);
    (SilenceLayer { waiting: shared() }, filter)
}

/// The minutes of silence of a new warning. Each warning comes out one time.
pub fn take() -> Option<u64> {
    shared().lock().unwrap_or_else(|e| e.into_inner()).take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use minutes_core::capture::{RecordingSafetyGuard, SafetyAction};
    use std::time::{Duration, Instant};
    use tracing_subscriber::{filter::filter_fn, layer::SubscriberExt, Layer};

    const WARNING: &str = "No audio for 30 minutes. Auto-stopping in 1 minute unless audio resumes.";

    /// What waits after `log` ran with the layer, on Windows or on macOS.
    fn heard(windows: bool, log: impl FnOnce()) -> Option<u64> {
        let waiting = Waiting::default();
        let layer = SilenceLayer { waiting: waiting.clone() }.with_filter(filter_fn(move |meta| hears(windows, meta.target())));
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), log);
        let minutes = waiting.lock().unwrap().take();
        minutes
    }

    #[test]
    fn the_warning_of_core_is_kept_on_windows() {
        assert_eq!(heard(true, || tracing::warn!(target: "minutes_core::capture", "{}", WARNING)), Some(30));
    }

    #[test]
    fn a_mac_gets_no_second_warning() {
        assert_eq!(heard(false, || tracing::warn!(target: "minutes_core::capture", "{}", WARNING)), None);
        let (_, filter) = app_layer();
        let subscriber = tracing_subscriber::registry().with(SilenceLayer { waiting: Waiting::default() }.with_filter(filter));
        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(tracing::enabled!(target: "minutes_core::capture", tracing::Level::WARN), cfg!(windows));
        });
    }

    #[test]
    fn other_messages_are_no_warning() {
        let others = || {
            // The reminder, the stop itself and the longest recording are other messages.
            tracing::info!(target: "minutes_core::capture", "No audio detected for 5 minutes. Still recording.");
            tracing::warn!(target: "minutes_core::capture", "No audio for 31 minutes. Recording auto-stopped and processing.");
            tracing::warn!(target: "minutes_core::capture", "Recording will auto-stop in 48 minutes (time limit).");
            tracing::warn!(target: "somewhere_else", "{}", WARNING);
        };
        assert_eq!(heard(true, others), None);
    }

    /// The guard of the pinned core decides, not a copy of it. It warns one time in each
    /// silence, and again only after a sound.
    #[test]
    fn core_warns_one_time_in_each_silence() {
        let config = minutes_core::config::RecordingConfig { silence_auto_stop_secs: 1, silence_reminder_secs: 0, max_duration_secs: 0, min_disk_space_mb: 0, ..Default::default() };
        let mut guard = RecordingSafetyGuard::new(&config, &std::env::temp_dir());
        let warnings_in_silence = |guard: &mut RecordingSafetyGuard| {
            let (start, mut warnings) = (Instant::now(), 0);
            while start.elapsed() < Duration::from_millis(1_600) {
                match guard.check(0, false) {
                    SafetyAction::Warning(text) => {
                        assert!(silent_minutes(&text).is_some(), "core has a new text: {text}");
                        warnings += 1;
                    }
                    SafetyAction::None => {}
                    other => panic!("{other:?}"),
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            warnings
        };
        assert_eq!(warnings_in_silence(&mut guard), 1);
        assert!(matches!(guard.check(100, false), SafetyAction::None));
        assert_eq!(warnings_in_silence(&mut guard), 1, "a new silence");
    }

    /// Both recordings of core, a call and in person, give the warning to `tracing`.
    #[test]
    fn core_still_logs_the_warning() {
        let source = crate::coresrc::core_source("capture.rs").split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(source.matches(r#"SafetyAction::Warning(msg) => { tracing::warn!("{}", msg); send_silence_notification_msg(&msg); }"#).count(), 2);
    }

    #[test]
    fn a_warning_comes_out_one_time() {
        assert_eq!(take(), None);
        *shared().lock().unwrap() = Some(30);
        assert_eq!((take(), take()), (Some(30), None));
    }

    #[test]
    fn the_text_says_what_happens_and_what_to_do() {
        let (title, body) = notice(30);
        assert_eq!(title, concat!(app_name!(), " stops recording in 1 minute"));
        assert_eq!(body, "There was no sound for 30 minutes. To keep recording, check that your microphone is on and say something. If not, the recording stops and is saved.");
        assert!(notice(1).1.starts_with("There was no sound for 1 minute. "));
    }
}
