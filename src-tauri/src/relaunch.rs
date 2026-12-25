//! Starts Margin again after an update on macOS (DECISIONS.md D139).
//!
//! `app.restart()` opens the new Margin while the old one still runs. The Dock then sees that
//! the icon you keep there belongs to a running app, and makes a second icon. So a small
//! helper waits until this process ended, and only then opens the app.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Arguments: the process to wait for, the program that opens, the app, the app's arguments.
/// After 60 s it opens the app in any case: a second icon is better than no Margin.
const WAIT: &str = r#"pid=$1; opener=$2; app=$3; shift 3; i=0
while kill -0 "$pid" 2>/dev/null && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done
sleep 0.3
exec "$opener" -n "$app" --args "$@""#;

/// Open this app again when this process has ended. The caller exits next.
pub fn after_exit() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    // Margin.app/Contents/MacOS/margin
    let app = exe.ancestors().nth(3).filter(|p| p.extension().is_some_and(|e| e == "app")).ok_or_else(|| std::io::Error::other("not in an app bundle"))?;
    // You asked for this start, so the window opens, also when the old one came from the login item.
    let args = std::env::args_os().skip(1).filter(|a| a != crate::extras::LOGIN_ARG);
    helper(std::process::id(), Path::new("/usr/bin/open"), app, args).map(|_| ())
}

fn helper(pid: u32, opener: &Path, app: &Path, args: impl Iterator<Item = OsString>) -> std::io::Result<Child> {
    Command::new("/bin/sh")
        .args(["-c", WAIT, "margin-relaunch"])
        .arg(pid.to_string())
        .args([opener, app])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // launchd ends the process group of an app that quits.
        .process_group(0)
        .spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    #[test]
    fn the_app_opens_only_after_the_old_process_ended() {
        let dir = std::env::temp_dir().join(format!("margin-relaunch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (opener, said) = (dir.join("open"), dir.join("said"));
        std::fs::write(&opener, format!("#!/bin/sh\nprintf '%s|' \"$@\" > '{}'\n", said.display())).unwrap();
        std::fs::set_permissions(&opener, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut old = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let mut helper = helper(old.id(), &opener, Path::new("/A folder/Margin.app"), ["--one two".into()].into_iter()).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!said.exists(), "it opened while the old process ran");
        old.kill().unwrap();
        old.wait().unwrap();
        assert!(helper.wait().unwrap().success());
        assert_eq!(std::fs::read_to_string(&said).unwrap(), "-n|/A folder/Margin.app|--args|--one two|");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
