//! Model downloads with progress. minutes-core has no public downloader (UPSTREAM-PATCHES.md
//! #2), so we use the same URLs core and its CLI use and write to the directories our config
//! points at.

use crate::{corecfg, events, paths, speakermodel};
use minutes_core::config::Config;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::PathBuf;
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
    /// Recording does not wait for this file: the live transcript model, and the speaker model
    /// (D149).
    pub optional: bool,
    /// The file must have this checksum. For a file that does not come from its authors.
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
    let whisper = |model: &str, label: String, approx: u64| ModelFile {
        id: format!("whisper-{model}"),
        label,
        url: match model {
            corecfg::HINDI_MODEL => HINDI_MODEL_URL.into(),
            _ => format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{model}.bin"),
        },
        dest: models.join(format!("ggml-{model}.bin")),
        approx_bytes: approx,
        installed: false,
        optional: false,
        sha256: (model == corecfg::HINDI_MODEL).then_some(HINDI_MODEL_SHA256),
    };
    let mut files = vec![whisper(model, format!("Transcription model ({label})"), approx)];
    // The live transcript uses a smaller model when the chosen one is too slow for it.
    let live = corecfg::live_model(model);
    if &live != model {
        let approx = corecfg::MODELS.iter().find(|(id, _, _)| *id == live).map(|(_, _, b)| *b).unwrap_or(0);
        files.push(ModelFile { optional: true, ..whisper(&live, "Live transcript model".into(), approx) });
    }
    if cfg.transcription.vad_model == "silero-v6.2.0" {
        files.push(ModelFile {
            id: "vad".into(),
            label: "Voice activity detector".into(),
            url: "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v6.2.0.bin".into(),
            dest: models.join("ggml-silero-v6.2.0.bin"),
            approx_bytes: 885_000,
            installed: false,
            optional: false,
            sha256: None,
        });
    }
    files.extend(speakermodel::files());
    for f in &mut files {
        f.installed = std::fs::metadata(&f.dest).map(|m| m.len() > 0).unwrap_or(false);
    }
    files
}

pub fn all_installed(cfg: &Config) -> bool {
    required(cfg).iter().all(|f| f.installed)
}

/// Every model that recording needs is on disk. Without the live transcript model the live
/// transcript is empty, and without the speaker model the lines have no speakers. The meeting
/// is still transcribed.
pub fn ready_to_record(cfg: &Config) -> bool {
    ready(&required(cfg))
}

pub fn ready(files: &[ModelFile]) -> bool {
    files.iter().all(|f| f.installed || f.optional)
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
    let files: Vec<ModelFile> = required(&corecfg::load()).into_iter().filter(|f| !f.installed).collect();
    std::thread::Builder::new()
        .name("margin-models".into())
        .spawn(move || {
            show(match fetch_all(&files, &mut |f| fetch(f, &mut show)) {
                Some((id, error)) => Progress { id, downloaded: 0, total: 0, finished: false, all_done: true, error: Some(error) },
                None => Progress { id: "all".into(), downloaded: 0, total: 0, finished: true, all_done: true, error: None },
            });
            DOWNLOADING.store(false, Ordering::SeqCst);
        })
        .map_err(|e| {
            DOWNLOADING.store(false, Ordering::SeqCst);
            e.to_string()
        })?;
    Ok(())
}

/// Downloads each file, in this order. One that does not come keeps no other one away. The
/// answer is the first failure: the files that recording needs come first.
fn fetch_all(files: &[ModelFile], fetch: &mut dyn FnMut(&ModelFile) -> Result<(), String>) -> Option<(String, String)> {
    let mut failed = None;
    for f in files {
        if let Err(error) = fetch(f) {
            failed.get_or_insert((f.id.clone(), error));
        }
    }
    failed
}

fn show(p: Progress) {
    events::emit("model-progress", p);
}

/// One download that nobody asked for. Settings shows its progress, but an error is only the
/// answer: Margin tries again later.
pub fn fetch_quietly(f: &ModelFile) -> Result<(), String> {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Err("another download runs".into());
    }
    let done = fetch(f, &mut show);
    DOWNLOADING.store(false, Ordering::SeqCst);
    done
}

pub fn fetch(f: &ModelFile, progress: &mut dyn FnMut(Progress)) -> Result<(), String> {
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

/// The file on the disk has its checksum.
pub fn is_the_file(f: &ModelFile) -> bool {
    let mut hash = Sha256::new();
    let read = std::fs::File::open(&f.dest).and_then(|mut file| std::io::copy(&mut file, &mut hash));
    read.is_ok() && check_sum(f.sha256, &format!("{:x}", hash.finalize())).is_ok()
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
    fn one_file_that_does_not_come_keeps_no_other_one_away() {
        let files = required(&Config::default());
        let mut tried = Vec::new();
        let failed = fetch_all(&files, &mut |f| {
            tried.push(f.id.clone());
            if f.id == "vad" || f.id == "diarize-embedding" { Err(format!("no {}", f.id)) } else { Ok(()) }
        });
        assert_eq!(tried, files.iter().map(|f| f.id.clone()).collect::<Vec<_>>());
        assert_eq!(failed, Some(("vad".to_string(), "no vad".to_string())));
        assert_eq!(fetch_all(&files, &mut |_| Ok(())), None);
    }

    #[test]
    fn the_size_check_uses_only_the_size_the_server_sent() {
        assert!(check_size(100, Some(100)).is_ok());
        assert!(check_size(99, Some(100)).is_err());
        // No Content-Length: the estimate is not the size of the file.
        assert!(check_size(487_601_967, None).is_ok());
        assert!(check_size(0, None).is_err());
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
            optional: false,
            sha256: Some(HINDI_MODEL_SHA256),
        };
        let error = fetch(&file, &mut |_| {}).unwrap_err();
        serve.join().unwrap();
        assert!(error.contains("not the expected file"), "{error}");
        assert!(!dest.exists() && !dest.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
