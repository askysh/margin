//! A review list for the knowledge base: facts below the confidence threshold, and
//! people who may be one person (UPSTREAM-PATCHES #38 in Margin's vendored copy).
//!
//! Without review, a fact below `knowledge.min_confidence` is only counted
//! (`facts_skipped`). With `knowledge.review = true`, each such fact is also kept in a
//! review store under `Config::minutes_dir()`, where a host can accept it (as written or
//! edited), or reject it. A decision takes effect through the normal authorized write:
//! `decide` records it and refreshes the source meeting with
//! `knowledge::refresh_after_source_change`, which retracts that meeting's derivatives
//! and writes them again. An accepted fact is then written at `Explicit` confidence,
//! because a person confirmed it. A rejected one is dropped. Nothing is written without a
//! decision.
//!
//! People: `suggest_person_merges` proposes names that `entity_cluster` finds plausibly
//! the same person. It never merges. `merge_people` records an explicit merge, and every
//! later write files the merged person's facts under the person kept. The meetings that
//! name the merged person are refreshed at once, so their facts move.

use crate::config::Config;
use crate::knowledge::{Confidence, PersonFacts};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The longest accepted fact text, in characters. A fact is one line on a person page.
const MAX_FACT_CHARS: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    /// Write the fact, with this text.
    Accepted { text: String },
    /// Never write the fact.
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewItem {
    pub id: String,
    pub meeting_path: String,
    pub source: String,
    pub person_slug: String,
    pub person_name: String,
    pub text: String,
    pub category: String,
    pub confidence: String,
    pub source_date: String,
    #[serde(default)]
    pub decision: Option<Decision>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Merge {
    pub into_slug: String,
    pub into_name: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    items: BTreeMap<String, ReviewItem>,
    /// Merged slug to the person kept.
    #[serde(default)]
    merges: BTreeMap<String, Merge>,
}

fn store_path() -> PathBuf {
    Config::minutes_dir().join("knowledge-review.json")
}

/// Runs `f` on the store under an exclusive file lock, so the processing worker and the
/// host process do not lose each other's changes. The store is written only when `f`
/// changed it, through a temp file and a rename. A store that does not parse is an error
/// and is never overwritten.
fn with_store<T>(f: impl FnOnce(&mut Store) -> T) -> Result<T, String> {
    use fs2::FileExt;
    let path = store_path();
    let dir = path.parent().ok_or("no folder for the review store")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("knowledge-review.lock"))
        .map_err(|e| e.to_string())?;
    lock.lock_exclusive().map_err(|e| e.to_string())?;
    let before = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    let mut store: Store = if before.is_empty() {
        Store::default()
    } else {
        serde_json::from_slice(&before).map_err(|e| format!("the knowledge review store is damaged: {e}"))?
    };
    let out = f(&mut store);
    let after = serde_json::to_vec_pretty(&store).map_err(|e| e.to_string())?;
    if after != before && !(before.is_empty() && store.items.is_empty() && store.merges.is_empty()) {
        let tmp = dir.join(format!(".knowledge-review.json.tmp-{}", std::process::id()));
        std::fs::write(&tmp, &after).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    }
    let _ = FileExt::unlock(&lock);
    Ok(out)
}

/// A stable id for a fact: the same fact from the same source keeps its decision when
/// the meeting is written again.
pub fn item_id(source: &str, person_slug: &str, text: &str) -> String {
    let mut h = Sha256::new();
    for part in [source, person_slug, text] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// Files merged people under the person kept, and joins their facts.
fn apply_merges(merges: &BTreeMap<String, Merge>, person_facts: &mut Vec<PersonFacts>) {
    let mut joined: Vec<PersonFacts> = Vec::with_capacity(person_facts.len());
    for mut pf in person_facts.drain(..) {
        if let Some(m) = merges.get(&pf.slug) {
            pf.slug.clone_from(&m.into_slug);
            pf.name.clone_from(&m.into_name);
        }
        match joined.iter_mut().find(|j| j.slug == pf.slug) {
            Some(j) => j.facts.extend(pf.facts),
            None => joined.push(pf),
        }
    }
    *person_facts = joined;
}

/// Applies merges and review decisions to the facts of one meeting, and keeps each new
/// fact below `min` for review. Called by the authorized write with the policy lock held.
/// A fact with no decision stays as it is, so the adapter skips and counts it as before.
pub(crate) fn apply(
    config: &Config,
    meeting_path: &Path,
    source: &str,
    person_facts: &mut Vec<PersonFacts>,
    min: Confidence,
) {
    if !config.knowledge.review {
        return;
    }
    let result = with_store(|store| {
        apply_merges(&store.merges, person_facts);
        for pf in person_facts.iter_mut() {
            pf.facts.retain_mut(|fact| {
                if fact.confidence.meets(min) {
                    return true;
                }
                let id = item_id(source, &pf.slug, &fact.text);
                match store.items.get(&id).and_then(|i| i.decision.clone()) {
                    Some(Decision::Accepted { text }) => {
                        fact.text = text;
                        fact.confidence = Confidence::Explicit;
                        true
                    }
                    Some(Decision::Rejected) => false,
                    None => {
                        store.items.entry(id.clone()).or_insert_with(|| ReviewItem {
                            id,
                            meeting_path: meeting_path.display().to_string(),
                            source: source.to_string(),
                            person_slug: pf.slug.clone(),
                            person_name: pf.name.clone(),
                            text: fact.text.clone(),
                            category: fact.category.clone(),
                            confidence: fact.confidence.as_str().to_string(),
                            source_date: fact.source_date.clone(),
                            decision: None,
                        });
                        true
                    }
                }
            });
        }
    });
    if let Err(error) = result {
        tracing::warn!(%error, "knowledge review store unavailable; facts below the threshold are only counted");
    }
}

/// Facts that wait for a decision, newest first. Facts of meetings that are gone are left
/// out.
pub fn pending(_config: &Config) -> Result<Vec<ReviewItem>, String> {
    let mut items: Vec<ReviewItem> = with_store(|store| {
        store.items.values().filter(|i| i.decision.is_none() && Path::new(&i.meeting_path).is_file()).cloned().collect()
    })?;
    items.sort_by(|a, b| b.source_date.cmp(&a.source_date).then_with(|| a.person_name.cmp(&b.person_name)).then_with(|| a.id.cmp(&b.id)));
    Ok(items)
}

/// One line of at most `MAX_FACT_CHARS` characters, or None.
fn clean_text(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty() && line.chars().count() <= MAX_FACT_CHARS).then_some(line)
}

/// Records a decision for one fact, then writes its meeting's knowledge again so the
/// decision takes effect.
pub fn decide(config: &Config, id: &str, decision: Decision) -> Result<(), String> {
    let decision = match decision {
        Decision::Accepted { text } => Decision::Accepted {
            text: clean_text(&text).ok_or(format!("A fact is one line of up to {MAX_FACT_CHARS} characters."))?,
        },
        Decision::Rejected => Decision::Rejected,
    };
    let meeting = with_store(|store| store.items.get(id).map(|item| item.meeting_path.clone()))?
        .ok_or("That fact is no longer in the review list.")?;
    // A fact's id holds its text, and its text can hold the meeting title, so a renamed or
    // edited meeting no longer makes that fact. A decision on it would be stored and never
    // written, while the list drops it. Such an item goes, and the person is told.
    let current = crate::knowledge::current_facts_for_review(Path::new(&meeting), config).ok();
    let still_there = with_store(|store| {
        let Some((source_key, mut person_facts)) = current else { return false };
        apply_merges(&store.merges, &mut person_facts);
        let found = person_facts.iter().any(|pf| pf.facts.iter().any(|f| item_id(&source_key, &pf.slug, &f.text) == id));
        match store.items.get_mut(id) {
            Some(item) if found => item.decision = Some(decision),
            _ => {
                store.items.remove(id);
            }
        }
        found
    })?;
    if !still_there {
        return Err("That fact is no longer in its meeting. The meeting changed since Margin listed it.".into());
    }
    crate::knowledge::refresh_after_source_change(Path::new(&meeting), config).map_err(|e| e.to_string())
}

/// Groups of names that may be one person, for a person to confirm. Names that are
/// already one person (the same slug, or merged) are left out. Each group is sorted.
pub fn suggest_person_merges(names: &[String]) -> Vec<Vec<String>> {
    let merges = with_store(|store| store.merges.clone()).unwrap_or_default();
    let canonical = |name: &str| {
        let slug = crate::knowledge::slugify(name);
        merges.get(&slug).map(|m| m.into_slug.clone()).unwrap_or(slug)
    };
    let mut unique: Vec<String> = Vec::new();
    for name in names {
        let name = name.trim();
        if !name.is_empty() && !unique.iter().any(|u| canonical(u) == canonical(name)) {
            unique.push(name.to_string());
        }
    }
    unique.sort();
    let mut edges = Vec::new();
    for i in 0..unique.len() {
        for j in (i + 1)..unique.len() {
            if crate::entity_cluster::names_plausibly_same_person(&unique[i], &unique[j]).is_some() {
                edges.push((i, j));
            }
        }
    }
    crate::entity_cluster::cluster_indices_with_check(unique.len(), &edges, || true)
        .unwrap_or_default()
        .into_iter()
        .filter(|group| group.len() > 1)
        .map(|group| group.into_iter().map(|i| unique[i].clone()).collect())
        .collect()
}

/// Files `from_name`'s facts under `into_name` from now on, and refreshes the meetings
/// that name `from_name` so their facts move. Returns how many meetings were refreshed.
pub fn merge_people(config: &Config, from_name: &str, into_name: &str) -> Result<usize, String> {
    let (from_name, into_name) = (from_name.trim(), into_name.trim());
    let from = crate::knowledge::slugify(from_name);
    let into = crate::knowledge::slugify(into_name);
    if from.is_empty() || into.is_empty() || from == into {
        return Err("Choose two different people.".into());
    }
    with_store(|store| {
        // Merging into someone already merged files under the person that one went to.
        let target = store.merges.get(&into).cloned().unwrap_or(Merge { into_slug: into.clone(), into_name: into_name.to_string() });
        if target.into_slug == from {
            return Err("These people are already one person.".to_string());
        }
        for m in store.merges.values_mut() {
            if m.into_slug == from {
                *m = target.clone();
            }
        }
        store.merges.insert(from.clone(), target);
        Ok(())
    })??;
    let needle = from_name.to_lowercase();
    let mut refreshed = 0;
    let mut failures = Vec::new();
    for path in crate::knowledge::live_corpus_markdown_paths(config) {
        let names_them = std::fs::read_to_string(&path).is_ok_and(|c| c.to_lowercase().contains(&needle));
        if !names_them {
            continue;
        }
        match crate::knowledge::refresh_after_source_change(&path, config) {
            Ok(()) => refreshed += 1,
            Err(e) => failures.push(e.to_string()),
        }
    }
    if failures.is_empty() {
        Ok(refreshed)
    } else {
        Err(format!("The merge is saved. {} meetings could not be updated yet: {}", failures.len(), failures.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::KnowledgeConfig;
    use crate::knowledge::Fact;
    use crate::test_support::TempHome;
    use tempfile::TempDir;

    fn fact(text: &str, confidence: Confidence) -> Fact {
        Fact { text: text.into(), category: "context".into(), confidence, source_meeting: "s".into(), source_date: "2026-12-01".into() }
    }

    fn config(meetings: &Path, knowledge: &Path, review: bool) -> Config {
        Config {
            output_dir: meetings.to_path_buf(),
            knowledge: KnowledgeConfig { enabled: true, path: knowledge.to_path_buf(), adapter: "wiki".into(), review, ..Default::default() },
            ..Config::default()
        }
    }

    #[test]
    fn ids_are_stable_and_separate_their_parts() {
        assert_eq!(item_id("a", "b", "c"), item_id("a", "b", "c"));
        assert_ne!(item_id("ab", "", "c"), item_id("a", "b", "c"));
        assert_eq!(item_id("a", "b", "c").len(), 24);
    }

    #[test]
    fn merges_join_facts_under_the_person_kept() {
        let mut merges = BTreeMap::new();
        merges.insert("jon".to_string(), Merge { into_slug: "john".into(), into_name: "John".into() });
        let mut people = vec![
            PersonFacts { slug: "john".into(), name: "John".into(), facts: vec![fact("a", Confidence::Strong)] },
            PersonFacts { slug: "jon".into(), name: "Jon".into(), facts: vec![fact("b", Confidence::Strong)] },
            PersonFacts { slug: "ann".into(), name: "Ann".into(), facts: vec![] },
        ];
        apply_merges(&merges, &mut people);
        assert_eq!(people.len(), 2);
        assert_eq!(people[0].facts.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
    }

    #[test]
    fn low_facts_wait_for_review_and_decisions_apply() {
        let _home = TempHome::new();
        let dir = TempDir::new().unwrap();
        let cfg = config(dir.path(), &dir.path().join("kb"), true);
        let meeting = dir.path().join("m.md");
        std::fs::write(&meeting, "x").unwrap();
        let facts = || vec![PersonFacts {
            slug: "priya".into(),
            name: "Priya".into(),
            facts: vec![fact("Mentioned in meeting: Plan", Confidence::Inferred), fact("Committed to: ship", Confidence::Explicit)],
        }];

        let mut people = facts();
        apply(&cfg, &meeting, "src", &mut people, Confidence::Strong);
        assert_eq!(people[0].facts.len(), 2, "no decision: the adapter skips it as before");
        let queue = pending(&cfg).unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].text, "Mentioned in meeting: Plan");
        assert_eq!(queue[0].confidence, "inferred");
        apply(&cfg, &meeting, "src", &mut facts(), Confidence::Strong);
        assert_eq!(pending(&cfg).unwrap().len(), 1, "the same fact is listed once");

        let id = queue[0].id.clone();
        with_store(|s| s.items.get_mut(&id).unwrap().decision = Some(Decision::Accepted { text: "Leads the plan".into() })).unwrap();
        let mut people = facts();
        apply(&cfg, &meeting, "src", &mut people, Confidence::Strong);
        assert_eq!(people[0].facts[0].text, "Leads the plan");
        assert_eq!(people[0].facts[0].confidence, Confidence::Explicit);
        assert!(pending(&cfg).unwrap().is_empty());

        with_store(|s| s.items.get_mut(&id).unwrap().decision = Some(Decision::Rejected)).unwrap();
        let mut people = facts();
        apply(&cfg, &meeting, "src", &mut people, Confidence::Strong);
        assert_eq!(people[0].facts.len(), 1, "a rejected fact is dropped");
    }

    #[test]
    fn without_review_nothing_is_stored() {
        let _home = TempHome::new();
        let dir = TempDir::new().unwrap();
        let cfg = config(dir.path(), &dir.path().join("kb"), false);
        let mut people = vec![PersonFacts { slug: "p".into(), name: "P".into(), facts: vec![fact("t", Confidence::Tentative)] }];
        apply(&cfg, &dir.path().join("m.md"), "src", &mut people, Confidence::Strong);
        assert!(!store_path().exists());
    }

    #[test]
    fn accepted_text_is_one_bounded_line() {
        assert_eq!(clean_text("  a\n b  "), Some("a b".into()));
        assert_eq!(clean_text("   "), None);
        assert_eq!(clean_text(&"x".repeat(MAX_FACT_CHARS + 1)), None);
    }

    #[test]
    fn suggestions_skip_names_that_are_already_one_person() {
        let _home = TempHome::new();
        let names: Vec<String> = ["Junrei", "Junlei", "Alex Kim", "alex kim", "Zoe"].iter().map(|s| s.to_string()).collect();
        assert_eq!(suggest_person_merges(&names), vec![vec!["Junlei".to_string(), "Junrei".to_string()]]);
        with_store(|s| s.merges.insert("junlei".into(), Merge { into_slug: "junrei".into(), into_name: "Junrei".into() })).unwrap();
        assert!(suggest_person_merges(&names).is_empty());
    }

    fn meeting(title: &str, attendee: &str, mentioned: &str) -> String {
        format!(
            "---\ntitle: {title}\ntype: meeting\ndate: 2026-06-10T12:00:00-07:00\nduration: 30m\nattendees: [{attendee}]\naction_items:\n  - assignee: {attendee}\n    task: Send the deck\n    status: open\ndecisions: []\nintents: []\nentities:\n  people:\n    - slug: {}\n      label: {mentioned}\n---\n\nnotes\n",
            crate::knowledge::slugify(mentioned)
        )
    }

    #[test]
    fn a_decision_and_a_merge_go_through_the_authorized_write() {
        let _home = TempHome::new();
        let meetings = TempDir::new().unwrap();
        let knowledge = TempDir::new().unwrap();
        let kb = knowledge.path().join("kb");
        std::fs::create_dir_all(&kb).unwrap();
        let cfg = config(meetings.path(), &kb, true);
        let path = meetings.path().join("plan.md");
        std::fs::write(&path, meeting("Plan", "Alex Kim", "Priya Raman")).unwrap();
        crate::knowledge::ingest_file(&path, &cfg).unwrap();
        let priya = kb.join("people").join("priya-raman.md");
        assert!(!priya.exists() || !std::fs::read_to_string(&priya).unwrap().contains("Mentioned in meeting"), "below the threshold: not written");

        let item = pending(&cfg).unwrap().into_iter().find(|i| i.person_slug == "priya-raman").expect("listed for review");
        decide(&cfg, &item.id, Decision::Accepted { text: "Owns the plan".into() }).unwrap();
        assert!(std::fs::read_to_string(&priya).unwrap().contains("Owns the plan"), "written after Accept");

        merge_people(&cfg, "Alex Kim", "Alexander Kim").unwrap();
        let kept = std::fs::read_to_string(kb.join("people").join("alexander-kim.md")).unwrap();
        assert!(kept.contains("Send the deck"), "the merged person's facts moved");
        let old = kb.join("people").join("alex-kim.md");
        assert!(!old.exists() || !std::fs::read_to_string(&old).unwrap().contains("Send the deck"), "and left the old page");
    }

    #[test]
    fn a_decision_on_a_fact_the_meeting_no_longer_makes_is_refused_and_the_item_goes() {
        let _home = TempHome::new();
        let meetings = TempDir::new().unwrap();
        let knowledge = TempDir::new().unwrap();
        let kb = knowledge.path().join("kb");
        std::fs::create_dir_all(&kb).unwrap();
        let cfg = config(meetings.path(), &kb, true);
        let path = meetings.path().join("plan.md");
        std::fs::write(&path, meeting("Plan", "Alex Kim", "Priya Raman")).unwrap();
        crate::knowledge::ingest_file(&path, &cfg).unwrap();
        let item = pending(&cfg).unwrap().into_iter().find(|i| i.person_slug == "priya-raman").expect("listed for review");

        // The fact reads "Mentioned in meeting: Plan": a new title makes it a different fact.
        std::fs::write(&path, meeting("Launch plan", "Alex Kim", "Priya Raman")).unwrap();
        let refused = decide(&cfg, &item.id, Decision::Accepted { text: "Owns the plan".into() });
        assert!(refused.is_err(), "a decision that cannot take effect is not stored as done");
        assert!(with_store(|s| !s.items.contains_key(&item.id)).unwrap(), "the stale item is gone");

        with_store(|s| {
            s.items.insert("a1".into(), ReviewItem {
                id: "a1".into(),
                meeting_path: path.display().to_string(),
                source: "hiring".into(),
                person_slug: "priya-raman".into(),
                person_name: "Priya Raman".into(),
                text: "Hand-written".into(),
                category: "mention".into(),
                confidence: "inferred".into(),
                source_date: "2026-06-10".into(),
                decision: None,
            })
        })
        .unwrap();
        assert!(decide(&cfg, "a1", Decision::Rejected).is_err(), "an item no fact matches is refused too");
        assert!(with_store(|s| !s.items.contains_key("a1")).unwrap());
    }
}
