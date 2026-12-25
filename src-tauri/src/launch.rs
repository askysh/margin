//! What the arguments of `margin` ask for, decided before anything touches the user's data.
//!
//! `margin --version` once started a second full copy of the app on the real data. So
//! `--version` and `--help` print and end. Every other argument starts Margin as before, also
//! one that Margin does not know: macOS, Windows, an updater or a debugger can pass arguments
//! of their own, and an app that does not start is worse than a flag with no effect.

use crate::processing;

/// What `main` does with the arguments.
#[derive(Debug, PartialEq)]
pub enum Launch {
    /// Start as the app, the worker or a developer command.
    Run,
    /// Print this and end.
    Print(String),
}

/// The modes that read the arguments after them on their own, when the mode comes first. So a
/// `-h` there is theirs. The last three are the modes of Connect Claude.
const MODES: &[&str] = &["--dev", processing::WORKER_FLAG, "--mcp", "--claude-job", "--claude-relay", crate::claude_job::HOLD_FLAG, crate::calendar::secrets::FORGET_FLAG];

/// `args` are the arguments after the program name.
pub fn launch(args: &[String]) -> Launch {
    if args.first().is_some_and(|a| MODES.contains(&a.as_str())) {
        return Launch::Run;
    }
    for arg in args {
        match arg.as_str() {
            "--version" | "-V" => return Launch::Print(version()),
            "--help" | "-h" => return Launch::Print(format!("{}\n\n{USAGE}", version())),
            _ => {}
        }
    }
    Launch::Run
}

const USAGE: &str = "\
Margin is a meeting notepad. With no option, this starts the app.

  --version, -V   Print the version.
  --help, -h      Print this help.
  --at-login      Start in the menu bar only, as \"Open at login\" does.
  --dev <command> Developer commands (docs/development.md).";

fn version() -> String {
    format!("margin {} (minutes-core {})", env!("CARGO_PKG_VERSION"), env!("MARGIN_CORE_LABEL"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(args: &[&str]) -> Launch {
        launch(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn version_prints_the_version_and_the_core() {
        for flag in ["--version", "-V"] {
            let Launch::Print(text) = of(&[flag]) else { panic!("{flag} does not print") };
            assert_eq!(text, format!("margin {} (minutes-core {})", env!("CARGO_PKG_VERSION"), env!("MARGIN_CORE_LABEL")));
        }
    }

    #[test]
    fn help_prints_the_usage() {
        for args in [&["--help"][..], &["-h"], &["--at-login", "--help"]] {
            let Launch::Print(text) = of(args) else { panic!("{args:?} does not print") };
            assert!(text.contains("--version") && text.contains("--help") && text.contains("--dev"), "{text}");
        }
    }

    /// Every launch that works today still works.
    #[test]
    fn real_launches_run() {
        let real: &[&[&str]] = &[
            // Finder, the Dock and the updater's restart.
            &[],
            // The login item (extras.rs).
            &["--at-login"],
            // The worker (processing.rs).
            &["--process-queue-worker"],
            // The developer CLI. Its own flags are its own business.
            &["--dev", "serve", "4545"],
            &["--dev", "rolling-job", "a.wav", "4", "--off"],
            &["--dev", "--help"],
            // Connect Claude. The text after a mode is its own.
            &["--mcp", "--connection", "ab"],
            &["--mcp", "-h"],
            &["--claude-job"],
            &["--claude-relay", "--version"],
            &["--claude-hold", "claude", "--version"],
            // macOS adds these: a process serial number, and user defaults of the system,
            // the debugger and Xcode.
            &["-psn_0_12345"],
            &["-NSDocumentRevisionsDebugMode", "YES"],
            &["-ApplePersistenceIgnoreState", "YES"],
            &["-AppleLanguages", "(hi)"],
            &["-com.apple.CoreData.ConcurrencyDebug", "1"],
            &["--at-login", "-psn_0_1"],
            // Windows starts a program for a notification with these.
            &["-Embedding"],
            &["-ToastActivated"],
            &["-ServerName:App.AppX.mca"],
            // A value that looks like a flag.
            &["-NSScrollAnimationDuration", "-1"],
            // A file or a link is not a flag.
            &["meeting.md"],
            // Nobody knows these. The app starts.
            &["--hidden"],
            &["-x"],
            &["--at-login", "--verbose"],
        ];
        for args in real {
            assert_eq!(of(args), Launch::Run, "{args:?}");
        }
    }
}
