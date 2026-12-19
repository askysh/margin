//! The operations the UI can ask for. Each is a plain function (`ops::*`). The Tauri
//! commands below run them on the blocking pool so the UI thread stays free, and the
//! `--dev serve` QA bridge calls the same functions over HTTP.

use crate::recorder::{recorder, Kind, RecorderView, Stopped};
use crate::{chat, corecfg, extras, library, models, paths, permissions, prefs, processing, reset, speakers, summaries};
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
        orphaned_draft: Option<String>,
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
            orphaned_draft: crate::recorder::orphaned_draft(),
            upstream_tag: env!("MARGIN_CORE_LABEL"),
            version: env!("CARGO_PKG_VERSION"),
        })
    }

    /// The QA bridge and the developer CLI save here. They have no app to ask with, so
    /// turning on the calendar is refused (calendar_access.rs).
    pub fn save_settings(settings: corecfg::AppSettings) -> Res<corecfg::AppSettings> {
        save_settings_with(settings, &crate::calendar_access::refuse_in_bridge)
    }

    /// `ask` raises the Calendars prompt. It runs before anything is saved, and without
    /// the save lock, because it can wait up to 2 minutes for an answer.
    pub fn save_settings_with(
        settings: corecfg::AppSettings,
        ask: &dyn Fn() -> Res<crate::calendar_access::Access>,
    ) -> Res<corecfg::AppSettings> {
        crate::calendar_access::gate(settings.calendar, corecfg::load().calendar.enabled, ask)?;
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
        if !(first_save && cfg.output_dir == paths::default_output_dir()) {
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

    pub fn current_settings() -> corecfg::AppSettings {
        extras::fill(corecfg::settings(&corecfg::load()))
    }

    #[derive(Serialize)]
    pub struct SettingsOptions {
        languages: Vec<Language>,
        input_devices: Vec<String>,
        silence_stop_minutes: &'static [u64],
        keep_audio_days: &'static [u32],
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
        // Turning auto-capture on is the moment to ask for Screen Recording (D107). The
        // Settings row explains why first.
        if prefs.screen_auto_capture && p.no_screen_auto_capture {
            crate::screens::ensure_access_or_explain();
        }
        p.no_screen_auto_capture = !prefs.screen_auto_capture;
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

    pub fn summary_backends() -> Res<summaries::SummaryBackends> {
        Ok(summaries::detect(&corecfg::load().summarization.ollama_url))
    }

    /// The brain model's state (D110). `model` is the one Settings shows, saved or not.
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
        let view = recorder().start(kind, title)?;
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

    /// Start notes for a calendar offer: a call under the event's title, and its call
    /// link when that is an `https://` link (calendar_watch.rs).
    pub fn start_calendar_notes(offer: crate::events::CalendarOffer) -> Res<RecorderView> {
        crate::calendar_watch::start_notes(&offer)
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

    /// Hold (`held` true) or Resume, from the chip, the live view or the menu bar (D105).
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

    /// Snap the shared screen now (D107). The first snap asks for Screen Recording.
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
        Ok(())
    }

    /// The facts of a job (jobfacts.rs), or `None` when it has none.
    pub fn job_facts(job_id: String) -> Res<Option<crate::jobfacts::FactsView>> {
        Ok(crate::jobfacts::view(&job_id))
    }

    /// The facts of the newest job that wrote the meeting file at `path`.
    pub fn meeting_facts(path: String) -> Res<Option<crate::jobfacts::FactsView>> {
        Ok(crate::jobfacts::view_for_meeting(&PathBuf::from(path)))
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
        let p = PathBuf::from(&path);
        let mut detail = library::read(&p)?;
        detail.summarizing = summaries::is_running(&path);
        detail.times = processing::times_for(&p);
        if let Some(title) = processing::typed_title_for(&p) {
            detail.summary.title = title;
        }
        // Until the job is done, the file has core's copy of the notes; the draft has yours.
        if let Some(notes) = processing::notes_draft_for(&p).or_else(|| summaries::notes_draft(&path)) {
            detail.notes = notes;
        }
        Ok(detail)
    }

    pub fn save_notes(path: String, notes: String) -> Res<()> {
        let p = PathBuf::from(path);
        library::ensure_inside_output(&p)?;
        processing::save_notes(&p, &notes)
    }

    pub fn set_meeting_title(path: String, title: String) -> Res<()> {
        let p = PathBuf::from(path);
        processing::ensure_not_processing(&p)?;
        library::set_title(&p, &title)?;
        crate::events::refresh_tray();
        Ok(())
    }

    pub fn search_meetings(query: String) -> Res<library::SearchResults> {
        Ok(library::search(&query))
    }

    pub fn trash_meeting(path: String) -> Res<()> {
        let p = PathBuf::from(&path);
        processing::ensure_not_processing(&p)?;
        library::trash(&p)?;
        let _ = chat::clear(Some(&path));
        crate::events::refresh_tray();
        Ok(())
    }

    /// Both files of a sync conflict copy, for the compare view (D112).
    pub fn conflict_pair(path: String) -> Res<crate::conflicts::Pair> {
        crate::conflicts::pair(Path::new(&path))
    }

    /// Keeps one file of a conflict pair. The other goes to the Trash. Returns the path the
    /// kept meeting has now.
    pub fn keep_conflict(path: String, keep_copy: bool) -> Res<String> {
        let copy = PathBuf::from(&path);
        if let Some(original) = crate::conflicts::original_of(&copy) {
            processing::ensure_not_processing(&original)?;
        }
        crate::conflicts::keep(&copy, keep_copy)
    }

    #[derive(Serialize)]
    pub struct KnowledgeReview {
        /// Facts below the confidence threshold that wait for Accept, Edit or Reject.
        facts: Vec<minutes_core::knowledge_review::ReviewItem>,
        /// Names from the library that may be one person. Nothing merges without a click.
        people: Vec<Vec<String>>,
    }

    /// Settings → Knowledge → Review (D114). Reads core's review list.
    pub fn knowledge_review() -> Res<KnowledgeReview> {
        let cfg = corecfg::load();
        let mut names: Vec<String> = library::list().into_iter().flat_map(|m| m.people).collect();
        names.sort();
        names.dedup();
        Ok(KnowledgeReview {
            facts: minutes_core::knowledge_review::pending(&cfg)?,
            people: minutes_core::knowledge_review::suggest_person_merges(&names),
        })
    }

    /// Accept (with the text shown, edited or not) or reject one fact, through core.
    pub fn knowledge_decide(id: String, accept: bool, text: Option<String>) -> Res<KnowledgeReview> {
        use minutes_core::knowledge_review::Decision;
        let decision = if accept { Decision::Accepted { text: text.unwrap_or_default() } } else { Decision::Rejected };
        minutes_core::knowledge_review::decide(&corecfg::load(), &id, decision)?;
        knowledge_review()
    }

    /// Files one person's facts under another, through core. Only a click calls this.
    pub fn knowledge_merge(from: String, into: String) -> Res<KnowledgeReview> {
        minutes_core::knowledge_review::merge_people(&corecfg::load(), &from, &into)?;
        knowledge_review()
    }

    /// Search by meaning: the switch, the helper, the model and the index (D115).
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
        crate::win::reveal(std::path::Path::new(&path));
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn reveal_in_finder(path: String) -> Res<()> {
        let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
        Ok(())
    }

    pub fn open_in_obsidian(path: String) -> Res<()> {
        let p = PathBuf::from(&path);
        library::obsidian_vault_for(&p).ok_or("This meeting isn't inside an Obsidian vault.")?;
        let url = format!("obsidian://open?path={}", percent_encode(&path));
        #[cfg(windows)]
        crate::win::shell_open(&url).map_err(|e| e.to_string())?;
        #[cfg(not(windows))]
        std::process::Command::new("/usr/bin/open").arg(url).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn rename_speaker(path: String, label: String, name: String, remember_voice: bool) -> Res<speakers::RenameResult> {
        let p = PathBuf::from(path);
        processing::ensure_not_processing(&p)?;
        speakers::rename(&p, &label, &name, remember_voice)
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
        let p = PathBuf::from(path);
        library::ensure_inside_output(&p)?;
        processing::ensure_not_processing(&p)?;
        let cfg = corecfg::load();
        if cfg.summarization.engine == "none" {
            return Err("Summaries are off. Turn on Claude or Ollama in Settings → Summaries.".into());
        }
        if cfg.summarization.engine == "ollama" {
            let model = &cfg.summarization.ollama_model;
            match summaries::ollama_models(&cfg.summarization.ollama_url) {
                None => return Err("Ollama isn't running. Start the Ollama app, then try again.".into()),
                Some(installed) if !installed.iter().any(|m| m == model || m.trim_end_matches(":latest") == model) => {
                    return Err(format!("Ollama doesn't have the model “{model}”. Pick another in Settings → Summaries."));
                }
                _ => {}
            }
        }
        let Some(_running) = summaries::start(&p.display().to_string()) else {
            return Err(summaries::ALREADY_WRITING.into());
        };
        let mut cfg = cfg;
        let _forwarder = crate::ollama_proxy::route_ollama(&mut cfg);
        // Hold the file's lock while core rewrites the file, so a title or speaker edit
        // waits for it. Notes typed meanwhile go into a draft (summaries::save_notes).
        let report = crate::fsutil::with_file_lock(&p, || {
            // Core writes the whole file, and drops the frontmatter keys it does not know.
            // Read the file first, then put those keys back before the lock is released.
            let before = std::fs::read_to_string(&p).ok();
            let report = minutes_core::resummarize::resummarize_meeting(
                &p,
                &cfg,
                &minutes_core::resummarize::ResummarizeOptions {
                    apply: true,
                    template_override: extras::summary_template_slug(),
                    refresh: Default::default(),
                },
            );
            if let (Ok(r), Some(before)) = (&report, &before) {
                if r.applied {
                    if let Err(error) = crate::frontmatter::restore_unknown_keys(&p, before) {
                        tracing::warn!(%error, "frontmatter keys that core does not know were not put back");
                    }
                    // The model's lead-in and closing offer go, under the same lock (D94).
                    match summaries::clean_summary_locked(&p) {
                        Ok(true) => tracing::info!("removed chatter from the summary"),
                        Ok(false) => {}
                        Err(error) => tracing::warn!(%error, "could not clean the summary"),
                    }
                    // Core wrote the file itself, so the folder watcher must not take it
                    // for another app's change (D111). The summary event reloads the view.
                    crate::fswatch::note_written_file(&p);
                }
            }
            report
        })
        .map_err(|e| {
            if cfg.summarization.engine == "ollama" {
                // With the switch on, the model already answers without thinking first.
                let next = if crate::prefs::load().ollama_thinking {
                    "Turn on \u{201c}Answer without thinking first\u{201d} in Settings \u{2192} Summaries, or try"
                } else {
                    "Try"
                };
                let minutes = cfg.summarization.ollama_timeout_secs / 60;
                format!(
                    "Ollama didn't finish the summary. Margin waits up to {minutes} minutes for each part of the meeting, and local models that think before answering (such as qwen3) are often slower than that. {next} llama3.2 or gemma3, or Claude. ({e})"
                )
            } else {
                format!("Summary failed: {e}")
            }
        })?;
        if !report.applied {
            return Err("The summary engine returned nothing. Check that it's running, then try again.".into());
        }
        // While the summary still counts as running, so the view reads the file once.
        summaries::title_from_summary(&p, after_processing, fallback_title.as_deref());
        // After the title, because core's wiki log is append-only and keeps the title it saw.
        if after_processing && cfg.knowledge.enabled {
            let refresh = minutes_core::derived::refresh_derived_views(&p, &cfg, &minutes_core::derived::RefreshOptions { ingest_knowledge: true });
            for warning in refresh.warnings {
                tracing::warn!(%warning, "knowledge wiki update after the summary");
            }
        }
        Ok(())
    }

    pub fn set_action_item(path: String, index: usize, done: bool, task: Option<String>) -> Res<()> {
        let p = PathBuf::from(&path);
        processing::ensure_not_processing(&p)?;
        // A summary replaces the action items, so an index from before it names another item.
        if summaries::is_running(&path) {
            return Err("Margin is writing the summary. Tick the item when it is done.".into());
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

    pub fn mcp_snippet() -> Res<String> {
        let dir = corecfg::load().output_dir.display().to_string();
        Ok(serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": { "minutes": { "command": "npx", "args": ["-y", "minutes-mcp"], "env": { "MEETINGS_DIR": dir } } }
        }))
        .unwrap_or_default())
    }

    pub fn chat_status() -> Res<chat::Readiness> {
        Ok(chat::readiness())
    }

    pub fn chat_thread(meeting: Option<String>) -> Res<chat::Thread> {
        Ok(chat::load(meeting.as_deref()))
    }

    pub fn chat_send(meeting: Option<String>, text: String) -> Res<chat::Thread> {
        chat::send(meeting.as_deref(), &text)
    }

    pub fn chat_stop(meeting: Option<String>) -> Res<()> {
        chat::stop(meeting.as_deref());
        Ok(())
    }

    pub fn chat_clear(meeting: Option<String>) -> Res<()> {
        chat::clear(meeting.as_deref())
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
        "start_recording" => out(ops::start_recording(arg(a, "kind")?, arg(a, "title")?)),
        "stop_recording" => out(ops::stop_recording(arg(a, "notes")?, arg(a, "title")?)),
        // The bridge has no calendar, and it never opens a link in a browser.
        "start_calendar_notes" => Err("Calendar offers work only in the app.".into()),
        "recorder_view" => out(ops::recorder_view()),
        "hold_recording" => out(ops::hold_recording(arg(a, "held")?)),
        "set_mic_muted" => out(ops::set_mic_muted(arg(a, "muted")?)),
        // A snap can raise the Screen Recording prompt, which the QA bridge must never do.
        "snap_screen" => Err("Screen snapshots work only in the app.".into()),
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
        "list_jobs" => out(ops::list_jobs()),
        "live_draft" => out(ops::live_draft(arg(a, "jobId")?)),
        "retry_job" => out(ops::retry_job(arg(a, "id")?)),
        "dismiss_job" => out(ops::dismiss_job(arg(a, "id")?)),
        "job_facts" => out(ops::job_facts(arg(a, "jobId")?)),
        "meeting_facts" => out(ops::meeting_facts(arg(a, "path")?)),
        "diagnostics_text" => out(ops::diagnostics_text(arg(a, "jobId")?)),
        "list_meetings" => out(ops::list_meetings()),
        "read_meeting" => out(ops::read_meeting(arg(a, "path")?)),
        "save_notes" => out(ops::save_notes(arg(a, "path")?, arg(a, "notes")?)),
        "search_meetings" => out(ops::search_meetings(arg(a, "query")?)),
        "set_meeting_title" => out(ops::set_meeting_title(arg(a, "path")?, arg(a, "title")?)),
        "trash_meeting" => out(ops::trash_meeting(arg(a, "path")?)),
        "conflict_pair" => out(ops::conflict_pair(arg(a, "path")?)),
        "keep_conflict" => out(ops::keep_conflict(arg(a, "path")?, arg(a, "keepCopy")?)),
        "knowledge_review" => out(ops::knowledge_review()),
        "knowledge_decide" => out(ops::knowledge_decide(arg(a, "id")?, arg(a, "accept")?, arg(a, "text")?)),
        "knowledge_merge" => out(ops::knowledge_merge(arg(a, "from")?, arg(a, "into")?)),
        "meaning_state" => out(ops::meaning_state()),
        "set_meaning_search" => out(ops::set_meaning_search(arg(a, "on")?)),
        "download_meaning_model" => out(ops::download_meaning_model()),
        "reveal_in_finder" | "open_in_obsidian" => Ok(serde_json::Value::Null),
        "rename_speaker" => out(ops::rename_speaker(arg(a, "path")?, arg(a, "label")?, arg(a, "name")?, arg(a, "rememberVoice")?)),
        "summarize_meeting" => out(ops::summarize_meeting(arg(a, "path")?)),
        "desk_command" => out(ops::desk_command()),
        "set_action_item" => out(ops::set_action_item(arg(a, "path")?, arg(a, "index")?, arg(a, "done")?, arg(a, "task")?)),
        // The app adds the file to the asset scope; the bridge serves it at /asset.
        "meeting_audio" => out(library::audio_path(&PathBuf::from(arg::<String>(a, "path")?)).map(|p| p.display().to_string())),
        "list_voices" => out(ops::list_voices()),
        "forget_voice" => out(ops::forget_voice(arg(a, "slug")?)),
        "reset_preview" => out(ops::reset_preview()),
        "reset_app" => out(ops::reset_app(arg(a, "options")?)),
        "mcp_snippet" => out(ops::mcp_snippet()),
        "chat_status" => out(ops::chat_status()),
        "chat_thread" => out(ops::chat_thread(arg(a, "meeting")?)),
        "chat_send" => out(ops::chat_send(arg(a, "meeting")?, arg(a, "text")?)),
        "chat_stop" => out(ops::chat_stop(arg(a, "meeting")?)),
        "chat_clear" => out(ops::chat_clear(arg(a, "meeting")?)),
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
    /// Turning on the calendar asks macOS for access first. The prompt must follow the
    /// click, so the window comes forward, and the wait runs here on the blocking pool.
    #[tauri::command]
    pub async fn save_settings(app: tauri::AppHandle, settings: corecfg::AppSettings) -> Res<corecfg::AppSettings> {
        blocking(move || {
            ops::save_settings_with(settings, &|| {
                crate::tray::show_main(&app);
                Ok(crate::calendar_access::request(&app))
            })
        })
        .await
    }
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
    cmd!(start_recording(kind: Kind, title: Option<String>) -> RecorderView);
    cmd!(start_calendar_notes(offer: crate::events::CalendarOffer) -> RecorderView);
    cmd!(stop_recording(notes: Option<String>, title: Option<String>) -> Stopped);
    cmd!(recorder_view() -> RecorderView);
    cmd!(hold_recording(held: bool) -> RecorderView);
    cmd!(set_mic_muted(muted: bool) -> RecorderView);
    cmd!(snap_screen() -> crate::capturelog::Snap);
    cmd!(shrink_to_chip() -> ());
    cmd!(toggle_notepad() -> ());
    cmd!(chip_open_notes() -> ());
    cmd!(chip_stop() -> ());
    cmd!(set_draft_notes(text: String) -> ());
    cmd!(set_recording_title(title: Option<String>) -> ());
    cmd!(discard_orphaned_draft() -> ());
    cmd!(list_jobs() -> Vec<processing::JobView>);
    cmd!(live_draft(job_id: String) -> Vec<crate::recorder::LiveLine>);
    cmd!(retry_job(id: String) -> ());
    cmd!(dismiss_job(id: String) -> ());
    cmd!(job_facts(job_id: String) -> Option<crate::jobfacts::FactsView>);
    cmd!(meeting_facts(path: String) -> Option<crate::jobfacts::FactsView>);
    cmd!(diagnostics_text(job_id: String) -> Option<String>);
    cmd!(list_meetings() -> Vec<library::MeetingSummary>);
    cmd!(read_meeting(path: String) -> library::MeetingDetail);
    cmd!(save_notes(path: String, notes: String) -> ());
    cmd!(search_meetings(query: String) -> library::SearchResults);
    cmd!(set_meeting_title(path: String, title: String) -> ());
    cmd!(trash_meeting(path: String) -> ());
    cmd!(conflict_pair(path: String) -> crate::conflicts::Pair);
    cmd!(keep_conflict(path: String, keep_copy: bool) -> String);
    cmd!(knowledge_review() -> ops::KnowledgeReview);
    cmd!(knowledge_decide(id: String, accept: bool, text: Option<String>) -> ops::KnowledgeReview);
    cmd!(knowledge_merge(from: String, into: String) -> ops::KnowledgeReview);
    cmd!(meaning_state() -> crate::meaning::MeaningView);
    cmd!(set_meaning_search(on: bool) -> crate::meaning::MeaningView);
    cmd!(download_meaning_model() -> crate::meaning::MeaningView);
    cmd!(reveal_in_finder(path: String) -> ());
    cmd!(open_in_obsidian(path: String) -> ());
    cmd!(rename_speaker(path: String, label: String, name: String, remember_voice: bool) -> speakers::RenameResult);
    cmd!(summarize_meeting(path: String) -> ());
    cmd!(desk_command() -> Option<String>);
    cmd!(set_action_item(path: String, index: usize, done: bool, task: Option<String>) -> ());
    cmd!(list_voices() -> Vec<speakers::VoiceProfileView>);
    cmd!(forget_voice(slug: String) -> ());
    cmd!(reset_preview() -> reset::ResetPreview);
    cmd!(reset_app(options: reset::ResetOptions) -> reset::ResetReport);
    cmd!(mcp_snippet() -> String);
    cmd!(chat_status() -> chat::Readiness);
    cmd!(chat_thread(meeting: Option<String>) -> chat::Thread);
    cmd!(chat_send(meeting: Option<String>, text: String) -> chat::Thread);
    cmd!(chat_stop(meeting: Option<String>) -> ());
    cmd!(chat_clear(meeting: Option<String>) -> ());
}
