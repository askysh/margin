//! Auto-update (DECISIONS.md D38). Margin checks GitHub's latest release a short while
//! after launch and then every six hours, downloads a newer version in the background,
//! and says so. The update installs when you choose "Restart to update", or when you
//! quit Margin. It never installs or restarts during a recording.
//!
//! On Windows only the copy from the NSIS installer updates itself (`win::installed_by_setup`).
//! The Microsoft Store updates the Store package, and a Store build must not update
//! itself (D61). A build folder has nothing to update. In those cases `status` says
//! "not supported", the background loop does not start, and Settings does not show the
//! update controls.
//!
//! The download is a `.app.tar.gz` on macOS and the setup exe on Windows, signed with
//! Margin's updater key (minisign). The plugin refuses anything that the public key in
//! tauri.conf.json does not verify.
//!
//! On Windows the plugin starts the setup exe and then ends the process itself. The setup
//! runs with a progress bar only, for the current user, so Windows asks nothing. After
//! "Restart to update" it starts the new version. After Quit it does not.

use crate::{events, prefs, recorder::recorder, tray::APP_NAME};
use serde::Serialize;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use tauri::AppHandle;
use tauri_plugin_updater::{Update, UpdaterExt};

const FIRST_CHECK: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// Points the check at another latest.json (tests, a staging channel). The download
/// must still verify against the built-in public key.
const ENDPOINT_ENV: &str = "MARGIN_UPDATE_ENDPOINT";
/// Test only: install and restart as soon as an update is downloaded.
const AUTO_INSTALL_ENV: &str = "MARGIN_UPDATE_AUTO_INSTALL";
/// The macOS app, and on Windows the copy that the installer installed. Decided once, at
/// run time.
fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        #[cfg(windows)]
        let supported = crate::win::installed_by_setup();
        #[cfg(not(windows))]
        let supported = cfg!(target_os = "macos");
        tracing::info!(supported, "updater");
        supported
    })
}

struct Ready {
    update: Update,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct State {
    ready: Option<Ready>,
    checking: bool,
    last_checked: Option<SystemTime>,
    error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State { ready: None, checking: false, last_checked: None, error: None });

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    /// False in the QA bridge, which has no app to update.
    pub supported: bool,
    pub current: String,
    /// A newer version that is downloaded and ready to install.
    pub ready: Option<String>,
    pub notes: Option<String>,
    pub checking: bool,
    /// Seconds since the last finished check.
    pub checked_secs_ago: Option<u64>,
    pub error: Option<String>,
}

pub fn status() -> UpdateStatus {
    if !supported() {
        return unsupported();
    }
    let s = STATE.lock().unwrap();
    UpdateStatus {
        supported: true,
        current: env!("CARGO_PKG_VERSION").into(),
        ready: s.ready.as_ref().map(|r| r.update.version.clone()),
        notes: s.ready.as_ref().and_then(|r| r.update.body.clone()),
        checking: s.checking,
        checked_secs_ago: s.last_checked.and_then(|t| t.elapsed().ok()).map(|d| d.as_secs()),
        error: s.error.clone(),
    }
}

/// The status the QA bridge reports: no updater there.
pub fn unsupported() -> UpdateStatus {
    UpdateStatus {
        supported: false,
        current: env!("CARGO_PKG_VERSION").into(),
        ready: None,
        notes: None,
        checking: false,
        checked_secs_ago: None,
        error: None,
    }
}

pub fn ready_version() -> Option<String> {
    STATE.lock().unwrap().ready.as_ref().map(|r| r.update.version.clone())
}

/// The background loop: a first check soon after launch, then one every six hours.
pub fn spawn(app: &AppHandle) {
    if !supported() {
        return;
    }
    let app = app.clone();
    std::thread::Builder::new()
        .name("margin-updater".into())
        .spawn(move || {
            std::thread::sleep(FIRST_CHECK);
            loop {
                if !prefs::load().no_auto_update {
                    check(&app);
                }
                std::thread::sleep(EVERY);
            }
        })
        .expect("spawn updater");
}

/// Look for a newer version and download it. Safe to call from any thread; a second
/// call while one runs returns at once.
pub fn check(app: &AppHandle) -> UpdateStatus {
    if !supported() {
        return unsupported();
    }
    {
        let mut s = STATE.lock().unwrap();
        if s.checking || s.ready.is_some() {
            drop(s);
            return status();
        }
        s.checking = true;
        s.error = None;
    }
    events::emit("update-status", status());
    let result = tauri::async_runtime::block_on(find_and_download(app));
    {
        let mut s = STATE.lock().unwrap();
        s.checking = false;
        s.last_checked = Some(SystemTime::now());
        match result {
            Ok(Some(ready)) => {
                tracing::info!(version = %ready.update.version, "update downloaded");
                s.ready = Some(ready);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "update check failed");
                s.error = Some(error);
            }
        }
    }
    let now = status();
    events::emit("update-status", now.clone());
    if now.ready.is_some() {
        events::refresh_tray();
        if std::env::var_os(AUTO_INSTALL_ENV).is_some() {
            let _ = install_and_restart(app);
        }
    }
    now
}

async fn find_and_download(app: &AppHandle) -> Result<Option<Ready>, String> {
    // On Windows the plugin ends the process after it starts the setup. Remove the tray
    // icon first, as a normal exit does.
    let handle = app.clone();
    let mut builder = app.updater_builder().on_before_exit(move || handle.cleanup_before_exit());
    if let Ok(url) = std::env::var(ENDPOINT_ENV) {
        let url = url.parse().map_err(|e| format!("{ENDPOINT_ENV}: {e}"))?;
        builder = builder.endpoints(vec![url]).map_err(|e| e.to_string())?;
    }
    let updater = builder.build().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(friendly)? else {
        return Ok(None);
    };
    let bytes = update.download(|_, _| {}, || {}).await.map_err(friendly)?;
    Ok(Some(Ready { update, bytes }))
}

fn friendly(error: tauri_plugin_updater::Error) -> String {
    use tauri_plugin_updater::Error as E;
    match error {
        E::Reqwest(_) | E::Network(_) => "Couldn't reach GitHub to check for updates.".into(),
        E::Minisign(_) | E::SignatureUtf8(_) => format!("The update's signature didn't match, so {APP_NAME} didn't install it."),
        other => other.to_string(),
    }
}

/// "Restart to update": install the downloaded version and start it.
pub fn install_and_restart(app: &AppHandle) -> Result<(), String> {
    no_recording()?;
    // A restart is a Quit, so it asks the D55 question too. The exit has a
    // code, which the ExitRequested handler in main.rs lets through without asking.
    if !crate::processing::confirm_quit(app) {
        return Ok(());
    }
    // A recording can start while the question is open.
    no_recording()?;
    // On Windows `install` does not return: the setup starts the new version.
    install(true)?;
    // The install takes a moment, and a recording can start in it too. Never lose one.
    recorder().finish_before_exit(Duration::from_secs(120));
    // Not `app.restart()`: it starts the new Margin beside the old one, and the Dock then
    // makes a second icon (relaunch.rs, D139).
    #[cfg(target_os = "macos")]
    match crate::relaunch::after_exit() {
        Ok(()) => {
            app.exit(0);
            return Ok(());
        }
        Err(error) => tracing::warn!(%error, "the helper that opens the new version did not start"),
    }
    app.restart();
}

fn no_recording() -> Result<(), String> {
    if recorder().is_recording() {
        return Err(format!("Stop the recording first. {APP_NAME} updates once it's saved."));
    }
    Ok(())
}

/// Quitting with an update downloaded installs it, so the next launch is the new one.
pub fn install_on_quit() {
    if recorder().is_recording() || STATE.lock().unwrap().ready.is_none() {
        return;
    }
    if let Err(error) = install(false) {
        tracing::warn!(%error, "update not installed on quit");
    }
}

/// `restart` matters on Windows only: whether the setup starts the app when it is done.
fn install(restart: bool) -> Result<(), String> {
    let Some(ready) = STATE.lock().unwrap().ready.take() else {
        return Err("No update is ready.".into());
    };
    tracing::info!(version = %ready.update.version, restart, "installing update");
    let update = ready.update.restart_after_install(restart);
    update.install(&ready.bytes).map_err(|e| format!("The update couldn't be installed: {e}"))
}
