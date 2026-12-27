//! A stand-in for the `claude` CLI, for tests/mcp_connect.rs and scripts/e2e/connect.mjs.
//! The test compiles it with rustc, so it uses the standard library only. It signs in nobody,
//! sends nothing and starts nothing.
//!
//! It knows `--help`, `auth status --json` (the account is the file `who` in the config folder, as in
//! tests/fake/claude.rs), `mcp add` and `mcp remove`. Each call adds a line to `calls.log`
//! beside the program: the config folder, the working folder, whether a key of the shell
//! reached it, and the arguments, with tabs between.
//!
//! The servers of a config folder are in its file `servers` (one a line: scope, name,
//! command, arguments, with tabs between), and `.claude.json` is written from it, where
//! Claude Code keeps it. While the file `fail` is beside the program, `mcp add` fails.

use std::io::Write;
use std::path::{Path, PathBuf};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let here = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let chosen = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let home = PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap());
    let config = chosen.clone().unwrap_or_else(|| home.join(".claude"));
    let who = std::fs::read_to_string(config.join("who")).unwrap_or_default();
    let mut who = who.lines();
    let (email, org) = (who.next().unwrap_or_default(), who.next().unwrap_or_default());
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if words.contains(&"--help") {
        // What Margin reads to know that a run can be held to its folder.
        return println!("--tools <tools...> --resume [value] --permission-mode <mode> (\"dontAsk\") --safe-mode --restricted");
    }
    if words.first() == Some(&"auth") {
        let signed_in = !email.is_empty();
        let method = if signed_in { "claude.ai" } else { "none" };
        println!(r#"{{"loggedIn":{signed_in},"authMethod":"{method}","email":{},"orgId":{},"configDirectory":{}}}"#, quote(email), quote(org), quote(&config.display().to_string()));
        std::process::exit(if signed_in { 0 } else { 1 });
    }
    let key = std::env::vars().any(|(name, _)| name == "ANTHROPIC_API_KEY" || name == "CLAUDE_CODE_OAUTH_TOKEN");
    let line = format!(
        "{}\t{}\t{}\t{}\n",
        chosen.as_deref().map(Path::display).map(|d| d.to_string()).unwrap_or_default(),
        std::env::current_dir().unwrap().display(),
        key,
        args.join("\t")
    );
    std::fs::OpenOptions::new().create(true).append(true).open(here.join("calls.log")).unwrap().write_all(line.as_bytes()).unwrap();

    let store = config.join("servers");
    let mut servers: Vec<Vec<String>> = std::fs::read_to_string(&store).unwrap_or_default().lines().map(|l| l.split('\t').map(String::from).collect()).collect();
    let scope = |s: &str| if s == "local" { format!("local:{}", std::env::current_dir().unwrap().display()) } else { s.to_string() };
    match words.as_slice() {
        ["mcp", "add", "--scope", s, name, rest @ ..] => {
            if here.join("fail").exists() {
                fail("The config cannot be written.");
            }
            if servers.iter().any(|e| e[0] == scope(s) && e[1] == *name) {
                fail(&format!("MCP server {name} already exists in {s} config"));
            }
            let dashes = rest.iter().position(|a| *a == "--").unwrap_or_else(|| fail("no command"));
            let env = rest[..dashes].iter().filter(|a| **a != "-e").map(|a| format!("env:{a}"));
            let mut entry = vec![scope(s), name.to_string()];
            entry.extend(rest[dashes + 1..].iter().map(|a| a.to_string()));
            entry.extend(env);
            servers.push(entry);
        }
        ["mcp", "remove", "--scope", s, name] => {
            let before = servers.len();
            servers.retain(|e| !(e[0] == scope(s) && e[1] == *name));
            if servers.len() == before {
                fail(&format!("No MCP server found with name: {name}"));
            }
        }
        _ => fail("unknown command"),
    }
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(&store, servers.iter().map(|e| e.join("\t") + "\n").collect::<String>()).unwrap();
    let json = chosen.unwrap_or(home).join(".claude.json");
    std::fs::write(json, render(&servers, email, org)).unwrap();
}

fn fail(why: &str) -> ! {
    eprintln!("{why}");
    std::process::exit(1);
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn render(servers: &[Vec<String>], email: &str, org: &str) -> String {
    let entry = |e: &[String]| {
        let args: Vec<String> = e[3..].iter().filter(|a| !a.starts_with("env:")).map(|a| quote(a)).collect();
        let env: Vec<String> = e[3..].iter().filter_map(|a| a.strip_prefix("env:")?.split_once('=')).map(|(k, v)| format!("{}:{}", quote(k), quote(v))).collect();
        format!("{}:{{\"command\":{},\"args\":[{}],\"env\":{{{}}}}}", quote(&e[1]), quote(&e[2]), args.join(","), env.join(","))
    };
    let of = |scope: &str| servers.iter().filter(|e| e[0] == scope).map(|e| entry(e)).collect::<Vec<_>>().join(",");
    let mut projects: Vec<&str> = servers.iter().filter_map(|e| e[0].strip_prefix("local:")).collect();
    projects.dedup();
    let projects: Vec<String> = projects.iter().map(|p| format!("{}:{{\"mcpServers\":{{{}}}}}", quote(p), of(&format!("local:{p}")))).collect();
    let account = if email.is_empty() { String::new() } else { format!(",\"oauthAccount\":{{\"emailAddress\":{},\"organizationUuid\":{}}}", quote(email), quote(org)) };
    format!("{{\"mcpServers\":{{{}}},\"projects\":{{{}}}{account}}}", of("user"), projects.join(","))
}
