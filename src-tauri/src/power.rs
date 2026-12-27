//! Power: keep the Mac awake while the worker transcribes, and read the power source and
//! the thermal state for the job facts (jobfacts.rs, DECISIONS.md D97 and D98).
//!
//! Why: after Stop, the worker process transcribes the meeting. With no sign to the OS, the
//! Mac goes to idle sleep, and the worker stops with it (issue #28). `KeepAwake` holds a
//! power request while it lives:
//!
//! - macOS: an IOKit assertion of type `PreventUserIdleSystemSleep`. It stops idle sleep.
//!   It does not keep the display on: the display may dim and sleep. It does not stop a
//!   forced sleep, such as a closed lid, the Apple menu, a low battery or a thermal
//!   emergency. Apple's header `IOPMLib.h` says this at `kIOPMAssertPreventUserIdleSystemSleep`
//!   ("The system may still sleep for lid close, Apple menu, low battery, or other sleep
//!   reasons"), and so does Technical Q&A QA1340 ("it is not possible to prevent forced
//!   sleep, only delay it").
//! - Windows: `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` on the thread
//!   that holds the guard. The state belongs to that thread, so the guard is not `Send`. It
//!   does not set `ES_DISPLAY_REQUIRED`. Microsoft's page for the function says the state
//!   stays "until the next call that uses ES_CONTINUOUS and one of the other state flags is
//!   cleared", which is what `Drop` does. The code for Windows is not compiled or run on
//!   this Mac.
//! - Other systems: nothing.
//!
//! The assertion goes away when the worker exits, and the worker exits when the queue is
//! empty. What the OS does with a request when the process crashes or is killed is not in
//! `IOPMLib.h` or in Microsoft's page. Only `man caffeinate` says it, for its own `-w`
//! option. So this comment cites no source for it. It states a test instead. A test on 2026-11-29, on a MacBook Air with macOS 26, held the assertion
//! with the `#[ignore]` test `assertion_goes_away_when_the_process_is_killed`, and
//! `pmset -g assertions` listed it. After `kill -9` of the test process, the list did not
//! have it. That is one observation on one Mac. The Windows case is not tested.
//!
//! The same module reads the power source (IOKit `IOPSGetProvidingPowerSourceType`) and
//! the thermal state (`NSProcessInfo.thermalState`) for the job facts. Windows gives the
//! power source (`GetSystemPowerStatus`) and no thermal state. Work that can wait asks for the
//! power source too (voicesagain.rs).

use std::marker::PhantomData;

/// Holds the request while it lives. It is tied to the thread that made it.
pub struct KeepAwake {
    #[cfg(target_os = "macos")]
    id: u32,
    _thread: PhantomData<*const ()>,
}

impl KeepAwake {
    /// `reason` is the name that `pmset -g assertions` and Activity Monitor show. `None`
    /// when the OS refuses. The caller goes on without the request: a refused request must
    /// not stop the transcript.
    pub fn new(reason: &str) -> Option<KeepAwake> {
        imp::acquire(reason)
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        imp::release(self);
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::KeepAwake;
    use std::ffi::{c_char, c_void, CString};
    use std::marker::PhantomData;

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    const UTF8: u32 = 0x0800_0100; // kCFStringEncodingUTF8
    const LEVEL_ON: u32 = 255; // kIOPMAssertionLevelOn

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(alloc: *const c_void, c_str: *const c_char, encoding: u32) -> CFStringRef;
        fn CFStringGetCString(s: CFStringRef, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOPMAssertionCreateWithName(kind: CFStringRef, level: u32, name: CFStringRef, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
        fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
        /// Follows the "Get" rule: the string belongs to the snapshot.
        fn IOPSGetProvidingPowerSourceType(snapshot: CFTypeRef) -> CFStringRef;
    }

    /// A CFString that releases itself.
    struct CfString(CFStringRef);

    impl CfString {
        fn new(text: &str) -> Option<CfString> {
            let c = CString::new(text).ok()?;
            let s = unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) };
            (!s.is_null()).then_some(CfString(s))
        }
    }

    impl Drop for CfString {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) };
        }
    }

    pub fn acquire(reason: &str) -> Option<KeepAwake> {
        let kind = CfString::new("PreventUserIdleSystemSleep")?;
        let name = CfString::new(reason)?;
        let mut id = 0u32;
        let status = unsafe { IOPMAssertionCreateWithName(kind.0, LEVEL_ON, name.0, &mut id) };
        if status != 0 {
            tracing::warn!(status, "could not keep the Mac awake");
            return None;
        }
        Some(KeepAwake { id, _thread: PhantomData })
    }

    pub fn release(guard: &mut KeepAwake) {
        unsafe { IOPMAssertionRelease(guard.id) };
    }

    pub fn power_source() -> Option<String> {
        let snapshot = unsafe { IOPSCopyPowerSourcesInfo() };
        if snapshot.is_null() {
            return None;
        }
        let kind = unsafe { IOPSGetProvidingPowerSourceType(snapshot) };
        let text = (!kind.is_null()).then(|| {
            let mut buffer = [0 as c_char; 64];
            let ok = unsafe { CFStringGetCString(kind, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) };
            (ok != 0).then(|| unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy().into_owned())
        });
        unsafe { CFRelease(snapshot) };
        super::power_source_name(text.flatten()?.as_str())
    }

    pub fn thermal_state() -> Option<String> {
        use objc2::runtime::{AnyClass, AnyObject};
        let class = AnyClass::get(c"NSProcessInfo")?;
        // SAFETY: `processInfo` and `thermalState` are documented NSProcessInfo calls with
        // these return types. The shared instance is not owned by the caller.
        let state: isize = unsafe {
            let info: *mut AnyObject = objc2::msg_send![class, processInfo];
            if info.is_null() {
                return None;
            }
            objc2::msg_send![info, thermalState]
        };
        super::thermal_name(state)
    }
}

#[cfg(windows)]
mod imp {
    use super::KeepAwake;
    use std::marker::PhantomData;

    const ES_CONTINUOUS: u32 = 0x8000_0000;
    const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

    #[link(name = "kernel32")]
    extern "system" {
        /// Returns the previous state, or 0 when it fails.
        fn SetThreadExecutionState(flags: u32) -> u32;
    }

    pub fn acquire(_reason: &str) -> Option<KeepAwake> {
        // No ES_DISPLAY_REQUIRED: the display may sleep.
        let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        if previous == 0 {
            tracing::warn!("could not keep the PC awake");
            return None;
        }
        Some(KeepAwake { _thread: PhantomData })
    }

    pub fn release(_guard: &mut KeepAwake) {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }

    pub fn power_source() -> Option<String> {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        // SAFETY: the struct is plain numbers, and Windows fills it.
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
            return None;
        }
        super::ac_line_name(status.ACLineStatus)
    }

    pub fn thermal_state() -> Option<String> {
        None
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use super::KeepAwake;
    use std::marker::PhantomData;

    pub fn acquire(_reason: &str) -> Option<KeepAwake> {
        Some(KeepAwake { _thread: PhantomData })
    }

    pub fn release(_guard: &mut KeepAwake) {}

    pub fn power_source() -> Option<String> {
        None
    }

    pub fn thermal_state() -> Option<String> {
        None
    }
}

/// "ac", "battery" or "ups", or `None` when the OS gives no source or a name Margin does
/// not know.
pub fn power_source() -> Option<String> {
    imp::power_source()
}

/// "nominal", "fair", "serious" or "critical", or `None` when the OS does not say.
pub fn thermal_state() -> Option<String> {
    imp::thermal_state()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn power_source_name(os_name: &str) -> Option<String> {
    match os_name {
        "AC Power" => Some("ac"),
        "Battery Power" => Some("battery"),
        "UPS Power" => Some("ups"),
        _ => None,
    }
    .map(str::to_string)
}

/// `ACLineStatus` of `SYSTEM_POWER_STATUS`: 255 is "unknown".
#[cfg_attr(not(windows), allow(dead_code))]
fn ac_line_name(status: u8) -> Option<String> {
    match status {
        0 => Some("battery"),
        1 => Some("ac"),
        _ => None,
    }
    .map(str::to_string)
}

/// The values of `NSProcessInfoThermalState`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn thermal_name(state: isize) -> Option<String> {
    match state {
        0 => Some("nominal"),
        1 => Some("fair"),
        2 => Some("serious"),
        3 => Some("critical"),
        _ => None,
    }
    .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_the_power_source_and_the_thermal_state() {
        assert_eq!(power_source_name("AC Power").as_deref(), Some("ac"));
        assert_eq!(power_source_name("Battery Power").as_deref(), Some("battery"));
        assert_eq!(power_source_name("Something new"), None);
        assert_eq!([0, 1, 255].map(ac_line_name), [Some("battery".into()), Some("ac".into()), None]);
        assert_eq!(thermal_name(0).as_deref(), Some("nominal"));
        assert_eq!(thermal_name(3).as_deref(), Some("critical"));
        assert_eq!(thermal_name(9), None);
    }

    #[test]
    fn the_guard_can_be_made_and_dropped() {
        let guard = KeepAwake::new("Margin test: the guard");
        drop(guard);
    }

    #[cfg(target_os = "macos")]
    fn assertions() -> String {
        let out = std::process::Command::new("pmset").args(["-g", "assertions"]).output().expect("pmset runs");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// By hand: `cargo test power -- --ignored --nocapture`. `pmset -g assertions` only reads.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn the_assertion_shows_in_pmset_while_the_guard_lives() {
        let name = "Margin is transcribing a meeting (power.rs test)";
        assert!(!assertions().contains(name));
        let guard = KeepAwake::new(name).expect("the OS gives the assertion");
        let held = assertions();
        let lines: Vec<&str> = held.lines().filter(|l| l.contains("PreventUserIdleSystemSleep") && l.contains(name)).collect();
        println!("while held: {lines:#?}");
        assert!(!lines.is_empty(), "{held}");
        // The display is not held awake by this assertion.
        assert!(!held.lines().any(|l| l.contains("PreventUserIdleDisplaySleep") && l.contains(name)));
        drop(guard);
        let after = assertions();
        println!("after drop: {} lines with the name", after.lines().filter(|l| l.contains(name)).count());
        assert!(!after.contains(name), "{after}");
        println!("power source: {:?}, thermal state: {:?}", power_source(), thermal_state());
        let started = std::time::Instant::now();
        let _ = (power_source(), thermal_state());
        println!("reading both took {:?}", started.elapsed());
    }

    /// By hand: run it in the background, check `pmset -g assertions`, then `kill -9` the
    /// test process and check again.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn assertion_goes_away_when_the_process_is_killed() {
        let _guard = KeepAwake::new("Margin is transcribing a meeting (kill test)").expect("the OS gives the assertion");
        println!("held, pid {}", std::process::id());
        std::thread::sleep(std::time::Duration::from_secs(90));
    }
}
