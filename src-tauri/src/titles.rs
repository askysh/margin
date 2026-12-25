//! Titles cut at a word (DECISIONS.md D124). Core cuts a title that is longer than 60
//! characters after the 57th, often in the middle of a word, and adds "..." (`finalize_title`
//! in core's pipeline.rs). It does that to a title from the first words of a transcript and to
//! a long title of a calendar event. Margin cuts such a title after the last whole word, with
//! one "…".
//!
//! An older meeting shows this way and its file stays as it is. A new meeting gets the title
//! in its file when core is done with it (processing.rs). The file keeps its name.

/// Core's cut title: 57 characters and three dots.
const CORE_CUT: usize = 60;

/// Marks that no title ends on before the "…".
const MARKS: [char; 17] = [',', ';', ':', '.', '-', '–', '—', '(', '[', '/', '"', '\'', '“', '‘', '।', '&', '…'];

/// Words that do not end a title, in English and in Hindi.
const JOINING: &[&str] = &[
    "a", "an", "and", "as", "at", "but", "by", "for", "from", "in", "into", "of", "on", "or", "so", "that", "the", "then", "to", "with",
    "और", "या", "कि", "की", "के", "का", "को", "में", "से", "पर", "तो", "लिए",
];

/// The title with its cut at a word. None when core did not cut it.
pub fn tidied(title: &str) -> Option<String> {
    let head = title.strip_suffix("...").filter(|_| title.chars().count() == CORE_CUT)?;
    // Core does not say where its cut fell, so the last word counts as a part of a word.
    Some(at_a_word(head, true))
}

/// The title as Margin shows it.
pub fn shown(title: String) -> String {
    tidied(&title).unwrap_or(title)
}

/// `title` in at most `max` characters, cut after a whole word, for a place with little room.
pub fn within(title: &str, max: usize) -> String {
    if title.chars().count() <= max {
        return title.to_string();
    }
    let mut rest = title.chars();
    let head: String = rest.by_ref().take(max.saturating_sub(1)).collect();
    let partial = rest.next().is_some_and(|c| !c.is_whitespace());
    at_a_word(&head, partial)
}

/// `head`, the start of a longer text, as whole words and "…". `partial` says that its last
/// word can be the start of a longer one. A word is what stands between spaces, so no letter
/// and no Hindi vowel sign is cut off.
fn at_a_word(head: &str, partial: bool) -> String {
    let mut words: Vec<&str> = head.split_whitespace().collect();
    // One long word stays as far as it goes: there is no earlier place to cut.
    if partial && !head.ends_with(char::is_whitespace) && words.len() > 1 {
        words.pop();
    }
    while let Some(last) = words.pop() {
        let clean = last.trim_end_matches(MARKS);
        if clean.is_empty() || (!words.is_empty() && JOINING.contains(&clean.to_lowercase().as_str())) {
            continue;
        }
        words.push(clean);
        break;
    }
    format!("{}…", words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A title as core cuts it.
    fn core_cut(text: &str) -> String {
        assert!(text.chars().count() > 60, "{text}");
        format!("{}...", text.chars().take(57).collect::<String>())
    }

    #[test]
    fn a_cut_of_core_ends_at_a_whole_word() {
        let long = "We Should Move the Beta to Thursday Because the Import Fixes Need One More Review";
        assert_eq!(tidied(&core_cut(long)).unwrap(), "We Should Move the Beta to Thursday Because the Import…");
    }

    #[test]
    fn no_comma_and_no_joining_word_stays_before_the_dots() {
        let and = "Quarterly Planning for the Support Team, the Sales Team and the Product Group Together";
        assert_eq!(tidied(&core_cut(and)).unwrap(), "Quarterly Planning for the Support Team, the Sales Team…");
        // The cut falls just after "Help," so the word stays and its comma goes.
        let comma = "Pricing Onboarding Retention Hiring Budget Roadmap Help, Marketing Matters Today";
        assert_eq!(tidied(&core_cut(comma)).unwrap(), "Pricing Onboarding Retention Hiring Budget Roadmap Help…");
        assert_eq!(at_a_word("Plans - and the ", false), "Plans…");
    }

    #[test]
    fn hindi_and_mixed_titles_are_cut_between_words() {
        let long = "Aaj Ki Meeting में हम Release की Timing और Testing के बारे में विस्तार से बात करेंगे";
        let cut = tidied(&core_cut(long)).unwrap();
        assert!(cut.ends_with('…'), "{cut}");
        let words: Vec<&str> = cut.trim_end_matches('…').split(' ').collect();
        assert!(long.split(' ').collect::<Vec<_>>().starts_with(&words), "whole words of the text: {cut}");
        assert!(!["और", "के", "में", "से", "की"].contains(words.last().unwrap()), "{cut}");
    }

    #[test]
    fn a_title_that_core_did_not_cut_stays() {
        for title in ["Weekly sync", "Wait... what did we decide?", "Short and cut...", &"x".repeat(60)] {
            assert_eq!(tidied(title), None, "{title}");
            assert_eq!(shown(title.to_string()), title);
        }
    }

    #[test]
    fn a_short_place_gets_whole_words() {
        assert_eq!(within("Weekly sync", 40), "Weekly sync");
        assert_eq!(within("Design review of the onboarding and the permissions step", 40), "Design review of the onboarding…");
        // The cut falls just after a word: that word stays.
        assert_eq!(within("Design review of the onboarding", 14), "Design review…");
        assert!(within(&"a".repeat(80), 40).chars().count() <= 40);
    }

    /// The signature of core's cut. When core changes it, `tidied` must change with it.
    #[test]
    fn core_still_cuts_a_title_the_same_way() {
        let source = crate::coresrc::core_source("pipeline.rs").split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            source.contains(r#"if title.chars().count() > 60 { let truncated: String = title.chars().take(57).collect(); format!("{}...", truncated)"#),
            "core changed finalize_title. Recheck titles.rs (D124)."
        );
    }
}
