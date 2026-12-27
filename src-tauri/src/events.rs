//! One place where backend events leave the process. The app routes them to Tauri; the
//! `--dev serve` QA bridge queues them for a browser. Backend modules never need a Tauri
//! handle just to tell the UI something happened.

use serde::Serialize;
use std::sync::OnceLock;

type Sink = Box<dyn Fn(&str, serde_json::Value) + Send + Sync>;
static SINK: OnceLock<Sink> = OnceLock::new();

/// Pseudo-event asking the host to refresh the menu-bar item.
pub const TRAY_REFRESH: &str = "__tray-refresh";

/// Pseudo-event asking the host to register or drop the global shortcut.
pub const SHORTCUT_REFRESH: &str = "__shortcut-refresh";

/// Pseudo-event asking the host to apply "Hide Margin from screen sharing" to its windows.
pub const SCREEN_SHARE_REFRESH: &str = "__screen-share-refresh";

/// Hide the main window and show the recording chip (chip.rs). The app does this at Start
/// when the chip is on, and when you ask for it in the live view.
pub const SHRINK_TO_CHIP: &str = "shrink-to-chip";

/// Enter or leave the notepad view (notepad.rs). The window's own button sends it. The QA
/// bridge has no window: its test resizes the page when it sees this event.
pub const NOTEPAD_TOGGLE: &str = "notepad-toggle";

/// Bring the main window back on the live notes. The chip sends it when you click it.
pub const OPEN_LIVE: &str = "open-live";

/// Bring the main window forward, without telling the page. A recording that ended by
/// itself sends it, so the person sees why while the chip is the only window.
pub const SHOW_MAIN: &str = "__show-main";

/// "Add a Recording…" in a menu: bring the window forward and open its file dialog.
pub const ADD_RECORDING: &str = "add-recording";

/// The saved voices changed (voicesagain.rs). Settings reads the list again.
pub const VOICES: &str = "voices";

/// A system notification for the host to show (the QA bridge only queues it).
pub const NOTIFY: &str = "notify";

/// A meeting that Margin offers to record (calendar_watch.rs). The page gets a list of them as
/// the `calendar-upcoming` event, and sends one back to start. The people, the calendars and the
/// link of the event stay in the backend, under this id.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct CalendarOffer {
    pub id: String,
    pub title: String,
    /// "YYYY-MM-DD HH:MM", local.
    pub start: String,
    /// The end of the meeting, in seconds since 1970. The offer ends then too.
    pub end: i64,
    /// The id of the folder that the meeting goes to. Only the events of the home page have it
    /// (D140). It is for the page: the click takes the folder from the event itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// Opened by a click on the notification.
    pub meeting: Option<String>,
    /// Set for "a call app is active": the notification offers Record.
    pub call_app: Option<String>,
    /// The job a failure notification is about. A click opens it in the window.
    #[serde(default)]
    pub job: Option<String>,
    /// Set for "a calendar event starts": the notification offers Record call.
    #[serde(default)]
    pub calendar: Option<CalendarOffer>,
}

pub fn notify(notice: Notice) {
    emit(NOTIFY, notice);
}

pub fn set_sink(sink: Sink) {
    let _ = SINK.set(sink);
}

pub fn emit<T: Serialize>(name: &str, payload: T) {
    if let (Some(sink), Ok(value)) = (SINK.get(), serde_json::to_value(payload)) {
        sink(name, value);
    }
}

pub fn refresh_tray() {
    emit(TRAY_REFRESH, ());
}

/// Says how far a long move of meetings is: `move-progress` with `{ done, total }`, and null at
/// the end. The first second says nothing, because most moves are done by then.
pub struct Progress {
    total: usize,
    done: usize,
    next: std::time::Instant,
    said: bool,
}

impl Progress {
    pub fn new(total: usize) -> Self {
        Progress { total, done: 0, next: std::time::Instant::now() + std::time::Duration::from_secs(1), said: false }
    }

    pub fn step(&mut self) {
        self.done += 1;
        if self.done < self.total && std::time::Instant::now() >= self.next {
            self.next = std::time::Instant::now() + std::time::Duration::from_millis(250);
            self.said = true;
            emit("move-progress", serde_json::json!({ "done": self.done, "total": self.total }));
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if self.said {
            emit("move-progress", ());
        }
    }
}
