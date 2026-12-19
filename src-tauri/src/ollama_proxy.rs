//! A local forwarder for every Ollama call core makes.
//!
//! Core's Ollama calls set neither `keep_alive` nor `think`. Without `keep_alive`, Ollama
//! unloads the model 5 minutes after the last call, so the next summary first waits for the
//! model to load again (D110). Models that think first, such as qwen3, spend most of core's
//! 2-minute summary limit on hidden reasoning, so the summary fails. Ollama turns this off
//! with `"think": false` in the request body, and an Ollama Modelfile cannot set it. So for
//! the length of one call Margin points core's `ollama_url` at this forwarder. It adds
//! `keep_alive`, a `num_ctx` that fits core's summary chunks (D117) and, when "Answer
//! without thinking first" is on, `"think": false` to the
//! JSON body of `/api/generate` and `/api/chat`, and passes every other request through
//! unchanged. UPSTREAM-PATCHES.md asks core for `ollama_think` and `ollama_keep_alive`
//! keys. This module goes away when core has them.

use std::sync::Arc;
use std::time::Duration;

/// Paths whose JSON body gets `keep_alive` and, when asked, `"think": false`.
const MODEL_PATHS: &[&str] = &["/api/generate", "/api/chat"];

/// How long Ollama keeps the brain model in memory after a call (D110). One meeting makes
/// up to three calls within minutes (summary, title, a Summarize click), and meetings
/// often follow each other within half an hour. Longer would hold several GB of memory
/// through a whole idle afternoon. Core's own prewarm uses "10m" (ollama.rs), which runs
/// out between two meetings of a normal day.
pub const KEEP_ALIVE: &str = "30m";

/// Core gives up on an Ollama call after `summarization.ollama_timeout_secs`. Ollama stops
/// generating only when its client disconnects, so the forwarder gives up a little earlier,
/// and a timed-out summary does not leave the model busy for the next try.
pub fn upstream_timeout(core_secs: u64) -> Duration {
    Duration::from_secs(core_secs.saturating_sub(5).max(5))
}

/// The context window asked of Ollama (D117). Core sends no `num_ctx`, so Ollama ran
/// qwen3.5:4b at 4096 tokens and cut each summary chunk to about 2050 evaluated tokens.
/// Core's chunks are 16000 characters, and a speaker-labelled transcript runs about 2.9
/// characters per token, so a chunk is about 5500 tokens plus the prompt and the answer.
/// At 16384 the whole 7032-token test meeting was evaluated.
pub const NUM_CTX: u64 = 16384;

/// A running forwarder. It stops when dropped.
pub struct Forwarder {
    url: String,
    server: Arc<tiny_http::Server>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Forwarder {
    /// The base URL to give core in place of the real Ollama URL.
    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Point `cfg` at a forwarder when it uses Ollama. Keep the returned guard alive for the
/// whole call. The forwarder stops when it drops. With another engine, or no free port,
/// `cfg` stays as it is.
pub fn route_ollama(cfg: &mut minutes_core::config::Config) -> Option<Forwarder> {
    if cfg.summarization.engine != "ollama" {
        return None;
    }
    let think_off = !crate::prefs::load().ollama_thinking;
    match start(&cfg.summarization.ollama_url, think_off, upstream_timeout(cfg.summarization.ollama_timeout_secs)) {
        Ok(forwarder) => {
            cfg.summarization.ollama_url = forwarder.url().to_string();
            Some(forwarder)
        }
        Err(error) => {
            tracing::warn!(%error, "Ollama forwarder not started; the model may think first and unload after 5 minutes");
            None
        }
    }
}

/// The request body for a model path and a JSON object body, with `keep_alive` and
/// `options.num_ctx` added and, with `think_off`, `"think": false` added. A key the caller
/// set stays as it is. Any other body comes back unchanged.
pub fn rewrite(path: &str, body: &[u8], think_off: bool) -> Vec<u8> {
    let path = path.split('?').next().unwrap_or(path);
    if !MODEL_PATHS.contains(&path) {
        return body.to_vec();
    }
    match serde_json::from_slice::<serde_json::Value>(body) {
        Ok(serde_json::Value::Object(mut map)) => {
            let mut changed = false;
            if !map.contains_key("keep_alive") {
                map.insert("keep_alive".into(), KEEP_ALIVE.into());
                changed = true;
            }
            if think_off && !map.contains_key("think") {
                map.insert("think".into(), serde_json::Value::Bool(false));
                changed = true;
            }
            match map.entry("options").or_insert_with(|| serde_json::json!({})) {
                serde_json::Value::Object(options) if !options.contains_key("num_ctx") => {
                    options.insert("num_ctx".into(), NUM_CTX.into());
                    changed = true;
                }
                _ => {}
            }
            if !changed {
                return body.to_vec();
            }
            serde_json::to_vec(&map).unwrap_or_else(|_| body.to_vec())
        }
        _ => body.to_vec(),
    }
}

/// Start a forwarder to `upstream` (an Ollama base URL such as `http://localhost:11434`) on
/// a free local port.
pub fn start(upstream: &str, think_off: bool, timeout: Duration) -> Result<Forwarder, String> {
    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").map_err(|e| format!("Could not start the Ollama forwarder: {e}"))?);
    let port = server.server_addr().to_ip().map(|a| a.port()).ok_or("The Ollama forwarder has no port")?;
    let upstream = upstream.trim_end_matches('/').to_string();
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let listener = Arc::clone(&server);
    let thread = std::thread::Builder::new()
        .name("margin-ollama-forwarder".into())
        .spawn(move || {
            for request in listener.incoming_requests() {
                let agent = agent.clone();
                let upstream = upstream.clone();
                // One thread per request: core sends one chunk at a time, and a slow answer
                // must not block a second caller.
                std::thread::spawn(move || forward(&agent, &upstream, think_off, request));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Forwarder { url: format!("http://127.0.0.1:{port}"), server, thread: Some(thread) })
}

fn forward(agent: &ureq::Agent, upstream: &str, think_off: bool, mut request: tiny_http::Request) {
    let path = request.url().to_string();
    let mut body = Vec::new();
    if let Err(error) = request.as_reader().read_to_end(&mut body) {
        let _ = request.respond(tiny_http::Response::from_string(error.to_string()).with_status_code(400));
        return;
    }
    let url = format!("{upstream}{path}");
    let result = match request.method() {
        tiny_http::Method::Get => agent.get(&url).call(),
        _ => agent.post(&url).header("Content-Type", "application/json").send(&rewrite(&path, &body, think_off)[..]),
    };
    let response = match result {
        Ok(mut answer) => {
            let status = answer.status().as_u16();
            match answer.body_mut().with_config().limit(256 * 1024 * 1024).read_to_vec() {
                Ok(bytes) => tiny_http::Response::from_data(bytes).with_status_code(status),
                Err(error) => tiny_http::Response::from_string(format!("{{\"error\":{}}}", serde_json::Value::String(error.to_string()))).with_status_code(502),
            }
        }
        Err(error) => tiny_http::Response::from_string(format!("{{\"error\":{}}}", serde_json::Value::String(error.to_string()))).with_status_code(502),
    };
    let header = tiny_http::Header::from_bytes("Content-Type", "application/json").expect("static header");
    let _ = request.respond(response.with_header(header));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_adds_keep_alive_and_think_false_only_where_they_belong() {
        let generate = rewrite("/api/generate", br#"{"model":"qwen3.5:4b","prompt":"hi","stream":false}"#, true);
        let v: serde_json::Value = serde_json::from_slice(&generate).unwrap();
        assert_eq!(v["think"], false);
        assert_eq!(v["keep_alive"], KEEP_ALIVE);
        assert_eq!(v["model"], "qwen3.5:4b");
        assert_eq!(v["options"]["num_ctx"], NUM_CTX);
        let chat: serde_json::Value = serde_json::from_slice(&rewrite("/api/chat?x=1", br#"{"model":"m","messages":[]}"#, true)).unwrap();
        assert_eq!(chat["think"], false);
        assert_eq!(chat["keep_alive"], KEEP_ALIVE);
        assert_eq!(rewrite("/api/tags", b"{}", true), b"{}".to_vec());
        assert_eq!(rewrite("/api/embed", br#"{"model":"e"}"#, true), br#"{"model":"e"}"#.to_vec());
        let kept: serde_json::Value = serde_json::from_slice(&rewrite("/api/generate", br#"{"think":true,"keep_alive":"1m"}"#, true)).unwrap();
        assert_eq!(kept["think"], true, "a caller's own choice stays");
        assert_eq!(kept["keep_alive"], "1m", "a caller's own choice stays");
        assert_eq!(rewrite("/api/generate", b"not json", true), b"not json".to_vec());
        assert_eq!(rewrite("/api/generate", b"[1,2]", true), b"[1,2]".to_vec());
    }

    #[test]
    fn with_thinking_allowed_think_is_not_added() {
        let v: serde_json::Value = serde_json::from_slice(&rewrite("/api/generate", br#"{"model":"m"}"#, false)).unwrap();
        assert_eq!(v["keep_alive"], KEEP_ALIVE);
        assert_eq!(v["options"]["num_ctx"], NUM_CTX);
        assert!(v.get("think").is_none(), "the model may think first");
        let body = br#"{"model":"m","keep_alive":"5m","options":{"num_ctx":8192}}"#;
        assert_eq!(rewrite("/api/generate", body, false), body.to_vec(), "nothing to add leaves the bytes as they were");
    }

    #[test]
    fn num_ctx_joins_the_callers_options_and_never_replaces_its_own() {
        let v: serde_json::Value = serde_json::from_slice(&rewrite("/api/generate", br#"{"model":"m","options":{"temperature":0.2}}"#, true)).unwrap();
        assert_eq!(v["options"]["num_ctx"], NUM_CTX);
        assert_eq!(v["options"]["temperature"], 0.2, "the caller's other options stay");
        let own: serde_json::Value = serde_json::from_slice(&rewrite("/api/chat", br#"{"model":"m","options":{"num_ctx":4096}}"#, true)).unwrap();
        assert_eq!(own["options"]["num_ctx"], 4096, "a caller's own num_ctx stays");
    }

    /// A stand-in for Ollama that answers with the body it received.
    fn echo_server() -> (String, std::thread::JoinHandle<()>, Arc<tiny_http::Server>) {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let port = server.server_addr().to_ip().unwrap().port();
        let s = Arc::clone(&server);
        let handle = std::thread::spawn(move || {
            for mut request in s.incoming_requests() {
                let mut body = String::new();
                request.as_reader().read_to_string(&mut body).unwrap();
                let reply = if request.url() == "/api/tags" { r#"{"models":[{"name":"qwen3.5:4b"}]}"#.to_string() } else { body };
                let status = if request.url() == "/missing" { 404 } else { 200 };
                request.respond(tiny_http::Response::from_string(reply).with_status_code(status)).unwrap();
            }
        });
        (format!("http://127.0.0.1:{port}"), handle, server)
    }

    #[test]
    fn forwarder_injects_think_and_passes_the_rest_through() {
        let (upstream, handle, server) = echo_server();
        let fwd = start(&upstream, true, Duration::from_secs(5)).unwrap();
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().new_agent();
        let echoed: serde_json::Value = agent
            .post(&format!("{}/api/generate", fwd.url()))
            .send(&br#"{"model":"qwen3.5:4b","prompt":"hi"}"#[..])
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap();
        assert_eq!(echoed["think"], false);
        assert_eq!(echoed["keep_alive"], KEEP_ALIVE);
        assert_eq!(echoed["prompt"], "hi");
        let tags: serde_json::Value = agent.get(&format!("{}/api/tags", fwd.url())).call().unwrap().body_mut().read_json().unwrap();
        assert_eq!(tags["models"][0]["name"], "qwen3.5:4b");
        let missing = agent.post(&format!("{}/missing", fwd.url())).send(&b"{}"[..]).unwrap();
        assert_eq!(missing.status().as_u16(), 404, "the upstream status reaches core");
        drop(fwd);
        server.unblock();
        handle.join().unwrap();
    }

    #[test]
    fn an_unreachable_upstream_is_a_502_not_a_hang() {
        let closed = {
            let s = tiny_http::Server::http("127.0.0.1:0").unwrap();
            format!("http://127.0.0.1:{}", s.server_addr().to_ip().unwrap().port())
        };
        let fwd = start(&closed, true, Duration::from_secs(5)).unwrap();
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().new_agent();
        let answer = agent.post(&format!("{}/api/generate", fwd.url())).send(&b"{}"[..]).unwrap();
        assert_eq!(answer.status().as_u16(), 502);
    }
}
