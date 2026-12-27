//! Model downloads with progress. minutes-core has no public downloader (UPSTREAM-PATCHES.md
//! #2), so we use the same URLs core and its CLI use and write to the directories our config
//! points at.

use crate::{corecfg, events, paths};
use minutes_core::config::Config;
use minutes_core::diarize;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Margin's own copy of the Hindi and English model (D137). The file came from the upload of a
/// person that nobody has checked, so the download must be this file and no other one.
const HINDI_MODEL_URL: &str =
    "https://github.com/askysh/margin/releases/download/0.0.0-model-hindi-1/ggml-large-v3-turbo-hindi.bin";
const HINDI_MODEL_SHA256: &str = "7607eb47d5fe50ff9a5994cbbb3e585649ff77536471df29314a46cbac6aef2e";

static DOWNLOADING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize)]
pub struct ModelFile {
    pub id: String,
    pub label: String,
    pub url: String,
    #[serde(skip)]
    pub dest: PathBuf,
    pub approx_bytes: u64,
    pub installed: bool,
    /// The live transcript model. Recording does not wait for it.
    pub live: bool,
    /// No download exists: the user copies the file to `dest` (corecfg::LOCAL_ONLY_MODELS).
    pub local_only: bool,
    /// The file must have this checksum. Only for a file that Margin itself hosts.
    #[serde(skip)]
    pub sha256: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub id: String,
    pub downloaded: u64,
    pub total: u64,
    pub finished: bool,
    pub all_done: bool,
    pub error: Option<String>,
}

pub fn required(cfg: &Config) -> Vec<ModelFile> {
    let models = paths::models_dir();
    let model = &cfg.transcription.model;
    let (label, approx) = corecfg::MODELS
        .iter()
        .find(|(id, _, _)| id == model)
        .map(|(_, label, bytes)| (*label, *bytes))
        .unwrap_or(("Custom", 0));
    let whisper = |model: &str, label: String, approx: u64| {
        let local_only = corecfg::LOCAL_ONLY_MODELS.contains(&model);
        ModelFile {
            id: format!("whisper-{model}"),
            label,
            url: match model {
                _ if local_only => String::new(),
                corecfg::HINDI_MODEL => HINDI_MODEL_URL.into(),
                _ => format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{model}.bin"),
            },
            dest: models.join(format!("ggml-{model}.bin")),
            approx_bytes: approx,
            installed: false,
            live: false,
            local_only,
            sha256: (model == corecfg::HINDI_MODEL).then_some(HINDI_MODEL_SHA256),
        }
    };
    let mut files = vec![whisper(model, format!("Transcription model ({label})"), approx)];
    // The live transcript uses a smaller model when the chosen one is too slow for it.
    let live = corecfg::live_model(model);
    if &live != model {
        let approx = corecfg::MODELS.iter().find(|(id, _, _)| *id == live).map(|(_, _, b)| *b).unwrap_or(0);
        files.push(ModelFile { live: true, ..whisper(&live, "Live transcript model".into(), approx) });
    }
    if cfg.transcription.vad_model == "silero-v6.2.0" {
        files.push(ModelFile {
            id: "vad".into(),
            label: "Voice activity detector".into(),
            url: "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v6.2.0.bin".into(),
            dest: models.join("ggml-silero-v6.2.0.bin"),
            approx_bytes: 885_000,
            installed: false,
            live: false,
            local_only: false,
            sha256: None,
        });
    }
    let seg = diarize::diarization_model_for_config(cfg);
    let emb = diarize::embedding_model_for_config(cfg);
    files.push(ModelFile {
        id: "diarize-segmentation".into(),
        label: "Speaker separation".into(),
        url: seg.segmentation_url.into(),
        dest: paths::diarization_models_dir().join(seg.segmentation_filename),
        approx_bytes: 5_900_000,
        installed: false,
        live: false,
        local_only: false,
        sha256: None,
    });
    files.push(ModelFile {
        id: "diarize-embedding".into(),
        label: "Voice recognition".into(),
        url: emb.url.into(),
        dest: paths::diarization_models_dir().join(emb.filename),
        approx_bytes: 28_000_000,
        installed: false,
        live: false,
        local_only: false,
        sha256: None,
    });
    for f in &mut files {
        f.installed = if f.local_only { local_model_installed(&f.dest) } else { file_installed(&f.dest) };
    }
    files
}

/// A model file counts as installed when it is there and not empty.
pub fn file_installed(path: &std::path::Path) -> bool {
    std::fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false)
}

/// A local-only model is copied by hand, so a half-copied file is likely: it counts as
/// installed only from `corecfg::MIN_LOCAL_MODEL_BYTES` (the Hinglish q5_0 is 1.08 GB), and
/// only when it starts as a ggml model does (D204).
pub fn local_model_installed(path: &Path) -> bool {
    local_model_state(path) == LocalModelState::Ready
}

/// whisper.cpp reads a model's first 4 bytes as a native-endian u32 and refuses anything but
/// `GGML_FILE_MAGIC` (0x67676d6c, ggml.h). Macs are little-endian.
pub const GGML_MAGIC: [u8; 4] = 0x6767_6d6c_u32.to_le_bytes();

/// A local-only model file as Settings and setup show it (D204).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalModelState {
    Missing,
    Ready,
    /// There, but too small or not a ggml model.
    Invalid,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalModelStatus {
    pub id: String,
    pub state: LocalModelState,
    pub dest: PathBuf,
}

pub fn local_model_state(path: &Path) -> LocalModelState {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LocalModelState::Missing,
        Err(_) => return LocalModelState::Invalid,
    };
    if !meta.is_file() || meta.len() < corecfg::MIN_LOCAL_MODEL_BYTES {
        return LocalModelState::Invalid;
    }
    let mut head = [0u8; 4];
    match std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)) {
        Ok(()) if head == GGML_MAGIC => LocalModelState::Ready,
        _ => LocalModelState::Invalid,
    }
}

fn local_model_dest(id: &str) -> Result<PathBuf, String> {
    if !corecfg::LOCAL_ONLY_MODELS.contains(&id) {
        return Err(format!("Unknown model {id}"));
    }
    Ok(paths::models_dir().join(format!("ggml-{id}.bin")))
}

pub fn local_model_status(id: &str) -> Result<LocalModelStatus, String> {
    let dest = local_model_dest(id)?;
    Ok(LocalModelStatus { id: id.into(), state: local_model_state(&dest), dest })
}

/// Puts the file the user chose in the models folder as `ggml-<id>.bin`, where core and
/// `required` look for it. The original stays where it was.
pub fn add_local_model(id: &str, source: &Path) -> Result<LocalModelStatus, String> {
    place_local_model(source, &local_model_dest(id)?)?;
    local_model_status(id)
}

/// The source is checked before anything is written, and the copy goes to a `.part` file
/// that is renamed at the end, so a refused or broken copy never replaces a working file
/// and never counts as installed.
fn place_local_model(source: &Path, dest: &Path) -> Result<(), String> {
    let name = dest.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    match local_model_state(source) {
        LocalModelState::Ready => {}
        LocalModelState::Missing => return Err("That file is not there any more. Choose it again.".into()),
        LocalModelState::Invalid => {
            return Err(format!(
                "That file is not a whole whisper model. Choose {name}, at least {} MB.",
                corecfg::MIN_LOCAL_MODEL_BYTES / 1_000_000
            ))
        }
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not add the model: {e}"))?;
    }
    let part = dest.with_file_name(format!("{name}.part"));
    if let Err(e) = std::fs::copy(source, &part).and_then(|_| std::fs::rename(&part, dest)) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("Could not add the model: {e}"));
    }
    Ok(())
}

pub fn all_installed(cfg: &Config) -> bool {
    required(cfg).iter().all(|f| f.installed)
}

/// Every model that recording needs is on disk. The live transcript model is not one of
/// them: without it the live transcript is empty, and the meeting is still transcribed.
pub fn ready_to_record(cfg: &Config) -> bool {
    let fallback = local_model_fallback(cfg).is_some();
    required(cfg).iter().all(|f| f.installed || f.live || (f.local_only && fallback))
}

/// The first installed model of `corecfg::MISSING_LOCAL_MODEL_FALLBACKS`, while the chosen
/// local-only model's file is missing: something can transcribe. Core may still skip it when
/// it fails to load, so never name it as the model that will run.
pub fn local_model_fallback(cfg: &Config) -> Option<String> {
    missing_local_model(cfg)?;
    pick_fallback(|m| file_installed(&paths::models_dir().join(format!("ggml-{m}.bin"))))
}

/// Said once when a recording starts while `file` (the chosen local-only model) is missing.
/// It names no model: which one runs is core's choice (`ModelFallback` in the meeting file).
pub fn local_model_fallback_notice(cfg: &Config, file: &ModelFile) -> events::Notice {
    let language = match cfg.transcription.missing_model_fallback_language.as_deref() {
        None => "auto-detect",
        Some(code) => corecfg::LANGUAGES.iter().find(|(id, _)| *id == code).map_or(code, |(_, name)| name),
    };
    events::Notice {
        title: "Hindi + English model file is missing or unreadable".into(),
        body: format!(
            "This meeting uses another installed model, language {language}. Copy ggml-hinglish.bin to {} to use it again.",
            file.dest.parent().unwrap_or(&file.dest).display()
        ),
        meeting: None,
        call_app: None,
        job: None,
        calendar: None,
    }
}

fn pick_fallback(installed: impl Fn(&str) -> bool) -> Option<String> {
    corecfg::MISSING_LOCAL_MODEL_FALLBACKS.iter().find(|m| installed(m)).map(|m| m.to_string())
}

/// The chosen model when it is local-only and its file is not in the models folder. Margin
/// cannot download it, so recording says where the file goes instead of "still getting".
pub fn missing_local_model(cfg: &Config) -> Option<ModelFile> {
    required(cfg).into_iter().find(|f| f.local_only && !f.installed)
}

/// The live transcript model to use for this recording. A Best user who updated from 0.0.8
/// has `base` but not yet `small` (D52). Until `small` is downloaded, use `base`.
pub fn live_model_on_disk(cfg: &Config) -> String {
    let on_disk = |m: &str| paths::models_dir().join(format!("ggml-{m}.bin")).exists();
    pick_live(&cfg.live_transcript.model, on_disk)
}

fn pick_live(want: &str, on_disk: impl Fn(&str) -> bool) -> String {
    if !on_disk(want) && on_disk("base") { "base".into() } else { want.into() }
}

/// Download every missing model in the background. Emits `model-progress`.
pub fn download_missing() -> Result<(), String> {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    // A missing local-only model cannot be downloaded. Leave it to the user and get the rest.
    let files: Vec<ModelFile> = required(&corecfg::load()).into_iter().filter(|f| !f.installed && !f.local_only).collect();
    std::thread::Builder::new()
        .name("margin-models".into())
        .spawn(move || {
            let mut failed = None;
            for f in &files {
                if let Err(error) = fetch(f, &mut |p| events::emit("model-progress", p)) {
                    events::emit(
                        "model-progress",
                        Progress { id: f.id.clone(), downloaded: 0, total: 0, finished: false, all_done: true, error: Some(error.clone()) },
                    );
                    failed = Some(error);
                    break;
                }
            }
            if failed.is_none() {
                events::emit(
                    "model-progress",
                    Progress { id: "all".into(), downloaded: 0, total: 0, finished: true, all_done: true, error: None },
                );
            }
            DOWNLOADING.store(false, Ordering::SeqCst);
        })
        .map_err(|e| {
            DOWNLOADING.store(false, Ordering::SeqCst);
            e.to_string()
        })?;
    Ok(())
}

pub fn fetch(f: &ModelFile, progress: &mut dyn FnMut(Progress)) -> Result<(), String> {
    if f.local_only {
        return Err(format!(
            "{} has no download. Copy its file to {} and try again.",
            f.label,
            f.dest.display()
        ));
    }
    if let Some(dir) = f.dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let part = f.dest.with_extension("part");
    // A model is up to 1.6 GB, so there is no limit on the whole download. A connection
    // that stops sending for a minute fails, so the download does not wait for ever.
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(std::time::Duration::from_secs(20)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(60)))
        .timeout_per_read(Some(std::time::Duration::from_secs(60)))
        .build()
        .new_agent();
    let response = agent
        .get(&f.url)
        .call()
        .map_err(|e| format!("Couldn't download {}: {e}. Check your internet connection and try again.", f.label))?;
    // The size the server sends. The estimate is for the progress bar only: a file of
    // another size is not an incomplete download.
    let length = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let total = length.unwrap_or(f.approx_bytes);
    let mut reader = response.into_body().into_reader();
    let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut downloaded = 0u64;
    let mut last_emit = std::time::Instant::now();
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Download of {} was interrupted: {e}", f.label))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| format!("Couldn't save {}: {e}", f.label))?;
        if f.sha256.is_some() {
            hash.update(&buf[..n]);
        }
        downloaded += n as u64;
        if last_emit.elapsed().as_millis() > 150 {
            last_emit = std::time::Instant::now();
            progress(Progress { id: f.id.clone(), downloaded, total, finished: false, all_done: false, error: None });
        }
    }
    out.sync_all().map_err(|e| e.to_string())?;
    let checked = check_size(downloaded, length).and_then(|()| check_sum(f.sha256, &format!("{:x}", hash.finalize())));
    if let Err(error) = checked {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{} {error}", f.label));
    }
    std::fs::rename(&part, &f.dest).map_err(|e| e.to_string())?;
    progress(Progress { id: f.id.clone(), downloaded, total: downloaded, finished: true, all_done: false, error: None });
    Ok(())
}

/// A download is complete when it has the size the server sent. Without a size, any
/// file that is not empty is accepted.
fn check_size(downloaded: u64, length: Option<u64>) -> Result<(), String> {
    match length {
        Some(total) if downloaded != total => Err(format!("download was incomplete ({downloaded} of {total} bytes). Try again.")),
        None if downloaded == 0 => Err("download was empty. Try again.".into()),
        _ => Ok(()),
    }
}

/// A file with another checksum is not the file that Margin knows, so it is not used.
fn check_sum(want: Option<&str>, got: &str) -> Result<(), String> {
    match want {
        Some(want) if want != got => Err("download was not the expected file. Try again.".into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_check_uses_only_the_size_the_server_sent() {
        assert!(check_size(100, Some(100)).is_ok());
        assert!(check_size(99, Some(100)).is_err());
        // No Content-Length: the estimate is not the size of the file.
        assert!(check_size(487_601_967, None).is_ok());
        assert!(check_size(0, None).is_err());
    }

    #[test]
    fn a_local_only_model_is_never_downloaded() {
        let mut cfg = Config::default();
        cfg.transcription.model = "hinglish".into();
        let files = required(&cfg);
        let main = files.iter().find(|f| f.id == "whisper-hinglish").unwrap();
        assert!(main.local_only && main.url.is_empty());
        assert!(main.dest.ends_with("ggml-hinglish.bin"));
        let err = fetch(main, &mut |_| {}).unwrap_err();
        assert!(err.contains("no download"), "{err}");
        assert_eq!(missing_local_model(&cfg).map(|f| f.id), Some("whisper-hinglish".into()));
        cfg.transcription.model = "small".into();
        assert!(missing_local_model(&cfg).is_none());
        assert!(files.iter().all(|f| f.id == "whisper-hinglish" || !f.local_only));
    }

    #[test]
    fn the_fallback_notice_names_the_language_but_no_model() {
        let mut cfg = Config::default();
        cfg.transcription.model = "hinglish".into();
        cfg.transcription.missing_model_fallback_language = Some("de".into());
        let file = required(&cfg).into_iter().find(|f| f.local_only).unwrap();
        let notice = local_model_fallback_notice(&cfg, &file);
        let text = format!("{} {}", notice.title, notice.body);
        assert!(text.contains("missing or unreadable") && text.contains("another installed model, language German"), "{text}");
        for model in corecfg::MISSING_LOCAL_MODEL_FALLBACKS {
            assert!(!text.contains(model), "core may skip {model}: {text}");
        }
        cfg.transcription.missing_model_fallback_language = None;
        assert!(local_model_fallback_notice(&cfg, &file).body.contains("language auto-detect"));
    }

    #[test]
    fn a_half_copied_local_model_is_not_installed() {
        let dir = std::env::temp_dir().join(format!("margin-local-model-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ggml-hinglish.bin");
        std::fs::write(&file, GGML_MAGIC).unwrap();
        assert!(file_installed(&file) && !local_model_installed(&file));
        std::fs::File::options().write(true).open(&file).unwrap().set_len(corecfg::MIN_LOCAL_MODEL_BYTES).unwrap();
        assert!(local_model_installed(&file));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A sparse file of `len` bytes that starts with `head`.
    fn model_file(path: &Path, head: &[u8], len: u64) {
        std::fs::write(path, head).unwrap();
        std::fs::File::options().write(true).open(path).unwrap().set_len(len).unwrap();
    }

    #[test]
    fn a_local_model_file_is_missing_ready_or_invalid() {
        let dir = std::env::temp_dir().join(format!("margin-local-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ggml-hinglish.bin");
        assert_eq!(local_model_state(&file), LocalModelState::Missing);
        model_file(&file, b"GGUF", corecfg::MIN_LOCAL_MODEL_BYTES);
        assert_eq!(local_model_state(&file), LocalModelState::Invalid, "not a ggml model");
        model_file(&file, &GGML_MAGIC, corecfg::MIN_LOCAL_MODEL_BYTES - 1);
        assert_eq!(local_model_state(&file), LocalModelState::Invalid, "half copied");
        model_file(&file, &GGML_MAGIC, corecfg::MIN_LOCAL_MODEL_BYTES);
        assert_eq!(local_model_state(&file), LocalModelState::Ready);
        assert_eq!(local_model_state(&dir), LocalModelState::Invalid, "a folder");
        assert_eq!(serde_json::to_value(LocalModelState::Missing).unwrap(), "missing");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_chosen_model_file_is_checked_before_it_is_copied_in() {
        let dir = std::env::temp_dir().join(format!("margin-local-add-{}", std::process::id()));
        let models = dir.join("models");
        std::fs::create_dir_all(&dir).unwrap();
        let dest = models.join("ggml-hinglish.bin");
        let wrong = dir.join("wrong.bin");
        model_file(&wrong, b"GGUF", corecfg::MIN_LOCAL_MODEL_BYTES);
        let err = place_local_model(&wrong, &dest).unwrap_err();
        assert!(err.contains("ggml-hinglish.bin") && err.contains("500 MB"), "{err}");
        assert!(!dest.exists() && !models.join("ggml-hinglish.bin.part").exists(), "a refused file writes nothing");
        assert!(place_local_model(&dir.join("gone.bin"), &dest).unwrap_err().contains("not there"));

        let good = dir.join("Downloads-ggml-hinglish.bin");
        model_file(&good, &GGML_MAGIC, corecfg::MIN_LOCAL_MODEL_BYTES);
        place_local_model(&good, &dest).unwrap();
        assert_eq!(local_model_state(&dest), LocalModelState::Ready);
        assert!(good.exists(), "the original stays");
        assert!(!models.join("ggml-hinglish.bin.part").exists());

        model_file(&wrong, &GGML_MAGIC, 10);
        assert!(place_local_model(&wrong, &dest).is_err());
        assert_eq!(local_model_state(&dest), LocalModelState::Ready, "a refused file never replaces a working one");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_a_local_only_model_can_be_added() {
        assert!(local_model_status("small").unwrap_err().contains("Unknown model"));
        assert!(add_local_model("../evil", Path::new("/dev/null")).unwrap_err().contains("Unknown model"));
        let status = local_model_status("hinglish").unwrap();
        assert!(status.dest.ends_with("ggml-hinglish.bin"));
    }

    #[test]
    fn a_missing_local_model_falls_back_to_turbo_then_small() {
        assert_eq!(pick_fallback(|m| m == "small" || m == "large-v3-turbo").as_deref(), Some("large-v3-turbo"));
        assert_eq!(pick_fallback(|m| m == "small").as_deref(), Some("small"));
        assert_eq!(pick_fallback(|_| false), None);
    }

    #[test]
    fn live_model_falls_back_to_base_until_small_is_downloaded() {
        assert_eq!(pick_live("small", |m| m == "small" || m == "base"), "small");
        assert_eq!(pick_live("small", |m| m == "base"), "base");
        // Without `base` too, keep the wanted model. The live transcript is then empty.
        assert_eq!(pick_live("small", |_| false), "small");
    }

    #[test]
    fn only_the_hindi_model_comes_from_margin_and_has_a_checksum() {
        let mut cfg = Config::default();
        for (id, _, bytes) in corecfg::MODELS {
            cfg.transcription.model = id.to_string();
            let model = required(&cfg).remove(0);
            if model.local_only {
                continue;
            }
            let ours = *id == corecfg::HINDI_MODEL;
            assert_eq!(model.url.starts_with("https://github.com/askysh/margin/"), ours, "{id}");
            assert_eq!(model.sha256.is_some(), ours, "{id}");
            assert!(model.url.ends_with(&format!("/ggml-{id}.bin")), "{id}: {}", model.url);
            assert_eq!(model.approx_bytes, *bytes);
        }
    }

    #[test]
    fn a_file_with_another_checksum_is_refused() {
        assert!(check_sum(Some("aa"), "aa").is_ok());
        assert!(check_sum(Some("aa"), "ab").is_err());
        assert!(check_sum(None, "ab").is_ok());
    }

    #[test]
    fn a_download_with_another_checksum_leaves_no_file() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/ggml.bin", server.local_addr().unwrap());
        let serve = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let _ = socket.read(&mut [0; 4096]);
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nother").unwrap();
        });
        let dir = std::env::temp_dir().join(format!("margin-model-{}", std::process::id()));
        let dest = dir.join("ggml.bin");
        let file = ModelFile {
            id: "m".into(),
            label: "Model".into(),
            url,
            dest: dest.clone(),
            approx_bytes: 5,
            installed: false,
            live: false,
            sha256: Some(HINDI_MODEL_SHA256),
            local_only: false,
        };
        let error = fetch(&file, &mut |_| {}).unwrap_err();
        serve.join().unwrap();
        assert!(error.contains("not the expected file"), "{error}");
        assert!(!dest.exists() && !dest.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
