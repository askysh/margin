//! Who was invited to the events near a time, for the folder rules (D107).
//!
//! Core's calendar helper gives the names of the attendees, not their addresses, and a rule
//! needs the address. So Margin reads them itself, with the access that "Start notes from my
//! calendar" already has. Nothing is kept: the answer goes to the rules and is dropped.
//! macOS only. Other systems have no calendar in Margin.

use crate::placement::Event;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// `calendar/calendar-people.swift`. Null without full access. Raises no prompt.
    fn margin_events_near(epoch: f64) -> *mut std::ffi::c_char;
    fn margin_free_events(text: *mut std::ffi::c_char);
}

/// The events within 2 hours of `epoch`. Empty when the calendar switch is off.
#[cfg(target_os = "macos")]
pub fn events_near(epoch: f64) -> Vec<Event> {
    if !crate::corecfg::load().calendar.enabled {
        return vec![];
    }
    // Safety: the bridge gives null or a string that ends with a zero. It is copied before
    // it is freed, and freed once.
    let json = unsafe {
        let text = margin_events_near(epoch);
        if text.is_null() {
            return vec![];
        }
        let json = std::ffi::CStr::from_ptr(text).to_string_lossy().into_owned();
        margin_free_events(text);
        json
    };
    serde_json::from_str(&json).unwrap_or_default()
}

#[cfg(not(target_os = "macos"))]
pub fn events_near(_epoch: f64) -> Vec<Event> {
    vec![]
}
