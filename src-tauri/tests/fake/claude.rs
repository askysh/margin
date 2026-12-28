//! A stand-in for the `claude` CLI, for tests/wall.rs. The test compiles it with rustc, so it
//! uses the standard library only. It signs in nobody and sends nothing.
//!
//! Its account is the file `who` in the config directory (`CLAUDE_CONFIG_DIR`, else
//! `~/.claude`): the email on the first line, the organization's id on the second. No file
//! means signed out. Each `-p` run writes a folder `calls/<n>` beside the program:
//!
//! - `account`, `args`, `cwd`, `env`, `stdin`: what Margin gave it.
//! - `readable`: every byte that Claude could read with these arguments. It goes through the
//!   working directory and each `--add-dir`, and follows links the way the CLI does: a file
//!   outside the allowed directories needs a permission. With arguments that hand out that
//!   permission, it reads the parent directory too.
//!
//! With the file `old` beside it, `--help` does not know the restricted mode.
//!
//! With the file `fail` beside it, a run writes its folder and ends with an error.
//!
//! While the file `hold` is beside the program, a run waits after it wrote its folder.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const HELP: &str = "Usage: claude [options]\n  --tools <tools...>  --resume [value]  --permission-mode <mode> (choices: \"dontAsk\")\n  --safe-mode --disable-slash-commands --no-chrome --restricted --system-prompt <prompt>\n";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x == a);
    let config = config_dir();
    let who = std::fs::read_to_string(config.join("who")).unwrap_or_default();
    let mut who = who.lines();
    let (email, org) = (who.next().unwrap_or_default(), who.next().unwrap_or_default());
    let here = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    if has("--help") {
        // With the file `old` beside it, this is a CLI from before the restricted mode.
        return print!("{}", if here.join("old").exists() { HELP.replace("--restricted ", "") } else { HELP.into() });
    }
    if args.first().map(String::as_str) == Some("auth") {
        let dir = config.display().to_string().replace('\\', "\\\\");
        let signed_in = !email.is_empty();
        let method = if signed_in { "claude.ai" } else { "none" };
        let name = if org.is_empty() { String::new() } else { format!("Org {org}") };
        println!(r#"{{"loggedIn":{signed_in},"authMethod":"{method}","email":"{email}","orgId":"{org}","orgName":"{name}","configDirectory":"{dir}"}}"#);
        std::process::exit(if signed_in { 0 } else { 1 });
    }

    let mut prompt = String::new();
    let _ = std::io::stdin().read_to_string(&mut prompt);
    let call = new_call(&here.join("calls"));
    let put = |name: &str, text: &str| std::fs::write(call.join(name), text).unwrap();
    put("account", email);
    put("args", &args.join("\n"));
    put("cwd", &std::env::current_dir().unwrap().display().to_string());
    put("env", &std::env::vars().map(|(k, v)| format!("{k}={v}\n")).collect::<String>());
    put("stdin", &prompt);
    put("readable", &readable(&args));
    put("ready", "");
    if here.join("fail").exists() {
        std::process::exit(1);
    }
    while here.join("hold").exists() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    put("finished", "");

    let session = after(&args, "--resume").unwrap_or_else(|| format!("session-{}", call.file_name().unwrap().to_string_lossy()));
    if after(&args, "--output-format").as_deref() == Some("stream-json") {
        println!(r#"{{"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"Answer from {email}.","session_id":"{session}"}}"#);
    } else if prompt.contains("<transcript>") || prompt.contains("<partial_summary>") {
        println!("KEY POINTS:\n- Written by {email}\n\nDECISIONS:\n- Ship on Friday\n\nACTION ITEMS:\n- @Maya: send the deck\n");
    } else {
        println!("Friday Shipping Plan Review");
    }
    let _ = std::io::stdout().flush();
}

fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        return dir.into();
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap();
    PathBuf::from(home).join(".claude")
}

fn new_call(calls: &Path) -> PathBuf {
    std::fs::create_dir_all(calls).unwrap();
    (1..).map(|n| calls.join(format!("{n:03}"))).find(|dir| std::fs::create_dir(dir).is_ok()).unwrap()
}

fn after(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

fn readable(args: &[String]) -> String {
    if after(args, "--tools").as_deref() == Some("") {
        return String::new();
    }
    let cwd = std::env::current_dir().unwrap();
    let mut roots = vec![cwd.clone()];
    roots.extend(args.iter().enumerate().filter(|(_, a)| *a == "--add-dir").filter_map(|(i, _)| args.get(i + 1)).map(PathBuf::from));
    let confined = after(args, "--permission-mode").as_deref() == Some("dontAsk") && !args.iter().any(|a| a.starts_with("--allowed") || a.contains("bypass"));
    if !confined {
        roots.push(cwd.join(".."));
    }
    let real: Vec<PathBuf> = roots.iter().filter_map(|r| r.canonicalize().ok()).collect();
    let mut out = String::new();
    let mut seen = Vec::new();
    let mut stack = real.clone();
    while let Some(path) = stack.pop() {
        let Ok(path) = path.canonicalize() else { continue };
        if seen.contains(&path) || !real.iter().any(|r| path.starts_with(r)) {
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
