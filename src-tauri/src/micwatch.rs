//! Windows: which programs use a microphone now (DECISIONS.md D119).
//!
//! The audio sessions of the microphones say which program has an open stream. The rules
//! for what Margin does with that are in calldetect.rs, the same as on macOS.
//!
//! The thread that asks has its own COM apartment. It registers no callback, so no COM code
//! runs on a thread that Windows owns. It reads names and states of sessions. It never opens
//! a stream, so it gets no sound.

#![cfg_attr(not(windows), allow(dead_code))] // The rules are tested on every system.

use crate::calldetect::User;
use std::collections::HashMap;

/// The call programs that Margin knows, with the name that it says.
const CALL_APPS: &[(&str, &str)] = &[
    ("zoom.exe", "Zoom"),
    ("ms-teams.exe", "Teams"),
    ("teams.exe", "Teams"),
    ("webex.exe", "Webex"),
    ("webexmta.exe", "Webex"),
    ("ciscocollabhost.exe", "Webex"),
    ("atmgr.exe", "Webex"),
    ("slack.exe", "Slack"),
    ("discord.exe", "Discord"),
    ("discordcanary.exe", "Discord"),
    ("discordptb.exe", "Discord"),
    ("whatsapp.exe", "WhatsApp"),
    ("whatsapp.root.exe", "WhatsApp"),
    ("signal.exe", "Signal"),
    ("telegram.exe", "Telegram"),
    ("skype.exe", "Skype"),
    ("lync.exe", "Skype for Business"),
    ("ringcentral.exe", "RingCentral"),
    ("g2mcomm.exe", "GoTo Meeting"),
    ("goto.exe", "GoTo Meeting"),
    ("phoneexperiencehost.exe", "Phone Link"),
];

/// Browsers. Their calls and their other pages look the same from here.
const BROWSERS: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "arc.exe",
    "opera.exe",
    "vivaldi.exe",
    "chromium.exe",
    "librewolf.exe",
    "waterfox.exe",
    "zen.exe",
    "thorium.exe",
];

/// What a program with an open microphone is to Margin. `more` is core's
/// `call_detection.apps`: an entry that is the file name of a program also counts.
/// Everything else (Margin, dictation, Voice Access, recorder programs) is left out.
fn classify(exe: &str, more: &[String]) -> Option<User> {
    let exe = exe.to_ascii_lowercase();
    if let Some((_, name)) = CALL_APPS.iter().find(|(file, _)| *file == exe) {
        return Some(User::App((*name).into()));
    }
    if BROWSERS.contains(&exe.as_str()) {
        return Some(User::Browser);
    }
    let added = more.iter().find(|entry| exe.ends_with(".exe") && entry.eq_ignore_ascii_case(&exe))?;
    Some(User::App(added[..added.len() - 4].into()))
}

/// The program of a process. New Teams and WhatsApp record in a WebView2 process, so for
/// one of those it is the first parent that is something else. `processes` maps each id
/// to its parent and its file name.
fn program(pid: u32, processes: &HashMap<u32, (u32, String)>) -> Option<&str> {
    let (mut parent, mut name) = processes.get(&pid).map(|(parent, name)| (*parent, name.as_str()))?;
    // A few steps only: an id that Windows used again must not make a circle.
    for _ in 0..8 {
        if !name.eq_ignore_ascii_case("msedgewebview2.exe") {
            return Some(name);
        }
        (parent, name) = processes.get(&parent).map(|(parent, name)| (*parent, name.as_str()))?;
    }
    None
}

/// The file name of the program of each process that had a microphone open at the last
/// look. The list of all processes costs far more than the rest of a look, so a look reads
/// it only when a new process has a microphone.
pub type Reader = HashMap<u32, String>;

/// A line of `MARGIN_SIMULATE_CALLS` is the file name of a program.
pub fn simulated(line: &str, more: &[String]) -> Option<User> {
    classify(line, more)
}

#[cfg(windows)]
pub use windows_look::look;

#[cfg(windows)]
mod windows_look {
    use super::*;
    use crate::calldetect::Look;
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        eCapture, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
        DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };

    /// One look at the audio sessions of the active microphones. The calling thread
    /// joins the multithreaded apartment here, so do not call it on the thread of a window.
    pub fn look(more: &[String], programs: &mut Reader) -> Result<Look, String> {
        let (microphones, pids) = capturing().map_err(|e| e.to_string())?;
        programs.retain(|pid, _| pids.contains(pid));
        if pids.iter().any(|pid| !programs.contains_key(pid)) {
            let processes = processes();
            for pid in &pids {
                // An empty name for a process that is gone already, so that it is not looked
                // for again.
                programs.insert(*pid, program(*pid, &processes).unwrap_or_default().to_string());
            }
        }
        let mut users = Vec::new();
        for pid in pids {
            let user = programs.get(&pid).and_then(|exe| classify(exe, more));
            if let Some(user) = user.filter(|user| !users.contains(user)) {
                users.push(user);
            }
        }
        Ok(Look { read: microphones, users })
    }

    /// The active microphones, and each process other than this one with an open stream.
    fn capturing() -> windows::core::Result<(usize, Vec<u32>)> {
        thread_local! {
            // This thread joins the multithreaded apartment one time. A thread that is in
            // an apartment already keeps it, and the calls below work there too.
            // SAFETY: nothing is shared, and the thread stays in the apartment to its end.
            static APARTMENT: () = unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            };
        }
        APARTMENT.with(|_| ());
        let mut pids = Vec::new();
        // SAFETY: COM calls on this thread only, and each object is released when it drops.
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let microphones = devices.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            let count = microphones.GetCount()?;
            for index in 0..count {
                // A device can go away during the look. Then it has no sessions.
                let Ok(sessions) = microphones
                    .Item(index)
                    .and_then(|device| device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                    .and_then(|manager| manager.GetSessionEnumerator())
                else {
                    continue;
                };
                for session in 0..sessions.GetCount().unwrap_or(0) {
                    let Ok(control) = sessions.GetSession(session).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                    if control.GetState().is_ok_and(|state| state == AudioSessionStateActive) {
                        let pid = control.GetProcessId().unwrap_or(0);
                        if pid != 0 && pid != std::process::id() {
                            pids.push(pid);
                        }
                    }
                }
            }
            Ok((count as usize, pids))
        }
    }

    /// Each process of the PC: its id, the id of its parent and its file name.
    fn processes() -> HashMap<u32, (u32, String)> {
        let mut all = HashMap::new();
        // SAFETY: the snapshot is closed here, and the entry has its size set.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return all;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot, &mut entry);
            while more != 0 {
                let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                all.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
                more = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> User {
        User::App(name.into())
    }

    #[test]
    fn call_programs_and_browsers_count_and_other_programs_do_not() {
        assert_eq!(classify("Zoom.exe", &[]), Some(app("Zoom")));
        assert_eq!(classify("ms-teams.exe", &[]), Some(app("Teams")));
        assert_eq!(classify("msedge.exe", &[]), Some(User::Browser));
        assert_eq!(classify("firefox.exe", &[]), Some(User::Browser));
        for other in [
            "margin.exe",
            "voiceaccess.exe",
            "textinputhost.exe",
            "speechruntime.exe",
            "soundrec.exe",
            "voicerecorder.exe",
            "obs64.exe",
            "audacity.exe",
        ] {
            assert_eq!(classify(other, &[]), None, "{other}");
        }
    }

    #[test]
    fn a_file_name_in_the_config_counts_too() {
        let more = ["zoom.us".to_string(), "Huddle.exe".to_string()];
        assert_eq!(classify("huddle.exe", &more), Some(app("Huddle")));
        assert_eq!(classify("zoom.us", &more), None);
    }

    #[test]
    fn a_web_view_belongs_to_the_program_that_has_it() {
        let processes = HashMap::from([
            (10, (1, "ms-teams.exe".to_string())),
            (11, (10, "msedgewebview2.exe".to_string())),
            (12, (11, "msedgewebview2.exe".to_string())),
            (20, (99, "msedgewebview2.exe".to_string())),
        ]);
        assert_eq!(program(12, &processes), Some("ms-teams.exe"));
        assert_eq!(program(10, &processes), Some("ms-teams.exe"));
        assert_eq!(program(20, &processes), None, "no parent left");
        assert_eq!(program(30, &processes), None);
    }
}
