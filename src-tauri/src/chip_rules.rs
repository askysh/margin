//! What the recording chip does on every system (DECISIONS.md D53): when it shows, how
//! large it is and where it sits. chip.rs (macOS) and chip_win.rs (Windows) make and move
//! the window.

use std::time::Duration;

pub const LABEL: &str = "chip";
/// The page's slide-out takes 240 ms (150 ms with reduced motion). The window hides after it.
pub const SLIDE_OUT: Duration = Duration::from_millis(280);
/// After Stop, "Saving" shows at least this long, so the chip does not just blink away.
pub const SAVING_MIN: Duration = Duration::from_millis(1400);
/// The window at rest. The page sets the width to fit the pill (`chip_width`).
pub const WIDTH: f64 = 96.0;
pub const HEIGHT: f64 = 52.0;
/// Room left of the pill and above and below it for its shadow. The same as in chip.css.
pub const PAD_LEFT: f64 = 20.0;
pub const PAD_Y: f64 = 11.0;
/// About a third of the way down the screen.
pub const DEFAULT_PLACE: f64 = 0.33;

/// Whether the chip shows. While Margin saves after Stop, a chip that shows stays (it says
/// "Saving"), and a chip that does not show does not appear.
pub fn should_show(enabled: bool, recording: bool, stopping: bool, main_visible: bool, shown: bool) -> bool {
    enabled && recording && !main_visible && (!stopping || shown)
}

/// The window top for a saved place, down from the top of the visible part of the screen,
/// in the unit of the two heights. The place is the middle of the window as a fraction of
/// that height, so it survives a change of display. The window always stays inside.
pub fn top_for(place: f64, visible_h: f64, win_h: f64) -> f64 {
    let top = place.clamp(0.0, 1.0) * visible_h - win_h / 2.0;
    top.clamp(0.0, (visible_h - win_h).max(0.0))
}

/// The place to save for a window top. The inverse of `top_for`.
pub fn place_for(top: f64, visible_h: f64, win_h: f64) -> f64 {
    if visible_h <= 0.0 {
        return DEFAULT_PLACE;
    }
    ((top + win_h / 2.0) / visible_h).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_only_while_recording_with_the_window_away() {
        assert!(should_show(true, true, false, false, false));
        assert!(!should_show(true, true, false, true, false), "the window is visible");
        assert!(!should_show(false, true, false, false, false), "the setting is off");
        assert!(!should_show(true, false, false, false, true), "not recording");
        // Saving after Stop: a chip that shows stays, and one that does not stays away.
        assert!(should_show(true, true, true, false, true));
        assert!(!should_show(true, true, true, false, false));
        assert!(!should_show(true, true, true, true, true), "the window came back");
    }

    #[test]
    fn place_is_a_fraction_of_the_visible_height() {
        let (vis, h) = (900.0, 52.0);
        assert_eq!(top_for(DEFAULT_PLACE, vis, h), 0.33 * 900.0 - 26.0);
        // Kept inside the visible frame.
        assert_eq!(top_for(0.0, vis, h), 0.0);
        assert_eq!(top_for(1.0, vis, h), vis - h);
        assert_eq!(top_for(7.0, vis, h), vis - h);
        // A round trip keeps the place, and a smaller display keeps the fraction.
        let top = top_for(0.6, vis, h);
        assert!((place_for(top, vis, h) - 0.6).abs() < 1e-9);
        assert!((place_for(top_for(0.6, 600.0, h), 600.0, h) - 0.6).abs() < 1e-9);
        assert_eq!(place_for(10.0, 0.0, h), DEFAULT_PLACE);
    }
}
