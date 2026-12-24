//! System notifications: "meeting ready", "processing failed", "a call app is active" and
//! "a calendar event starts". They are shown only when the window isn't in front, since the
//! window already shows the same news. A click opens the meeting. The call notification and
//! the calendar notification offer Record call.
//! Backend modules send them as `events::NOTIFY`, so the QA bridge can see them without
//! showing anything.

use crate::events::Notice;
use crate::{events, recorder::Kind, tray};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::{Action, ActionPerformed, ActionType, NotificationExt};

const CALL_ACTIONS: &str = "margin-call";
const RECORD: &str = "record";
const CALENDAR_ACTIONS: &str = "margin-calendar";
/// What this computer can record (D61).
const RECORD_LABEL: &str = if crate::recorder::CAN_RECORD_CALLS { "Record call" } else { "Record" };

static NEXT_ID: AtomicI32 = AtomicI32::new(1);
static SHOWN: Mutex<Option<HashMap<i32, Notice>>> = Mutex::new(None);

pub fn init(app: &AppHandle) {
    let n = app.notification();
    let _ = n.register_action_types(vec![
        ActionType::builder(CALL_ACTIONS)
            .actions(vec![Action::builder(RECORD, "Record call").foreground(true).build()])
            .build(),
        ActionType::builder(CALENDAR_ACTIONS)
            .actions(vec![Action::builder(RECORD, RECORD_LABEL).foreground(true).build()])
            .build(),
    ]);
    let handle = app.clone();
    let _ = n.on_action(move |performed| clicked(&handle, performed));
}

pub fn show(app: &AppHandle, notice: Notice) {
    let in_front = app
        .get_webview_window("main")
        .is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false));
    if in_front {
        return;
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut builder = app.notification().builder().id(id).title(&notice.title).body(&notice.body);
    if notice.call_app.is_some() {
        builder = builder.action_type_id(CALL_ACTIONS);
    } else if notice.calendar.is_some() {
        builder = builder.action_type_id(CALENDAR_ACTIONS);
    }
    SHOWN.lock().unwrap().get_or_insert_with(HashMap::new).insert(id, notice);
    if let Err(error) = builder.show() {
        tracing::warn!(%error, "notification not shown");
    }
}

fn clicked(app: &AppHandle, performed: &ActionPerformed) {
    let notice = performed
        .notification()
        .and_then(|n| SHOWN.lock().unwrap().as_mut()?.remove(&n.id()));
    match notice {
        Some(Notice { call_app: Some(_), .. }) if performed.action_id() == RECORD => tray::start_outside(app, Kind::Call),
        Some(Notice { calendar: Some(offer), .. }) if performed.action_id() == RECORD => {
            tray::start_outside_with(app, move || crate::calendar_watch::start_notes(&offer).map(drop));
        }
        Some(Notice { meeting: Some(path), .. }) => {
            tray::show_main(app);
            events::emit("open-meeting", path);
        }
        // A failed job has no meeting to open. The UI shows the job.
        Some(Notice { job: Some(id), .. }) => {
            tray::show_main(app);
            events::emit("open-job", id);
        }
        _ => tray::show_main(app),
    }
}
