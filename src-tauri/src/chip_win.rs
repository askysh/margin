//! The recording chip on Windows (DECISIONS.md D53, D119). chip.rs says what the chip is,
//! chip_rules.rs says when it shows and where it sits. This module makes its window.
//!
//! The window has no frame, is above all others, has no taskbar button and is not in
//! Alt+Tab. It never takes the keyboard (`WS_EX_NOACTIVATE`), so a click on it leaves the
//! keys with the call. It sits at the right edge of the work area of a monitor, in
//! physical pixels, so it is right on screens with different scales.
//!
//! Margin shows and hides the window with the Windows calls, not with Tauri's `show`,
//! which would make it the active window.
//!
//! Two rules keep the main thread free. `apply` decides under the lock and calls Windows
//! after it, because a window call can come back into this module. And the window is made
//! on a thread of its own, because Tauri can stop for good when a window is made on the
//! main thread of a Windows app.

use crate::chip_rules::*;
use crate::{prefs, recorder::recorder};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindowVisible, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE,
    HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

/// How often the pointer is looked up while the chip shows.
const POINTER_EVERY: Duration = Duration::from_millis(100);
/// Every so many looks at the pointer, the window is put back where it belongs: above the
/// others, and on a screen that is still there.
const KEEP_EVERY: u32 = 20;
/// The width of the window stays between these, in CSS pixels, as on macOS.
const WIDTH_LIMITS: (f64, f64) = (40.0, 420.0);
/// `DWMWA_COLOR_NONE`: no line around the window.
const NO_BORDER: u32 = 0xFFFF_FFFE;

struct State {
    shown: bool,
    /// A slide-out runs. The window hides when it ends.
    hiding: bool,
    /// Counts shows and hides, so a late slide-out never hides a chip that came back.
    generation: u64,
    stopping_since: Option<Instant>,
    /// The width that the page asks for, in CSS pixels.
    width: f64,
    /// The saved place (chip_rules.rs).
    place: f64,
    /// The window top when a drag started, in pixels below the top of the work area.
    drag_from: Option<f64>,
    pointer_inside: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    shown: false,
    hiding: false,
    generation: 0,
    stopping_since: None,
    width: WIDTH,
    place: DEFAULT_PLACE,
    drag_from: None,
    pointer_inside: false,
});
static BUILDING: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);

/// What `apply` found to do.
enum Change {
    Show,
    Hide(u64),
    Destroy,
    Keep,
}

/// Look at the recorder and the main window, and show or hide the chip to match. Safe from
/// any thread: the work runs on the main thread.
pub fn sync(app: &AppHandle) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || apply(&a));
}

/// Hide the main window, so only the chip shows. Windows gives the keyboard to the window
/// below, such as the call.
pub fn shrink(app: &AppHandle) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(w) = a.get_webview_window("main") {
            let _ = w.hide();
        }
        apply(&a);
    });
}

fn apply(app: &AppHandle) {
    let enabled = prefs::load().recording_chip();
    let (recording, stopping) = recorder().status();
    let main_visible = main_visible(app);
    let (change, hold) = {
        let mut st = STATE.lock().unwrap();
        if (stopping || (!recording && st.shown)) && st.stopping_since.is_none() {
            st.stopping_since = Some(Instant::now());
        }
        let hold = (!recording && st.shown).then(|| st.stopping_since.map(|t| SAVING_MIN.saturating_sub(t.elapsed()))).flatten();
        let hold = hold.filter(|left| !left.is_zero() && enabled && !main_visible);
        let want = should_show(enabled, recording, stopping, main_visible, st.shown) || hold.is_some();
        let change = if want && !st.shown {
            Change::Show
        } else if !want && st.shown {
            st.shown = false;
            st.hiding = true;
            st.generation += 1;
            Change::Hide(st.generation)
        } else if !recording && !st.shown && !st.hiding {
            Change::Destroy
        } else {
            Change::Keep
        };
        if !recording && !st.shown {
            st.stopping_since = None;
        }
        (change, hold)
    };
    match change {
        Change::Show => show(app),
        Change::Hide(generation) => hide(app, generation),
        Change::Destroy => {
            if let Some(window) = app.get_webview_window(LABEL) {
                let _ = window.destroy();
            }
        }
        Change::Keep => {}
    }
    if let Some(left) = hold {
        let a = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(left + Duration::from_millis(20));
            sync(&a);
        });
    }
}

fn hwnd(window: &WebviewWindow) -> Option<HWND> {
    window.hwnd().ok().map(|h| h.0 as HWND)
}

fn chip(app: &AppHandle) -> Option<HWND> {
    app.get_webview_window(LABEL).and_then(|w| hwnd(&w))
}

fn main_visible(app: &AppHandle) -> bool {
    // SAFETY: the handle is of a live window.
    app.get_webview_window("main").and_then(|w| hwnd(&w)).is_some_and(|w| unsafe { IsWindowVisible(w) != 0 && IsIconic(w) == 0 })
}

/// Make the window on a thread of its own, then look again.
fn build_later(app: &AppHandle) {
    if BUILDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        match build(&app) {
            Ok(_) => sync(&app),
            Err(error) => tracing::warn!(%error, "could not make the recording chip"),
        }
        BUILDING.store(false, Ordering::SeqCst);
    });
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("chip.html".into()))
        .title("Margin recording")
        .inner_size(WIDTH, HEIGHT)
        // Without a smallest size, Windows keeps a window with a title bar wider than this.
        .min_inner_size(WIDTH_LIMITS.0, HEIGHT)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        .content_protected(crate::screenshare::hidden())
        .visible(false)
        .build()?;
    crate::win::tame_webview(&window);
    if let Some(w) = hwnd(&window) {
        tool_window(w);
        // Windows 11 rounds the corners and draws a line around a window. The pill has its own.
        let set = |attribute: u32, value: u32| {
            // SAFETY: a live window, and a value of the size that is given.
            unsafe { DwmSetWindowAttribute(w, attribute, (&value as *const u32).cast(), 4) };
        };
        set(DWMWA_WINDOW_CORNER_PREFERENCE as u32, DWMWCP_DONOTROUND as u32);
        set(DWMWA_BORDER_COLOR as u32, NO_BORDER);
    }
    Ok(())
}

/// Out of the taskbar and of Alt+Tab, and never the active window.
fn tool_window(w: HWND) {
    // SAFETY: a live window of this process.
    unsafe {
        let style = GetWindowLongPtrW(w, GWL_EXSTYLE);
        let wanted = (style & !(WS_EX_APPWINDOW as isize)) | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize;
        if wanted != style {
            SetWindowLongPtrW(w, GWL_EXSTYLE, wanted);
        }
    }
}

/// The work area of a monitor, in physical pixels, and its scale.
#[derive(Clone, Copy)]
struct Screen {
    work: RECT,
    scale: f64,
}

impl Screen {
    /// The monitor of a window. A window on a screen that is gone gets the nearest one.
    fn of(window: HWND) -> Option<Screen> {
        // SAFETY: the sizes are set, and each value is written before it is read.
        unsafe {
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let (mut dpi, mut unused) = (96, 96);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
            Some(Screen { work: info.rcWork, scale: f64::from(dpi) / 96.0 })
        }
    }

    fn height(&self) -> f64 {
        f64::from(self.work.bottom - self.work.top)
    }

    /// The window at the right edge, `top` pixels below the top of the work area.
    fn window(&self, width: f64, top: f64) -> RECT {
        let w = (width * self.scale).round() as i32;
        let h = (HEIGHT * self.scale).round() as i32;
        let top = top.clamp(0.0, (self.height() - f64::from(h)).max(0.0)).round() as i32;
        RECT { left: self.work.right - w, top: self.work.top + top, right: self.work.right, bottom: self.work.top + top + h }
    }

    /// The window for a saved place.
    fn placed(&self, width: f64, place: f64) -> RECT {
        self.window(width, top_for(place, self.height(), HEIGHT * self.scale))
    }
}

fn window_rect(w: HWND) -> RECT {
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: a live window, and a rectangle to write.
    unsafe { GetWindowRect(w, &mut rect) };
    rect
}

/// Put the window at `rect`, above all others, without making it active.
fn put(w: HWND, rect: RECT) {
    // SAFETY: a live window of this process.
    unsafe { SetWindowPos(w, HWND_TOPMOST, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE) };
}

fn show(app: &AppHandle) {
    let Some(w) = chip(app) else {
        build_later(app);
        return;
    };
    // The monitor of the main window, where you pressed Start.
    let anchor = app.get_webview_window("main").and_then(|m| hwnd(&m)).unwrap_or(w);
    let Some(screen) = Screen::of(anchor) else { return };
    let rect = {
        let mut st = STATE.lock().unwrap();
        st.shown = true;
        st.hiding = false;
        st.generation += 1;
        st.place = prefs::load().chip_place.unwrap_or(DEFAULT_PLACE);
        screen.placed(st.width, st.place)
    };
    // Twice: a move to a screen with another scale makes Windows change the size once.
    put(w, rect);
    put(w, rect);
    // SAFETY: a live window of this process.
    unsafe { ShowWindow(w, SW_SHOWNOACTIVATE) };
    let _ = app.emit_to(LABEL, "chip-visible", true);
    watch_pointer(app);
}

fn hide(app: &AppHandle, generation: u64) {
    let _ = app.emit_to(LABEL, "chip-visible", false);
    let a = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(SLIDE_OUT);
        let b = a.clone();
        let _ = a.run_on_main_thread(move || {
            {
                let mut st = STATE.lock().unwrap();
                if st.generation != generation {
                    return;
                }
                st.hiding = false;
            }
            if let Some(window) = b.get_webview_window(LABEL) {
                if let Some(w) = hwnd(&window) {
                    // SAFETY: a live window of this process.
                    unsafe { ShowWindow(w, SW_HIDE) };
                }
                if !recorder().is_recording() {
                    let _ = window.destroy();
                }
            }
        });
    });
}

/// Tells the page where the pointer is, about 10 times a second, while the chip shows. A
/// window that is never active may get no hover events. Every 2 s it also puts the window
/// back on top and on a screen that is there.
fn watch_pointer(app: &AppHandle) {
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let mut looks = 0u32;
        while STATE.lock().unwrap().shown {
            looks = looks.wrapping_add(1);
            let a = app.clone();
            let keep = looks % KEEP_EVERY == 0;
            let _ = app.run_on_main_thread(move || {
                let Some(w) = chip(&a) else { return };
                if keep {
                    keep_in_place(w);
                }
                let inside = pointer_inside(w);
                let changed = {
                    let mut st = STATE.lock().unwrap();
                    std::mem::replace(&mut st.pointer_inside, inside) != inside
                };
                if changed {
                    let _ = a.emit_to(LABEL, "chip-pointer", inside);
                }
            });
            std::thread::sleep(POINTER_EVERY);
        }
        STATE.lock().unwrap().pointer_inside = false;
        WATCHING.store(false, Ordering::SeqCst);
    });
}

/// Whether the pointer is on the pill, not on the room for its shadow.
fn pointer_inside(w: HWND) -> bool {
    let Some(screen) = Screen::of(w) else { return false };
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: a point to write.
    if unsafe { GetCursorPos(&mut p) } == 0 {
        return false;
    }
    let r = window_rect(w);
    let px = |css: f64| (css * screen.scale).round() as i32;
    p.x >= r.left + px(PAD_LEFT - 2.0) && p.x < r.right && p.y >= r.top + px(PAD_Y) && p.y < r.bottom - px(PAD_Y)
}

fn keep_in_place(w: HWND) {
    let Some(screen) = Screen::of(w) else { return };
    let rect = {
        let st = STATE.lock().unwrap();
        if !st.shown || st.drag_from.is_some() {
            return;
        }
        screen.placed(st.width, st.place)
    };
    tool_window(w);
    let now = window_rect(w);
    if (now.left, now.top, now.right, now.bottom) == (rect.left, rect.top, rect.right, rect.bottom) {
        // SAFETY: a live window of this process.
        unsafe { SetWindowPos(w, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
    } else {
        put(w, rect);
    }
    // SAFETY: a live window of this process.
    unsafe {
        if IsWindowVisible(w) == 0 {
            ShowWindow(w, SW_SHOWNOACTIVATE);
        }
    }
}

/// The chip's top, in pixels below the top of the work area.
fn top_of(w: HWND, screen: &Screen) -> f64 {
    f64::from(window_rect(w).top - screen.work.top)
}

/// Move the chip to `top` pixels and return the place to keep.
fn move_to(w: HWND, screen: &Screen, top: f64) -> f64 {
    let width = STATE.lock().unwrap().width;
    let rect = screen.window(width, top);
    put(w, rect);
    place_for(f64::from(rect.top - screen.work.top), screen.height(), f64::from(rect.bottom - rect.top))
}

fn save_place(place: f64) {
    STATE.lock().unwrap().place = place;
    let mut p = prefs::load();
    p.chip_place = Some(place);
    if let Err(error) = prefs::save(&p) {
        tracing::warn!(%error, "could not save the chip's place");
    }
}

/// Run `f` with the chip's window and its screen, on the main thread (sync commands run
/// there).
fn with_chip<T>(app: &AppHandle, f: impl FnOnce(HWND, &Screen) -> T) -> Option<T> {
    let w = chip(app)?;
    let screen = Screen::of(w)?;
    Some(f(w, &screen))
}

/// The page asks once it listens: does the chip show now?
#[tauri::command]
pub fn chip_hello() -> bool {
    STATE.lock().unwrap().shown
}

/// The window follows the pill's width, anchored to the right edge, so no empty part of it
/// takes clicks meant for the app behind.
#[tauri::command]
pub fn chip_width(app: AppHandle, width: f64) {
    STATE.lock().unwrap().width = width.clamp(WIDTH_LIMITS.0, WIDTH_LIMITS.1).round();
    with_chip(&app, |w, screen| {
        let top = top_of(w, screen);
        move_to(w, screen, top);
    });
}

#[tauri::command]
pub fn chip_drag_start(app: AppHandle) {
    let top = with_chip(&app, |w, screen| top_of(w, screen));
    STATE.lock().unwrap().drag_from = top;
}

/// `dy`: CSS pixels the pointer moved down since the drag started. Only y changes.
#[tauri::command]
pub fn chip_drag(app: AppHandle, dy: f64) {
    let Some(from) = STATE.lock().unwrap().drag_from else { return };
    with_chip(&app, |w, screen| {
        move_to(w, screen, from + dy * screen.scale);
    });
}

#[tauri::command]
pub fn chip_drag_end(app: AppHandle) {
    STATE.lock().unwrap().drag_from = None;
    let place = with_chip(&app, |w, screen| {
        let r = window_rect(w);
        place_for(top_of(w, screen), screen.height(), f64::from(r.bottom - r.top))
    });
    if let Some(place) = place {
        save_place(place);
    }
}

/// The arrow keys on macOS: move by `dy` pixels and keep the place.
#[tauri::command]
pub fn chip_nudge(app: AppHandle, dy: f64) {
    let place = with_chip(&app, |w, screen| move_to(w, screen, top_of(w, screen) + dy * screen.scale));
    if let Some(place) = place {
        save_place(place);
    }
}

/// On macOS a click makes Margin active, and this gives the keyboard back. On Windows the
/// chip never takes it.
#[tauri::command]
pub fn chip_release_focus() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_sits_at_the_right_edge_of_the_work_area_at_each_scale() {
        // A second monitor to the left of the main one, at 150 %, with a taskbar below.
        let screen = Screen { work: RECT { left: -2560, top: -200, right: 0, bottom: 1192 }, scale: 1.5 };
        let r = screen.placed(WIDTH, 0.5);
        assert_eq!((r.right, r.right - r.left, r.bottom - r.top), (0, 144, 78));
        assert_eq!(r.top, -200 + 696 - 39);
        // It stays inside, also for a drag past an edge.
        assert_eq!(screen.window(WIDTH, -500.0).top, -200);
        assert_eq!(screen.window(WIDTH, 5000.0).bottom, 1192);
    }
}
