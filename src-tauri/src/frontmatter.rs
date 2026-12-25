//! Edit the frontmatter of a meeting file and keep every byte that the edit does not change.
//!
//! Core reads the YAML into a fixed `Frontmatter` struct and writes the struct back. That
//! drops keys that core does not know (`aliases`, `cssclasses`, `audio_retention: pinned`),
//! comments, key order and quoting (DATA-2). This module does the edit in text instead.
//!
//! - `edit` reads the frontmatter through core's struct, runs the change on a copy, and
//!   compares the struct before and after. Only the top-level keys whose value differs are
//!   written again. Every other key keeps its exact bytes. The comparison is between the two
//!   structs, not between the file and the new struct, so a `date` that core reads as local
//!   time is not rewritten unless the edit changes it.
//! - `merge_unknown_keys` puts back the keys that core dropped when it rewrote the whole
//!   file (Summarize again).
//!
//! The frontmatter is cut into blocks. A block is a line at column 0 that starts a key, with
//! its continuation lines: indented lines, `- ` items at column 0 and blank or comment lines
//! that sit between them. Blank lines and comment lines at column 0 that come right before a
//! key line are the `lead` of that block. A lead is never rewritten and never dropped, also
//! when its key changes or goes. A comment on the same line as a key belongs to the key, so
//! it goes when the key is rewritten.
//!
//! The result is read again through core's struct and compared with the expected values. If
//! it differs (for example, a frontmatter written in flow style), nothing is written.

use minutes_core::markdown::{split_frontmatter, Frontmatter};
use serde_yaml::{Mapping, Value};
use std::path::Path;

/// One top-level key with its lines. `key` is `None` only for the lines after the last key.
#[derive(Debug, Clone, PartialEq)]
struct Block {
    key: Option<String>,
    lead: String,
    text: String,
}

/// A file cut into the parts that an edit keeps: `open` is `---` and its line ending,
/// `fm` the frontmatter text as core's `split_frontmatter` returns it, `rest` everything
/// after it (the closing line and the body).
struct Split<'a> {
    open: &'a str,
    fm: &'a str,
    inner: &'a str,
    rest: &'a str,
    eol: &'static str,
}

fn split(content: &str) -> Result<Split<'_>, String> {
    let (fm, _) = split_frontmatter(content);
    if fm.is_empty() {
        return Err("not a meeting file (no frontmatter)".into());
    }
    let lead = if fm.starts_with("\r\n") {
        2
    } else if fm.starts_with('\n') {
        1
    } else {
        return Err("the frontmatter does not start on its own line".into());
    };
    let open = &content[..3 + lead];
    Ok(Split {
        open,
        fm: &content[3..3 + fm.len()],
        inner: &fm[lead..],
        rest: &content[3 + fm.len()..],
        eol: if lead == 2 { "\r\n" } else { "\n" },
    })
}

fn parse(fm: &str) -> Result<Frontmatter, String> {
    serde_yaml::from_str(fm).map_err(|e| format!("frontmatter does not parse: {e}"))
}

fn mapping(fm: &Frontmatter) -> Result<Mapping, String> {
    match serde_yaml::to_value(fm).map_err(|e| e.to_string())? {
        Value::Mapping(m) => Ok(m),
        _ => Err("frontmatter is not a mapping".into()),
    }
}

/// The key that a line starts at column 0, if it starts one.
fn key_of(line: &str) -> Option<String> {
    let first = line.chars().next()?;
    match first {
        ' ' | '\t' | '#' | '-' => None,
        '"' | '\'' => {
            let mut chars = line.char_indices().skip(1);
            while let Some((i, c)) = chars.next() {
                if first == '"' && c == '\\' {
                    chars.next();
                } else if c == first {
                    if first == '\'' && line[i + 1..].starts_with('\'') {
                        chars.next();
                        continue;
                    }
                    return line[i + 1..].trim_start_matches(' ').starts_with(':').then(|| line[1..i].to_string());
                }
            }
            None
        }
        _ => {
            let mut from = 0;
            while let Some(i) = line[from..].find(':') {
                let at = from + i;
                if line[at + 1..].is_empty() || line[at + 1..].starts_with([' ', '\t']) {
                    let key = line[..at].trim_end();
                    return (!key.is_empty()).then(|| key.to_string());
                }
                from = at + 1;
            }
            None
        }
    }
}

/// Cut frontmatter text (every line ends with a line ending) into blocks.
fn blocks(work: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut pending = String::new();
    for line in work.split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']);
        let trivia = text.trim().is_empty() || text.starts_with('#');
        if trivia {
            pending.push_str(line);
        } else if let Some(key) = key_of(text) {
            out.push(Block { key: Some(key), lead: std::mem::take(&mut pending), text: line.to_string() });
        } else if let Some(last) = out.last_mut() {
            last.text.push_str(&pending);
            last.text.push_str(line);
            pending.clear();
        } else {
            // Lines before the first key that are not a key: keep them as they are.
            out.push(Block { key: None, lead: String::new(), text: std::mem::take(&mut pending) + line });
        }
    }
    if !pending.is_empty() {
        out.push(Block { key: None, lead: pending, text: String::new() });
    }
    out
}

fn render_key(key: &Value, value: &Value, eol: &str) -> Result<String, String> {
    let mut one = Mapping::new();
    one.insert(key.clone(), value.clone());
    let yaml = serde_yaml::to_string(&one).map_err(|e| e.to_string())?;
    Ok(if eol == "\r\n" { yaml.replace('\n', "\r\n") } else { yaml })
}

fn assemble(sp: &Split, parts: &[Block]) -> String {
    let mut work = String::new();
    for b in parts {
        work.push_str(&b.lead);
        work.push_str(&b.text);
    }
    // The last line ending belongs to the closing `---` line, as in core's split.
    work.pop();
    format!("{}{}{}", sp.open, work, sp.rest)
}

/// Check that `text` reads back as the values that the edit wanted.
fn check(text: &str, want: &Mapping) -> Result<(), String> {
    let sp = split(text)?;
    if mapping(&parse(sp.fm)?)? == *want {
        Ok(())
    } else {
        Err("the frontmatter layout is not one that Margin can edit safely".into())
    }
}

/// Run `change` on the frontmatter of `content` and return the new file text. Only the
/// top-level keys whose value the change alters are written again, in place. A key that the
/// change adds goes at the end. A key that it removes is dropped.
pub fn edit(content: &str, change: impl FnOnce(&mut Frontmatter)) -> Result<String, String> {
    let sp = split(content)?;
    let current = parse(sp.fm)?;
    let before = mapping(&current)?;
    let mut edited = current;
    change(&mut edited);
    let after = mapping(&edited)?;

    let changed: Vec<&Value> = after.iter().filter(|(k, v)| before.get(*k) != Some(*v)).map(|(k, _)| k).collect();
    let removed: Vec<&Value> = before.keys().filter(|k| !after.contains_key(*k)).collect();
    if changed.is_empty() && removed.is_empty() {
        return Ok(content.to_string());
    }

    let work = format!("{}\n", sp.inner);
    let mut parts = blocks(&work);
    let mut seen: Vec<String> = Vec::new();
    for b in parts.iter_mut() {
        let Some(key) = b.key.clone() else { continue };
        let k = Value::String(key.clone());
        seen.push(key);
        if removed.contains(&&k) {
            b.text.clear();
        } else if changed.contains(&&k) {
            b.text = render_key(&k, &after[&k], sp.eol)?;
        }
    }
    for k in changed {
        if !matches!(k, Value::String(s) if seen.contains(s)) {
            let name = if let Value::String(s) = k { s.clone() } else { String::new() };
            parts.push(Block { key: Some(name), lead: String::new(), text: render_key(k, &after[k], sp.eol)? });
        }
    }
    let out = assemble(&sp, &parts);
    check(&out, &after)?;
    Ok(out)
}

/// After core rewrote a whole file, put back the top-level keys that core does not know.
/// A key is unknown to core when it is in the original frontmatter text but not in the
/// original read through core's struct. Each one goes (with its lead) after the key that
/// came before it in the original, when that key is still there, else at the end. The
/// order of the keys that core knows stays as core wrote it. The returned text is `None`
/// when there is nothing to put back.
pub fn merge_unknown_keys(original: &str, rewritten: &str) -> Result<Option<String>, String> {
    let Ok(old) = split(original) else { return Ok(None) };
    let Ok(old_struct) = parse(old.fm) else { return Ok(None) };
    let known = mapping(&old_struct)?;
    let old_blocks = blocks(&format!("{}\n", old.inner));
    let missing: Vec<usize> = old_blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.key.as_ref().is_some_and(|k| !known.contains_key(k.as_str())))
        .map(|(i, _)| i)
        .collect();
    if missing.is_empty() {
        return Ok(None);
    }

    let new = split(rewritten)?;
    let want = mapping(&parse(new.fm)?)?;
    let mut parts = blocks(&format!("{}\n", new.inner));
    let to_new_eol = |s: &str| {
        let lf = s.replace("\r\n", "\n");
        if new.eol == "\r\n" { lf.replace('\n', "\r\n") } else { lf }
    };
    for i in missing {
        let b = &old_blocks[i];
        let key = b.key.clone().unwrap_or_default();
        if parts.iter().any(|p| p.key.as_deref() == Some(key.as_str())) {
            continue;
        }
        let block = Block { key: Some(key), lead: to_new_eol(&b.lead), text: to_new_eol(&b.text) };
        let after = old_blocks[..i].iter().rev().find_map(|p| p.key.as_deref()).and_then(|prev| parts.iter().position(|p| p.key.as_deref() == Some(prev)));
        match after {
            Some(at) => parts.insert(at + 1, block),
            None => parts.push(block),
        }
    }
    // Lines after the last key (comments) stay last only when nothing was put behind them.
    let out = assemble(&new, &parts);
    check(&out, &want)?;
    Ok(Some(out))
}

/// Put back the keys that core dropped, in the file at `path` (see `merge_unknown_keys`).
/// The caller holds the file's lock. `original` is the file text from before core ran.
pub fn restore_unknown_keys(path: &Path, original: &str) -> Result<(), String> {
    let rewritten = crate::fsutil::read_meeting(path).map_err(|e| e.to_string())?;
    if let Some(merged) = merge_unknown_keys(original, &rewritten)? {
        crate::fsutil::write_atomic(path, merged.as_bytes(), None).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FM: &str = "title: \"T: one\"\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\nduration: 5m\n# a comment\naliases:\n  - Alpha\n  - 'b c'\ncssclasses: [wide]\naudio_retention: pinned\nstatus: complete\nattendees:\n  - A\n  - B\naction_items:\n- assignee: unassigned\n  task: send the deck\n  status: open\nspeaker_map:\n- speaker_label: SPEAKER_0\n  name: SPEAKER_0\n  confidence: low\n  source: llm\n";
    const BODY: &str = "\n## Summary\n\nS\n\n## Notes\n\n- a\n\n## Transcript\n\n[SPEAKER_0 0:00] hi\n";

    fn file(eol: &str) -> String {
        let lf = format!("---\n{FM}---\n{BODY}");
        if eol == "\n" { lf } else { lf.replace('\n', eol) }
    }

    /// The lines of `fm` for each top-level key, so a test can name what must stay.
    fn keep(text: &str, key: &str) -> String {
        let sp = split(text).unwrap();
        let work = format!("{}\n", sp.inner);
        let b = blocks(&work).into_iter().find(|b| b.key.as_deref() == Some(key)).unwrap();
        format!("{}{}", b.lead, b.text)
    }

    const OTHER_KEYS: [&str; 8] = ["title", "type", "date", "duration", "aliases", "cssclasses", "audio_retention", "status"];

    #[test]
    fn a_title_edit_changes_one_key() {
        for eol in ["\n", "\r\n"] {
            let before = file(eol);
            let after = edit(&before, |fm| fm.title = "New".into()).unwrap();
            let want = before.replace(&format!("title: \"T: one\"{eol}"), &format!("title: New{eol}"));
            assert_eq!(after, want, "eol {eol:?}");
        }
    }

    #[test]
    fn an_edit_that_changes_nothing_keeps_the_file() {
        let before = file("\n");
        assert_eq!(edit(&before, |_| {}).unwrap(), before);
        // The same value, so the key is not written again.
        assert_eq!(edit(&before, |fm| fm.title = "T: one".into()).unwrap(), before);
    }

    #[test]
    fn a_speaker_rename_keeps_every_other_key() {
        for eol in ["\n", "\r\n"] {
            let before = file(eol);
            let after = edit(&before, |fm| {
                fm.speaker_map[0].name = "Speaker A".into();
                fm.attendees.push("Speaker A".into());
            })
            .unwrap();
            for key in OTHER_KEYS.iter().chain(&["action_items"]) {
                assert_eq!(keep(&after, key), keep(&before, key), "{key} {eol:?}");
            }
            assert!(after.contains(&format!("- B{eol}- Speaker A{eol}")));
            assert!(after.contains(&format!("name: Speaker A{eol}")));
            assert_eq!(split_frontmatter(&after).1, split_frontmatter(&before).1);
            assert!(after.contains(&format!("# a comment{eol}")));
        }
    }

    #[test]
    fn a_tick_changes_the_status_only() {
        for eol in ["\n", "\r\n"] {
            let before = file(eol);
            let after = edit(&before, |fm| fm.action_items[0].status = "done".into()).unwrap();
            assert_eq!(after, before.replace(&format!("status: open{eol}"), &format!("status: done{eol}")));
        }
    }

    #[test]
    fn a_new_key_goes_to_the_end_and_a_removed_key_goes() {
        let before = file("\n");
        let after = edit(&before, |fm| {
            fm.tags.push("x".into());
            fm.attendees.clear();
        })
        .unwrap();
        assert!(after.contains("  confidence: low\n  source: llm\ntags:\n- x\n---\n"));
        assert!(!after.contains("attendees"));
        assert_eq!(keep(&after, "aliases"), keep(&before, "aliases"));
    }

    #[test]
    fn a_frontmatter_in_flow_style_is_refused() {
        let flow = "---\n{title: T, type: meeting, date: 2026-03-17T12:00:00-07:00}\n---\n\n## Notes\n\nn\n";
        assert!(edit(flow, |fm| fm.title = "U".into()).is_err());
        assert!(edit("no frontmatter\n", |fm| fm.title = "U".into()).is_err());
    }

    #[test]
    fn the_resummarize_merge_puts_unknown_keys_back() {
        for eol in ["\n", "\r\n"] {
            let original = file(eol);
            // What core writes: known keys only, its own order, LF.
            let rewritten = "---\ntitle: \"T: one\"\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\nduration: 5m\nstatus: complete\nattendees:\n- A\n- B\n---\n\n## Summary\n\nNew\n";
            let out = merge_unknown_keys(&original, rewritten).unwrap().unwrap();
            let (fm, body) = split_frontmatter(&out);
            assert!(body.ends_with("## Summary\n\nNew\n"));
            // The comment is the lead of `aliases`, and `aliases` follows `duration`.
            assert!(fm.contains("duration: 5m\n# a comment\naliases:\n  - Alpha\n  - 'b c'\ncssclasses: [wide]\naudio_retention: pinned\nstatus: complete\n"), "{fm:?}");
            assert!(!fm.contains('\r'));
        }
        // Nothing unknown, nothing to do.
        let plain = "---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\n---\n\n## Notes\n\nn\n";
        assert_eq!(merge_unknown_keys(plain, plain).unwrap(), None);
    }

    #[test]
    fn unknown_keys_keep_their_order_and_a_missing_neighbour_sends_one_to_the_end() {
        let original = "---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\nmystery: 1\nproject: x\n---\n\n## Notes\n\nn\n";
        let rewritten = "---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\n---\n\n## Notes\n\nn\n";
        let out = merge_unknown_keys(original, rewritten).unwrap().unwrap();
        // `mystery` follows `date`. `project` follows `mystery`.
        assert_eq!(out, original);
        // The key before `foo` is gone from the new file, so `foo` goes to the end.
        let original = "---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\ntags:\n- x\nfoo: 1\n---\n\n## Notes\n\nn\n";
        let out = merge_unknown_keys(original, rewritten).unwrap().unwrap();
        assert_eq!(out, "---\ntitle: T\ntype: meeting\ndate: 2026-03-17T12:00:00-07:00\nfoo: 1\n---\n\n## Notes\n\nn\n");
    }
}
