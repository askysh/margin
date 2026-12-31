//! "Report a problem" (DECISIONS.md D153): the text of a report, and the mail program or the
//! browser that opens with it.
//!
//! The text has what a developer asks for first: the version, the computer and the settings of
//! the transcription. The facts of a meeting (jobfacts.rs) are in it only when the user picks that
//! meeting. It never has a title, a name, a word of a transcript, a path, the day or the time of a
//! meeting, or the name of the computer or of its user. Text that Margin does not know itself is
//! left out, because it could hold one of these. The window shows the exact text, and the user
//! sends it: by email, as an issue, or as a file in any other way. Margin sends nothing and has no
//! server for this.

use crate::appname::APP_NAME;
use crate::{corecfg, jobfacts, power, prefs, rolling};
use serde::{Deserialize, Serialize};

/// `src/components/ReportProblem.tsx` shows the same address.
const MAIL: &str = "mail@akashmishra.com";
const ISSUES: &str = "https://github.com/askysh/margin/issues/new";
/// The form of a report that comes from the app: `.github/ISSUE_TEMPLATE/from-the-app.yml`.
const FORM: &str = "from-the-app.yml";

/// Windows refuses to open an address of more than 2083 characters.
const MAIL_LIMIT: usize = if cfg!(windows) { 2_000 } else { 8_000 };
/// GitHub refuses an address of more than about 8 KB. Windows gives a web address to the browser
/// with the same limit as above.
const ISSUE_LIMIT: usize = if cfg!(windows) { 2_000 } else { 7_500 };

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Way {
    Email,
    Issue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sent {
    /// False when the text was too long for an address, so the user pastes it.
    pub whole: bool,
}

/// The text of a report with the facts of the meetings that the user picked.
pub fn text(job_ids: &[String]) -> String {
    let (cfg, prefs) = (corecfg::load(), prefs::load());
    let on = |on: bool| if on { "on" } else { "off" };
    let mut lines = vec![format!("{APP_NAME} {}{}", env!("CARGO_PKG_VERSION"), if from_store() { ", from the Microsoft Store" } else { "" })];
    lines.extend(imp::computer());
    lines.push(format!("Power: {}", power::power_source().unwrap_or_else(|| "not known".into())));
    let model = corecfg::MODELS.iter().map(|m| m.0).find(|id| *id == cfg.transcription.model).unwrap_or("other");
    let language = cfg.transcription.language.as_deref().map_or("auto", |l| corecfg::LANGUAGES.iter().map(|&(code, _)| code).find(|code| *code == l).unwrap_or("other"));
    lines.push(format!("Speech model: {model}. Language: {language}"));
    lines.push(format!("Transcribe during the meeting: {}. Tell speakers apart: {}", on(rolling::pref()), on(cfg.diarization.engine != "none")));
    if cfg!(windows) {
        lines.push(format!("Use the graphics card: {}", on(!prefs.no_gpu)));
    }
    for (n, id) in job_ids.iter().enumerate() {
        lines.push(String::new());
        lines.push(format!("Meeting {}:", n + 1));
        lines.push(jobfacts::report_text(id).unwrap_or_else(|| "No facts are kept for it.".into()));
    }
    lines.join("\n")
}

fn from_store() -> bool {
    #[cfg(windows)]
    return crate::win::is_packaged();
    #[cfg(not(windows))]
    false
}

/// Opens the mail program or the browser with the report. The window has copied `text` before.
pub fn open(way: Way, about: &str, text: &str) -> Result<Sent, String> {
    let (url, sent) = address(way, about.trim(), text);
    let what = if way == Way::Email { "your mail program" } else { "your browser" };
    crate::calendar_watch::try_open_url(&url).map_err(|e| {
        tracing::warn!(error = %e, ?way, "could not open a report");
        format!("Couldn't open {what}. The report is copied. Send it to {MAIL}.")
    })?;
    Ok(sent)
}

/// Writes the report to the file that the user chose in the save dialog. It is always a `.txt`.
pub fn save(path: &std::path::Path, about: &str, text: &str) -> Result<std::path::PathBuf, String> {
    let mut path = path.to_path_buf();
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt")) {
        let mut name = path.file_name().ok_or("Choose a name for the file.")?.to_os_string();
        name.push(".txt");
        path.set_file_name(name);
    }
    std::fs::write(&path, whole(about.trim(), text) + "\n").map_err(|e| format!("Couldn't save the report: {e}"))?;
    Ok(path)
}

/// The words of the user, then the facts.
fn whole(about: &str, text: &str) -> String {
    if about.is_empty() {
        text.to_string()
    } else {
        format!("{about}\n\n{text}")
    }
}

/// The address, and if the whole text is in it.
fn address(way: Way, about: &str, text: &str) -> (String, Sent) {
    let limit = if way == Way::Email { MAIL_LIMIT } else { ISSUE_LIMIT };
    let whole = build(way, about, text);
    if whole.len() <= limit {
        return (whole, Sent { whole: true });
    }
    // The words of the user are more important than the facts, which are on the clipboard.
    const PASTE: &str = "(Paste the report here. It is copied. Or attach the file, if you saved one.)";
    let mut about = about.to_string();
    loop {
        let url = build(way, &about, PASTE);
        if url.len() <= limit || about.is_empty() {
            return (url, Sent { whole: false });
        }
        let keep = about.chars().count().saturating_sub(50);
        about = about.chars().take(keep).collect();
    }
}

fn build(way: Way, about: &str, text: &str) -> String {
    match way {
        Way::Email => {
            // RFC 6068: a line break in the body is %0D%0A.
            let body = whole(about, text).replace("\r\n", "\n").replace('\n', "\r\n");
            format!("mailto:{MAIL}?subject={}&body={}", encode(&format!("{APP_NAME}: a problem")), encode(&body))
        }
        Way::Issue => format!("{ISSUES}?template={FORM}&what={}&report={}", encode(about), encode(text)),
    }
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn gigabytes(bytes: u64) -> String {
    format!("Memory: {:.0} GB", bytes as f64 / f64::from(1u32 << 30))
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(0, usize::from)
}

#[cfg(windows)]
mod imp {
    pub fn computer() -> Vec<String> {
        let about = crate::win::about_computer();
        let known = |v: Option<String>| v.unwrap_or_else(|| "not known".into());
        vec![
            format!("Windows {}", known(about.windows)),
            format!("Processor: {}, {} threads", known(about.processor), super::threads()),
            about.memory.map_or("Memory: not known".into(), super::gigabytes),
            format!("Graphics: {}", if about.graphics.is_empty() { "not known".into() } else { about.graphics.join(", ") }),
        ]
    }
}

#[cfg(not(windows))]
mod imp {
    /// The processor has the graphics in it on a Mac with Apple silicon.
    pub fn computer() -> Vec<String> {
        let read = |name: &str| {
            let out = std::process::Command::new("/usr/sbin/sysctl").args(["-n", name]).output().ok()?;
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (out.status.success() && !text.is_empty()).then_some(text)
        };
        let known = |name: &str| read(name).unwrap_or_else(|| "not known".into());
        vec![
            format!("macOS {}", known("kern.osproductversion")),
            format!("Processor: {}, {} threads", known("machdep.cpu.brand_string"), super::threads()),
            read("hw.memsize").and_then(|t| t.parse().ok()).map_or("Memory: not known".into(), super::gigabytes),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_holds_the_words_and_the_text() {
        let (mail, sent) = address(Way::Email, "It stopped & I waited", "Margin 1\nMemory: 16 GB");
        assert!(sent.whole);
        assert!(mail.starts_with("mailto:mail@akashmishra.com?subject="), "{mail}");
        assert!(mail.ends_with("&body=It%20stopped%20%26%20I%20waited%0D%0A%0D%0AMargin%201%0D%0AMemory%3A%2016%20GB"), "{mail}");
        let (issue, _) = address(Way::Issue, "a#b", "x\ny");
        assert_eq!(issue, "https://github.com/askysh/margin/issues/new?template=from-the-app.yml&what=a%23b&report=x%0Ay");
    }

    #[test]
    fn a_long_report_asks_for_a_paste_and_keeps_the_words_of_the_user() {
        for way in [Way::Email, Way::Issue] {
            let (url, sent) = address(way, "The transcript took 13 hours", &"line of facts\n".repeat(900));
            assert!(!sent.whole);
            assert!(url.contains("took%2013%20hours") && url.contains("Paste%20the%20report"), "{url}");
            let (url, _) = address(way, &"मीटिंग ".repeat(2000), "x");
            assert!(url.len() <= MAIL_LIMIT.max(ISSUE_LIMIT), "{}", url.len());
        }
    }

    #[test]
    fn the_file_has_the_words_and_the_text_and_ends_with_txt() {
        let dir = std::env::temp_dir().join(format!("margin-report-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = save(&dir.join("Margin 0.0.17 report"), " It stopped ", "Memory: 16 GB").unwrap();
        assert_eq!(file.file_name().unwrap(), "Margin 0.0.17 report.txt");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "It stopped\n\nMemory: 16 GB\n");
        assert_eq!(save(&dir.join("a.TXT"), "", "x").unwrap().file_name().unwrap(), "a.TXT");
        std::fs::remove_dir_all(dir).ok();
    }

    /// The name of the computer and of its user are the two that a system call could bring in.
    #[test]
    fn the_lines_about_the_computer_do_not_name_it_or_its_user() {
        let lines = imp::computer().join("\n").to_lowercase();
        for name in ["COMPUTERNAME", "USERNAME", "USER", "HOSTNAME"].iter().filter_map(|v| std::env::var(v).ok()).filter(|n| n.len() > 3) {
            assert!(!lines.contains(&name.to_lowercase()), "a name of this computer is in: {lines}");
        }
    }

    #[test]
    fn the_window_shows_the_address_that_the_mail_uses() {
        assert!(include_str!("../../src/components/ReportProblem.tsx").contains(&format!("const MAIL = \"{MAIL}\";")));
    }

    /// The form on GitHub fills its fields from the address by their ids.
    #[test]
    fn the_form_has_the_fields_of_the_address() {
        let form = include_str!("../../.github/ISSUE_TEMPLATE/from-the-app.yml");
        assert!(form.contains("id: what") && form.contains("id: report"));
    }

    #[test]
    fn the_computer_has_a_processor_and_memory() {
        let lines = imp::computer();
        assert!(lines.iter().any(|l| l.starts_with("Processor: ")) && lines.iter().any(|l| l.starts_with("Memory: ")), "{lines:?}");
        #[cfg(windows)]
        assert!(!lines.iter().take(3).any(|l| l.contains("not known")), "{lines:?}");
    }
}
