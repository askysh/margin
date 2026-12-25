//! macOS: which programs use a microphone now (DECISIONS.md D119).
//!
//! Core Audio has one process object for each program that talks to it (macOS 14.2 and
//! later, and Margin needs 14.4). The object says the process, its bundle id and whether it
//! runs input. Reading these is no capture: macOS asks for no permission and shows no
//! prompt. Margin opens no stream, so it gets no sound.
//!
//! A browser or a call program often records in a helper process. Its id then starts with
//! the id of the program (`com.google.Chrome.helper`), or the name needs a second step: the
//! process that macOS holds responsible for the helper. Safari records in
//! `com.apple.WebKit.GPU`, which also serves each other app with a web view.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))] // The rules are tested on every system.

use crate::calldetect::User;

/// The call programs that Margin knows, by bundle id, with the name that it says. An id
/// also covers each id below it, such as `com.tinyspeck.slackmacgap.helper`.
const CALL_APPS: &[(&str, &str)] = &[
    ("us.zoom.xos", "Zoom"),
    ("com.microsoft.teams2", "Teams"),
    ("com.microsoft.teams", "Teams"),
    ("com.apple.FaceTime", "FaceTime"),
    // FaceTime records in this service of macOS.
    ("com.apple.avconferenced", "FaceTime"),
    ("Cisco-Systems.Spark", "Webex"),
    ("com.webex.meetingmanager", "Webex"),
    ("com.cisco.webexmeetingsapp", "Webex"),
    ("com.tinyspeck.slackmacgap", "Slack"),
    ("com.hnc.Discord", "Discord"),
    ("com.hnc.DiscordCanary", "Discord"),
    ("com.hnc.DiscordPTB", "Discord"),
    ("net.whatsapp.WhatsApp", "WhatsApp"),
    ("desktop.WhatsApp", "WhatsApp"),
    ("org.whispersystems.signal-desktop", "Signal"),
    ("ru.keepcoder.Telegram", "Telegram"),
    ("com.tdesktop.Telegram", "Telegram"),
    ("com.skype.skype", "Skype"),
    ("com.microsoft.SkypeForBusiness", "Skype for Business"),
    ("com.ringcentral.glip", "RingCentral"),
    ("com.logmein.GoToMeeting", "GoTo Meeting"),
    ("com.logmein.goto", "GoTo Meeting"),
];

/// Browsers. Their calls and their other pages look the same from here.
const BROWSERS: &[&str] = &[
    "com.apple.Safari",
    "com.apple.SafariTechnologyPreview",
    "com.google.Chrome",
    "com.microsoft.edgemac",
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
    "com.brave.Browser",
    "company.thebrowser.Browser", // Arc
    "company.thebrowser.dia",
    "com.operasoftware.Opera",
    "com.operasoftware.OperaGX",
    "com.vivaldi.Vivaldi",
    "org.chromium.Chromium",
    "io.gitlab.librewolf-community",
    "app.zen-browser.zen",
    "net.waterfox.waterfox",
    "com.kagi.kagimacOS", // Orion
    "ai.perplexity.comet",
    "com.openai.atlas",
];

/// The process in which each WebKit page records, also a page of Safari.
const WEB_KIT: &str = "com.apple.WebKit.GPU";
const MARGIN: &str = "com.akashmishra.margin";

/// A process, as the system names it.
#[derive(Debug, Clone, Default)]
struct Program {
    pid: i32,
    bundle: String,
    path: String,
}

/// A process with an open microphone.
#[derive(Debug, Clone, Default)]
struct Process {
    program: Program,
    /// The process that macOS holds responsible for it, when that is another one.
    owner: Option<Program>,
}

/// The programs that Margin asks about, each one time. `me` is Margin's own process: its
/// capture is an open microphone too, and a recording must not keep itself alive. `more` is
/// core's `call_detection.apps`.
fn users(processes: &[Process], me: i32, more: &[String]) -> Vec<User> {
    let own = |program: &Program| program.pid == me || under(&program.bundle, MARGIN);
    let mut users = Vec::new();
    for Process { program, owner } in processes {
        if own(program) || owner.as_ref().is_some_and(own) {
            continue;
        }
        let user = known(program, more)
            .or_else(|| known(owner.as_ref()?, more))
            .or_else(|| (under(&program.bundle, WEB_KIT) && owner.is_none()).then_some(User::Browser));
        if let Some(user) = user.filter(|user| !users.contains(user)) {
            users.push(user);
        }
    }
    users
}

/// What this program is to Margin. Everything else (dictation, Siri, Voice Memos, other
/// recorders) is left out, unless core's config lists it.
fn known(program: &Program, more: &[String]) -> Option<User> {
    let bundle = program.bundle.as_str();
    if let Some((_, name)) = CALL_APPS.iter().find(|(id, _)| under(bundle, id)) {
        return Some(User::App((*name).into()));
    }
    if BROWSERS.iter().any(|id| under(bundle, id)) {
        return Some(User::Browser);
    }
    // An entry of core's config: the bundle id, the name of the app, or the file name of
    // the program (core's own check compares process names).
    let path = std::path::Path::new(&program.path);
    let app = path.iter().filter_map(|part| part.to_str()?.strip_suffix(".app")).next();
    let file = path.file_name().and_then(|name| name.to_str());
    let listed = more.iter().filter(|entry| !entry.is_empty()).find(|entry| {
        [Some(bundle), app, file].iter().flatten().any(|name| name.eq_ignore_ascii_case(entry))
    })?;
    Some(User::App(listed.clone()))
}

/// Whether `bundle` is `id`, or an id below it.
fn under(bundle: &str, id: &str) -> bool {
    bundle.get(..id.len()).is_some_and(|start| start.eq_ignore_ascii_case(id))
        && matches!(bundle.as_bytes().get(id.len()), None | Some(b'.'))
}

/// A line of `MARGIN_SIMULATE_CALLS` is a bundle id, or the path of a program.
pub fn simulated(line: &str, more: &[String]) -> Option<User> {
    let mut program = Program::default();
    if line.contains('/') {
        program.path = line.into();
    } else {
        program.bundle = line.into();
    }
    known(&program, more)
}

#[cfg(target_os = "macos")]
pub use core_audio::{every_process, look, Reader};

#[cfg(target_os = "macos")]
mod core_audio {
    use super::*;
    use crate::calldetect::Look;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::NSString;
    use std::ffi::c_void;
    use std::sync::OnceLock;

    /// `AudioObjectPropertyAddress` of CoreAudio/AudioHardware.h.
    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyDataSize(object: u32, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32) -> i32;
        fn AudioObjectGetPropertyData(object: u32, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32, data: *mut c_void) -> i32;
    }

    const fn code(name: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*name)
    }

    /// `kAudioObjectSystemObject`.
    const SYSTEM: u32 = 1;
    /// `kAudioHardwarePropertyProcessObjectList`.
    const PROCESSES: u32 = code(b"prs#");
    /// `kAudioProcessPropertyPID`.
    const PID: u32 = code(b"ppid");
    /// `kAudioProcessPropertyBundleID`.
    const BUNDLE_ID: u32 = code(b"pbid");
    /// `kAudioProcessPropertyIsRunningInput`.
    const RUNNING_INPUT: u32 = code(b"piri");

    fn address(selector: u32) -> Address {
        // `kAudioObjectPropertyScopeGlobal` and the main element.
        Address { selector, scope: code(b"glob"), element: 0 }
    }

    /// One value of an object. `None` when the object is gone.
    ///
    /// # Safety
    /// `T` must be the type of the property, and all bit patterns of it must be valid.
    unsafe fn value<T: Default>(object: u32, selector: u32) -> Option<T> {
        let mut value = T::default();
        let mut size = std::mem::size_of::<T>() as u32;
        let status = AudioObjectGetPropertyData(object, &address(selector), 0, std::ptr::null(), &mut size, (&mut value as *mut T).cast());
        (status == 0).then_some(value)
    }

    /// The process object of each program that talks to Core Audio now.
    fn objects() -> Result<Vec<u32>, String> {
        let address = address(PROCESSES);
        let mut size = 0u32;
        // SAFETY: the address lives through both calls, and the list has `size` bytes.
        unsafe {
            let status = AudioObjectGetPropertyDataSize(SYSTEM, &address, 0, std::ptr::null(), &mut size);
            if status != 0 {
                return Err(format!("Core Audio gave no size of the process list ({status})"));
            }
            let mut objects = vec![0u32; size as usize / std::mem::size_of::<u32>()];
            let status = AudioObjectGetPropertyData(SYSTEM, &address, 0, std::ptr::null(), &mut size, objects.as_mut_ptr().cast());
            if status != 0 {
                return Err(format!("Core Audio gave no process list ({status})"));
            }
            objects.truncate(size as usize / std::mem::size_of::<u32>());
            Ok(objects)
        }
    }

    fn running_input(object: u32) -> bool {
        // SAFETY: the property is a UInt32.
        unsafe { value::<u32>(object, RUNNING_INPUT) }.is_some_and(|running| running != 0)
    }

    fn bundle_id(object: u32) -> String {
        // SAFETY: the property is a CFString that the caller releases. CFString and NSString
        // are one type, and `from_raw` takes that one reference.
        unsafe {
            let pointer = value::<usize>(object, BUNDLE_ID).unwrap_or(0) as *mut NSString;
            Retained::from_raw(pointer).map(|id| id.to_string()).unwrap_or_default()
        }
    }

    fn path(pid: i32) -> String {
        let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the buffer has the size that is given.
        let len = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
        buffer.truncate(len.max(0) as usize);
        String::from_utf8_lossy(&buffer).into_owned()
    }

    /// The process that macOS holds responsible for `pid`, such as Safari for one of its
    /// WebKit processes. macOS has no public call for it, so Margin looks the function up
    /// and does without it when it is not there.
    fn responsible(pid: i32) -> Option<i32> {
        type Responsible = unsafe extern "C" fn(i32) -> i32;
        static FUNCTION: OnceLock<Option<Responsible>> = OnceLock::new();
        let function = *FUNCTION.get_or_init(|| {
            // SAFETY: the name ends in a zero byte, and the function has this signature.
            unsafe {
                let symbol = libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr());
                (!symbol.is_null()).then(|| std::mem::transmute::<*mut c_void, Responsible>(symbol))
            }
        });
        // SAFETY: the function takes any process id.
        let owner = unsafe { function?(pid) };
        (owner > 0 && owner != pid).then_some(owner)
    }

    /// The process of this object, with what says which program it is.
    fn process(object: u32) -> Option<Process> {
        // SAFETY: the property is a pid_t.
        let pid = unsafe { value::<i32>(object, PID) }?;
        let owner = responsible(pid).map(|owner| {
            let bundle = NSRunningApplication::runningApplicationWithProcessIdentifier(owner)
                .and_then(|app| app.bundleIdentifier())
                .map(|id| id.to_string())
                .unwrap_or_default();
            Program { pid: owner, bundle, path: path(owner) }
        });
        Some(Process { program: Program { pid, bundle: bundle_id(object), path: path(pid) }, owner })
    }

    /// Nothing to keep between looks.
    #[derive(Default)]
    pub struct Reader;

    /// One look at the process objects of Core Audio. It reads names only for a process
    /// with an open microphone.
    pub fn look(more: &[String], _: &mut Reader) -> Result<Look, String> {
        autoreleasepool(|_| {
            let objects = objects()?;
            let open: Vec<Process> = objects.iter().copied().filter(|o| running_input(*o)).filter_map(process).collect();
            Ok(Look { read: objects.len(), users: users(&open, std::process::id() as i32, more) })
        })
    }

    /// Each process object, for the developer CLI: what a call on this Mac looks like.
    pub fn every_process() -> Result<Vec<serde_json::Value>, String> {
        autoreleasepool(|_| {
            Ok(objects()?
                .into_iter()
                .filter_map(|object| {
                    let Process { program, owner } = process(object)?;
                    Some(serde_json::json!({
                        "pid": program.pid,
                        "bundle": program.bundle,
                        "path": program.path,
                        "owner": owner.map(|owner| if owner.bundle.is_empty() { owner.path } else { owner.bundle }),
                        "input": running_input(object),
                    }))
                })
                .collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: i32 = 100;

    fn program(pid: i32, bundle: &str, path: &str) -> Program {
        Program { pid, bundle: bundle.into(), path: path.into() }
    }

    fn process(bundle: &str) -> Process {
        Process { program: program(200, bundle, ""), owner: None }
    }

    fn helper(bundle: &str, owner: &str) -> Process {
        Process { program: program(201, bundle, ""), owner: Some(program(200, owner, "")) }
    }

    fn found(processes: &[Process]) -> Vec<User> {
        users(processes, ME, &[])
    }

    fn app(name: &str) -> Vec<User> {
        vec![User::App(name.into())]
    }

    #[test]
    fn call_programs_and_browsers_are_known_by_their_ids_also_in_their_helpers() {
        assert_eq!(found(&[process("us.zoom.xos")]), app("Zoom"));
        assert_eq!(found(&[process("com.microsoft.teams2.modulehost")]), app("Teams"));
        assert_eq!(found(&[process("com.tinyspeck.slackmacgap.helper")]), app("Slack"));
        assert_eq!(found(&[process("net.whatsapp.WhatsApp")]), app("WhatsApp"));
        assert_eq!(found(&[process("com.apple.FaceTime")]), app("FaceTime"));
        assert_eq!(found(&[process("com.apple.avconferenced")]), app("FaceTime"));
        for browser in ["com.google.Chrome", "com.google.Chrome.helper", "com.apple.Safari", "org.mozilla.firefox", "com.microsoft.edgemac"] {
            assert_eq!(found(&[process(browser)]), vec![User::Browser], "{browser}");
        }
    }

    #[test]
    fn a_helper_with_an_id_of_its_own_belongs_to_the_responsible_program() {
        assert_eq!(found(&[helper("com.apple.WebKit.GPU", "com.apple.Safari")]), vec![User::Browser]);
        assert_eq!(found(&[helper("", "us.zoom.xos")]), app("Zoom"));
        assert_eq!(found(&[helper("org.mozilla.plugincontainer", "org.mozilla.firefox")]), vec![User::Browser]);
        // A web view of some other app is not Safari.
        assert_eq!(found(&[helper("com.apple.WebKit.GPU", "com.example.notes")]), vec![]);
        // With no responsible program, it is most likely Safari.
        assert_eq!(found(&[process("com.apple.WebKit.GPU")]), vec![User::Browser]);
    }

    #[test]
    fn dictation_siri_and_recorder_programs_do_not_count() {
        for other in [
            "com.apple.VoiceMemos",
            "com.apple.corespeechd",
            "com.apple.SiriNCService",
            "com.apple.assistantd",
            "com.apple.inputmethod.ironwood",
            "com.apple.QuickTimePlayerX",
            "com.obsproject.obs-studio",
            "org.audacityteam.audacity",
            "com.useminutes.desktop",
            "com.superduper.superwhisper",
            "com.google.ChromeRemoteDesktopHost",
            "",
        ] {
            assert_eq!(found(&[process(other)]), vec![], "{other}");
        }
    }

    #[test]
    fn margin_never_counts() {
        // Its own capture, also when the person lists Margin as a call app.
        let own = Process { program: program(ME, "com.akashmishra.margin", ""), owner: None };
        let web_view = Process { program: program(201, "com.apple.WebKit.GPU", ""), owner: Some(program(ME, "com.akashmishra.margin", "")) };
        // A second copy of Margin, and a developer build.
        let other = process("com.akashmishra.margin");
        let bare = Process { program: program(202, "", "/tmp/target/debug/margin"), owner: None };
        let more = ["com.akashmishra.margin".to_string(), "margin".to_string()];
        assert_eq!(users(&[own, web_view, other], ME, &more), vec![]);
        assert_eq!(users(&[bare], 202, &more), vec![]);
    }

    #[test]
    fn a_program_in_core_s_config_counts_by_its_id_its_app_name_or_its_file_name() {
        let huddle = Process {
            program: program(200, "com.example.huddle", "/Applications/Huddle.app/Contents/MacOS/huddled"),
            owner: None,
        };
        for entry in ["com.example.huddle", "Huddle", "huddled"] {
            assert_eq!(users(std::slice::from_ref(&huddle), ME, &[entry.to_string()]), app(entry), "{entry}");
        }
        assert_eq!(users(std::slice::from_ref(&huddle), ME, &[String::new()]), vec![]);
        // Core's own default entries keep the names that Margin says.
        let zoom = Process { program: program(200, "us.zoom.xos", "/Applications/zoom.us.app/Contents/MacOS/zoom.us"), owner: None };
        assert_eq!(users(&[zoom], ME, &["zoom.us".to_string()]), app("Zoom"));
    }

    #[test]
    fn each_program_counts_one_time() {
        let chrome = [process("com.google.Chrome.helper"), process("com.google.Chrome"), process("us.zoom.xos")];
        assert_eq!(found(&chrome), vec![User::Browser, User::App("Zoom".into())]);
    }
}
