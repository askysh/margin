//! The brain model: the one Ollama model that writes summaries and titles (D210).
//!
//! Settings → Summaries chooses it, and the forwarder (ollama_proxy.rs) keeps it in memory
//! between calls. This module tells the UI where the model stands, from Ollama's own lists:
//! `/api/tags` (downloaded) and `/api/ps` (in memory now). A download starts only from the
//! Download button, because a model is several GB.

use serde::Serialize;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BrainState {
    /// Ollama does not answer.
    NoOllama,
    /// Ollama runs, and the model is not downloaded.
    NotInstalled,
    /// Downloaded, and not in memory: the next call loads it first.
    Ready,
    /// In memory now: the next call starts at once.
    Loaded,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrainView {
    pub model: String,
    pub state: BrainState,
    /// How long Ollama keeps the model in memory after a call.
    pub keep_alive: &'static str,
}

/// Ollama names a model without a tag as `name:latest`.
fn same_model(listed: &str, wanted: &str) -> bool {
    let base = |m: &str| m.strip_suffix(":latest").unwrap_or(m).to_string();
    base(listed) == base(wanted)
}

/// `installed` is None when Ollama does not answer. `loaded` is None when `/api/ps` failed
/// after `/api/tags` answered (an older Ollama), and then a downloaded model reads as Ready.
pub fn state_from(installed: Option<&[String]>, loaded: Option<&[String]>, model: &str) -> BrainState {
    let Some(installed) = installed else { return BrainState::NoOllama };
    if !installed.iter().any(|m| same_model(m, model)) {
        return BrainState::NotInstalled;
    }
    if loaded.is_some_and(|l| l.iter().any(|m| same_model(m, model))) {
        BrainState::Loaded
    } else {
        BrainState::Ready
    }
}

/// The names in Ollama's `/api/ps` answer: the models in memory now.
pub fn loaded_models(base_url: &str) -> Option<Vec<String>> {
    let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_millis(800))).build().new_agent();
    let url = format!("{}/api/ps", base_url.trim_end_matches('/'));
    let body: serde_json::Value = agent.get(&url).call().ok()?.body_mut().read_json().ok()?;
    Some(model_names(&body))
}

fn model_names(body: &serde_json::Value) -> Vec<String> {
    body["models"]
        .as_array()
        .map(|models| models.iter().filter_map(|m| m["name"].as_str().or_else(|| m["model"].as_str()).map(String::from)).collect())
        .unwrap_or_default()
}

pub fn view(base_url: &str, model: &str) -> BrainView {
    let installed = crate::summaries::ollama_models(base_url);
    let loaded = installed.as_ref().and_then(|_| loaded_models(base_url));
    BrainView {
        model: model.to_string(),
        state: state_from(installed.as_deref(), loaded.as_deref(), model),
        keep_alive: crate::ollama_proxy::KEEP_ALIVE,
    }
}

/// A model name as Ollama's library writes it: `name`, `name:tag` or `namespace/name:tag`.
/// Refusing anything else keeps a typo from starting a long download of the wrong thing.
pub fn valid_model_name(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 200
        && !model.starts_with(['.', '/', ':', '-'])
        && model.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '/'))
}

/// Download `model` with Ollama's `/api/pull`, and wait until it is done. No overall time
/// limit: a large model on a slow line takes long. The connection limit stays, so a
/// stopped Ollama fails at once.
pub fn pull(base_url: &str, model: &str) -> Result<(), String> {
    if !valid_model_name(model) {
        return Err(format!("“{model}” is not an Ollama model name."));
    }
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(3)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let url = format!("{}/api/pull", base_url.trim_end_matches('/'));
    let body = serde_json::json!({ "model": model, "stream": false });
    let mut answer = agent.post(&url).send_json(&body).map_err(|_| "Ollama isn't running. Start the Ollama app, then try again.".to_string())?;
    let status = answer.status().as_u16();
    let reply: serde_json::Value = answer.body_mut().read_json().unwrap_or_default();
    pull_result(status, &reply, model)
}

fn pull_result(status: u16, reply: &serde_json::Value, model: &str) -> Result<(), String> {
    if let Some(error) = reply["error"].as_str() {
        return Err(format!("Ollama could not download “{model}”: {error}"));
    }
    if status == 200 && reply["status"].as_str() == Some("success") {
        return Ok(());
    }
    Err(format!("Ollama could not download “{model}” (status {status})."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_state_comes_from_both_lists() {
        let installed = names(&["llama3.2:latest", "qwen3:4b"]);
        let loaded = names(&["qwen3:4b"]);
        assert_eq!(state_from(None, None, "llama3.2"), BrainState::NoOllama);
        assert_eq!(state_from(Some(&installed), Some(&loaded), "gemma3"), BrainState::NotInstalled);
        assert_eq!(state_from(Some(&installed), Some(&loaded), "llama3.2"), BrainState::Ready, "no tag means :latest");
        assert_eq!(state_from(Some(&installed), Some(&loaded), "qwen3:4b"), BrainState::Loaded);
        assert_eq!(state_from(Some(&installed), None, "qwen3:4b"), BrainState::Ready, "no /api/ps answer is not loaded");
        assert_eq!(state_from(Some(&installed), Some(&loaded), "qwen3:8b"), BrainState::NotInstalled, "another tag is another model");
    }

    #[test]
    fn ps_names_are_read_from_name_or_model() {
        let body = serde_json::json!({"models": [{"name": "a:latest"}, {"model": "b:1b"}, {"size": 1}]});
        assert_eq!(model_names(&body), names(&["a:latest", "b:1b"]));
        assert!(model_names(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn only_library_names_are_pulled() {
        for good in ["llama3.2", "qwen3:4b", "library/gemma3:1b", "hf.co/org/model:Q4_K_M"] {
            assert!(valid_model_name(good), "{good}");
        }
        for bad in ["", "a b", "../x", "-rf", ":tag", "x;rm", "名前"] {
            assert!(!valid_model_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_pull_succeeds_only_on_ollamas_success() {
        assert!(pull_result(200, &serde_json::json!({"status": "success"}), "m").is_ok());
        let missing = pull_result(500, &serde_json::json!({"error": "pull model manifest: file does not exist"}), "m").unwrap_err();
        assert!(missing.contains("file does not exist"), "{missing}");
        assert!(pull_result(200, &serde_json::json!({"status": "pulling"}), "m").is_err());
        assert!(pull_result(404, &serde_json::Value::Null, "m").is_err());
    }

    #[test]
    fn pull_and_view_talk_to_ollama() {
        let server = std::sync::Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let base = format!("http://127.0.0.1:{}", server.server_addr().to_ip().unwrap().port());
        let s = std::sync::Arc::clone(&server);
        let handle = std::thread::spawn(move || {
            for mut request in s.incoming_requests() {
                let mut body = String::new();
                request.as_reader().read_to_string(&mut body).unwrap();
                let reply = match request.url() {
                    "/api/tags" => r#"{"models":[{"name":"llama3.2:latest"}]}"#.to_string(),
                    "/api/ps" => r#"{"models":[{"name":"llama3.2:latest"}]}"#.to_string(),
                    "/api/pull" => {
                        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
                        assert_eq!(v["stream"], false, "one answer at the end, not a stream");
                        format!(r#"{{"status":"success","model":{}}}"#, v["model"])
                    }
                    _ => "{}".into(),
                };
                request.respond(tiny_http::Response::from_string(reply)).unwrap();
            }
        });
        let v = view(&base, "llama3.2");
        assert_eq!(v.state, BrainState::Loaded);
        assert_eq!(v.keep_alive, crate::ollama_proxy::KEEP_ALIVE);
        assert!(pull(&base, "llama3.2").is_ok());
        assert!(pull(&base, "bad name").is_err());
        server.unblock();
        handle.join().unwrap();
    }
}
