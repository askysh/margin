//! Which speaker model Margin uses, and the change from the old one to the new one (D149).
//!
//! The model has two files: one finds speech and changes of voice, the other one tells voices
//! apart. A Margin before 0.0.16 has the files of the old model. After the update the new ones
//! are missing, and nobody may wait for them: Margin records and finishes meetings with the old
//! model, or without speakers when there is none.
//!
//! The files on the disk are the state, so there is no other record that can be wrong:
//!
//! - The old files are there: Margin uses the old model, also when the new files are there too.
//! - They are not there: Margin uses the new model. Without its files, core leaves the lines
//!   without speakers.
//!
//! So the change is one step, the removal of the old files. It happens only after the new model
//! worked on this computer, and while no worker runs. A worker reads the choice when it starts
//! and holds `speakers.lock` until it ends, so a meeting never loses its model in the middle.

use crate::models::{self, ModelFile};
use crate::{events, paths, prefs, processing};
use minutes_core::config::Config;
use minutes_core::diarize;
use serde::Serialize;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const NEW: &str = diarize::DIARIZATION_MODEL_COMMUNITY_1;
const OLD: &str = diarize::DIARIZATION_MODEL_LEGACY;
/// Measured on a real call and on synthetic meetings (D149).
const NEW_THRESHOLD: f32 = 0.55;

/// The files of the new model. They are a copy that another person made of the files of the
/// authors, so the download is one fixed version, and must have these checksums.
const SOURCE: &str = "https://huggingface.co/altunenes/speaker-diarization-community-1-onnx/resolve/e2e09da94ae093a56cd5a60a09b138ae3da1959c";
const SEGMENTATION_SHA256: &str = "62d59a487d8ba877d0bd1638c53aa06a810bdb104fb776a27ec2204521711006";
const VOICES_SHA256: &str = "b62448ababb2ee9fc1ce51870553507893ea427fb1fd77e199af425ff1ed0677";

/// Reset leaves this file: another process can hold it.
pub const LOCK: &str = "speakers.lock";

/// A quiet moment comes soon. A download that failed waits longer each time.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
const FIRST_RETRY: Duration = Duration::from_secs(60);
const LAST_RETRY: Duration = Duration::from_secs(3600);

/// What the config needs for one of the two models.
fn config_of(name: &str) -> Config {
    let mut cfg = Config::default();
    cfg.diarization.model = name.into();
    cfg.diarization.model_path = paths::diarization_models_dir();
    if name == NEW {
        cfg.diarization.threshold = NEW_THRESHOLD;
    }
    cfg
}

fn names_of(model: &str) -> [&'static str; 2] {
    let cfg = config_of(model);
    [diarize::diarization_model_for_config(&cfg).segmentation_filename, diarize::embedding_model_for_config(&cfg).filename]
}

fn is_there(file: &Path) -> bool {
    std::fs::metadata(file).is_ok_and(|m| m.len() > 0)
}

fn complete(dir: &Path, model: &str) -> bool {
    names_of(model).iter().all(|name| is_there(&dir.join(name)))
}

fn chosen(dir: &Path) -> &'static str {
    if complete(dir, OLD) { OLD } else { NEW }
}

/// Puts the model of this moment in the config.
pub fn choose(cfg: &mut Config) {
    put(cfg, chosen(&paths::diarization_models_dir()));
}

fn put(cfg: &mut Config, model: &str) {
    let of = config_of(model).diarization;
    (cfg.diarization.model, cfg.diarization.threshold) = (of.model, of.threshold);
}

/// The config for saved voices. They are always of the new model: a voice of the old one would
/// have to be made again.
pub fn for_voices(mut cfg: Config) -> Config {
    put(&mut cfg, NEW);
    cfg
}

/// Margin uses the new model now. Before that it saves no voice.
pub fn in_use() -> bool {
    in_use_in(&paths::diarization_models_dir())
}

fn in_use_in(dir: &Path) -> bool {
    chosen(dir) == NEW && complete(dir, NEW)
}

/// The downloads. The old files are never one of them.
pub fn files() -> Vec<ModelFile> {
    let [segmentation, voices] = names_of(NEW);
    let file = |id: &str, label: &str, name: &str, dest: &str, approx_bytes, sha256| ModelFile {
        id: id.into(),
        label: label.into(),
        url: format!("{SOURCE}/{name}"),
        dest: paths::diarization_models_dir().join(dest),
        approx_bytes,
        installed: false,
        optional: true,
        sha256: Some(sha256),
    };
    vec![
        file("diarize-segmentation", "Speaker separation", "segmentation-community-1.onnx", segmentation, 5_916_375, SEGMENTATION_SHA256),
        file("diarize-embedding", "Voice recognition", "embedding_model.onnx", voices, 26_544_032, VOICES_SHA256),
    ]
}

// ---------------------------------------------------------------- one worker, one model

fn lock_file(state: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(state)?;
    OpenOptions::new().create(true).truncate(false).write(true).read(true).open(state.join(LOCK))
}

/// The worker holds this from before it reads the config until it ends. More than one process
/// can hold it. Without a lock file the worker goes on: a meeting is worth more than a model.
pub fn hold(state: &Path) -> Option<File> {
    let file = lock_file(state).inspect_err(|error| tracing::warn!(%error, "no lock for the speaker model")).ok()?;
    file.lock_shared().inspect_err(|error| tracing::warn!(%error, "no lock for the speaker model")).ok()?;
    Some(file)
}

// ---------------------------------------------------------------- the change

/// The parts of the change that a test replaces.
struct Hands<'a> {
    /// Downloads one file.
    fetch: &'a mut dyn FnMut(&ModelFile) -> Result<(), String>,
    /// Runs the new model once.
    works: &'a mut dyn FnMut() -> bool,
    /// Nothing records and no meeting waits.
    quiet: &'a dyn Fn() -> bool,
}

#[derive(Debug, PartialEq)]
enum Next {
    /// The new model is in use, or it does not work here. The next start looks again.
    Done,
    /// The download failed.
    Retry,
    /// It is no quiet moment.
    Wait,
}

fn step(dir: &Path, state: &Path, files: &[ModelFile], hands: &mut Hands) -> Next {
    // A link: the files belong to another place, such as the real Margin of a person who runs
    // a test copy. Nothing there is ours to change.
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_symlink()) {
        tracing::warn!("the folder of the speaker models is a link, so its files stay as they are");
        return Next::Done;
    }
    for file in files.iter().filter(|f| !is_there(&f.dest)) {
        if let Err(error) = (hands.fetch)(file) {
            tracing::info!(%error, "the new speaker model is not here yet");
            return Next::Retry;
        }
    }
    let old: Vec<PathBuf> = names_of(OLD).iter().map(|name| dir.join(name)).filter(|f| f.exists()).collect();
    if old.is_empty() {
        return Next::Done;
    }
    if !(hands.quiet)() {
        return Next::Wait;
    }
    if !(hands.works)() {
        // A disk can break a file after the download. Then it comes again.
        let broken: Vec<_> = files.iter().filter(|f| !models::is_the_file(f)).collect();
        tracing::error!(broken = broken.len(), "the new speaker model does not work, so the old one stays");
        let gone = broken.iter().filter(|f| std::fs::remove_file(&f.dest).is_ok()).count();
        return if gone > 0 { Next::Retry } else { Next::Done };
    }
    // A worker that started in the meantime uses the old files. Its turn first.
    let Ok(lock) = lock_file(state) else { return Next::Wait };
    if lock.try_lock().is_err() {
        return Next::Wait;
    }
    // The check of the model takes seconds, and a recording can start in them.
    if !(hands.quiet)() {
        return Next::Wait;
    }
    // The first file that goes makes the old model incomplete, so a failure here changes nothing.
    let removed = old.iter().map(std::fs::remove_file).filter(|r| r.is_ok()).count();
    let _ = lock.unlock();
    tracing::info!(removed, of = old.len(), "the new speaker model is in use");
    if chosen(dir) == NEW { Next::Done } else { Next::Wait }
}

/// The whole engine runs on a few seconds of made-up sound. It finds nobody in it, but both
/// files load and give an answer. A model that this computer cannot run gives none.
fn works() -> bool {
    works_in(&paths::diarization_models_dir(), &paths::state_dir())
}

fn works_in(dir: &Path, state: &Path) -> bool {
    let wav = state.join("speaker-model-check.wav");
    let mut cfg = config_of(NEW);
    cfg.diarization.model_path = dir.into();
    let ok = write_sound(&wav).is_ok()
        && diarize::diarize(&wav, &cfg).is_some()
        && diarize::SpeakerEmbeddingSession::load(&cfg).and_then(|mut s| s.extract_window(&sound())).is_ok_and(|voice| !voice.is_empty() && voice.iter().all(|v| v.is_finite()));
    let _ = std::fs::remove_file(&wav);
    ok
}

/// Three seconds of a sound with the pitch and the pulse of a voice.
fn sound() -> Vec<i16> {
    (0..48_000)
        .map(|n| {
            let t = f64::from(n) / 16_000.0;
            let tone: f64 = (1..12).map(|k| (std::f64::consts::TAU * 140.0 * f64::from(k) * t).sin() / f64::from(k)).sum();
            (tone * (0.6 + 0.4 * (std::f64::consts::TAU * 4.0 * t).sin()) * 6000.0) as i16
        })
        .collect()
}

fn write_sound(path: &Path) -> Result<(), String> {
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut wav = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    sound().into_iter().try_for_each(|s| wav.write_sample(s)).and_then(|()| wav.finalize()).map_err(|e| e.to_string())
}

/// Brings the new model in the background, and changes to it. Setup downloads the files of a
/// new user, so this waits for the end of setup.
pub fn spawn() {
    let run = || {
        let mut retry = FIRST_RETRY;
        loop {
            let next = if prefs::load().onboarding_complete {
                step(
                    &paths::diarization_models_dir(),
                    &paths::state_dir(),
                    &files(),
                    &mut Hands {
                        fetch: &mut |f: &ModelFile| models::fetch_quietly(f),
                        works: &mut works,
                        quiet: &|| !crate::recorder::recorder().is_recording() && !processing::busy() && !minutes_core::jobs::worker_active(),
                    },
                )
            } else {
                Next::Wait
            };
            match next {
                Next::Done => break,
                Next::Wait => std::thread::sleep(LOOK_AGAIN),
                Next::Retry => {
                    std::thread::sleep(retry);
                    retry = (retry * 4).min(LAST_RETRY);
                }
            }
        }
        // Settings → Speakers says what Margin does with the saved voices now.
        events::emit(events::VOICES, ());
    };
    if let Err(error) = std::thread::Builder::new().name("margin-speakers".into()).spawn(run) {
        tracing::error!(%error, "the new speaker model does not come");
    }
}

/// What Settings says about the speaker model.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Ready,
    /// The old model does the work until the new one is in use.
    Old,
    /// Meetings have no speakers for now.
    Missing,
}

pub fn state() -> State {
    state_in(&paths::diarization_models_dir())
}

fn state_in(dir: &Path) -> State {
    match chosen(dir) {
        OLD => State::Old,
        _ if complete(dir, NEW) => State::Ready,
        _ => State::Missing,
    }
}

#[cfg(test)]
#[path = "speakermodel_tests.rs"]
mod tests;
