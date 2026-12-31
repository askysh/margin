//! The Windows API calls that Margin makes, in one place (DECISIONS.md D61).
//!
//! The macOS build does the same work with process groups, `open`, TCC and thread QoS.
//! Windows has other tools for each one:
//!
//! - A Job Object holds a child process and every process that the child starts. Margin
//!   stops Ask with it. A plain "kill the child" leaves `node` running when `claude` is a
//!   `claude.cmd` shim.
//! - The shell opens a URL (`ShellExecuteW`), and Explorer shows a file.
//! - The registry holds the microphone privacy switches.
//! - Open at login is a value in the `Run` key, or the startup task of the Store package.
//! - The account's display name comes from `GetUserNameExW`.
//! - WebView2 has its own settings for the browser keys and the context menu.
//! - The Vulkan loader reads a variable that hides the graphics drivers from Whisper.
//! - OneDrive names its folders in three variables and in the registry.
//!
//! Each function fails soft: a call that Windows refuses gives `None`, `false` or an
//! `io::Error`, never a panic.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::io::{PipeReader, PipeWriter};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use crate::extras::LoginItem;
use windows_sys::Win32::Foundation::{CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_ANY, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetCurrentThread, GetExitCodeProcess, InitializeProcThreadAttributeList, SetThreadPriority,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY_BELOW_NORMAL,
};

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------- child processes

/// A Job Object. Every process in it stops when Margin calls `terminate`, and also when
/// Margin itself goes away (`KILL_ON_JOB_CLOSE`).
pub struct Job(HANDLE);

// SAFETY: a job handle is a kernel object. Windows lets any thread use it.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    fn new() -> std::io::Result<Job> {
        // SAFETY: null arguments ask for a new job with no name and default security.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let job = Job(handle);
        job.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
        Ok(job)
    }

    fn limit(&self, flags: JOB_OBJECT_LIMIT) -> std::io::Result<()> {
        // SAFETY: the struct is plain data, and zero is a valid value for each field.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = flags;
        // SAFETY: `info` lives for the call, and the size is the size of its type.
        let ok = unsafe {
            SetInformationJobObject(self.0, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of_val(&info) as u32)
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// The processes in the job go on when it closes.
    fn let_go(&self) -> std::io::Result<()> {
        self.limit(0)
    }

    /// Stop every process in the job, now. Windows has no SIGTERM for a process tree.
    pub fn terminate(&self) {
        // SAFETY: the handle is a live job for as long as `self` is.
        unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateJobObjectW and is closed only here.
        unsafe { CloseHandle(self.0) };
    }
}

/// A program of Margin that runs in a job, and the ends of its pipes.
///
/// The pipes are not the ones of `std::process::Child`: the standard library wants its own
/// kind there, and these are plain ones.
pub struct Helper {
    process: OwnedHandle,
    pub stdin: Option<PipeWriter>,
    pub stdout: Option<PipeReader>,
    pub stderr: Option<PipeReader>,
}

impl Helper {
    /// Wait for the end, and give the exit code.
    pub fn wait(&mut self) -> std::io::Result<u32> {
        let mut code = 0;
        // SAFETY: the handle is a live process for as long as `self` is.
        unsafe {
            if WaitForSingleObject(self.process.as_raw_handle(), INFINITE) != WAIT_OBJECT_0 || GetExitCodeProcess(self.process.as_raw_handle(), &mut code) == 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(code)
    }
}

/// Start `command` inside a new Job Object, with no console window (D136). With `errors`, the
/// caller reads what the program writes to stderr.
///
/// The process is in the job from its first moment. Before, it started asleep, and Margin put
/// it in the job and woke it. A Margin that was killed in between left a process that never
/// woke up, and that held `margin.exe` until the next start of Windows.
pub fn start_in_job(command: &Command, errors: bool) -> std::io::Result<(Helper, Arc<Job>)> {
    let (their_in, our_in) = std::io::pipe()?;
    let (our_out, their_out) = std::io::pipe()?;
    let (our_err, their_err) = if errors { std::io::pipe().map(|(r, w)| (Some(r), OwnedHandle::from(w)))? } else { (None, nothing()?) };
    let (process, job) = born_in_job(command, [their_in.into(), their_out.into(), their_err], 0)?;
    Ok((Helper { process, stdin: Some(our_in), stdout: Some(our_out), stderr: our_err }, Arc::new(job)))
}

/// Start the processing worker. It outlives Margin, and it takes no Ctrl-C meant for Margin:
/// the same purpose as a new process group on macOS. What it prints goes to `log`.
///
/// Windows makes each process asleep and wakes it a moment later, also in a plain start. So
/// the worker is born in a job too. A Margin that is killed in this moment takes it along, and
/// the next Margin starts another one. Then the job lets it go.
pub fn start_worker(command: &Command, log: Option<std::fs::File>) -> std::io::Result<()> {
    let (out, err) = match log {
        Some(log) => (log.try_clone()?.into(), log.into()),
        None => (nothing()?, nothing()?),
    };
    let (_process, job) = born_in_job(command, [nothing()?, out, err], CREATE_NEW_PROCESS_GROUP)?;
    job.let_go()
}

/// The job of `take_children_along`. This process is in it, so it closes only with the process.
static OWN: Mutex<Option<Job>> = Mutex::new(None);

/// Every process that this one starts from now on ends with it, however it ends. For the
/// worker and the relay, which start `claude` through core or on their own.
pub fn take_children_along() -> std::io::Result<()> {
    let mut own = OWN.lock().unwrap_or_else(|e| e.into_inner());
    let job = own.insert(Job::new()?);
    // SAFETY: the job is live, and GetCurrentProcess gives a handle that is always valid.
    if unsafe { AssignProcessToJobObject(job.0, GetCurrentProcess()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// What still runs goes on after this process.
pub fn let_children_go() -> std::io::Result<()> {
    OWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(Ok(()), Job::let_go)
}

fn nothing() -> std::io::Result<OwnedHandle> {
    Ok(std::fs::OpenOptions::new().read(true).write(true).open("NUL")?.into())
}

/// One start at a time. For a moment the ends of the pipes are open to every new process, and
/// a program that got one would keep the pipe open for as long as it runs.
static STARTS: Mutex<()> = Mutex::new(());

/// Start a program with a console, such as `claude --help`: no console window opens.
pub fn start_quietly(command: &mut Command) -> std::io::Result<Child> {
    command.creation_flags(CREATE_NO_WINDOW);
    start(command)
}

/// Every plain start of the app comes through here (`STARTS`).
pub fn start(command: &mut Command) -> std::io::Result<Child> {
    let _one = STARTS.lock().unwrap_or_else(|e| e.into_inner());
    command.spawn()
}

/// `CreateProcessW` with the job in the attributes. When Windows refuses the job, nothing
/// starts: the wall between two accounts needs a run that Margin can stop (D107).
///
/// The program is a full path to an `.exe`, in practice always `margin.exe` itself. The rules
/// for a `.cmd` file are not here, and the standard library has them (`claude_job::hold`).
/// Of `command`, this uses the program, the arguments, the directory and the changes to the
/// environment.
fn born_in_job(command: &Command, streams: [OwnedHandle; 3], flags: PROCESS_CREATION_FLAGS) -> std::io::Result<(OwnedHandle, Job)> {
    let program = std::path::Path::new(command.get_program());
    if !program.is_absolute() || !program.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "only a full path to an .exe can start in a job"));
    }
    let job = Job::new()?;
    let mut line = command_line(command)?;
    let environment = environment(command)?;
    let (name, dir) = (whole(program.as_os_str())?, command.get_current_dir().map(|d| whole(d.as_os_str())).transpose()?);
    let _one = STARTS.lock().unwrap_or_else(|e| e.into_inner());
    let streams = streams.into_iter().map(for_the_child).collect::<std::io::Result<Vec<_>>>()?;
    let handles: Vec<HANDLE> = streams.iter().map(|s| s.as_raw_handle()).collect();
    let jobs = [job.0];
    let mut attributes = Attributes::new(2)?;
    // SAFETY: `jobs` and `handles` live until after CreateProcessW, and the sizes are theirs.
    unsafe {
        attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
    }
    // SAFETY: both structs are plain data, and zero is a valid value for each field. Each
    // string ends with a zero and lives for the call. The two handles are new and owned here.
    unsafe {
        let mut startup: STARTUPINFOEXW = std::mem::zeroed();
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        (startup.StartupInfo.hStdInput, startup.StartupInfo.hStdOutput, startup.StartupInfo.hStdError) = (handles[0], handles[1], handles[2]);
        startup.lpAttributeList = attributes.list();
        let mut made: PROCESS_INFORMATION = std::mem::zeroed();
        let flags = flags | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
        let dir = dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr());
        if CreateProcessW(name.as_ptr(), line.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 1, flags, environment.as_ptr().cast(), dir, &startup.StartupInfo, &mut made) == 0 {
            return Err(refused("start it"));
        }
        CloseHandle(made.hThread);
        Ok((OwnedHandle::from_raw_handle(made.hProcess), job))
    }
}

/// What the person reads after "Couldn't start the summary: ".
fn refused(what: &str) -> std::io::Error {
    let error = std::io::Error::last_os_error();
    std::io::Error::new(error.kind(), format!("Windows did not {what} under the control of {}, so nothing runs. {error}", crate::appname::APP_NAME))
}

/// A copy that a child process can have. The first one closes here.
fn for_the_child(handle: OwnedHandle) -> std::io::Result<OwnedHandle> {
    let mut copy: HANDLE = std::ptr::null_mut();
    // SAFETY: `handle` is live, and the copy is new and owned by the result.
    unsafe {
        if DuplicateHandle(GetCurrentProcess(), handle.as_raw_handle(), GetCurrentProcess(), &mut copy, 0, 1, DUPLICATE_SAME_ACCESS) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(OwnedHandle::from_raw_handle(copy))
    }
}

/// The list of attributes of a new process.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> std::io::Result<Attributes> {
        let mut size = 0;
        // SAFETY: the first call only gives the size. The second one gets a buffer of that size.
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size);
            let mut room = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
            if size == 0 || InitializeProcThreadAttributeList(room.as_mut_ptr().cast(), count, 0, &mut size) == 0 {
                return Err(refused("prepare the start"));
            }
            Ok(Attributes(room))
        }
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    /// # Safety
    /// `value` must live until the list is gone.
    unsafe fn set(&mut self, attribute: u32, value: &[HANDLE]) -> std::io::Result<()> {
        if UpdateProcThreadAttribute(self.list(), 0, attribute as usize, value.as_ptr().cast(), std::mem::size_of_val(value), std::ptr::null_mut(), std::ptr::null()) == 0 {
            return Err(refused("put it"));
        }
        Ok(())
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was made in `new` and goes away only here.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// With the zero at the end. A zero inside would cut the text, so it is an error.
fn whole(text: &OsStr) -> std::io::Result<Vec<u16>> {
    let wide = wide(text);
    if wide[..wide.len() - 1].contains(&0) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "a zero in the text"));
    }
    Ok(wide)
}

/// The program and the arguments in one line, as an `.exe` takes it apart again
/// (`CommandLineToArgvW`).
fn command_line(command: &Command) -> std::io::Result<Vec<u16>> {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let mut line = vec![QUOTE];
    line.extend(whole(command.get_program())?.iter().take_while(|c| **c != 0));
    line.push(QUOTE);
    for arg in command.get_args() {
        let arg = whole(arg)?;
        let arg = &arg[..arg.len() - 1];
        line.push(b' ' as u16);
        // `cmd.exe` knows its `/c` only without quotes.
        let quoted = arg.is_empty() || arg.iter().any(|c| [b' ' as u16, b'\t' as u16, b'\n' as u16, 0x0b, QUOTE].contains(c));
        if quoted {
            line.push(QUOTE);
        }
        let mut backslashes = 0;
        for &c in arg {
            // Before a quote, each backslash counts double, and one more keeps the quote.
            if c == QUOTE {
                line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
            }
            backslashes = if c == BACKSLASH { backslashes + 1 } else { 0 };
            line.push(c);
        }
        if quoted {
            line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
            line.push(QUOTE);
        }
    }
    line.push(0);
    Ok(line)
}

/// The environment of this process with the changes of `command`. Windows sees no difference
/// between `Path` and `PATH`.
fn environment(command: &Command) -> std::io::Result<Vec<u16>> {
    let mut all: std::collections::BTreeMap<_, _> = std::env::vars_os().map(|(name, value)| (name.to_ascii_uppercase(), (name, value))).collect();
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => all.insert(name.to_ascii_uppercase(), (name.to_owned(), value.to_owned())),
            None => all.remove(&name.to_ascii_uppercase()),
        };
    }
    let mut block = Vec::new();
    for (name, value) in all.values() {
        block.extend(whole(name)?.iter().take_while(|c| **c != 0));
        block.push(b'=' as u16);
        block.extend(whole(value)?);
    }
    // An empty block has two zeros.
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// Below-normal priority for the calling thread. Windows does not pass a thread's priority
/// to the threads it starts, so Whisper's own worker threads keep the normal priority.
pub fn lower_thread_priority() -> bool {
    // SAFETY: GetCurrentThread gives a pseudo-handle that is always valid.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) != 0 }
}

/// The lowest priority for the calling thread, for its reads from the disk too.
pub fn background_thread() -> bool {
    // SAFETY: GetCurrentThread gives a pseudo-handle that is always valid.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) != 0 }
}

// ---------------------------------------------------------------- the shell

/// Open a URL or a file with the program that Windows has for it. No shell reads the text,
/// so the characters in it have no special meaning.
pub fn shell_open(target: &str) -> std::io::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let (verb, target) = (wide("open"), wide(target));
    // SAFETY: both strings end with a zero and live for the call. The other pointers are
    // null, which ShellExecuteW allows.
    let result = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    // ShellExecuteW gives a value above 32 when it worked.
    if result as usize > 32 {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("Windows could not open it (code {})", result as usize)))
    }
}

/// Show a file in Explorer, selected.
pub fn reveal(path: &std::path::Path) {
    // Explorer gives exit code 1 also when it worked, so the result says nothing.
    let _ = start(Command::new("explorer.exe").raw_arg(select(path)));
}

/// Explorer needs the comma form with no space, and quotes around the path alone. `arg` puts
/// them around the whole argument when the path has a space, and Explorer then opens Documents.
/// A path on Windows never holds a quote.
fn select(path: &std::path::Path) -> std::ffi::OsString {
    let mut arg = std::ffi::OsString::from("/select,\"");
    arg.push(path);
    arg.push("\"");
    arg
}

// ---------------------------------------------------------------- the graphics card

/// Make Whisper use the CPU in this process and in the processes it starts.
///
/// The Store build runs Whisper on the graphics card through Vulkan (D63). minutes-core
/// has no setting to turn that off (UPSTREAM-PATCHES.md #23). The Vulkan loader has one:
/// with this variable it hides every driver, whisper.cpp finds no device, and it uses the
/// CPU. Nothing else in Margin uses Vulkan. Call it before any other thread starts.
pub fn whisper_on_cpu() {
    std::env::set_var("VK_LOADER_DRIVERS_DISABLE", "*");
}

// ---------------------------------------------------------------- the webview

/// The context menu items that a desktop app keeps: the ones that edit text. WebView2
/// gives each item a name that does not change with the language of Windows.
const KEPT_MENU_ITEMS: [&str; 8] = ["undo", "redo", "cut", "copy", "paste", "pasteAndMatchStyle", "selectAll", "emoji"];

/// Make the page behave as an app window, not as a browser tab.
///
/// WebView2 is a browser. Ctrl+R and F5 load the page again, which loses what the window
/// shows. Ctrl+P prints, F12 opens the developer tools, and the context menu has Back,
/// Refresh, Save as and Print. Tauri turns none of this off. Two settings do:
///
/// - No browser keys. The keys that edit text stay: copy, cut, paste, select all, undo.
///   The page still gets each key press, so Margin's own Ctrl+F and Ctrl+Shift+R work.
/// - The context menu keeps the items that edit text. Where none is left, for example on
///   a button, no menu opens.
pub fn tame_webview(window: &tauri::WebviewWindow) {
    use webview2_com::ContextMenuRequestedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Settings3, ICoreWebView2_11};
    use windows_core::Interface;
    let result = window.with_webview(|webview| {
        // SAFETY: Tauri runs this on the thread that owns the webview, and the COM objects
        // are live while `webview` is. Each call that fails leaves the default in place.
        unsafe {
            let Ok(core) = webview.controller().CoreWebView2() else {
                return;
            };
            if let Ok(settings) = core.Settings().and_then(|s| s.cast::<ICoreWebView2Settings3>()) {
                let _ = settings.SetAreBrowserAcceleratorKeysEnabled(false);
            }
            if let Ok(core) = core.cast::<ICoreWebView2_11>() {
                let handler = ContextMenuRequestedEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        trim_context_menu(&args)?;
                    }
                    Ok(())
                }));
                let mut token = 0;
                let _ = core.add_ContextMenuRequested(&handler, &mut token);
            }
        }
    });
    if let Err(error) = result {
        tracing::warn!(%error, "could not change the WebView2 settings");
    }
}

/// Which items of a context menu to remove. `items` has the name of each item, or `None`
/// for a separator. The result is in falling order, so that removing one item does not
/// move the ones still to remove. A separator goes when it is first, last or after
/// another separator.
fn menu_items_to_remove(items: &[Option<String>]) -> Vec<u32> {
    let kept: Vec<usize> =
        (0..items.len()).filter(|&i| items[i].as_deref().is_none_or(|name| KEPT_MENU_ITEMS.contains(&name))).collect();
    let mut keep = vec![false; items.len()];
    let mut last_was_item = false;
    for &i in &kept {
        let is_item = items[i].is_some();
        keep[i] = is_item || last_was_item;
        last_was_item = is_item;
    }
    // A separator can still be last.
    if let Some(&i) = kept.iter().rev().find(|&&i| keep[i]) {
        keep[i] = items[i].is_some();
    }
    (0..items.len()).rev().filter(|&i| !keep[i]).map(|i| i as u32).collect()
}

/// SAFETY: call it from the handler of the context menu event, with its arguments.
unsafe fn trim_context_menu(
    args: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2ContextMenuRequestedEventArgs,
) -> windows_core::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR;
    let menu = args.MenuItems()?;
    let mut count = 0;
    menu.Count(&mut count)?;
    let mut items = Vec::with_capacity(count as usize);
    for index in 0..count {
        let item = menu.GetValueAtIndex(index)?;
        let mut kind = Default::default();
        item.Kind(&mut kind)?;
        let mut name = windows_core::PWSTR::null();
        item.Name(&mut name)?;
        let name = webview2_com::take_pwstr(name);
        items.push((kind != COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR).then_some(name));
    }
    let remove = menu_items_to_remove(&items);
    tracing::debug!(?items, ?remove, "context menu");
    if remove.len() == items.len() {
        // Nothing is left. "Handled" tells WebView2 to show no menu.
        return args.SetHandled(true);
    }
    for index in remove {
        menu.RemoveValueAtIndex(index)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- locked files

/// `count` bytes of `file` from `offset`, through a mapped view (growing.rs). They must be
/// inside the file, and nobody may make the file shorter meanwhile.
pub fn read_mapped(file: &std::fs::File, offset: u64, count: usize) -> std::io::Result<Vec<u8>> {
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, PAGE_READONLY};
    /// A view starts on a multiple of this (the allocation granularity of Windows).
    const UNIT: u64 = 64 * 1024;
    let start = offset / UNIT * UNIT;
    let skip = (offset - start) as usize;
    // SAFETY: the handles and the view are checked, and released once. The view holds
    // `skip + count` bytes, and the copy ends before it is released.
    unsafe {
        let mapping = CreateFileMappingW(file.as_raw_handle() as HANDLE, std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null());
        if mapping.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let view = MapViewOfFile(mapping, FILE_MAP_READ, (start >> 32) as u32, start as u32, skip + count);
        let result = if view.Value.is_null() {
            Err(std::io::Error::last_os_error())
        } else {
            let bytes = std::slice::from_raw_parts((view.Value as *const u8).add(skip), count).to_vec();
            UnmapViewOfFile(view);
            Ok(bytes)
        };
        CloseHandle(mapping);
        result
    }
}

// ---------------------------------------------------------------- the computer

/// What a problem report says about the PC (report.rs). `None` where Windows does not say.
pub struct Computer {
    pub windows: Option<String>,
    pub processor: Option<String>,
    pub memory: Option<u64>,
    /// The name of each graphics card, once.
    pub graphics: Vec<String>,
}

pub fn about_computer() -> Computer {
    const WINDOWS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    const PROCESSOR: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    let version = |value: &str| reg_string(HKEY_LOCAL_MACHINE, WINDOWS, value);
    // `ProductName` says "Windows 10" on Windows 11 too. The build number tells them apart.
    let build = version("CurrentBuildNumber");
    let name = if build.as_deref().and_then(|b| b.parse::<u32>().ok()).is_some_and(|b| b >= 22_000) { "11" } else { "10" };
    Computer {
        windows: build.map(|build| format!("{name} {} (build {build})", version("DisplayVersion").unwrap_or_default())),
        processor: reg_string(HKEY_LOCAL_MACHINE, PROCESSOR, "ProcessorNameString").map(|n| n.trim().to_string()),
        memory: memory_bytes(),
        graphics: graphics_cards(),
    }
}

fn memory_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: the struct is plain numbers, and `dwLength` is its size, as the function requires.
    unsafe {
        let mut status: MEMORYSTATUSEX = std::mem::zeroed();
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut status) != 0).then_some(status.ullTotalPhys)
    }
}

fn graphics_cards() -> Vec<String> {
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};
    let mut names: Vec<String> = Vec::new();
    // Windows lists each output of a card, and 64 is more than any PC has.
    for index in 0..64 {
        // SAFETY: the struct is plain data, `cb` is its size, and a null name asks for the cards.
        let device = unsafe {
            let mut device: DISPLAY_DEVICEW = std::mem::zeroed();
            device.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            if EnumDisplayDevicesW(std::ptr::null(), index, &mut device, 0) == 0 {
                break;
            }
            device
        };
        let end = device.DeviceString.iter().position(|&c| c == 0).unwrap_or(device.DeviceString.len());
        let name = String::from_utf16_lossy(&device.DeviceString[..end]);
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

// ---------------------------------------------------------------- the registry

fn reg_string(root: HKEY, key: &str, value: &str) -> Option<String> {
    let (key, value) = (wide(key), wide(value));
    let mut buf = [0u16; 512];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the strings end with a zero, and `bytes` is the size of `buf` in bytes.
    let rc = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut bytes) };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn reg_has(root: HKEY, key: &str, value: &str) -> bool {
    let (key, value) = (wide(key), wide(value));
    // SAFETY: the strings end with a zero. With no buffer, only the answer comes back.
    let rc = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), RRF_RT_ANY, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
    rc == ERROR_SUCCESS
}

/// The first byte of a binary value.
fn reg_first_byte(root: HKEY, key: &str, value: &str) -> Option<u8> {
    let (key, value) = (wide(key), wide(value));
    let mut buf = [0u8; 64];
    let mut bytes = buf.len() as u32;
    // SAFETY: the strings end with a zero, and `bytes` is the size of `buf`.
    let rc = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut bytes) };
    (rc == ERROR_SUCCESS && bytes > 0).then_some(buf[0])
}

/// Write a string value. Windows makes the key when it is not there.
fn reg_set_string(root: HKEY, key: &str, value: &str, data: &OsStr) -> std::io::Result<()> {
    let (key, value, data) = (wide(key), wide(value), wide(data));
    // SAFETY: the strings end with a zero, and the length is the size of `data` in bytes.
    let rc = unsafe { RegSetKeyValueW(root, key.as_ptr(), value.as_ptr(), REG_SZ, data.as_ptr() as *const _, (data.len() * 2) as u32) };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(rc as i32))
    }
}

/// Delete a value. A value that is not there is not an error.
fn reg_delete(root: HKEY, key: &str, value: &str) -> std::io::Result<()> {
    let (key, value) = (wide(key), wide(value));
    // SAFETY: the strings end with a zero and live for the call.
    let rc = unsafe { RegDeleteKeyValueW(root, key.as_ptr(), value.as_ptr()) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(rc as i32))
    }
}

/// The microphone switches in Settings, Privacy and security, Microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicConsent {
    Allowed,
    Denied,
    /// The Store package only: Windows has not asked the user yet.
    NotAsked,
    Unknown,
}

/// What Windows says about microphone access for this app. No prompt can appear.
///
/// The Store package has its own answer, and Windows gives it (`package_microphone`).
/// For other desktop programs, this reads the same registry values as the Settings page.
pub fn microphone_consent() -> MicConsent {
    if package_family_name().is_some() {
        return package_microphone(false);
    }
    const STORE: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
    let read = |root: HKEY, sub: Option<&str>| {
        let key = sub.map_or(STORE.to_string(), |s| format!(r"{STORE}\{s}"));
        reg_string(root, &key, "Value")
    };
    // Desktop programs share one switch.
    let app = read(HKEY_CURRENT_USER, Some("NonPackaged"));
    mic_consent_from(read(HKEY_LOCAL_MACHINE, None).as_deref(), read(HKEY_CURRENT_USER, None).as_deref(), app.as_deref())
}

/// Ask Windows for the microphone, with its prompt when the user has not answered yet.
///
/// Only the Store package gets a prompt. Until the user says yes, Windows shows the
/// package no microphone at all, so Margin must ask before it looks for one. Other
/// desktop programs have no question to ask: this reads the switches again.
pub fn request_microphone() -> MicConsent {
    if package_family_name().is_some() {
        package_microphone(true)
    } else {
        microphone_consent()
    }
}

/// The answer of Windows for the `microphone` capability of the package. With `ask`,
/// Windows shows its prompt when it needs one, and this waits for the answer.
fn package_microphone(ask: bool) -> MicConsent {
    use windows::Security::Authorization::AppCapabilityAccess::{AppCapability, AppCapabilityAccessStatus as Status};
    let status = AppCapability::Create(&windows_core::HSTRING::from("microphone")).and_then(|capability| {
        if ask {
            capability.RequestAccessAsync()?.join()
        } else {
            capability.CheckAccess()
        }
    });
    match status {
        Ok(Status::Allowed) => MicConsent::Allowed,
        Ok(Status::UserPromptRequired) => MicConsent::NotAsked,
        Ok(Status::DeniedByUser) | Ok(Status::DeniedBySystem) => MicConsent::Denied,
        Ok(_) => MicConsent::Unknown,
        Err(error) => {
            tracing::warn!(%error, ask, "Windows gave no answer about the microphone");
            MicConsent::Unknown
        }
    }
}

/// `device`: the switch for the whole PC. `user`: the switch for this account. `app`: the
/// switch for this app, or for all desktop apps. One "Deny" is enough to block the
/// microphone. With no "Deny", one "Allow" is enough to say that it is allowed. A missing
/// value means that Windows uses its default, which Margin cannot read.
pub fn mic_consent_from(device: Option<&str>, user: Option<&str>, app: Option<&str>) -> MicConsent {
    let all = [device, user, app];
    if all.iter().flatten().any(|v| v.eq_ignore_ascii_case("Deny")) {
        MicConsent::Denied
    } else if all.iter().flatten().any(|v| v.eq_ignore_ascii_case("Allow")) {
        MicConsent::Allowed
    } else {
        MicConsent::Unknown
    }
}

/// True in the Store package, where a program from outside cannot start `margin.exe`.
pub fn is_packaged() -> bool {
    package_family_name().is_some()
}

/// The package family name when Margin runs from its Store package, else `None`.
fn package_family_name() -> Option<String> {
    use windows_sys::Win32::Storage::Packaging::Appx::GetCurrentPackageFamilyName;
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: `len` is the size of `buf` in characters, as the function requires.
    let rc = unsafe { GetCurrentPackageFamilyName(&mut len, buf.as_mut_ptr()) };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

// ---------------------------------------------------------------- open at login

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows keeps the switch of Task Manager and of Settings, Apps, Startup for a `Run`
/// value. Microsoft does not document it.
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// The name of the `Run` value. The uninstaller of the installer deletes the value with the
/// product name, so it must stay the same as `productName` in tauri.windows.conf.json.
const RUN_VALUE: &str = "Margin Notes";
/// The startup task in windows/msix/AppxManifest.xml.
const STARTUP_TASK: &str = "MarginNotesStartup";

/// A test or a sandbox (`MARGIN_HOME`) has its own value, so it cannot change the entry of
/// the Margin that the person uses. The registry does not follow `HOME`.
fn run_value() -> &'static str {
    if cfg!(test) || std::env::var_os("MARGIN_HOME").is_some() {
        "Margin Notes (test)"
    } else {
        RUN_VALUE
    }
}

/// Whether Windows starts Margin at sign-in, and who turned it off when it does not.
pub fn login_item() -> LoginItem {
    if package_family_name().is_some() {
        return startup_task(None).unwrap_or_else(|error| {
            tracing::warn!(%error, "Windows gave no answer about the startup task");
            LoginItem::Off
        });
    }
    if !reg_has(HKEY_CURRENT_USER, RUN_KEY, run_value()) {
        return LoginItem::Off;
    }
    match reg_first_byte(HKEY_CURRENT_USER, APPROVED_KEY, run_value()) {
        Some(byte) if disabled_by_user(byte) => LoginItem::OffByUser,
        _ => LoginItem::On,
    }
}

/// Ask Windows to start Margin at sign-in, or to stop. When the person turned it off in
/// Windows, it stays off: only they can turn it on there.
pub fn set_login_item(on: bool) -> std::io::Result<()> {
    if package_family_name().is_some() {
        return startup_task(Some(on)).map(drop).map_err(|e| std::io::Error::other(e.to_string()));
    }
    if !on {
        return reg_delete(HKEY_CURRENT_USER, RUN_KEY, run_value());
    }
    let exe = std::env::current_exe()?;
    reg_set_string(HKEY_CURRENT_USER, RUN_KEY, run_value(), &run_command(&exe))
}

/// The command of the `Run` value. The path is in quotes, because it has spaces.
fn run_command(exe: &std::path::Path) -> std::ffi::OsString {
    let mut command = std::ffi::OsString::from("\"");
    command.push(exe);
    command.push("\" ");
    command.push(crate::extras::LOGIN_ARG);
    command
}

/// Task Manager writes 2 or 6 for on, and 3 or 7 for off.
fn disabled_by_user(first_byte: u8) -> bool {
    first_byte & 1 == 1
}

/// The startup task of the Store package, after `change` when there is one. It runs on a
/// thread of its own: a WinRT call that waits must not run on the thread of the window.
fn startup_task(change: Option<bool>) -> windows_core::Result<LoginItem> {
    use windows::ApplicationModel::{StartupTask, StartupTaskState as State};
    let run = move || -> windows_core::Result<LoginItem> {
        let task = StartupTask::GetAsync(&windows_core::HSTRING::from(STARTUP_TASK))?.join()?;
        match change {
            // Windows shows no prompt to a desktop program. A task that the person turned
            // off stays off.
            Some(true) => drop(task.RequestEnableAsync()?.join()?),
            // Only a task that is on: Disable must not replace "turned off by the person".
            Some(false) if task.State()? == State::Enabled => task.Disable()?,
            _ => {}
        }
        Ok(match task.State()? {
            State::Enabled | State::EnabledByPolicy => LoginItem::On,
            State::DisabledByUser => LoginItem::OffByUser,
            State::DisabledByPolicy => LoginItem::OffByPolicy,
            _ => LoginItem::Off,
        })
    };
    std::thread::spawn(run).join().unwrap_or_else(|_| Err(windows_core::Error::empty()))
}

// ---------------------------------------------------------------- updates

/// True when this copy came from the NSIS installer, so the updater can replace it.
///
/// - The Store package updates through the Store, and a Store build must not update
///   itself (D61). Package identity tells the two apart at run time, so one `margin.exe`
///   serves the installer and the package.
/// - `tauri bundle` writes the bundle type into the exe. A plain `cargo build` has none.
/// - The installer puts `uninstall.exe` beside the exe. The build folder, a layout
///   folder or a copy elsewhere has no such file, and nothing there to update.
pub fn installed_by_setup() -> bool {
    use tauri::utils::{config::BundleType, platform::bundle_type};
    if package_family_name().is_some() || bundle_type() != Some(BundleType::Nsis) {
        return false;
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("uninstall.exe").is_file()))
        .unwrap_or(false)
}

// ---------------------------------------------------------------- OneDrive

/// True when `folder` is inside a OneDrive folder of this account.
///
/// The default meetings folder is in Documents, and OneDrive backup moves Documents into
/// OneDrive. The recordings then go to OneDrive too, so the UI says so. Both sides are
/// compared as real paths, so a link or another spelling of the same folder still matches.
pub fn in_onedrive(folder: &std::path::Path) -> bool {
    let folder = real_path(folder);
    onedrive_roots().iter().any(|root| is_inside(&folder, &real_path(root)))
}

/// The OneDrive folders that Windows knows for this account. OneDrive sets three
/// variables for the programs it starts with, and it keeps the folder of each account,
/// personal or work, in the registry.
fn onedrive_roots() -> Vec<std::path::PathBuf> {
    let mut roots: Vec<std::path::PathBuf> =
        ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(std::env::var_os).map(Into::into).collect();
    const ACCOUNTS: &str = r"Software\Microsoft\OneDrive\Accounts";
    for account in reg_subkeys(HKEY_CURRENT_USER, ACCOUNTS) {
        if let Some(folder) = reg_string(HKEY_CURRENT_USER, &format!(r"{ACCOUNTS}\{account}"), "UserFolder") {
            roots.push(folder.into());
        }
    }
    roots.retain(|root: &std::path::PathBuf| root.is_absolute());
    roots
}

/// The names of the keys directly under a registry key. Empty when the key is not there.
fn reg_subkeys(root: HKEY, key: &str) -> Vec<String> {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, KEY_READ};
    let key = wide(key);
    let mut names = Vec::new();
    // SAFETY: the key name ends with a zero. The handle is checked, and closed at the end.
    // `len` is the size of `buf` in characters before each call, as RegEnumKeyExW requires.
    unsafe {
        let mut handle: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(root, key.as_ptr(), 0, KEY_READ, &mut handle) != ERROR_SUCCESS {
            return names;
        }
        for index in 0.. {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            let rc = RegEnumKeyExW(handle, index, buf.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            if rc != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        RegCloseKey(handle);
    }
    names
}

/// The path with its links followed. A folder that does not exist yet, such as a new
/// meetings folder, keeps its last names as they are, after the real path of the part
/// that does exist.
fn real_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut rest = Vec::new();
    let mut existing = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(existing) {
            return rest.iter().rev().fold(real, |path, name| path.join(name));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// True when `folder` is `root` or a folder in it. Windows paths do not care about the
/// case of a letter. The comparison is by whole names, so `C:\OneDrive2` is not inside
/// `C:\OneDrive`.
pub fn is_inside(folder: &std::path::Path, root: &std::path::Path) -> bool {
    let lower = |path: &std::path::Path| -> Vec<String> { path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect() };
    let (folder, root) = (lower(folder), lower(root));
    !root.is_empty() && folder.len() >= root.len() && folder[..root.len()] == root[..]
}

// ---------------------------------------------------------------- the account

/// The account's display name, such as "Priya Sharma". `None` for an account that has
/// none, which is usual for a local account.
pub fn display_name() -> Option<String> {
    use windows_sys::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: `len` is the size of `buf` in characters, as the function requires.
    let ok = unsafe { GetUserNameExW(NameDisplay, buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return None;
    }
    let name = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]).trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With quotes around the whole argument, Explorer opened Documents and not the folder.
    #[test]
    fn explorer_gets_quotes_around_the_path_alone() {
        assert_eq!(select(std::path::Path::new(r"C:\Users\Asha\My notes\a, b.txt")), r#"/select,"C:\Users\Asha\My notes\a, b.txt""#);
    }

    #[test]
    fn a_folder_is_inside_onedrive_by_whole_names_in_any_case() {
        use std::path::Path;
        let root = Path::new(r"C:\Users\Priya\OneDrive");
        assert!(is_inside(Path::new(r"C:\Users\Priya\OneDrive\Documents\Meetings"), root));
        assert!(is_inside(Path::new(r"c:\users\PRIYA\onedrive\documents"), root));
        assert!(is_inside(root, root), "the OneDrive folder itself");
        assert!(!is_inside(Path::new(r"C:\Users\Priya\OneDrive - Work\Meetings"), root), "another folder that starts the same");
        assert!(!is_inside(Path::new(r"C:\Users\Priya\Documents\Meetings"), root));
        assert!(!is_inside(Path::new(r"C:\Users\Priya"), root), "the folder above it");
        assert!(!is_inside(Path::new(r"D:\Users\Priya\OneDrive\Meetings"), root), "another drive");
        assert!(!is_inside(Path::new(r"C:\Meetings"), Path::new("")), "no root");
    }

    #[test]
    fn a_new_folder_in_a_real_folder_gets_the_real_path_of_its_parent() {
        let dir = std::env::temp_dir().join(format!("margin-realpath-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let real = std::fs::canonicalize(&dir).unwrap();
        assert_eq!(real_path(&dir.join("Meetings").join("2026")), real.join("Meetings").join("2026"));
        assert!(is_inside(&real_path(&dir.join("Meetings")), &real_path(&dir)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn names(items: &[&str]) -> Vec<Option<String>> {
        items.iter().map(|&name| (name != "-").then(|| name.to_string())).collect()
    }

    #[test]
    fn the_context_menu_keeps_only_the_items_that_edit_text() {
        // A text field: the browser items go, and one separator stays between groups.
        let field = names(&["emoji", "-", "undo", "redo", "-", "cut", "copy", "paste", "pasteAndMatchStyle", "selectAll", "-", "share", "-", "inspectElement"]);
        assert_eq!(menu_items_to_remove(&field), vec![13, 12, 11, 10]);
        // Selected text: "copy" stays, with no separator around it.
        let selection = names(&["copy", "-", "webSearch", "print", "-", "inspectElement"]);
        assert_eq!(menu_items_to_remove(&selection), vec![5, 4, 3, 2, 1]);
        // The page itself: every item goes, so no menu opens.
        let page = names(&["back", "forward", "reload", "-", "saveAs", "print", "-", "inspectElement"]);
        assert_eq!(menu_items_to_remove(&page).len(), page.len());
        // Separators that end up first or side by side go too.
        let gaps = names(&["reload", "-", "copy", "-", "-", "print", "-", "paste"]);
        assert_eq!(menu_items_to_remove(&gaps), vec![6, 5, 4, 1, 0]);
    }

    #[test]
    fn the_run_value_has_the_path_in_quotes_and_the_login_argument() {
        let command = run_command(std::path::Path::new(r"C:\Users\Priya\AppData\Local\Margin Notes\margin.exe"));
        assert_eq!(command, r#""C:\Users\Priya\AppData\Local\Margin Notes\margin.exe" --at-login"#);
    }

    #[test]
    fn task_manager_marks_an_entry_that_is_off_with_an_odd_byte() {
        assert!(!disabled_by_user(2) && !disabled_by_user(6));
        assert!(disabled_by_user(3) && disabled_by_user(7));
    }

    /// The uninstaller of the installer deletes the `Run` value with the product name, and
    /// the Store package starts the task that the manifest declares.
    #[test]
    fn the_names_match_the_installer_and_the_package() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.windows.conf.json")).unwrap();
        assert_eq!(conf["productName"], RUN_VALUE);
        let manifest = include_str!("../../windows/msix/AppxManifest.xml");
        assert!(manifest.contains(&format!("TaskId=\"{STARTUP_TASK}\"")));
        assert!(manifest.contains(&format!("uap10:Parameters=\"{}\"", crate::extras::LOGIN_ARG)));
        assert_ne!(run_value(), RUN_VALUE, "a test must not touch the real value");
    }

    /// Writes, reads and deletes a value in a key of its own under HKEY_CURRENT_USER.
    #[test]
    fn a_registry_value_can_be_written_read_and_deleted() {
        let key = format!(r"Software\Askysh\Margin Test {}", std::process::id());
        assert!(!reg_has(HKEY_CURRENT_USER, &key, "v"));
        reg_delete(HKEY_CURRENT_USER, &key, "v").expect("a value that is not there is not an error");
        reg_set_string(HKEY_CURRENT_USER, &key, "v", OsStr::new("abc")).unwrap();
        assert!(reg_has(HKEY_CURRENT_USER, &key, "v"));
        assert_eq!(reg_string(HKEY_CURRENT_USER, &key, "v").as_deref(), Some("abc"));
        assert_eq!(reg_first_byte(HKEY_CURRENT_USER, &key, "v"), None, "not a binary value");
        reg_delete(HKEY_CURRENT_USER, &key, "v").unwrap();
        assert!(!reg_has(HKEY_CURRENT_USER, &key, "v"));
        let wide_key = wide(&key);
        // SAFETY: the name ends with a zero. The key is the one that this test made.
        unsafe { windows_sys::Win32::System::Registry::RegDeleteKeyW(HKEY_CURRENT_USER, wide_key.as_ptr()) };
    }

    #[test]
    fn one_deny_blocks_the_microphone() {
        assert_eq!(mic_consent_from(Some("Allow"), Some("Allow"), Some("Allow")), MicConsent::Allowed);
        assert_eq!(mic_consent_from(Some("Allow"), Some("Deny"), Some("Allow")), MicConsent::Denied);
        assert_eq!(mic_consent_from(Some("Deny"), None, None), MicConsent::Denied);
        assert_eq!(mic_consent_from(Some("Allow"), Some("Allow"), Some("deny")), MicConsent::Denied);
        assert_eq!(mic_consent_from(None, Some("Allow"), None), MicConsent::Allowed);
        assert_eq!(mic_consent_from(None, None, None), MicConsent::Unknown);
        assert_eq!(mic_consent_from(Some("Prompt"), None, None), MicConsent::Unknown);
    }

    fn cmd() -> Command {
        Command::new(std::path::Path::new(&std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe"))
    }

    /// A job stops the whole tree: `cmd.exe` and the `ping` that it starts.
    #[test]
    fn a_job_stops_the_child_and_its_children() {
        let mut command = cmd();
        // The full path of ping: under `cargo test` the PATH has every build folder of
        // whisper.cpp in it, and cmd.exe does not search a PATH that long.
        command.args(["/c", r"%SystemRoot%\System32\ping.exe -n 30 127.0.0.1 >nul"]);
        let (mut child, job) = start_in_job(&command, false).expect("start in a job");
        // Give cmd.exe time to start ping.
        std::thread::sleep(std::time::Duration::from_millis(700));
        assert!(processes_in(&job) >= 2, "cmd and ping are in the job");
        let started = std::time::Instant::now();
        job.terminate();
        assert_ne!(child.wait().unwrap(), 0);
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "ping ran for 30 s without the job");
        assert_eq!(processes_in(&job), 0, "no process of the tree is left");
    }

    /// The pipes, the arguments, the directory and the environment arrive.
    #[test]
    fn a_helper_gets_what_the_command_says() {
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let dir = std::path::PathBuf::from(dir.to_str().unwrap().trim_start_matches(r"\\?\"));
        std::env::set_var("MARGIN_TEST_GOES", "x");
        let mut command = cmd();
        command.args(["/v:on", "/c", "set /p line=& echo !line!& cd& set margin_test_& echo bad 1>&2& exit 7"]).current_dir(&dir);
        command.env("Margin_Test_Comes", "a b=c").env_remove("margin_test_goes");
        let (mut child, _job) = start_in_job(&command, true).unwrap();
        child.stdin.take().unwrap().write_all(b"hello\r\n").unwrap();
        let (mut out, mut err) = (String::new(), String::new());
        child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        assert_eq!(child.wait().unwrap(), 7);
        let lines: Vec<&str> = out.lines().map(str::trim).collect();
        assert_eq!(lines, ["hello", dir.to_str().unwrap(), "Margin_Test_Comes=a b=c"]);
        assert_eq!(err.trim(), "bad");
    }

    /// Windows takes the line apart into the same arguments.
    #[test]
    fn each_argument_arrives_as_it_is() {
        use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};
        let args = ["", "a b", r#"say "hi""#, r"C:\dir with space\", r#"\\"x\\"#, "%PATH%", "line\nline", "हिन्दी", "--x=^&|<>", r#"{"mcpServers":{}}"#];
        let mut command = Command::new(r"C:\Program Files\x.exe");
        command.args(args);
        let line = command_line(&command).unwrap();
        let mut count = 0;
        // SAFETY: the line ends with a zero. The result has `count` texts, and is freed once.
        let back: Vec<String> = unsafe {
            let list = CommandLineToArgvW(line.as_ptr(), &mut count);
            assert!(!list.is_null());
            let texts = (0..count as usize).map(|n| {
                let text = *list.add(n);
                String::from_utf16_lossy(std::slice::from_raw_parts(text, (0..).take_while(|i| *text.add(*i) != 0).count()))
            });
            let texts = texts.collect();
            LocalFree(list.cast());
            texts
        };
        assert_eq!(back[0], r"C:\Program Files\x.exe");
        assert_eq!(back[1..], args);
        assert!(command_line(Command::new("x").arg("a\0b")).is_err());
    }

    /// Windows refuses the job, so the program does not run at all.
    #[test]
    fn with_no_job_nothing_starts() {
        let file = std::env::temp_dir().join(format!("margin-no-job-{}", std::process::id()));
        let handles: [HANDLE; 1] = [0x7fff_fff0 as HANDLE];
        let mut attributes = Attributes::new(1).unwrap();
        // SAFETY: as in `born_in_job`. The handle names no object, and Windows checks it.
        let made = unsafe {
            let set = attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &handles);
            let mut startup: STARTUPINFOEXW = std::mem::zeroed();
            startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            startup.lpAttributeList = attributes.list();
            let mut made: PROCESS_INFORMATION = std::mem::zeroed();
            let mut command = cmd();
            command.arg("/c").arg(format!("echo x>{}", file.display()));
            let (name, mut line) = (whole(command.get_program()).unwrap(), command_line(&command).unwrap());
            set.is_ok() && CreateProcessW(name.as_ptr(), line.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT, std::ptr::null(), std::ptr::null(), &startup.StartupInfo, &mut made) != 0
        };
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!made && !file.exists());
        // A program that this cannot hold is no reason for a plain start.
        for program in ["cmd.exe", r"C:\tools\claude.cmd"] {
            assert!(start_in_job(&Command::new(program), false).is_err());
        }
    }

    fn processes_in(job: &Job) -> u32 {
        use windows_sys::Win32::System::JobObjects::{JobObjectBasicAccountingInformation, QueryInformationJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION};
        // SAFETY: the struct is plain data, and the size is the size of its type.
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            let ok = QueryInformationJobObject(job.0, JobObjectBasicAccountingInformation, &mut info as *mut _ as *mut _, std::mem::size_of_val(&info) as u32, std::ptr::null_mut());
            assert!(ok != 0);
            info.ActiveProcesses
        }
    }
}
