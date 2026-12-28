//! The operations the UI can ask for. Each is a plain function (`ops::*`). The Tauri
//! commands below run them on the blocking pool so the UI thread stays free, and the
//! `--dev serve` QA bridge calls the same functions over HTTP.

use crate::recorder::{recorder, Kind, RecorderView, Stopped};
use crate::{calendar, chat, claude_job, connect, connections, corecfg, extras, folders, forget, library, models, moves, paths, permissions, placement, prefs, processing, reset, speakers, summaries, wall};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub type Res<T> = Result<T, String>;

pub mod ops {
    use super::*;

    #[derive(Serialize)]
    pub struct Boot {
        onboarded: bool,
        settings: corecfg::AppSettings,
        prefs: prefs::AppPrefs,
        recorder: RecorderView,
        upstream_tag: &'static str,
        version: &'static str,
    }

    pub fn boot() -> Res<Boot> {
        // Each load of the window's page calls boot: a launch, a reload, a Reset.
        tracing::info!("window page loaded (boot)");
        Ok(Boot {
            onboarded: prefs::load().onboarding_complete && corecfg::exists(),
            settings: current_settings(),
            prefs: prefs::load().app(),
            recorder: recorder().view(),
            upstream_tag: env!("MARGIN_CORE_LABEL"),
            version: env!("CARGO_PKG_VERSION"),
        })
    }

    pub fn save_settings(settings: corecfg::AppSettings) -> Res<corecfg::AppSettings> {
        static SAVING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one_at_a_time = SAVING.lock().unwrap_or_else(|e| e.into_inner());
        let first_save = !corecfg::exists();
        let mut cfg = corecfg::load();
        let before = corecfg::settings(&cfg);
        corecfg::apply(&mut cfg, &settings)?;
        // Margin keeps this switch in its own prefs (D54). `save` copies it into the config.
        if let Some(on) = settings.hide_from_screen_share {
            let mut p = prefs::load();
            p.hide_from_screen_share = on;
            prefs::save(&p)?;
        }
        // Onboarding saves your name before you choose a folder. Don't create the default
        // folder until it has actually been chosen.
        // After that, only a new choice makes a folder. A folder that is gone stays gone, and the
        // start page says so (homenotes.rs).
        let chosen = !prefs::load().onboarding_complete || before.output_dir != cfg.output_dir.display().to_string();
        if chosen && !(first_save && cfg.output_dir == paths::default_output_dir()) {
            std::fs::create_dir_all(&cfg.output_dir).map_err(|e| format!("Can't use that folder: {e}"))?;
        }
        corecfg::save(&mut cfg)?;
        extras::apply(&settings)?;
        if settings.keep_audio_days.is_some() && settings.keep_audio_days != before.keep_audio_days {
            corecfg::audio_cleanup(&cfg);
        }
        if settings.hide_from_screen_share.is_some() && settings.hide_from_screen_share != before.hide_from_screen_share {
            crate::events::emit(crate::events::SCREEN_SHARE_REFRESH, settings.hide_from_screen_share);
        }
        Ok(current_settings())
    }

    /// The Startup switch again, after the person looked at Windows Settings.
    pub fn login_state() -> Res<extras::LoginState> {
        Ok(extras::login_state())
    }

    pub fn current_settings() -> corecfg::AppSettings {
        extras::fill(corecfg::settings(&corecfg::load()))
    }

    #[derive(Serialize)]
    pub struct SettingsOptions {
        languages: Vec<Language>,
        input_devices: Vec<String>,
        silence_stop_minutes: &'static [u64],
        keep_audio_days: &'static [u32],
        local_audio_dir: String,
    }

    #[derive(Serialize)]
    pub struct Language {
        code: &'static str,
        name: &'static str,
    }

    /// The choices Settings offers. Listing input devices reads Core Audio's device list
    /// only; it opens no device, so it raises no permission prompt.
    pub fn settings_options() -> Res<SettingsOptions> {
        let mut languages: Vec<Language> = corecfg::LANGUAGES.iter().map(|&(code, name)| Language { code, name }).collect();
        languages.sort_by_key(|l| l.name);
        let input_devices = input_devices();
        Ok(SettingsOptions {
            languages,
            input_devices,
            silence_stop_minutes: corecfg::SILENCE_STOP_CHOICES,
            keep_audio_days: corecfg::KEEP_AUDIO_CHOICES,
            local_audio_dir: paths::local_audio_dir().display().to_string(),
        })
    }

    /// The microphones macOS lists. Core Audio can stall for a long time while it looks
    /// for devices (an iPhone's Continuity mic, for one), and Settings waits for this
    /// list. So the lookup runs on its own thread, and after 2 s the last list is used.
    fn input_devices() -> Vec<String> {
        use std::sync::{mpsc, Mutex};
        static LAST: Mutex<Vec<String>> = Mutex::new(Vec::new());
        static LOOKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let (tx, rx) = mpsc::channel();
        if !LOOKING.swap(true, std::sync::atomic::Ordering::SeqCst) {
            std::thread::spawn(move || {
                let found: Vec<String> = minutes_core::capture::list_devices_categorized()
                    .into_iter()
                    .filter(|d| d.category == minutes_core::capture::DeviceCategory::Microphone)
                    .map(|d| d.name)
                    .collect();
                *LAST.lock().unwrap() = found.clone();
                LOOKING.store(false, std::sync::atomic::Ordering::SeqCst);
                let _ = tx.send(found);
            });
        }
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or_else(|_| LAST.lock().unwrap().clone())
    }

    pub fn save_app_prefs(prefs: prefs::AppPrefs) -> Res<prefs::AppPrefs> {
        let mut p = prefs::load();
        p.mute_cues = !prefs.sound_cues;
        p.record_shortcut = prefs.record_shortcut;
        p.no_auto_update = !prefs.auto_update;
        p.no_recording_chip = !prefs.recording_chip;
        p.no_gpu = !prefs.use_gpu;
        p.no_screen_auto_capture = Some(!prefs.screen_auto_capture);
        p.text_size = Some(crate::prefs::text_size_or_standard(prefs.text_size));
        let locale = Some(prefs.live_transcript.clone()).filter(|l| crate::applespeech::LOCALES.contains(&l.as_str()));
        let new_locale = locale.is_some() && locale != p.live_transcript;
        p.live_transcript = locale.clone();
        prefs::save(&p)?;
        if let Some(locale) = locale.filter(|_| new_locale) {
            // Get the speech assets now, so the first recording does not wait for them.
            std::thread::spawn(move || {
                if let Err(error) = crate::applespeech::install(&locale) {
                    tracing::warn!(%locale, %error, "Apple Speech assets not installed");
                    crate::events::emit("error-toast", format!("Apple Speech is not ready on this Mac, so the live transcript uses Whisper. {error}"));
                }
            });
        }
        crate::events::emit(crate::events::SHORTCUT_REFRESH, ());
        crate::events::emit("app-prefs", p.app());
        Ok(p.app())
    }

    #[derive(Serialize)]
    pub struct FolderChoices {
        default_dir: String,
        obsidian_vaults: Vec<Vault>,
    }

    #[derive(Serialize)]
    pub struct Vault {
        name: String,
        path: String,
    }

    pub fn folder_choices() -> Res<FolderChoices> {
        // Obsidian keeps its list of vaults in its own data folder: %APPDATA% on Windows.
        #[cfg(windows)]
        let registry = dirs::data_dir().unwrap_or_else(paths::home).join("obsidian").join("obsidian.json");
        #[cfg(not(windows))]
        let registry = paths::home().join("Library/Application Support/obsidian/obsidian.json");
        let vaults = std::fs::read(registry)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v["vaults"].as_object().cloned())
            .map(|m| {
                m.values()
                    .filter_map(|v| v["path"].as_str())
                    .filter(|p| std::path::Path::new(p).is_dir())
                    .map(|p| Vault {
                        name: std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                        path: p.to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(FolderChoices { default_dir: paths::default_output_dir().display().to_string(), obsidian_vaults: vaults })
    }

    /// The sync service that holds this folder, so the UI can say that Margin's files
    /// leave this computer (D101). None when the folder is not synced.
    pub fn folder_sync_service(path: String) -> Res<Option<crate::syncfolder::SyncService>> {
        Ok(crate::syncfolder::detect(std::path::Path::new(&path)))
    }

    pub fn complete_onboarding() -> Res<()> {
        let mut p = prefs::load();
        p.onboarding_complete = true;
        prefs::save(&p)?;
        crate::events::refresh_tray();
        crate::events::emit(crate::events::SHORTCUT_REFRESH, ());
        Ok(())
    }

    pub fn models_status() -> Res<Vec<models::ModelFile>> {
        tracing::debug!("models_status");
        Ok(models::required(&corecfg::load()))
    }

    pub fn download_models() -> Res<()> {
        models::download_missing()
    }

    pub fn local_model_status(id: String) -> Res<models::LocalModelStatus> {
        models::local_model_status(&id)
    }

    pub fn add_local_model(id: String, path: String) -> Res<models::LocalModelStatus> {
        tracing::info!("add_local_model {id}");
        models::add_local_model(&id, Path::new(&path))
    }

    pub fn permissions_state() -> Res<permissions::PermissionState> {
        Ok(permissions::state())
    }

    pub fn request_permission(which: String) -> Res<&'static str> {
        Ok(match which.as_str() {
            "microphone" => permissions::request_microphone(),
            "screen-recording" => permissions::request_screen_recording(),
            _ => permissions::request_system_audio(),
        })
    }

    pub fn open_privacy_settings(pane: String) -> Res<()> {
        permissions::open_settings(&pane);
        Ok(())
    }

    /// "Names and words to spell right", for the box that a transcript opens (D128).
    pub fn vocabulary() -> Res<Vec<String>> {
        Ok(extras::vocabulary_terms())
    }

    /// The list alone, so a save from a meeting changes no other setting. The answer is the
    /// list as it is kept.
    pub fn save_vocabulary(words: Vec<String>) -> Res<Vec<String>> {
        extras::set_vocabulary(&words)?;
        Ok(extras::vocabulary_terms())
    }

    pub fn summary_backends() -> Res<summaries::SummaryBackends> {
        Ok(summaries::detect(&corecfg::load().summarization.ollama_url))
    }

    /// The brain model's state (D210). `model` is the one Settings shows, saved or not.
    pub fn brain_state(model: String) -> Res<crate::brain::BrainView> {
        Ok(crate::brain::view(&corecfg::load().summarization.ollama_url, model.trim()))
    }

    /// Download the brain model. Only the Download button calls this.
    pub fn pull_brain_model(model: String) -> Res<crate::brain::BrainView> {
        let url = corecfg::load().summarization.ollama_url;
        crate::brain::pull(&url, model.trim())?;
        Ok(crate::brain::view(&url, model.trim()))
    }

    pub fn start_recording(kind: Kind, title: Option<String>) -> Res<RecorderView> {
        start_recording_of(kind, title, None)
    }

    /// `offer` is the calendar event that the person clicked (calendar_watch.rs).
    pub fn start_recording_of(kind: Kind, title: Option<String>, offer: Option<crate::calendar::Event>) -> Res<RecorderView> {
        let cfg = corecfg::load();
        let mut fallback_notice = None;
        if let Some(file) = models::missing_local_model(&cfg) {
            if models::local_model_fallback(&cfg).is_none() {
                return Err(format!("{} has no download. Copy its file to {}, or choose another model in Settings → Transcription.", file.label, file.dest.display()));
            }
            // Core transcribes with a fallback and its own language (corecfg pins
            // missing_model_fallbacks and missing_model_fallback_language).
            fallback_notice = Some(models::local_model_fallback_notice(&cfg, &file));
        }
        if !models::ready_to_record(&cfg) {
            let missing: Vec<String> = models::required(&cfg).into_iter().filter(|f| !f.installed && !f.live).map(|f| f.label.to_lowercase()).collect();
            return Err(format!("Margin is still getting the {} model. Open Settings → Transcription to see the download.", missing.join(" and ")));
        }
        let view = recorder().start(kind, title, offer)?;
        // Once per recording: a refused or failed start says nothing yet.
        if let Some(notice) = fallback_notice {
            crate::events::notify(notice);
        }
        // However the recording started, the window makes room for the call (D53).
        if prefs::load().recording_chip() {
            crate::events::emit(crate::events::SHRINK_TO_CHIP, ());
        }
        Ok(view)
    }

    /// Record for a calendar offer: a call under the event's title, and its call link when
    /// that is an `https://` link (calendar_watch.rs).
    pub fn start_calendar_notes(offer: crate::events::CalendarOffer) -> Res<RecorderView> {
        crate::calendar_watch::start_notes(&offer)
    }

    pub fn calendar_state() -> Res<calendar::settings::View> {
        Ok(calendar::settings::view())
    }

    /// Settings opened: ask every provider now.
    pub fn refresh_calendars() -> Res<calendar::settings::View> {
        Ok(calendar::settings::refresh())
    }

    pub fn set_calendar_on(on: bool) -> Res<calendar::settings::View> {
        calendar::settings::set_on(on)
    }

    /// The QA bridge and the developer CLI have no app to ask with, so they are refused.
    pub fn set_system_calendars(on: bool) -> Res<calendar::settings::View> {
        calendar::settings::set_system(on, &crate::calendar_access::refuse_in_bridge)
    }

    pub fn add_calendar_link(link: String, name: String) -> Res<calendar::settings::View> {
        calendar::settings::add_link(calendar::net::Wire::of_the_app(), &link, &name)
    }

    pub fn replace_calendar_link(id: String, link: String) -> Res<calendar::settings::View> {
        calendar::settings::replace_link(calendar::net::Wire::of_the_app(), &id, &link)
    }

    pub fn remove_calendar_source(id: String) -> Res<calendar::settings::View> {
        calendar::settings::remove(&id)
    }

    /// Google's page of the apps that can read an account.
    pub fn open_google_connections() -> Res<()> {
        crate::calendar_watch::open_url(calendar::google::CONNECTIONS);
        Ok(())
    }

    /// The user says which meeting the recording is. The answer is the title now.
    pub fn pick_live_meeting(id: String) -> Res<Option<String>> {
        recorder().pick_meeting(&id)
    }

    pub fn dismiss_live_question() -> Res<()> {
        recorder().dismiss_question();
        Ok(())
    }

    /// "Is this Weekly review?", for a finished meeting that started by hand.
    pub fn meeting_question(path: String) -> Res<Option<calendar::suggest::Question>> {
        Ok(calendar::suggest::about(Path::new(&path)))
    }

    /// Yes. `folder` is the id of the folder that the window showed.
    pub fn answer_question(path: String, id: String, folder: Option<String>) -> Res<()> {
        calendar::suggest::answer(Path::new(&path), &id, folder.as_deref())
    }

    pub fn dismiss_question(path: String) -> Res<()> {
        calendar::suggest::dismiss(Path::new(&path));
        Ok(())
    }

    /// Waits until the person is done in the browser. `again` is the id of a source.
    pub fn google_sign_in(again: Option<String>) -> Res<calendar::settings::View> {
        calendar::settings::sign_in(again.as_deref(), crate::calendar_watch::open_url)
    }

    pub fn cancel_sign_in() -> Res<()> {
        calendar::google::cancel();
        Ok(())
    }

    pub fn set_calendar(source: String, calendar: String, on: bool, folder: calendar::sources::Choice) -> Res<calendar::settings::View> {
        crate::calendar::settings::set_calendar(&source, &calendar, on, folder)
    }

    /// The meetings of today that are still to come, for the start page.
    pub fn today_events() -> Res<Vec<crate::events::CalendarOffer>> {
        Ok(crate::calendar_watch::today())
    }

    /// The live view's control: hide the window, so only the chip shows.
    pub fn shrink_to_chip() -> Res<()> {
        crate::events::emit(crate::events::SHRINK_TO_CHIP, ());
        Ok(())
    }

    /// The window's notepad button: enter or leave the notepad view (D57).
    pub fn toggle_notepad() -> Res<()> {
        crate::events::emit(crate::events::NOTEPAD_TOGGLE, ());
        Ok(())
    }

    /// A click on the chip: the window comes back on the live notes.
    pub fn chip_open_notes() -> Res<()> {
        crate::events::emit(crate::events::OPEN_LIVE, ());
        Ok(())
    }

    /// Stop from the chip. The window is hidden, so a failure also goes out as a system
    /// notification. The notes are the ones the live view saved last; it saves them when
    /// the window hides.
    pub fn chip_stop() -> Res<()> {
        match recorder().stop(None, None) {
            Ok(_) => Ok(()),
            // A second click, the menu bar or auto-stop got there first.
            Err(e) if e == crate::recorder::ALREADY_STOPPING || e == "Not recording." => Ok(()),
            Err(e) => {
                crate::events::emit("error-toast", &e);
                crate::events::notify(crate::events::Notice {
                    title: "The recording was not saved".into(),
                    body: e.clone(),
                    meeting: None,
                    call_app: None,
                    job: None,
                    calendar: None,
                });
                Err(e)
            }
        }
    }

    pub fn stop_recording(notes: Option<String>, title: Option<String>) -> Res<Stopped> {
        recorder().stop(notes, title)
    }

    pub fn recorder_view() -> Res<RecorderView> {
        Ok(recorder().view())
    }

    /// Hold (`held` true) or Resume, from the chip, the live view or the menu bar (D205).
    pub fn hold_recording(held: bool) -> Res<RecorderView> {
        if held {
            recorder().hold()
        } else {
            recorder().resume()
        }
    }

    pub fn set_mic_muted(muted: bool) -> Res<RecorderView> {
        recorder().set_mic_muted(muted)
    }

    /// Snap the shared screen now (D207). The first snap asks for Screen Recording.
    pub fn snap_screen() -> Res<crate::capturelog::Snap> {
        crate::screens::snap_now()
    }

    pub fn set_draft_notes(text: String) -> Res<()> {
        recorder().set_notes(text);
        Ok(())
    }

    pub fn set_recording_title(title: Option<String>) -> Res<()> {
        recorder().set_title(title);
        Ok(())
    }

    pub fn discard_orphaned_draft() -> Res<()> {
        let _ = std::fs::remove_file(paths::drafts_dir().join("current.md"));
        Ok(())
    }

    /// What the start page says at its top (homenotes.rs).
    pub fn home_notes() -> Res<crate::homenotes::HomeNotes> {
        Ok(crate::homenotes::view())
    }

    /// `path` null is the message about the meetings folder.
    pub fn dismiss_home_note(path: Option<String>) -> Res<()> {
        crate::homenotes::dismiss(path.as_deref());
        Ok(())
    }

    pub fn kept_audio_to_meeting(path: String) -> Res<crate::added::First> {
        if !models::ready_to_record(&corecfg::load()) {
            return Err("The speech models aren't downloaded yet. Open Settings → Transcription.".into());
        }
        crate::homenotes::make_meeting(&path)
    }

    pub fn list_jobs() -> Res<Vec<processing::JobView>> {
        Ok(processing::job_views())
    }

    pub fn live_draft(job_id: String) -> Res<Vec<crate::recorder::LiveLine>> {
        Ok(processing::live_draft(&job_id))
    }

    pub fn retry_job(id: String) -> Res<()> {
        minutes_core::jobs::requeue_job(&id).map_err(|e| e.to_string())?;
        // The run rewrites the meeting file, so its transcript is cleaned again.
        processing::mark_for_cleaning(&id);
        processing::spawn_worker();
        Ok(())
    }

    /// Hide the notice of a failed job. Core keeps the job and its audio, and a retry still
    /// works. The job watcher sees the changed record and pushes the `jobs` event.
    pub fn dismiss_job(id: String) -> Res<()> {
        minutes_core::jobs::dismiss_job_notice(&id).map_err(|e| e.to_string())?;
        calendar::suggest::forget(&id);
        Ok(())
    }

    /// The facts of a job (jobfacts.rs), or `None` when it has none.
    pub fn job_facts(job_id: String) -> Res<Option<crate::jobfacts::FactsView>> {
        Ok(crate::jobfacts::view(&job_id))
    }

    /// The facts of the newest job that wrote the meeting file at `path`.
    pub fn meeting_facts(path: String) -> Res<Option<crate::jobfacts::FactsView>> {
        Ok(crate::jobfacts::view_for_meeting(&moves::follow(Path::new(&path))))
    }

    /// The facts as plain text lines, with no title, name or file name, for "Copy diagnostics".
    pub fn diagnostics_text(job_id: String) -> Res<Option<String>> {
        Ok(crate::jobfacts::diagnostics_text(&job_id))
    }

    pub fn list_meetings() -> Res<Vec<library::MeetingSummary>> {
        let mut meetings = library::list();
        // A meeting that is still finishing shows the title that was typed after the first piece started (D96).
        let typed = processing::typed_titles();
        if !typed.is_empty() {
            for m in meetings.iter_mut() {
                if let Some((_, title)) = typed.iter().find(|(out, _)| processing::same_file(out, Path::new(&m.path))) {
                    m.title = title.clone();
                }
            }
        }
        Ok(meetings)
    }

    pub fn read_meeting(path: String) -> Res<library::MeetingDetail> {
        // The caller can still have the path from before a move.
        let p = moves::follow(Path::new(&path));
        let path = p.display().to_string();
        let mut detail = library::read(&p)?;
        detail.summarizing = summaries::is_running(&path);
        detail.times = processing::times_for(&p);
        let job = processing::job_for(&p);
        if job.as_ref().is_some_and(processing::made_here) {
            detail.missing = crate::missingaudio::of(&p, detail.summary.date.as_deref().unwrap_or_default());
            detail.capture_notice = detail.capture_notice.and_then(|n| crate::capturenotice::beside(n, &detail.missing));
        }
        let added = job.and_then(|j| crate::added::desk().ledger().for_job(&j.id).cloned());
        if let Some(missing) = added.as_ref().and_then(|e| e.missing.as_ref().map(|m| format!("The file “{}” {m}", e.name))) {
            detail.capture_notice.get_or_insert(missing);
        }
        detail.added_from = added.map(|e| e.name);
        detail.made_from = crate::voicenote::note_of(&p);
        detail.made_into = crate::voicenote::meeting_from(&p);
        if let Some(title) = processing::typed_title_for(&p) {
            detail.summary.title = title;
        }
        // Until the job is done, the file has core's copy of the notes; the draft has yours.
        if let Some(notes) = processing::notes_draft_for(&p) {
            detail.notes = notes;
        } else if let Some(notes) = summaries::notes_draft(&path) {
            detail.notes = notes;
            detail.typed_on = summaries::typed_on(&path);
        }
        Ok(detail)
    }

    /// Add audio files as meetings or Notes (added.rs). One answer for each file.
    pub fn add_recordings(paths: Vec<String>) -> Res<Vec<crate::added::Outcome>> {
        if !models::ready_to_record(&corecfg::load()) {
            return Err("The speech models aren't downloaded yet. Open Settings → Transcription.".into());
        }
        Ok(crate::added::add_all(&paths.into_iter().map(PathBuf::from).collect::<Vec<_>>()))
    }

    /// Make a meeting with speakers from the audio of a Note, or find the one that is there.
    pub fn note_to_meeting(path: String) -> Res<crate::added::First> {
        crate::voicenote::to_meeting(Path::new(&path))
    }

    pub fn phone_inbox() -> Res<crate::inbox::Status> {
        Ok(crate::inbox::status())
    }

    pub fn phone_inbox_on(folder: String, add_existing: Option<bool>) -> Res<crate::inbox::Answer> {
        crate::inbox::turn_on(Path::new(&folder), add_existing)
    }

    pub fn phone_inbox_off() -> Res<crate::inbox::Status> {
        crate::inbox::turn_off()
    }

    /// `loaded` is the content that the view started from. Without it the notes replace the
    /// notes of the file.
    pub fn save_notes(path: String, notes: String, how: Option<summaries::How>, loaded: Option<library::Loaded>) -> Res<library::Saved> {
        moves::at_current(Path::new(&path), |p| {
            library::ensure_inside_output(p)?;
            processing::save_notes(p, &notes, how.unwrap_or(summaries::How::Save), loaded.clone())
        })
    }

    pub fn drop_typed_notes(path: String) -> Res<()> {
        let p = moves::follow(Path::new(&path));
        library::ensure_inside_output(&p)?;
        processing::drop_typed_notes(&p)
    }

    pub fn set_meeting_title(path: String, title: String) -> Res<()> {
        moves::at_current(Path::new(&path), |p| {
            processing::ensure_not_processing(p)?;
            library::set_title(p, &title)?;
            calendar::suggest::named(p);
            Ok(())
        })?;
        crate::events::refresh_tray();
        Ok(())
    }

    pub fn search_meetings(query: String, place: Option<String>) -> Res<library::SearchResults> {
        Ok(library::search(&query, place.as_deref()))
    }

    pub fn trash_meeting(path: String) -> Res<()> {
        // No new summary starts before the file is in the Trash.
        let gate = moves::gate();
        let p = moves::follow(Path::new(&path));
        processing::ensure_not_processing(&p)?;
        library::ensure_inside_output(&p)?;
        // A summary holds the lock of the file for as long as the model writes.
        claude_job::stop_for_move(&p)?;
        processing::settle_notes(&p);
        // Read what the meeting is called while its file is there (forget.rs, D122).
        let places = forget::Places::of_margin();
        let shown = p.display().to_string();
        let others: Vec<String> = library::list().into_iter().filter(|m| m.path != shown).map(|m| m.title).collect();
        let meeting = forget::Meeting::read(&places, &p, &others, corecfg::load().identity.name.as_deref());
        library::trash(&p)?;
        drop(gate);
        summaries::drop_notes_draft(&shown);
        let _ = chat::clear(chat::About::Meeting(&shown));
        for step in forget::forget(&places, &meeting, recorder().is_recording(), moves::gate) {
            tracing::warn!(step, "a meeting in the Trash is still named in Margin's folder");
        }
        crate::events::refresh_tray();
        Ok(())
    }

    /// The lines that the clean-up took out of the transcript, for *Show* (D226).
    pub fn removed_lines(path: String) -> Res<Vec<String>> {
        let p = moves::follow(Path::new(&path));
        library::ensure_inside_output(&p)?;
        Ok(crate::scrub::removed_lines(&p))
    }

    /// *Put back* on a removed line, or on all of them.
    pub fn put_lines_back(path: String, lines: Vec<String>) -> Res<()> {
        moves::at_current(Path::new(&path), |p| {
            library::ensure_inside_output(p)?;
            processing::ensure_not_processing(p)?;
            if summaries::is_running_file(p) {
                return Err(concat!(app_name!(), " is writing the summary. Put the line back when it is done.").into());
            }
            crate::scrub::put_back(p, &lines)?;
            let _ = minutes_core::derived::refresh_derived_views(p, &corecfg::load(), &Default::default());
            Ok(())
        })
    }

    /// Both files of a sync conflict copy, for the compare view (D212).
    pub fn conflict_pair(path: String) -> Res<crate::conflicts::Pair> {
        crate::conflicts::pair(Path::new(&path))
    }

    /// Keeps one file of a conflict pair. The other goes to the Trash. Returns the path the
    /// kept meeting has now.
    pub fn keep_conflict(path: String, keep_copy: bool) -> Res<String> {
        let copy = PathBuf::from(&path);
        if let Some(original) = crate::conflicts::original_of(&copy) {
            processing::ensure_not_processing(&original)?;
            // A summary holds the lock of the file, so the choice would wait as long as the model.
            if summaries::is_running_file(&original) || summaries::is_running_file(&copy) {
                return Err(concat!(app_name!(), " is writing the summary. Choose a file when it is done.").into());
            }
        }
        crate::conflicts::keep(&copy, keep_copy)
    }

    #[derive(Serialize)]
    pub struct KnowledgeReview {
        /// Facts below the confidence threshold that wait for Accept, Edit or Reject.
        facts: Vec<minutes_core::knowledge_review::ReviewItem>,
        /// Names from the library that may be one person. Nothing merges without a click.
        people: Vec<Vec<String>>,
        /// Folders are in use, so there is no wiki (D107, D221).
        folders: bool,
    }

    /// The config for a change to the wiki. A merge reads every meeting of a person and writes one
    /// page, so with folders it would mix them, also with *Hidden* (D107). Keep both until the
    /// change is made.
    fn wiki_config() -> Res<(minutes_core::config::Config, claude_job::BeforeWall)> {
        let cfg = corecfg::load();
        match summaries::wiki_open(&cfg) {
            Some(open) => Ok((cfg, open)),
            None => Err("The knowledge wiki is off. It works only while you have no folders and no hidden meetings.".into()),
        }
    }

    /// Settings → Knowledge → Review (D214). Reads core's review list.
    pub fn knowledge_review() -> Res<KnowledgeReview> {
        let Ok((cfg, _open)) = wiki_config() else {
            return Ok(KnowledgeReview { facts: vec![], people: vec![], folders: folders::load().started });
        };
        let mut names: Vec<String> = library::list().into_iter().flat_map(|m| m.people).collect();
        names.sort();
        names.dedup();
        Ok(KnowledgeReview {
            facts: minutes_core::knowledge_review::pending(&cfg)?,
            people: minutes_core::knowledge_review::suggest_person_merges(&names),
            folders: false,
        })
    }

    /// Accept (with the text shown, edited or not) or reject one fact, through core.
    pub fn knowledge_decide(id: String, accept: bool, text: Option<String>) -> Res<KnowledgeReview> {
        use minutes_core::knowledge_review::Decision;
        let (cfg, _open) = wiki_config()?;
        let decision = if accept { Decision::Accepted { text: text.unwrap_or_default() } } else { Decision::Rejected };
        minutes_core::knowledge_review::decide(&cfg, &id, decision)?;
        knowledge_review()
    }

    /// Files one person's facts under another, through core. Only a click calls this.
    pub fn knowledge_merge(from: String, into: String) -> Res<KnowledgeReview> {
        let (cfg, _open) = wiki_config()?;
        minutes_core::knowledge_review::merge_people(&cfg, &from, &into)?;
        knowledge_review()
    }

    /// Search by meaning: the switch, the helper, the model and the index (D215).
    pub fn meaning_state() -> Res<crate::meaning::MeaningView> {
        Ok(crate::meaning::view())
    }

    pub fn set_meaning_search(on: bool) -> Res<crate::meaning::MeaningView> {
        crate::meaning::set_on(on)
    }

    /// Downloads the meaning model. Only the Download button calls this.
    pub fn download_meaning_model() -> Res<crate::meaning::MeaningView> {
        crate::meaning::download()
    }

    /// Windows: show the file in Explorer.
    #[cfg(windows)]
    pub fn reveal_in_finder(path: String) -> Res<()> {
        crate::win::reveal(&moves::follow(Path::new(&path)));
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn reveal_in_finder(path: String) -> Res<()> {
        let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(moves::follow(Path::new(&path))).spawn();
        Ok(())
    }

    pub fn open_in_obsidian(path: String) -> Res<()> {
        let p = moves::follow(Path::new(&path));
        let path = p.display().to_string();
        library::obsidian_vault_for(&p).ok_or("This meeting isn't inside an Obsidian vault.")?;
        let url = format!("obsidian://open?path={}", percent_encode(&path));
        #[cfg(windows)]
        crate::win::shell_open(&url).map_err(|e| e.to_string())?;
        #[cfg(not(windows))]
        std::process::Command::new("/usr/bin/open").arg(url).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn rename_speaker(path: String, labels: Vec<String>, name: String, remember_voice: bool) -> Res<speakers::RenameResult> {
        moves::at_current(Path::new(&path), |p| {
            processing::ensure_not_processing(p)?;
            speakers::rename(p, &labels, &name, remember_voice)
        })
    }

    /// The post-record command for Margin Desk when it is installed in the usual place, so
    /// Settings → Knowledge can fill it in. Both paths are quoted for the hook's shell.
    pub fn desk_command() -> Res<Option<String>> {
        let desk = paths::home().join("margin-desk").join("bin").join("desk.mjs");
        if !desk.is_file() {
            return Err("Margin Desk is not in ~/margin-desk. Put it there (see its README), then click this again.".into());
        }
        let node = summaries::find_node(&paths::home()).ok_or("Margin can't find Node.js, which Margin Desk needs. Install it (brew install node), then click this again.")?;
        Ok(Some(format!("{} {} run", corecfg::shell_word(&node), corecfg::shell_word(&desk))))
    }

    /// Writes the summary. A move, or a new Claude account for the folder, stops the run, and
    /// it starts again with the folder of that moment (D107).
    pub fn summarize_meeting(path: String) -> Res<()> {
        summarize_meeting_with(path, false, None)
    }

    /// `after_processing`: the automatic first summary of a newly finished meeting. Only it
    /// updates the knowledge wiki, because core appends a log entry on every update, so
    /// Summarize again would add a duplicate line (D70). Only it may replace a machine title
    /// (D92): a title the user typed can match the opening words, and a Summarize they click
    /// must not rename it. `fallback_title`: the title Stop left on a meeting that had none
    /// (D59).
    pub fn summarize_meeting_with(path: String, after_processing: bool, fallback_title: Option<String>) -> Res<()> {
        let mut stopped = false;
        loop {
            match summarize_once(Path::new(&path), after_processing, fallback_title.as_deref()) {
                Ok(true) => return Ok(()),
                Ok(false) => stopped = true,
                // A delete stopped the run, so nobody waits for this summary.
                Err(_) if stopped && !moves::follow(Path::new(&path)).exists() => return Ok(()),
                Err(error) => return Err(error),
            }
        }
    }

    /// False when a move or a delete stopped the run.
    fn summarize_once(path: &Path, after_processing: bool, fallback_title: Option<&str>) -> Res<bool> {
        // Until the run is registered, no meeting moves.
        let gate = moves::gate();
        let p = moves::follow(path);
        library::ensure_inside_output(&p)?;
        processing::ensure_not_processing(&p)?;
        let cfg = corecfg::load();
        let engine = wall::engine(&cfg).map_err(wall::Refusal::message)?;
        if engine == wall::Engine::Off {
            return Err("Summaries are off. Turn on Claude or Ollama in Settings → Summaries.".into());
        }
        if engine == wall::Engine::Ollama {
            let model = &cfg.summarization.ollama_model;
            match summaries::ollama_models(&cfg.summarization.ollama_url) {
                None => return Err("Ollama isn't running. Start the Ollama app, then try again.".into()),
                Some(installed) if !installed.iter().any(|m| m == model || m.trim_end_matches(":latest") == model) => {
                    return Err(format!("Ollama doesn't have the model “{model}”. Pick another in Settings → Summaries."));
                }
                _ => {}
            }
            wall::check_ollama(&cfg, &p).map_err(wall::Refusal::message)?;
        }
        if engine == wall::Engine::Other {
            // Core can start any agent CLI for it, also Claude.
            wall::check_restricted(&p).map_err(wall::Refusal::message)?;
        }
        let grant = match engine {
            wall::Engine::Claude => Some(wall::for_meeting(&p).map_err(wall::Refusal::message)?).filter(|g| !g.is_open()),
            _ => None,
        };
        let Some(_running) = summaries::start(&p.display().to_string()) else {
            return Err(summaries::ALREADY_WRITING.into());
        };
        let registered = claude_job::register(&p);
        let _before_wall = claude_job::before_wall();
        drop(gate);
        let mut interrupted = false;
        // Hold the file's lock while core rewrites the file, so a title or speaker edit
        // waits for it. Notes typed meanwhile go into a draft (summaries::save_notes).
        let report = crate::fsutil::with_file_lock(&p, || {
            // Core writes the whole file, and drops the frontmatter keys it does not know. A
            // recording or a move can stop the run just after that write. So the file, and not
            // only the answer of the run, says if there is a summary to finish.
            let before = crate::fsutil::read_meeting(&p).ok();
            let applied = match claude_job::run(&registered, grant.as_ref(), &p, claude_job::Kind::Summary) {
                claude_job::Outcome::Done { applied, .. } => Ok(applied),
                claude_job::Outcome::Failed(error) => Err(error),
                claude_job::Outcome::Interrupted => {
                    interrupted = true;
                    Ok(false)
                }
            };
            match before {
                Some(before) if applied == Ok(true) || summaries::core_wrote_summary(&p, &before) => {
                    summaries::settle_written_summary(&p, &before);
                    interrupted = false;
                    Ok(true)
                }
                _ => applied,
            }
        });
        if interrupted {
            return Ok(false);
        }
        let applied = report
        .map_err(|e| {
            if cfg.summarization.engine == "ollama" {
                summaries::ollama_failure(&e, cfg.summarization.ollama_timeout_secs / 60, crate::prefs::load().ollama_thinking)
            } else {
                format!("Summary failed: {e}")
            }
        })?;
        if !applied {
            return Err("The summary engine returned nothing. Check that it's running, then try again.".into());
        }
        // The title is its own run, so Summarize again and a move can go on beside it (D107).
        drop((_running, registered, _before_wall));
        summaries::title_from_summary(&p, after_processing, fallback_title);
        // After the title, because core's wiki log is append-only and keeps the title it saw.
        if let Some(_open) = summaries::wiki_open(&cfg).filter(|_| after_processing) {
            let refresh = minutes_core::derived::refresh_derived_views(&p, &cfg, &minutes_core::derived::RefreshOptions { ingest_knowledge: true });
            for warning in refresh.warnings {
                tracing::warn!(%warning, "knowledge wiki update after the summary");
            }
        }
        Ok(true)
    }

    pub fn set_action_item(path: String, index: usize, done: bool, task: Option<String>) -> Res<()> {
        let p = moves::follow(Path::new(&path));
        let path = p.display().to_string();
        processing::ensure_not_processing(&p)?;
        // A summary replaces the action items, so an index from before it names another item.
        if summaries::is_running(&path) {
            return Err(concat!(app_name!(), " is writing the summary. Tick the item when it is done.").into());
        }
        library::set_action_item(&p, index, done, task.as_deref())
    }

    pub fn list_voices() -> Res<Vec<speakers::VoiceProfileView>> {
        Ok(speakers::list_voices())
    }

    pub fn forget_voice(slug: String) -> Res<()> {
        speakers::forget_voice(&slug)
    }

    pub fn reset_preview() -> Res<reset::ResetPreview> {
        Ok(reset::preview())
    }

    pub fn reset_app(options: reset::ResetOptions) -> Res<reset::ResetReport> {
        let report = reset::run(recorder(), &options)?;
        // Prefs are gone: the shortcut is off and the menu has no meetings until setup.
        crate::events::emit(crate::events::SHORTCUT_REFRESH, ());
        crate::events::refresh_tray();
        Ok(report)
    }

    /// The meeting as it is now, for the chat commands: its key comes from its path.
    fn current(meeting: Option<String>) -> Option<String> {
        meeting.map(|p| moves::follow(Path::new(&p)).display().to_string())
    }

    pub fn chat_status(meeting: Option<String>, folder: Option<String>) -> Res<chat::Readiness> {
        Ok(chat::readiness(chat::About::of(current(meeting).as_deref(), folder.as_deref())))
    }

    pub fn chat_thread(meeting: Option<String>, folder: Option<String>) -> Res<chat::Thread> {
        Ok(chat::load(chat::About::of(current(meeting).as_deref(), folder.as_deref())))
    }

    pub fn chat_send(meeting: Option<String>, folder: Option<String>, text: String) -> Res<chat::Thread> {
        chat::send(chat::About::of(current(meeting).as_deref(), folder.as_deref()), &text)
    }

    pub fn chat_stop(meeting: Option<String>, folder: Option<String>) -> Res<()> {
        chat::stop(chat::About::of(current(meeting).as_deref(), folder.as_deref()));
        Ok(())
    }

    pub fn chat_clear(meeting: Option<String>, folder: Option<String>) -> Res<()> {
        chat::clear(chat::About::of(current(meeting).as_deref(), folder.as_deref()))
    }

    #[derive(Serialize)]
    pub struct FoldersState {
        /// The wall is on: each folder says which Claude account may read it.
        started: bool,
        folders: Vec<folders::Folder>,
    }

    pub fn folders_state() -> Res<FoldersState> {
        let store = folders::load();
        Ok(FoldersState { started: store.started, folders: store.folders })
    }

    /// The new folder. The window gets the whole state from `folders_state`.
    pub fn create_folder(name: String, color: String) -> Res<folders::Folder> {
        folders::create(&name, &color)
    }

    pub fn rename_folder(id: String, name: String) -> Res<()> {
        moves::rename_folder(&id, &name)
    }

    pub fn set_folder_color(id: String, color: String) -> Res<()> {
        folders::set_color(&id, &color)
    }

    pub fn set_folder_on_home(id: String, on: bool) -> Res<()> {
        folders::set_on_home(&id, on)
    }

    pub fn set_folder_rules(id: String, rules: Vec<String>) -> Res<()> {
        folders::set_rules(&id, &rules)
    }

    /// `account` null is "No Claude". Another account ends the folder's Claude connections.
    pub fn set_folder_claude(id: String, account: Option<wall::Pick>) -> Res<()> {
        let connections = connect::connections_of(&id);
        wall::choose(&id, account)?;
        connect::remove_dead(&connections);
        Ok(())
    }

    pub fn delete_folder(id: String) -> Res<moves::Report> {
        let connections = connect::connections_of(&id);
        let report = moves::delete_folder(&id)?;
        connect::remove_dead(&connections);
        Ok(report)
    }

    pub fn connect_state(id: String) -> Res<connect::State> {
        connect::state(&id)
    }

    pub fn connect_plan(id: String, program: connections::Program) -> Res<connect::Plan> {
        connect::plan(&id, program)
    }

    pub fn connect_claude(id: String, program: connections::Program) -> Res<()> {
        connect::connect(&id, program)
    }

    /// The answer is a note when the entry stays behind.
    pub fn disconnect_claude(connection: String) -> Res<Option<String>> {
        connect::disconnect(&connection)
    }

    pub fn old_claude_entries() -> Res<Vec<connect::OldEntry>> {
        Ok(connect::old_entries())
    }

    pub fn remove_old_claude_entry(key: String) -> Res<()> {
        connect::remove_old(&key)
    }

    /// `to` is a folder's id, "hidden", "" for Not sorted, or "back" for Unhide.
    pub fn move_meetings(paths: Vec<String>, to: String) -> Res<moves::Report> {
        let target = if to == "back" { moves::Target::Back } else { moves::Target::To(folders::Place::from_id(&to)) };
        moves::move_meetings(&paths, &target)
    }

    pub fn undo_moves(moved: Vec<moves::Moved>) -> Res<moves::Report> {
        moves::undo(&moved)
    }

    /// How many meetings in Not sorted the rules of this folder would take.
    pub fn folder_matches(id: String) -> Res<usize> {
        Ok(placement::preview(&id))
    }

    pub fn sort_into_folder(id: String) -> Res<moves::Report> {
        placement::sort_existing(&id)
    }

    pub fn claude_accounts() -> Res<wall::Accounts> {
        Ok(wall::accounts())
    }

    pub fn add_claude_dir(path: String) -> Res<()> {
        wall::add_config_dir(&path)
    }

    fn percent_encode(s: &str) -> String {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect()
    }
}

/// Dispatch by name with JSON arguments: the `--dev serve` bridge and its UI tests use
/// this. Argument names match what the frontend sends (camelCase, as Tauri expects).
pub fn dispatch(cmd: &str, args: serde_json::Value) -> Res<serde_json::Value> {
    fn arg<T: for<'de> Deserialize<'de>>(args: &serde_json::Value, key: &str) -> Res<T> {
        serde_json::from_value(args.get(key).cloned().unwrap_or(serde_json::Value::Null))
            .map_err(|e| format!("bad argument {key}: {e}"))
    }
    fn out<T: Serialize>(r: Res<T>) -> Res<serde_json::Value> {
        r.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
    }
    let a = &args;
    match cmd {
        "boot" => out(ops::boot()),
        "save_settings" => out(ops::save_settings(arg(a, "settings")?)),
        "settings_options" => out(ops::settings_options()),
        "save_app_prefs" => out(ops::save_app_prefs(arg(a, "prefs")?)),
        // The bridge has no app bundle to update.
        "update_status" | "check_updates" => out(Ok::<_, String>(crate::updater::unsupported())),
        "install_update" => Err("Updates work only in the app.".into()),
        "folder_choices" => out(ops::folder_choices()),
        "folder_sync_service" => out(ops::folder_sync_service(arg(a, "path")?)),
        "complete_onboarding" => out(ops::complete_onboarding()),
        "models_status" => out(ops::models_status()),
        "download_models" => out(ops::download_models()),
        "local_model_status" => out(ops::local_model_status(arg(a, "id")?)),
        "add_local_model" => out(ops::add_local_model(arg(a, "id")?, arg(a, "path")?)),
        "permissions_state" => out(ops::permissions_state()),
        // The QA bridge must never raise a macOS permission prompt.
        "request_permission" => Err("Permission prompts are disabled in the QA bridge.".into()),
        "open_privacy_settings" => Ok(serde_json::Value::Null),
        "summary_backends" => out(ops::summary_backends()),
        "brain_state" => out(ops::brain_state(arg(a, "model")?)),
        "pull_brain_model" => out(ops::pull_brain_model(arg(a, "model")?)),
        "vocabulary" => out(ops::vocabulary()),
        "save_vocabulary" => out(ops::save_vocabulary(arg(a, "words")?)),
        "start_recording" => out(ops::start_recording(arg(a, "kind")?, arg(a, "title")?)),
        "stop_recording" => out(ops::stop_recording(arg(a, "notes")?, arg(a, "title")?)),
        // The bridge never opens a link in a browser.
        "start_calendar_notes" => out(crate::calendar_watch::start_notes_with(&arg(a, "offer")?, |_| {})),
        "calendar_state" => out(ops::calendar_state()),
        "refresh_calendars" => out(ops::refresh_calendars()),
        "set_calendar_on" => out(ops::set_calendar_on(arg(a, "on")?)),
        "set_system_calendars" => out(ops::set_system_calendars(arg(a, "on")?)),
        "add_calendar_link" => out(ops::add_calendar_link(arg(a, "link")?, arg(a, "name")?)),
        "replace_calendar_link" => out(ops::replace_calendar_link(arg(a, "id")?, arg(a, "link")?)),
        "open_google_connections" => out(Ok::<_, String>(crate::events::emit("open-url", calendar::google::CONNECTIONS))),
        "pick_live_meeting" => out(ops::pick_live_meeting(arg(a, "id")?)),
        "dismiss_live_question" => out(ops::dismiss_live_question()),
        "meeting_question" => out(ops::meeting_question(arg(a, "path")?)),
        "answer_question" => out(ops::answer_question(arg(a, "path")?, arg(a, "id")?, arg(a, "folder")?)),
        "dismiss_question" => out(ops::dismiss_question(arg(a, "path")?)),
        "remove_calendar_source" => out(ops::remove_calendar_source(arg(a, "id")?)),
        // The bridge opens no browser. The test does what the person does, at a stand-in.
        "google_sign_in" => out(calendar::settings::sign_in(arg::<Option<String>>(a, "again")?.as_deref(), |url| crate::events::emit("open-url", url))),
        "cancel_sign_in" => out(ops::cancel_sign_in()),
        "set_calendar" => out(ops::set_calendar(arg(a, "source")?, arg(a, "calendar")?, arg(a, "on")?, arg(a, "folder")?)),
        "today_events" => out(ops::today_events()),
        "recorder_view" => out(ops::recorder_view()),
        "hold_recording" => out(ops::hold_recording(arg(a, "held")?)),
        "set_mic_muted" => out(ops::set_mic_muted(arg(a, "muted")?)),
        // A snap can raise the Screen Recording prompt, which the QA bridge must never do.
        "snap_screen" => Err("Screen snapshots work only in the app.".into()),
        "login_state" => out(ops::login_state()),
        "shrink_to_chip" => out(ops::shrink_to_chip()),
        "toggle_notepad" => out(ops::toggle_notepad()),
        "chip_open_notes" => out(ops::chip_open_notes()),
        "chip_stop" => out(ops::chip_stop()),
        // The chip window's own geometry and focus. The bridge has no window: it reports
        // the chip as shown while a recording runs.
        "chip_hello" => Ok(serde_json::Value::Bool(recorder().is_recording())),
        "chip_width" | "chip_drag_start" | "chip_drag" | "chip_drag_end" | "chip_nudge" | "chip_release_focus" => Ok(serde_json::Value::Null),
        "set_draft_notes" => out(ops::set_draft_notes(arg(a, "text")?)),
        "set_recording_title" => out(ops::set_recording_title(arg(a, "title")?)),
        "discard_orphaned_draft" => out(ops::discard_orphaned_draft()),
        "home_notes" => out(ops::home_notes()),
        "dismiss_home_note" => out(ops::dismiss_home_note(arg(a, "path")?)),
        "kept_audio_to_meeting" => out(ops::kept_audio_to_meeting(arg(a, "path")?)),
        "list_jobs" => out(ops::list_jobs()),
        "live_draft" => out(ops::live_draft(arg(a, "jobId")?)),
        "retry_job" => out(ops::retry_job(arg(a, "id")?)),
        "dismiss_job" => out(ops::dismiss_job(arg(a, "id")?)),
        "job_facts" => out(ops::job_facts(arg(a, "jobId")?)),
        "meeting_facts" => out(ops::meeting_facts(arg(a, "path")?)),
        "diagnostics_text" => out(ops::diagnostics_text(arg(a, "jobId")?)),
        "list_meetings" => out(ops::list_meetings()),
        "read_meeting" => out(ops::read_meeting(arg(a, "path")?)),
        "add_recordings" => out(ops::add_recordings(arg(a, "paths")?)),
        "note_to_meeting" => out(ops::note_to_meeting(arg(a, "path")?)),
        "phone_inbox" => out(ops::phone_inbox()),
        "phone_inbox_on" => out(ops::phone_inbox_on(arg(a, "folder")?, arg(a, "addExisting")?)),
        "phone_inbox_off" => out(ops::phone_inbox_off()),
        "save_notes" => out(ops::save_notes(arg(a, "path")?, arg(a, "notes")?, arg(a, "how")?, arg(a, "loaded")?)),
        "drop_typed_notes" => out(ops::drop_typed_notes(arg(a, "path")?)),
        "search_meetings" => out(ops::search_meetings(arg(a, "query")?, arg(a, "place")?)),
        "set_meeting_title" => out(ops::set_meeting_title(arg(a, "path")?, arg(a, "title")?)),
        "trash_meeting" => out(ops::trash_meeting(arg(a, "path")?)),
        "removed_lines" => out(ops::removed_lines(arg(a, "path")?)),
        "put_lines_back" => out(ops::put_lines_back(arg(a, "path")?, arg(a, "lines")?)),
        "conflict_pair" => out(ops::conflict_pair(arg(a, "path")?)),
        "keep_conflict" => out(ops::keep_conflict(arg(a, "path")?, arg(a, "keepCopy")?)),
        "knowledge_review" => out(ops::knowledge_review()),
        "knowledge_decide" => out(ops::knowledge_decide(arg(a, "id")?, arg(a, "accept")?, arg(a, "text")?)),
        "knowledge_merge" => out(ops::knowledge_merge(arg(a, "from")?, arg(a, "into")?)),
        "meaning_state" => out(ops::meaning_state()),
        "set_meaning_search" => out(ops::set_meaning_search(arg(a, "on")?)),
        "download_meaning_model" => out(ops::download_meaning_model()),
        "reveal_in_finder" | "open_in_obsidian" | "open_third_party_notices" => Ok(serde_json::Value::Null),
        "rename_speaker" => out(ops::rename_speaker(arg(a, "path")?, arg(a, "labels")?, arg(a, "name")?, arg(a, "rememberVoice")?)),
        "summarize_meeting" => out(ops::summarize_meeting(arg(a, "path")?)),
        "desk_command" => out(ops::desk_command()),
        "set_action_item" => out(ops::set_action_item(arg(a, "path")?, arg(a, "index")?, arg(a, "done")?, arg(a, "task")?)),
        // The app adds the file to the asset scope; the bridge serves it at /asset.
        "meeting_audio" => out(library::audio_path(&PathBuf::from(arg::<String>(a, "path")?)).map(|p| p.display().to_string())),
        "list_voices" => out(ops::list_voices()),
        "forget_voice" => out(ops::forget_voice(arg(a, "slug")?)),
        "reset_preview" => out(ops::reset_preview()),
        "reset_app" => out(ops::reset_app(arg(a, "options")?)),
        "chat_status" => out(ops::chat_status(arg(a, "meeting")?, arg(a, "folder")?)),
        "chat_thread" => out(ops::chat_thread(arg(a, "meeting")?, arg(a, "folder")?)),
        "chat_send" => out(ops::chat_send(arg(a, "meeting")?, arg(a, "folder")?, arg(a, "text")?)),
        "chat_stop" => out(ops::chat_stop(arg(a, "meeting")?, arg(a, "folder")?)),
        "chat_clear" => out(ops::chat_clear(arg(a, "meeting")?, arg(a, "folder")?)),
        "folders_state" => out(ops::folders_state()),
        "create_folder" => out(ops::create_folder(arg(a, "name")?, arg(a, "color")?)),
        "rename_folder" => out(ops::rename_folder(arg(a, "id")?, arg(a, "name")?)),
        "set_folder_color" => out(ops::set_folder_color(arg(a, "id")?, arg(a, "color")?)),
        "set_folder_on_home" => out(ops::set_folder_on_home(arg(a, "id")?, arg(a, "on")?)),
        "set_folder_rules" => out(ops::set_folder_rules(arg(a, "id")?, arg(a, "rules")?)),
        "set_folder_claude" => out(ops::set_folder_claude(arg(a, "id")?, arg(a, "account")?)),
        "connect_state" => out(ops::connect_state(arg(a, "id")?)),
        "connect_plan" => out(ops::connect_plan(arg(a, "id")?, arg(a, "program")?)),
        "connect_claude" => out(ops::connect_claude(arg(a, "id")?, arg(a, "program")?)),
        "disconnect_claude" => out(ops::disconnect_claude(arg(a, "connection")?)),
        "old_claude_entries" => out(ops::old_claude_entries()),
        "remove_old_claude_entry" => out(ops::remove_old_claude_entry(arg(a, "key")?)),
        "delete_folder" => out(ops::delete_folder(arg(a, "id")?)),
        "move_meetings" => out(ops::move_meetings(arg(a, "paths")?, arg(a, "to")?)),
        "undo_moves" => out(ops::undo_moves(arg(a, "moved")?)),
        "folder_matches" => out(ops::folder_matches(arg(a, "id")?)),
        "sort_into_folder" => out(ops::sort_into_folder(arg(a, "id")?)),
        "claude_accounts" => out(ops::claude_accounts()),
        "add_claude_dir" => out(ops::add_claude_dir(arg(a, "path")?)),
        other => Err(format!("unknown command {other}")),
    }
}

/// Tauri wrappers: same names and arguments as `ops`, run off the main thread.
pub mod tauri_cmds {
    use super::*;

    async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
        tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
    }

    macro_rules! cmd {
        ($name:ident ( $($arg:ident : $ty:ty),* ) -> $ret:ty) => {
            #[tauri::command]
            pub async fn $name($($arg: $ty),*) -> Res<$ret> {
                blocking(move || ops::$name($($arg),*)).await
            }
        };
    }

    cmd!(boot() -> ops::Boot);
    cmd!(save_settings(settings: corecfg::AppSettings) -> corecfg::AppSettings);
    /// Turning on the calendars of the Mac asks macOS for access first. The prompt must follow
    /// the click, so the window comes forward, and the wait runs here on the blocking pool.
    #[tauri::command]
    pub async fn set_system_calendars(app: tauri::AppHandle, on: bool) -> Res<calendar::settings::View> {
        blocking(move || {
            calendar::settings::set_system(on, &|| {
                crate::tray::show_main(&app);
                Ok(crate::calendar_access::request(&app))
            })
        })
        .await
    }
    cmd!(calendar_state() -> calendar::settings::View);
    cmd!(refresh_calendars() -> calendar::settings::View);
    cmd!(set_calendar_on(on: bool) -> calendar::settings::View);
    cmd!(add_calendar_link(link: String, name: String) -> calendar::settings::View);
    cmd!(replace_calendar_link(id: String, link: String) -> calendar::settings::View);
    cmd!(remove_calendar_source(id: String) -> calendar::settings::View);
    cmd!(open_google_connections() -> ());
    cmd!(pick_live_meeting(id: String) -> Option<String>);
    cmd!(dismiss_live_question() -> ());
    cmd!(meeting_question(path: String) -> Option<calendar::suggest::Question>);
    cmd!(answer_question(path: String, id: String, folder: Option<String>) -> ());
    cmd!(dismiss_question(path: String) -> ());
    cmd!(google_sign_in(again: Option<String>) -> calendar::settings::View);
    cmd!(cancel_sign_in() -> ());
    cmd!(set_calendar(source: String, calendar: String, on: bool, folder: crate::calendar::sources::Choice) -> crate::calendar::settings::View);
    cmd!(settings_options() -> ops::SettingsOptions);
    cmd!(save_app_prefs(prefs: prefs::AppPrefs) -> prefs::AppPrefs);
    cmd!(folder_choices() -> ops::FolderChoices);
    cmd!(folder_sync_service(path: String) -> Option<crate::syncfolder::SyncService>);
    cmd!(complete_onboarding() -> ());
    cmd!(models_status() -> Vec<models::ModelFile>);
    cmd!(download_models() -> ());
    cmd!(local_model_status(id: String) -> models::LocalModelStatus);
    cmd!(add_local_model(id: String, path: String) -> models::LocalModelStatus);
    cmd!(permissions_state() -> permissions::PermissionState);
    cmd!(request_permission(which: String) -> &'static str);
    cmd!(open_privacy_settings(pane: String) -> ());
    cmd!(summary_backends() -> summaries::SummaryBackends);
    cmd!(brain_state(model: String) -> crate::brain::BrainView);
    cmd!(pull_brain_model(model: String) -> crate::brain::BrainView);
    cmd!(vocabulary() -> Vec<String>);
    cmd!(save_vocabulary(words: Vec<String>) -> Vec<String>);
    cmd!(start_recording(kind: Kind, title: Option<String>) -> RecorderView);
    cmd!(start_calendar_notes(offer: crate::events::CalendarOffer) -> RecorderView);
    cmd!(today_events() -> Vec<crate::events::CalendarOffer>);
    cmd!(stop_recording(notes: Option<String>, title: Option<String>) -> Stopped);
    cmd!(recorder_view() -> RecorderView);
    cmd!(hold_recording(held: bool) -> RecorderView);
    cmd!(set_mic_muted(muted: bool) -> RecorderView);
    cmd!(snap_screen() -> crate::capturelog::Snap);
    cmd!(login_state() -> extras::LoginState);
    cmd!(shrink_to_chip() -> ());
    cmd!(toggle_notepad() -> ());
    cmd!(chip_open_notes() -> ());
    cmd!(chip_stop() -> ());
    cmd!(set_draft_notes(text: String) -> ());
    cmd!(set_recording_title(title: Option<String>) -> ());
    cmd!(discard_orphaned_draft() -> ());
    cmd!(home_notes() -> crate::homenotes::HomeNotes);
    cmd!(dismiss_home_note(path: Option<String>) -> ());
    cmd!(kept_audio_to_meeting(path: String) -> crate::added::First);
    cmd!(list_jobs() -> Vec<processing::JobView>);
    cmd!(live_draft(job_id: String) -> Vec<crate::recorder::LiveLine>);
    cmd!(retry_job(id: String) -> ());
    cmd!(dismiss_job(id: String) -> ());
    cmd!(job_facts(job_id: String) -> Option<crate::jobfacts::FactsView>);
    cmd!(meeting_facts(path: String) -> Option<crate::jobfacts::FactsView>);
    cmd!(diagnostics_text(job_id: String) -> Option<String>);
    cmd!(list_meetings() -> Vec<library::MeetingSummary>);
    cmd!(read_meeting(path: String) -> library::MeetingDetail);
    cmd!(add_recordings(paths: Vec<String>) -> Vec<crate::added::Outcome>);
    cmd!(note_to_meeting(path: String) -> crate::added::First);
    cmd!(phone_inbox() -> crate::inbox::Status);
    cmd!(phone_inbox_on(folder: String, add_existing: Option<bool>) -> crate::inbox::Answer);
    cmd!(phone_inbox_off() -> crate::inbox::Status);
    cmd!(save_notes(path: String, notes: String, how: Option<crate::summaries::How>, loaded: Option<library::Loaded>) -> library::Saved);
    cmd!(drop_typed_notes(path: String) -> ());
    cmd!(search_meetings(query: String, place: Option<String>) -> library::SearchResults);
    cmd!(set_meeting_title(path: String, title: String) -> ());
    cmd!(trash_meeting(path: String) -> ());
    cmd!(removed_lines(path: String) -> Vec<String>);
    cmd!(put_lines_back(path: String, lines: Vec<String>) -> ());
    cmd!(conflict_pair(path: String) -> crate::conflicts::Pair);
    cmd!(keep_conflict(path: String, keep_copy: bool) -> String);
    cmd!(knowledge_review() -> ops::KnowledgeReview);
    cmd!(knowledge_decide(id: String, accept: bool, text: Option<String>) -> ops::KnowledgeReview);
    cmd!(knowledge_merge(from: String, into: String) -> ops::KnowledgeReview);
    cmd!(meaning_state() -> crate::meaning::MeaningView);
    cmd!(set_meaning_search(on: bool) -> crate::meaning::MeaningView);
    cmd!(download_meaning_model() -> crate::meaning::MeaningView);
    cmd!(reveal_in_finder(path: String) -> ());
    /// Settings → About. The file is in the app's resources, so this needs the app handle. A
    /// text editor opens it: a computer can have no program for `.md` files.
    #[tauri::command]
    pub async fn open_third_party_notices(app: tauri::AppHandle) -> Res<()> {
        use tauri::Manager;
        let file = app.path().resource_dir().map_err(|e| e.to_string())?.join("THIRD-PARTY-NOTICES.md");
        if !file.is_file() {
            return Err(concat!("This copy of ", app_name!(), " does not have the file of third-party notices.").into());
        }
        #[cfg(windows)]
        let opened = crate::win::start(std::process::Command::new("notepad.exe").arg(&file));
        #[cfg(not(windows))]
        let opened = std::process::Command::new("/usr/bin/open").arg("-t").arg(&file).spawn();
        opened.map(drop).map_err(|e| e.to_string())
    }
    cmd!(open_in_obsidian(path: String) -> ());
    cmd!(rename_speaker(path: String, labels: Vec<String>, name: String, remember_voice: bool) -> speakers::RenameResult);
    cmd!(summarize_meeting(path: String) -> ());
    cmd!(desk_command() -> Option<String>);
    cmd!(set_action_item(path: String, index: usize, done: bool, task: Option<String>) -> ());
    cmd!(list_voices() -> Vec<speakers::VoiceProfileView>);
    cmd!(forget_voice(slug: String) -> ());
    cmd!(reset_preview() -> reset::ResetPreview);
    cmd!(reset_app(options: reset::ResetOptions) -> reset::ResetReport);
    cmd!(chat_status(meeting: Option<String>, folder: Option<String>) -> chat::Readiness);
    cmd!(chat_thread(meeting: Option<String>, folder: Option<String>) -> chat::Thread);
    cmd!(chat_send(meeting: Option<String>, folder: Option<String>, text: String) -> chat::Thread);
    cmd!(chat_stop(meeting: Option<String>, folder: Option<String>) -> ());
    cmd!(chat_clear(meeting: Option<String>, folder: Option<String>) -> ());
    cmd!(folders_state() -> ops::FoldersState);
    cmd!(create_folder(name: String, color: String) -> folders::Folder);
    cmd!(rename_folder(id: String, name: String) -> ());
    cmd!(set_folder_color(id: String, color: String) -> ());
    cmd!(set_folder_on_home(id: String, on: bool) -> ());
    cmd!(set_folder_rules(id: String, rules: Vec<String>) -> ());
    cmd!(set_folder_claude(id: String, account: Option<wall::Pick>) -> ());
    cmd!(connect_state(id: String) -> crate::connect::State);
    cmd!(connect_plan(id: String, program: crate::connections::Program) -> crate::connect::Plan);
    cmd!(connect_claude(id: String, program: crate::connections::Program) -> ());
    cmd!(disconnect_claude(connection: String) -> Option<String>);
    cmd!(old_claude_entries() -> Vec<crate::connect::OldEntry>);
    cmd!(remove_old_claude_entry(key: String) -> ());
    cmd!(delete_folder(id: String) -> moves::Report);
    cmd!(move_meetings(paths: Vec<String>, to: String) -> moves::Report);
    cmd!(undo_moves(moved: Vec<moves::Moved>) -> moves::Report);
    cmd!(folder_matches(id: String) -> usize);
    cmd!(sort_into_folder(id: String) -> moves::Report);
    cmd!(claude_accounts() -> wall::Accounts);
    cmd!(add_claude_dir(path: String) -> ());
}
