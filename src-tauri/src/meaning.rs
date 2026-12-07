//! Search by meaning (D115, D116): core's semantic index, and its fusion with Margin's
//! word search.
//!
//! Core embeds each meeting with EmbeddingGemma 2 in its own helper process,
//! `minutes-embed-worker` (core `semantic.rs`), and keeps the vectors under its state
//! folder (`semantic_index.rs`). Margin turns this on only from Settings: the switch is off
//! by default, and the 310 MB model downloads only on the Download click. The helper is
//! found where core looks for it: `MINUTES_EMBED_WORKER`, or beside Margin's binary, where
//! a bundled sidecar lands. Without it, the switch says so and stays off.
//!
//! When meaning search is ready, a search fuses the word hits and the meaning hits with
//! reciprocal rank fusion (`rrf`).

use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// RRF's constant. Cormack, Clarke and Büttcher, "Reciprocal Rank Fusion outperforms
/// Condorcet and individual Rank Learning Methods", SIGIR 2009, use k = 60.
pub const RRF_K: f64 = 60.0;

/// How many meetings the meaning side contributes.
const MEANING_LIMIT: usize = 10;

/// The lowest cosine similarity that counts as related. A guess, not measured on real
/// meetings: below it, a query with no related meeting would still list ten.
const MEANING_FLOOR: f32 = 0.3;

static INDEXING: AtomicBool = AtomicBool::new(false);
static DONE: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MeaningView {
    /// The switch in Settings.
    pub on: bool,
    /// The helper process is in this build or set by `MINUTES_EMBED_WORKER`.
    pub helper: bool,
    /// The model is downloaded.
    pub model: bool,
    /// Meetings checked and in total while the index catches up, else None.
    pub indexing: Option<(usize, usize)>,
}

fn model_root() -> PathBuf {
    crate::paths::models_dir()
}

pub fn view() -> MeaningView {
    MeaningView {
        on: crate::prefs::load().meaning_search,
        helper: minutes_core::semantic::worker_path().is_some(),
        model: minutes_core::semantic::model_installed(&model_root()),
        indexing: INDEXING.load(Ordering::Relaxed).then(|| (DONE.load(Ordering::Relaxed), TOTAL.load(Ordering::Relaxed))),
    }
}

fn ready(v: &MeaningView) -> bool {
    v.on && v.helper && v.model
}

/// Turns meaning search on or off. On needs the helper and the model, so that the switch
/// never reads on while nothing can run.
pub fn set_on(on: bool) -> Result<MeaningView, String> {
    let v = view();
    if on && !v.helper {
        return Err("Search by meaning needs a helper that this build of Margin does not have.".into());
    }
    if on && !v.model {
        return Err("Download the meaning model first.".into());
    }
    let mut p = crate::prefs::load();
    p.meaning_search = on;
    crate::prefs::save(&p)?;
    if on {
        index_in_background();
    }
    Ok(view())
}

/// Downloads and checks the model (core verifies its SHA-256), then turns meaning search
/// on. Only the Download button calls this.
pub fn download() -> Result<MeaningView, String> {
    if minutes_core::semantic::worker_path().is_none() {
        return Err("Search by meaning needs a helper that this build of Margin does not have.".into());
    }
    minutes_core::semantic::install_model(&model_root())?;
    set_on(true)
}

/// Brings the index in step with the meetings folder, on its own thread. A second call
/// while one runs does nothing: the running one reads the folder as it goes.
pub fn index_in_background() {
    if !ready(&view()) || INDEXING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("margin-meaning-index".into()).spawn(|| {
        let cfg = crate::corecfg::load();
        let mut embedder = minutes_core::semantic::SharedEmbedder::new(&model_root());
        let result = minutes_core::semantic_search::sync(&cfg, &mut embedder, |done, total| {
            DONE.store(done, Ordering::Relaxed);
            TOTAL.store(total, Ordering::Relaxed);
            crate::prefs::load().meaning_search
        });
        INDEXING.store(false, Ordering::SeqCst);
        match result {
            Ok(stats) => tracing::info!(embedded = stats.embedded, removed = stats.removed, "meaning index up to date"),
            Err(error) => tracing::warn!(%error, "meaning index not updated"),
        }
        crate::events::emit("meaning-index", view());
    });
    if spawned.is_err() {
        INDEXING.store(false, Ordering::SeqCst);
    }
}

/// Meetings related to `query` by meaning, best first, with an excerpt. None when meaning
/// search is off or not ready, or the helper fails: the word search then stands alone.
pub fn hits(query: &str) -> Option<Vec<(String, String)>> {
    if !ready(&view()) {
        return None;
    }
    let cfg = crate::corecfg::load();
    let mut embedder = minutes_core::semantic::SharedEmbedder::new(&model_root());
    let filters = minutes_core::search::SearchFilters::default();
    match minutes_core::semantic_search::search(&cfg, &mut embedder, query, &filters, MEANING_LIMIT) {
        Ok(found) => Some(
            found
                .into_iter()
                .filter(|(_, score)| *score >= MEANING_FLOOR)
                .map(|(r, _)| (r.path.display().to_string(), r.snippet))
                .collect(),
        ),
        Err(error) => {
            tracing::warn!(%error, "search by meaning failed; words only");
            None
        }
    }
}

/// Reciprocal rank fusion: each item scores the sum of 1 / (k + rank) over the lists it is
/// in, rank counted from 1 (Cormack et al. 2009). Best first. Equal scores keep the order
/// in which the items first appear, lists taken in order, so the result is the same on
/// every run.
pub fn rrf<T: Clone + Eq + std::hash::Hash>(lists: &[Vec<T>], k: f64) -> Vec<T> {
    let mut scores: HashMap<T, (f64, usize)> = HashMap::new();
    let mut seen = 0;
    for list in lists {
        for (i, item) in list.iter().enumerate() {
            let entry = scores.entry(item.clone()).or_insert_with(|| {
                seen += 1;
                (0.0, seen)
            });
            entry.0 += 1.0 / (k + (i + 1) as f64);
        }
    }
    let mut ranked: Vec<(T, (f64, usize))> = scores.into_iter().collect();
    ranked.sort_by(|a, b| b.1 .0.total_cmp(&a.1 .0).then(a.1 .1.cmp(&b.1 .1)));
    ranked.into_iter().map(|(item, _)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rrf_rewards_items_in_both_lists() {
        let words = vec!["a", "b", "c"];
        let meaning = vec!["c", "d"];
        assert_eq!(rrf(&[words, meaning], RRF_K), vec!["c", "a", "b", "d"]);
    }

    #[test]
    fn rrf_scores_follow_the_formula() {
        // a: 1/61 + 1/62, b: 1/62 + 1/61. Equal, so first seen wins.
        assert_eq!(rrf(&[vec!["a", "b"], vec!["b", "a"]], RRF_K), vec!["a", "b"]);
        // With k = 0: x and q score 1 (rank 1 once), y scores 1/2 + 1/2 = 1, and z scores
        // 1/3 + 1/3. The three ties keep the order in which they first appear.
        assert_eq!(rrf(&[vec!["x", "y", "z"], vec!["q", "y", "z"]], 0.0), vec!["x", "y", "q", "z"]);
    }

    #[test]
    fn rrf_of_one_list_keeps_its_order_and_of_none_is_empty() {
        assert_eq!(rrf(&[vec![3, 1, 2]], RRF_K), vec![3, 1, 2]);
        assert!(rrf::<u8>(&[], RRF_K).is_empty());
        assert_eq!(rrf(&[vec![1], vec![]], RRF_K), vec![1]);
    }

    #[test]
    fn the_switch_needs_the_helper_and_the_model() {
        let v = MeaningView { on: true, helper: true, model: false, indexing: None };
        assert!(!ready(&v));
        assert!(ready(&MeaningView { model: true, ..v.clone() }));
        assert!(!ready(&MeaningView { on: false, model: true, ..v }));
    }
}
