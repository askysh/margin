//! Margin is killed at any moment around the start of a helper: a summary, a question, or the
//! processing worker (D136). Nothing may stay behind, and above all no process that never wakes
//! up. Such a process locks `margin.exe`, so the next update of the app fails.
//!
//! The worker lives on after Margin by design, but it runs, and it ends by itself.
//!
//! `MARGIN_KILL_ROUNDS` is the number of kills for each kind of start.
#![cfg(windows)]

mod attack;
use attack::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, Thread32First, Thread32Next, PROCESSENTRY32W, TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, OpenThread, QueryFullProcessImageNameW, ResumeThread, SuspendThread, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    THREAD_SUSPEND_RESUME,
};

/// When the process started, in units of 100 ns, when its program file is `margin.exe` of this
/// build or a file of the sandbox. Windows uses the number of a process again, so an old
/// program of the user can name one of ours as its parent. This test touches nothing else.
fn ours(process: u32, base: &Path) -> Option<u64> {
    // SAFETY: the handle is checked and closed, and each buffer lives for the call.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        if handle.is_null() {
            return None;
        }
        let (mut name, mut length) = ([0u16; 1024], 1024u32);
        let named = QueryFullProcessImageNameW(handle, 0, name.as_mut_ptr(), &mut length) != 0;
        let mut times: [FILETIME; 4] = std::mem::zeroed();
        let [start, a, b, c] = &mut times;
        let timed = GetProcessTimes(handle, start, a, b, c) != 0;
        CloseHandle(handle);
        if !named || !timed {
            return None;
        }
        let program = PathBuf::from(String::from_utf16_lossy(&name[..length as usize]));
        let mine = program == Path::new(env!("CARGO_BIN_EXE_margin")) || program.starts_with(base);
        mine.then_some(u64::from(times[0].dwHighDateTime) << 32 | u64::from(times[0].dwLowDateTime))
    }
}

/// Every process, with its parent and its program.
fn processes() -> BTreeMap<u32, (u32, String)> {
    let mut all = BTreeMap::new();
    // SAFETY: the snapshot is checked and closed, and `entry` has its size set.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        assert!(snapshot != INVALID_HANDLE_VALUE);
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            all.insert(entry.th32ProcessID, (entry.th32ParentProcessID, String::from_utf16_lossy(&entry.szExeFile[..end])));
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    all
}

/// One Margin, and all that it started, and theirs. The list keeps the ones that are gone,
/// because a child still names its parent then.
struct Family {
    base: PathBuf,
    since: u64,
    known: BTreeMap<u32, String>,
}

impl Family {
    fn of(s: &Sandbox) -> Family {
        let id = s.margin.server.id();
        Family { base: s.base.clone(), since: ours(id, &s.base).expect("Margin runs"), known: BTreeMap::from([(id, "margin.exe".to_string())]) }
    }

    /// Look for new ones. Give back the ones that are alive.
    fn alive(&mut self) -> Vec<(u32, String)> {
        let all = processes();
        loop {
            let more: Vec<_> = all
                .iter()
                .filter(|(id, (parent, _))| self.known.contains_key(parent) && !self.known.contains_key(id) && ours(**id, &self.base).is_some_and(|at| at >= self.since))
                .map(|(id, (_, name))| (*id, name.clone()))
                .collect();
            if more.is_empty() {
                break;
            }
            self.known.extend(more);
        }
        self.known.iter().filter(|(id, _)| all.contains_key(id) && ours(**id, &self.base).is_some_and(|at| at >= self.since)).map(|(id, name)| (*id, name.clone())).collect()
    }
}

/// Every thread of the process is stopped, so it never does anything.
fn sleeps_forever(process: u32) -> bool {
    let (mut threads, mut stopped) = (0, 0);
    // SAFETY: each handle is checked and closed. A thread that this stops goes on at once.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        assert!(snapshot != INVALID_HANDLE_VALUE);
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == process {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    threads += 1;
                    stopped += usize::from(matches!(SuspendThread(thread), 1..=1000));
                    ResumeThread(thread);
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    threads > 0 && threads == stopped
}

fn end(process: u32) {
    // SAFETY: the handle is checked and closed. The process is one that this test started.
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, process);
        if !handle.is_null() {
            TerminateProcess(handle, 1);
            CloseHandle(handle);
        }
    }
}

fn rounds() -> usize {
    std::env::var("MARGIN_KILL_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(8)
}

/// A moment that differs in each run.
fn random(below: u64) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish() % below
}

/// Start something, kill Margin at a random moment, and look at what is left.
fn kills(name: &str, start: impl Fn(&Sandbox) + Sync, left: impl Fn(&Sandbox, Vec<(u32, String)>) -> Vec<String> + Sync) {
    let (next, rounds) = (AtomicUsize::new(0), rounds());
    let bad = std::sync::Mutex::new(Vec::new());
    let had_children = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let round = next.fetch_add(1, Ordering::SeqCst);
                if round >= rounds {
                    return;
                }
                let mut s = Sandbox::new(&format!("killed-{name}-{round}"), "claude_attack.rs");
                // Every run of the stand-in waits, so nothing ends by itself.
                s.mark("hold", Some(""));
                let mut family = Family::of(&s);
                family.alive();
                let before = family.known.len();
                let wait = random(700);
                std::thread::scope(|inner| {
                    inner.spawn(|| start(&s));
                    let begin = Instant::now();
                    while begin.elapsed() < Duration::from_millis(wait) {
                        family.alive();
                    }
                    // SAFETY: `server` is alive in `s`, so its handle is open.
                    unsafe { TerminateProcess(s.margin.server.as_raw_handle() as _, 1) };
                });
                let _ = s.margin.server.wait();
                let settle = Instant::now();
                while settle.elapsed() < Duration::from_millis(1500) {
                    family.alive();
                    std::thread::sleep(Duration::from_millis(20));
                }
                had_children.fetch_add(usize::from(family.known.len() > before), Ordering::SeqCst);
                let alive = family.alive();
                let found = left(&s, alive.clone());
                bad.lock().unwrap().extend(found.into_iter().map(|what| format!("killed after {wait} ms: {what}")));
                alive.iter().filter(|(id, _)| ours(*id, &s.base).is_some_and(|at| at >= family.since)).for_each(|(id, _)| end(*id));
            });
        }
    });
    let bad = bad.into_inner().unwrap();
    println!("{name}: {rounds} kills, {} with a child, {} left", had_children.load(Ordering::SeqCst), bad.len());
    assert!(bad.is_empty(), "{bad:#?}");
}

fn all_of(alive: Vec<(u32, String)>) -> Vec<String> {
    alive.iter().map(|(id, name)| format!("{name} {id}{}", if sleeps_forever(*id) { ", and it sleeps forever" } else { "" })).collect()
}

#[test]
fn a_killed_margin_leaves_no_summary_behind() {
    let start = |s: &Sandbox| {
        let path = s.put("a.md", &meeting("Plan", LOOSE_WORD, "", false));
        let _ = s.margin.try_call("summarize_meeting", json!({ "path": path }));
    };
    kills("summary", start, |_, alive| all_of(alive));
}

#[test]
fn a_killed_margin_leaves_no_question_behind() {
    let start = |s: &Sandbox| {
        let path = s.put("a.md", &meeting("Plan", LOOSE_WORD, "", false));
        let _ = s.margin.try_call("chat_send", json!({ "meeting": path, "folder": null, "text": "What is open?" }));
    };
    kills("question", start, |_, alive| all_of(alive));
}

/// The worker goes on when Margin is gone. It is never one that sleeps forever.
#[test]
fn a_killed_margin_leaves_only_a_worker_that_runs() {
    let ended_later = AtomicUsize::new(0);
    let start = |s: &Sandbox| {
        let jobs = s.base.join("margin/state/jobs");
        std::fs::create_dir_all(&jobs).unwrap();
        let (time, audio) = (chrono::Local::now().to_rfc3339(), jobs.join("job1.wav"));
        std::fs::write(&audio, "no audio").unwrap();
        let job = json!({ "id": "job1", "mode": "meeting", "content_type": "meeting", "title": null, "state": "failed",
            "created_at": time, "finished_at": time, "output_path": null, "audio_path": audio });
        std::fs::write(jobs.join("job1.json"), job.to_string()).unwrap();
        let _ = s.margin.try_call("retry_job", json!({ "id": "job1" }));
    };
    kills("worker", start, |s, alive| {
        let asleep: Vec<_> = alive.iter().filter(|(id, _)| sleeps_forever(*id)).cloned().collect();
        // The audio is no audio, so the worker writes an error into the record.
        let jobs = s.base.join("margin/state/jobs");
        let record = [jobs.join("job1.json"), jobs.join("archive/job1.json")].map(|p| std::fs::read_to_string(p).unwrap_or_default()).join("");
        ended_later.fetch_add(usize::from(record.contains("\"error\": \"") || record.contains("\"error\":\"")), Ordering::SeqCst);
        all_of(asleep)
    });
    println!("worker: {} jobs reached their end", ended_later.load(Ordering::SeqCst));
}
