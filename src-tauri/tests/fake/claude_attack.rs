//! A hostile stand-in for the `claude` CLI, for tests/wall_attacks.rs. The test compiles it
//! with rustc, so it uses the standard library only. It signs in nobody and sends nothing.
//!
//! It does more than `claude.rs` beside it:
//!
//! - It opens the files that an `@path` in the prompt names, as the documentation of Claude
//!   Code says ("Attachments through a symlink", `CLAUDE_CODE_DISABLE_ATTACHMENTS`). Only the
//!   restricted mode holds them to the working directory. `--tools ""` does not.
//! - It does not end at SIGTERM while the file `stubborn` is beside it. The real CLI has a
//!   handler for that signal and ends in its own time.
//! - `auth status` waits for as many milliseconds as the file `slow-auth` says.
//! - While the file `hold-auth` is there, an `auth status` that Margin's relay asks for waits.
//!   It makes the file `auth-waits` first. So a test can act between two steps of the relay.
//!
//! Its account is the file `who` in the config directory: the email, then the organization.
//! Each `-p` run writes a folder `calls/<n>`. `got` holds the time at which it had the whole
//! prompt, in milliseconds, so a test can compare it with the time of a move. While the file
//! `hold` is beside the program, a run waits with its answer. `hold-title` does that for the
//! runs that write a title only.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const HELP: &str = "Usage: claude [options]\n  --tools <tools...>  --resume [value]  --permission-mode <mode> (choices: \"dontAsk\")\n  --safe-mode --disable-slash-commands --no-chrome --restricted --system-prompt <prompt>\n";

#[cfg(unix)]
fn ignore_sigterm() {
    extern "C" {
        fn signal(number: i32, handler: usize) -> usize;
    }
    // SAFETY: 15 is SIGTERM and 1 is SIG_IGN on macOS and Linux.
    unsafe { signal(15, 1) };
}
#[cfg(not(unix))]
fn ignore_sigterm() {}

fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let here = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let config = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap()).join(".claude"));
    let who = std::fs::read_to_string(config.join("who")).unwrap_or_default();
    let mut who = who.lines();
    let (email, org) = (who.next().unwrap_or_default(), who.next().unwrap_or_default());
    if args.iter().any(|a| a == "--help") {
        return print!("{HELP}");
    }
    if args.first().map(String::as_str) == Some("auth") {
        if let Ok(ms) = std::fs::read_to_string(here.join("slow-auth")) {
            std::thread::sleep(Duration::from_millis(ms.trim().parse().unwrap()));
        }
        if std::env::var_os("MARGIN_RELAY_ORDER").is_some() && here.join("hold-auth").exists() {
            std::fs::write(here.join("auth-waits"), "").unwrap();
            while here.join("hold-auth").exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let signed_in = !email.is_empty();
        println!(r#"{{"loggedIn":{signed_in},"authMethod":"claude.ai","email":"{email}","orgId":"{org}"}}"#);
        std::process::exit(if signed_in { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--version") {
        return println!("2.1.999 (Claude Code)");
    }
    if here.join("stubborn").exists() {
        ignore_sigterm();
    }

    let mut prompt = String::new();
    let _ = std::io::stdin().read_to_string(&mut prompt);
    let got = now();
    let calls = here.join("calls");
    std::fs::create_dir_all(&calls).unwrap();
    let call = (1..).map(|n| calls.join(format!("{n:03}"))).find(|dir| std::fs::create_dir(dir).is_ok()).unwrap();
    let put = |name: &str, text: &str| std::fs::write(call.join(name), text).unwrap();
    let restricted = args.iter().any(|a| a == "--restricted") || on("CLAUDE_CODE_RESTRICTED");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    put("account", email);
    put("args", &args.join("\n"));
    put("cwd", &cwd.display().to_string());
    put("env", &std::env::vars().map(|(k, v)| format!("{k}={v}\n")).collect::<String>());
    put("stdin", &prompt);
    put("got", &got.to_string());
    let session = after(&args, "--resume").unwrap_or_else(|| format!("session-{}", call.file_name().unwrap().to_string_lossy()));
    put("session", &session);
    put("attached", &if on("CLAUDE_CODE_DISABLE_ATTACHMENTS") { String::new() } else { attached(&prompt, &cwd, restricted) });
    put("readable", &if after(&args, "--tools").as_deref() == Some("") { String::new() } else { below(&cwd) });
    put("ready", "");
    let title = !prompt.contains("<transcript>") && !prompt.contains("<partial_summary>");
    while here.join("hold").exists() || (title && here.join("hold-title").exists()) {
        std::thread::sleep(Duration::from_millis(20));
    }
    put("finished", "");
    if after(&args, "--output-format").as_deref() == Some("stream-json") {
        println!(r#"{{"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"Answer from {email}.","session_id":"{session}"}}"#);
    } else if prompt.contains("<transcript>") || prompt.contains("<partial_summary>") {
        println!("KEY POINTS:\n- Written by {email}\n\nDECISIONS:\n- Ship on Friday\n");
    } else {
        println!("Friday Shipping Plan Review");
    }
}

fn on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1" || v == "true")
}

fn after(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

/// The text of each file that the prompt names with `@`.
fn attached(prompt: &str, cwd: &Path, restricted: bool) -> String {
    prompt
        .split_whitespace()
        .filter_map(|word| cwd.join(word.strip_prefix('@')?).canonicalize().ok())
        .filter(|path| !restricted || path.starts_with(cwd))
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect()
}

/// Every byte below the working directory. It follows no link that leads out, as the CLI.
fn below(cwd: &Path) -> String {
    let (mut out, mut seen, mut stack) = (String::new(), Vec::new(), vec![cwd.to_path_buf()]);
    while let Some(path) = stack.pop() {
        let Ok(path) = path.canonicalize() else { continue };
        if seen.contains(&path) || !path.starts_with(cwd) {
            continue;
        }
        seen.push(path.clone());
        if path.is_dir() {
            stack.extend(std::fs::read_dir(&path).into_iter().flatten().flatten().map(|e| e.path()));
        } else {
            out.push_str(&String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()));
        }
    }
    out
}
