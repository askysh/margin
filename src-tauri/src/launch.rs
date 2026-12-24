//! What the arguments of `margin` ask for, decided before anything touches the user's data.
//!
//! `margin --version` once started a second full copy of the app on the real data. So
//! `--version` and `--help` print and end, and a flag that Margin does not know ends with an
//! error. The systems also pass arguments of their own at a normal launch, so those pass.

use crate::{extras, processing};

/// What `main` does with the arguments.
#[derive(Debug, PartialEq)]
pub enum Launch {
    /// Start as the app, the worker or a developer command.
    Run,
    /// Print this and end.
    Print(String),
    /// Print this to stderr and end with an error.
    Refuse(String),
}

/// The flags that Margin takes. A new one goes here, or Margin refuses it.
const FLAGS: &[&str] = &["--dev", processing::WORKER_FLAG, extras::LOGIN_ARG];

/// What the systems pass at a normal launch: the macOS process serial number, the user
/// defaults that macOS, Xcode and a debugger set, and what Windows adds for a notification.
const SYSTEM: &[&str] = &["-psn_", "-Apple", "-NS", "-com.apple.", "-Embedding", "-ToastActivated"];

/// `args` are the arguments after the program name.
pub fn launch(args: &[String]) -> Launch {
    // The developer CLI reads its own arguments.
    if args.first().is_some_and(|a| a == "--dev") {
        return Launch::Run;
    }
    for arg in args {
        match arg.as_str() {
            "--version" | "-V" => return Launch::Print(version()),
            "--help" | "-h" => return Launch::Print(format!("{}\n\n{USAGE}", version())),
            _ => {}
        }
    }
    // `--dev` works only as the first argument, and that case is over.
    let unknown = args.iter().find(|a| a.starts_with('-') && (*a == "--dev" || !FLAGS.contains(&a.as_str())) && !SYSTEM.iter().any(|s| a.starts_with(s)));
    match unknown {
        Some(flag) => Launch::Refuse(format!("margin: unknown option {flag}. Run `margin --help`.")),
        None => Launch::Run,
    }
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

    #[test]
    fn an_unknown_flag_is_refused_with_a_short_message() {
        for args in [&["--verbose"][..], &["-x"], &["--at-login", "--mpc"], &["--dev-mode"]] {
            let Launch::Refuse(text) = of(args) else { panic!("{args:?} starts the app") };
            let bad = args.last().unwrap();
            assert_eq!(text, format!("margin: unknown option {bad}. Run `margin --help`."));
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
            // A file or a link is not a flag.
            &["meeting.md"],
        ];
        for args in real {
            assert_eq!(of(args), Launch::Run, "{args:?}");
        }
    }
}
