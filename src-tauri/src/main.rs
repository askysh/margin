#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
mod appname;
mod added;
mod addedlist;
mod adts;
mod aftermeeting;
mod applespeech;
mod audio;
mod brain;
mod audiofile;
mod calendar;
mod calendar_access;
mod calendar_lookup;
mod calendar_watch;
mod calldetect;
mod capturelog;
mod capturenotice;
mod capturewatch;
mod chat;
#[cfg(target_os = "macos")]
mod chip;
// The same calls on Windows (D119).
#[cfg(windows)]
#[path = "chip_win.rs"]
mod chip;
mod chip_rules;
mod claude_job;
mod commands;
mod conflicts;
mod connect;
mod connections;
mod corecfg;
mod decode;
#[cfg(test)]
mod coresrc;
mod datewords;
mod devcli;
mod devserve;
mod events;
mod extras;
mod folders;
mod forget;
mod frontmatter;
mod fsutil;
mod fswatch;
mod growing;
mod hinttitle;
mod homenotes;
mod inbox;
mod jobfacts;
mod jsonedit;
mod keepaudio;
mod launch;
mod library;
mod localaudio;
mod meaning;
mod locks;
mod logs;
mod loudness;
mod micwatch;
mod micwatch_mac;
mod missingaudio;
mod modellock;
mod mcp;
mod mcp_guard;
mod mcp_tools;
mod models;
mod moves;
#[cfg(target_os = "macos")]
mod notepad;
// The notepad view with Tauri's own window calls, in place of AppKit.
#[cfg(not(target_os = "macos"))]
#[path = "notepad_plain.rs"]
mod notepad;
mod nooverwrite;
mod notify;
mod ollama_proxy;
mod opusfile;
mod paths;
mod people;
mod permissions;
mod piece_cut;
mod placement;
mod power;
mod prefs;
mod processing;
mod recorder;
mod recordingname;
mod records;
#[cfg(target_os = "macos")]
mod relaunch;
mod reset;
mod rolling;
mod screens;
mod screenshare;
mod scrub;
mod shortcut;
mod silencewatch;
mod speakers;
mod summaries;
mod summary_queue;
mod syncfolder;
mod titles;
mod tray;
mod trashcan;
mod updater;
mod voicenote;
mod wall;
mod wavfile;
#[cfg(windows)]
mod win;

use tauri::{Emitter, Manager, RunEvent, WindowEvent};

fn main() {
    // Before anything reads or writes the user's data: `margin --version` must not start
    // a second copy of the app (launch.rs).
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if let launch::Launch::Print(text) = launch::launch(&args) {
        println!("{text}");
        return;
    }
    // minutes-core re-executes this binary for a few sandboxed worker roles, with arguments
    // of its own. It marks them in the environment, and they inherit the parent's folders.
    if let Some(code) = minutes_core::graph_worker::maybe_run_policy_projection_worker() {
        std::process::exit(code);
    }
    if let Some(code) = minutes_core::audio_decode_worker::maybe_run_audio_decode_worker() {
        std::process::exit(code);
    }
    // The MCP server for a Claude program (mcp.rs, D113). Before anything that makes a
    // folder, writes a log or starts the app: it only reads, and its output is the protocol.
    if args.first().map(String::as_str) == Some(mcp::FLAG) {
        paths::point_core();
        minutes_core::exit_without_cxx_teardown(mcp::run(&args));
    }
    // The uninstaller of the Windows installer asks for this (installer.nsh). The settings and
    // the meetings stay.
    if args.first().map(String::as_str) == Some(calendar::secrets::FORGET_FLAG) {
        std::process::exit(i32::from(calendar::secrets::forget_all().is_err()));
    }
    // A question to Claude (claude_job.rs). Its environment is ready, so nothing changes it.
    #[cfg(windows)]
    if args.first().map(String::as_str) == Some(claude_job::HOLD_FLAG) {
        std::process::exit(claude_job::hold());
    }
    // Isolate minutes-core from any other Minutes install before anything reads its env.
    paths::install_env();
    // Before any thread starts, and before Whisper looks for a graphics card.
    #[cfg(windows)]
    if prefs::load().no_gpu {
        win::whisper_on_cpu();
    }

    minutes_core::install_whisper_logging_hooks();
    init_logging();
    extend_path();
    let worker = std::env::args().any(|a| a == processing::WORKER_FLAG);
    let dev = std::env::args().nth(1).as_deref() == Some("--dev");
    // One summary, as one Claude account (claude_job.rs).
    if std::env::args().nth(1).as_deref() == Some(claude_job::FLAG) {
        minutes_core::exit_without_cxx_teardown(claude_job::child());
    }
    // One part of a summary, on its way from core to `claude` (claude_job.rs).
    if std::env::args().nth(1).as_deref() == Some(claude_job::RELAY_FLAG) {
        minutes_core::exit_without_cxx_teardown(claude_job::relay());
    }
    if std::env::args().nth(1).as_deref() == Some(aftermeeting::FLAG) {
        minutes_core::exit_without_cxx_teardown(aftermeeting::child(&args[1..]));
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        core = env!("MARGIN_CORE_LABEL"),
        pid = std::process::id(),
        role = if worker { "worker" } else if dev { "dev" } else { "app" },
        "Margin started"
    );

    if worker {
        extras::use_state_cwd();
        minutes_core::exit_without_cxx_teardown(processing::run_worker_mode());
    }
    if args.first().map(String::as_str) == Some("--dev") {
        minutes_core::exit_without_cxx_teardown(devcli::run(&args[1..]));
    }
    extras::use_state_cwd();
    // Opened by "Open at login": start in the menu bar only.
    let at_login = args.iter().any(|a| a == extras::LOGIN_ARG);
    // Two apps with one data folder would each know only their own runs and drafts (D107).
    let Some(_one_app) = locks::one_app(at_login) else {
        tracing::info!("Margin runs already; asked it to show its window");
        return;
    };

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(shortcut::plugin())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            let handle = app.handle().clone();
            let sink = handle.clone();
            events::set_sink(Box::new(move |name, payload| route(&sink, name, payload)));
            apply_text_size(&handle);
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "macos")]
                {
                    use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
                    let _ = apply_vibrancy(&window, NSVisualEffectMaterial::Sidebar, None, None);
                }
                // WebView2 is a browser: turn off the reload key and the browser context menu.
                #[cfg(windows)]
                win::tame_webview(&window);
                let _ = window.set_content_protected(screenshare::hidden());
                let _ = if at_login { window.hide() } else { window.show() };
                // The notepad view follows the width (D57). Log the first size, so a window
                // that opens narrow can be explained.
                if let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) {
                    tracing::info!(width = size.width as f64 / scale, height = size.height as f64 / scale, "main window opened");
                }
            }
            notepad::install_menu(&handle)?;
            tray::init(&handle)?;
            notify::init(&handle);
            shortcut::refresh(&handle);
            locks::watch_show_requests();
            moves::recover();
            localaudio::recover();
            capturelog::settle_at_launch();
            summaries::recover_notes_drafts();
            added::recover();
            processing::spawn_watcher();
            fswatch::start();
            // The meaning index catches up with meetings changed while Margin was closed.
            meaning::index_in_background();
            // Meetings whose first summary failed get another try (D218).
            summary_queue::start();
            inbox::spawn();
            // A model that this version needs and an earlier one did not, such as the live
            // transcript model for Best (D52), downloads in the background.
            if prefs::load().onboarding_complete && !models::all_installed(&corecfg::load()) {
                if let Err(error) = models::download_missing() {
                    tracing::warn!(%error, "could not start the model download");
                }
            }
            calldetect::spawn();
            calendar::start();
            calendar_watch::spawn();
            updater::spawn(&handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                // Closing the window keeps Margin in the menu bar (and any recording going).
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    let _ = window.hide();
                    chip::sync(window.app_handle());
                }
                // Minimize, restore and focus changes can show or hide the window. The
                // recorder's tick also checks, for changes with no event, such as ⌘H.
                WindowEvent::Focused(_) => chip::sync(window.app_handle()),
                WindowEvent::Resized(_) => {
                    chip::sync(window.app_handle());
                    notepad::sync_menu(window.app_handle());
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::tauri_cmds::boot,
            commands::tauri_cmds::save_settings,
            commands::tauri_cmds::settings_options,
            commands::tauri_cmds::login_state,
            commands::tauri_cmds::save_app_prefs,
            commands::tauri_cmds::folder_choices,
            commands::tauri_cmds::folder_sync_service,
            commands::tauri_cmds::complete_onboarding,
            commands::tauri_cmds::models_status,
            commands::tauri_cmds::download_models,
            commands::tauri_cmds::local_model_status,
            commands::tauri_cmds::add_local_model,
            commands::tauri_cmds::permissions_state,
            commands::tauri_cmds::request_permission,
            commands::tauri_cmds::open_privacy_settings,
            commands::tauri_cmds::summary_backends,
            commands::tauri_cmds::brain_state,
            commands::tauri_cmds::pull_brain_model,
            commands::tauri_cmds::vocabulary,
            commands::tauri_cmds::save_vocabulary,
            commands::tauri_cmds::start_recording,
            commands::tauri_cmds::stop_recording,
            commands::tauri_cmds::recorder_view,
            commands::tauri_cmds::hold_recording,
            commands::tauri_cmds::set_mic_muted,
            commands::tauri_cmds::snap_screen,
            commands::tauri_cmds::shrink_to_chip,
            commands::tauri_cmds::toggle_notepad,
            commands::tauri_cmds::chip_open_notes,
            commands::tauri_cmds::chip_stop,
            commands::tauri_cmds::start_calendar_notes,
            commands::tauri_cmds::calendar_state,
            commands::tauri_cmds::refresh_calendars,
            commands::tauri_cmds::set_calendar_on,
            commands::tauri_cmds::set_system_calendars,
            commands::tauri_cmds::add_calendar_link,
            commands::tauri_cmds::replace_calendar_link,
            commands::tauri_cmds::remove_calendar_source,
            commands::tauri_cmds::open_google_connections,
            commands::tauri_cmds::pick_live_meeting,
            commands::tauri_cmds::dismiss_live_question,
            commands::tauri_cmds::meeting_question,
            commands::tauri_cmds::answer_question,
            commands::tauri_cmds::dismiss_question,
            commands::tauri_cmds::set_calendar,
            commands::tauri_cmds::google_sign_in,
            commands::tauri_cmds::cancel_sign_in,
            chip::chip_hello,
            chip::chip_width,
            chip::chip_drag_start,
            chip::chip_drag,
            chip::chip_drag_end,
            chip::chip_nudge,
            chip::chip_release_focus,
            commands::tauri_cmds::set_draft_notes,
            commands::tauri_cmds::set_recording_title,
            commands::tauri_cmds::discard_orphaned_draft,
            commands::tauri_cmds::home_notes,
            commands::tauri_cmds::dismiss_home_note,
            commands::tauri_cmds::kept_audio_to_meeting,
            commands::tauri_cmds::list_jobs,
            commands::tauri_cmds::live_draft,
            commands::tauri_cmds::retry_job,
            commands::tauri_cmds::today_events,
            commands::tauri_cmds::dismiss_job,
            commands::tauri_cmds::job_facts,
            commands::tauri_cmds::meeting_facts,
            commands::tauri_cmds::diagnostics_text,
            commands::tauri_cmds::list_meetings,
            commands::tauri_cmds::read_meeting,
            commands::tauri_cmds::add_recordings,
            commands::tauri_cmds::note_to_meeting,
            commands::tauri_cmds::phone_inbox,
            commands::tauri_cmds::phone_inbox_on,
            commands::tauri_cmds::phone_inbox_off,
            commands::tauri_cmds::save_notes,
            commands::tauri_cmds::drop_typed_notes,
            commands::tauri_cmds::search_meetings,
            commands::tauri_cmds::set_meeting_title,
            commands::tauri_cmds::trash_meeting,
            commands::tauri_cmds::removed_lines,
            commands::tauri_cmds::put_lines_back,
            commands::tauri_cmds::conflict_pair,
            commands::tauri_cmds::keep_conflict,
            commands::tauri_cmds::knowledge_review,
            commands::tauri_cmds::knowledge_decide,
            commands::tauri_cmds::knowledge_merge,
            commands::tauri_cmds::meaning_state,
            commands::tauri_cmds::set_meaning_search,
            commands::tauri_cmds::download_meaning_model,
            commands::tauri_cmds::reveal_in_finder,
            commands::tauri_cmds::open_third_party_notices,
            commands::tauri_cmds::open_in_obsidian,
            commands::tauri_cmds::rename_speaker,
            commands::tauri_cmds::summarize_meeting,
            commands::tauri_cmds::desk_command,
            commands::tauri_cmds::set_action_item,
            audio::meeting_audio,
            commands::tauri_cmds::list_voices,
            commands::tauri_cmds::forget_voice,
            commands::tauri_cmds::reset_preview,
            commands::tauri_cmds::reset_app,
            commands::tauri_cmds::chat_status,
            commands::tauri_cmds::chat_thread,
            commands::tauri_cmds::chat_send,
            commands::tauri_cmds::chat_stop,
            commands::tauri_cmds::chat_clear,
            commands::tauri_cmds::folders_state,
            commands::tauri_cmds::create_folder,
            commands::tauri_cmds::rename_folder,
            commands::tauri_cmds::set_folder_color,
            commands::tauri_cmds::set_folder_on_home,
            commands::tauri_cmds::set_folder_rules,
            commands::tauri_cmds::set_folder_claude,
            commands::tauri_cmds::connect_state,
            commands::tauri_cmds::connect_plan,
            commands::tauri_cmds::connect_claude,
            commands::tauri_cmds::disconnect_claude,
            commands::tauri_cmds::old_claude_entries,
            commands::tauri_cmds::remove_old_claude_entry,
            commands::tauri_cmds::delete_folder,
            commands::tauri_cmds::move_meetings,
            commands::tauri_cmds::undo_moves,
            commands::tauri_cmds::folder_matches,
            commands::tauri_cmds::sort_into_folder,
            commands::tauri_cmds::claude_accounts,
            commands::tauri_cmds::add_claude_dir,
            update_status,
            check_updates,
            install_update,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Margin");

    app.run(|app, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => tray::show_main(app),
        RunEvent::ExitRequested { api, code, .. } => {
            // Cmd-Q while recording or processing: save the meeting and ask first, off the
            // main thread (tray::quit). `code` is set when tray::quit itself exits.
            if code.is_none() && (recorder::recorder().is_recording() || processing::busy()) {
                api.prevent_exit();
                let app = app.clone();
                std::thread::spawn(move || tray::quit(&app));
            }
        }
        // Quitting with an update downloaded installs it (not during a recording).
        RunEvent::Exit => updater::install_on_quit(),
        _ => {}
    });
}

#[tauri::command]
fn update_status() -> updater::UpdateStatus {
    updater::status()
}

#[tauri::command]
async fn check_updates(app: tauri::AppHandle) -> updater::UpdateStatus {
    tauri::async_runtime::spawn_blocking(move || updater::check(&app)).await.unwrap_or_else(|_| updater::status())
}

#[tauri::command]
async fn install_update(app: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || updater::install_and_restart(&app)).await.map_err(|e| e.to_string())?
}

/// The text size of Settings → General, as a zoom of the main window (D126). The recording
/// chip is another window and keeps its size.
fn apply_text_size(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if let Err(error) = window.set_zoom(prefs::load().zoom()) {
            tracing::warn!(%error, "the text size was not applied");
        }
    }
}

/// Where a backend event goes in the app: host actions (menu bar, shortcut, system
/// notifications) are handled here; everything else goes to the window.
fn route(app: &tauri::AppHandle, name: &str, payload: serde_json::Value) {
    match name {
        events::TRAY_REFRESH => tray::refresh(app),
        events::SHORTCUT_REFRESH => shortcut::refresh(app),
        events::SCREEN_SHARE_REFRESH => screenshare::apply(app),
        events::SHOW_MAIN => tray::show_main(app),
        events::NOTIFY => {
            if let Ok(notice) = serde_json::from_value(payload) {
                notify::show(app, notice);
            }
        }
        _ => {
            match name {
                // A new text size, from Settings or from its keys.
                "app-prefs" => apply_text_size(app),
                events::SHRINK_TO_CHIP => chip::shrink(app),
                events::NOTEPAD_TOGGLE => notepad::toggle(app),
                events::OPEN_LIVE => tray::show_main(app),
                "recorder" => chip::sync(app),
                "recorder-tick" => {
                    tray::tick(app, payload["elapsed_secs"].as_u64().unwrap_or(0));
                    chip::sync(app);
                }
                _ => {}
            }
            let _ = app.emit(name, payload);
        }
    }
}

fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let dir = paths::state_dir().join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let filter = EnvFilter::try_new(logs::filter(std::env::var("MARGIN_LOG").ok())).unwrap_or_else(|_| EnvFilter::new(logs::filter(None)));
    let log_path = dir.join("margin.log");
    let worker = std::env::args().any(|a| a == processing::WORKER_FLAG);
    let dev = std::env::args().nth(1).is_some_and(|a| a == "--dev" || a == claude_job::FLAG || a == claude_job::RELAY_FLAG || a == aftermeeting::FLAG);
    // Only the app rotates the log, as it starts. A worker or a dev command that starts
    // later would rotate the file under a running app.
    if !worker && !dev {
        logs::rotate(&log_path, logs::MAX_BYTES, logs::KEEP);
    }
    let file = logs::open_private(&log_path).ok();
    if worker {
        init_worker_logging(filter, file);
    } else {
        init_app_logging(filter, file);
    }
}

/// The app logs to its file, and hears core's warning before a silent recording stops
/// (silencewatch.rs).
fn init_app_logging(filter: tracing_subscriber::EnvFilter, file: Option<std::fs::File>) {
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, Layer};
    let log = tracing_subscriber::fmt::layer().with_ansi(false).with_writer(log_writer(file)).with_filter(filter);
    let (silence, only_core) = silencewatch::app_layer();
    tracing_subscriber::registry().with(log).with(silence.with_filter(only_core)).init();
}

/// The worker logs as the app does, and counts what core says about the pieces it was
/// offered (jobfacts.rs). The counting layer has its own filter, so `MARGIN_LOG` cannot
/// hide the two events from it.
fn init_worker_logging(filter: tracing_subscriber::EnvFilter, file: Option<std::fs::File>) {
    use tracing_subscriber::{filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt, Layer};
    let log = tracing_subscriber::fmt::layer().with_ansi(false).with_writer(log_writer(file)).with_filter(filter);
    let counts = jobfacts::worker_layer().with_filter(filter_fn(|meta| meta.target() == jobfacts::CHECKPOINT_TARGET));
    tracing_subscriber::registry().with(log).with(counts).init();
}

/// The log file, or stderr when it does not open.
fn log_writer(file: Option<std::fs::File>) -> tracing_subscriber::fmt::writer::BoxMakeWriter {
    use tracing_subscriber::fmt::writer::BoxMakeWriter;
    match file {
        Some(file) => BoxMakeWriter::new(std::sync::Mutex::new(file)),
        None => BoxMakeWriter::new(std::io::stderr),
    }
}

/// Windows: a program started from the Start menu has the full PATH of the account. Add
/// the two places where `claude` installs, for a PATH that an installer has not changed
/// yet. Windows separates PATH entries with a semicolon, so the standard library splits it.
#[cfg(windows)]
fn extend_path() {
    let mut parts: Vec<std::path::PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let npm = dirs::data_dir().map(|d| d.join("npm"));
    for extra in [Some(paths::home().join(".local").join("bin")), npm].into_iter().flatten() {
        if !parts.contains(&extra) {
            parts.push(extra);
        }
    }
    if let Ok(path) = std::env::join_paths(parts) {
        std::env::set_var("PATH", path);
    }
}

/// Finder-launched apps get PATH=/usr/bin:/bin:/usr/sbin:/sbin. Summary agents (claude) and
/// ffmpeg usually live elsewhere.
#[cfg(not(windows))]
fn extend_path() {
    let home = paths::home();
    let mut parts: Vec<String> = std::env::var("PATH").unwrap_or_default().split(':').map(String::from).collect();
    for extra in [
        "/opt/homebrew/bin".to_string(),
        "/usr/local/bin".to_string(),
        home.join(".local/bin").display().to_string(),
    ] {
        if !parts.contains(&extra) {
            parts.push(extra);
        }
    }
    std::env::set_var("PATH", parts.join(":"));
}
