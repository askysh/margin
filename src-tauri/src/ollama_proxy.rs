//! A local forwarder for every Ollama call core makes.
//!
//! Core's Ollama calls set neither `keep_alive` nor `think`. Without `keep_alive`, Ollama
//! unloads the model 5 minutes after the last call, so the next summary first waits for the
//! model to load again (D210). Models that think first, such as qwen3, spend most of core's
//! 2-minute summary limit on hidden reasoning, so the summary fails. Ollama turns this off
//! with `"think": false` in the request body, and an Ollama Modelfile cannot set it. So for
//! the length of one call Margin points core's `ollama_url` at this forwarder. It adds
//! `keep_alive`, a `num_ctx` that fits core's summary chunks (D217) and, when "Answer
//! without thinking first" is on, `"think": false` to the
//! JSON body of `/api/generate` and `/api/chat`. UPSTREAM-PATCHES.md asks core for
//! `ollama_think` and `ollama_keep_alive` keys. This module goes away when core has them.
//!
//! Ollama refuses a web page by its `Origin`, and a request from here has none. So the forwarder
//! answers only a caller that knows its address: the path starts with a secret that is new for
//! each forwarder. It takes only a POST to those two paths, and only under its own `Host`, so a
//! web page whose name points at this computer gets nothing (`admit`).

use std::sync::Arc;
use std::time::Duration;

/// The only paths that are forwarded.
const MODEL_PATHS: &[&str] = &["/api/generate", "/api/chat"];

/// How long Ollama keeps the brain model in memory after a call (D210). One meeting makes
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

/// The context window asked of Ollama (D217). Core sends no `num_ctx`, so Ollama ran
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

/// A JSON object body with `keep_alive` and `options.num_ctx` added and, with `think_off`,
/// `"think": false` added. A key the caller set stays as it is. Any other body comes back
/// unchanged.
pub fn rewrite(body: &[u8], think_off: bool) -> Vec<u8> {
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

fn new_secret() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("No random numbers for the Ollama forwarder: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The path at Ollama for a request that may go there, or the status of the refusal.
/// `base` is the address that core got, without `http://`.
fn admit(base: &str, request: &tiny_http::Request) -> Result<&'static str, u16> {
    let (host, secret) = base.split_once('/').ok_or(404u16)?;
    let sent = request.headers().iter().find(|h| h.field.equiv("Host")).map(|h| h.value.as_str());
    if sent != Some(host) {
        return Err(403);
    }
    let path = request.url().strip_prefix('/').and_then(|url| url.strip_prefix(secret)).ok_or(404u16)?;
    let path = MODEL_PATHS.iter().find(|p| **p == path).ok_or(404u16)?;
    if *request.method() != tiny_http::Method::Post {
        return Err(405);
    }
    Ok(path)
}

/// Start a forwarder to `upstream` (an Ollama base URL such as `http://localhost:11434`) on
/// a free local port.
pub fn start(upstream: &str, think_off: bool, timeout: Duration) -> Result<Forwarder, String> {
    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").map_err(|e| format!("Could not start the Ollama forwarder: {e}"))?);
    let port = server.server_addr().to_ip().map(|a| a.port()).ok_or("The Ollama forwarder has no port")?;
    let base = format!("127.0.0.1:{port}/{}", new_secret()?);
    let url = format!("http://{base}");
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
                let path = match admit(&base, &request) {
                    Ok(path) => path,
                    Err(status) => {
                        let _ = request.respond(tiny_http::Response::empty(status));
                        continue;
                    }
                };
                let url = format!("{upstream}{path}");
                // One thread per request: core sends one chunk at a time, and a slow answer
                // must not block a second caller.
                std::thread::spawn(move || forward(&agent, &url, think_off, request));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Forwarder { url, server, thread: Some(thread) })
}

fn forward(agent: &ureq::Agent, url: &str, think_off: bool, mut request: tiny_http::Request) {
    let mut body = Vec::new();
    if let Err(error) = request.as_reader().read_to_end(&mut body) {
        let _ = request.respond(tiny_http::Response::from_string(error.to_string()).with_status_code(400));
        return;
    }
    let result = agent.post(url).header("Content-Type", "application/json").send(&rewrite(&body, think_off)[..]);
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
    fn rewrite_adds_keep_alive_and_think_false() {
        let generate = rewrite(br#"{"model":"qwen3.5:4b","prompt":"hi","stream":false}"#, true);
        let v: serde_json::Value = serde_json::from_slice(&generate).unwrap();
        assert_eq!(v["think"], false);
        assert_eq!(v["keep_alive"], KEEP_ALIVE);
        assert_eq!(v["model"], "qwen3.5:4b");
        assert_eq!(v["options"]["num_ctx"], NUM_CTX);
        let chat: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"model":"m","messages":[]}"#, true)).unwrap();
        assert_eq!(chat["think"], false);
        assert_eq!(chat["keep_alive"], KEEP_ALIVE);
        let kept: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"think":true,"keep_alive":"1m"}"#, true)).unwrap();
        assert_eq!(kept["think"], true, "a caller's own choice stays");
        assert_eq!(kept["keep_alive"], "1m", "a caller's own choice stays");
        assert_eq!(rewrite(b"not json", true), b"not json".to_vec());
        assert_eq!(rewrite(b"[1,2]", true), b"[1,2]".to_vec());
    }

    #[test]
    fn with_thinking_allowed_think_is_not_added() {
        let v: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"model":"m"}"#, false)).unwrap();
        assert_eq!(v["keep_alive"], KEEP_ALIVE);
        assert_eq!(v["options"]["num_ctx"], NUM_CTX);
        assert!(v.get("think").is_none(), "the model may think first");
        let body = br#"{"model":"m","keep_alive":"5m","options":{"num_ctx":8192}}"#;
        assert_eq!(rewrite(body, false), body.to_vec(), "nothing to add leaves the bytes as they were");
    }

    #[test]
    fn num_ctx_joins_the_callers_options_and_never_replaces_its_own() {
        let v: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"model":"m","options":{"temperature":0.2}}"#, true)).unwrap();
        assert_eq!(v["options"]["num_ctx"], NUM_CTX);
        assert_eq!(v["options"]["temperature"], 0.2, "the caller's other options stay");
        let own: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"model":"m","options":{"num_ctx":4096}}"#, true)).unwrap();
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
                let status = if body.contains("missing-model") { 404 } else { 200 };
                request.respond(tiny_http::Response::from_string(body).with_status_code(status)).unwrap();
            }
        });
        (format!("http://127.0.0.1:{port}"), handle, server)
    }

    #[test]
    fn forwarder_injects_think_and_passes_the_answer_back() {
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
        let missing = agent.post(&format!("{}/api/chat", fwd.url())).send(&br#"{"model":"missing-model"}"#[..]).unwrap();
        assert_eq!(missing.status().as_u16(), 404, "the upstream status reaches core");
        drop(fwd);
        server.unblock();
        handle.join().unwrap();
    }

    #[test]
    fn only_a_caller_with_the_secret_address_reaches_ollama() {
        let (upstream, handle, server) = echo_server();
        let fwd = start(&upstream, true, Duration::from_secs(5)).unwrap();
        let (host, secret) = fwd.url().strip_prefix("http://").unwrap().split_once('/').unwrap();
        let port = host.rsplit(':').next().unwrap();
        assert_eq!(secret.len(), 32);
        let other = start(&upstream, true, Duration::from_secs(5)).unwrap();
        assert!(!other.url().ends_with(secret), "each forwarder has its own");
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().new_agent();
        let post = |path: &str, host: &str| agent.post(&format!("http://127.0.0.1:{port}/{path}")).header("Host", host).send(&b"{}"[..]).unwrap().status().as_u16();
        assert_eq!(post(&format!("{secret}/api/generate"), host), 200);
        assert_eq!(post("api/generate", host), 404, "no secret");
        assert_eq!(post(&format!("{}/api/generate", "0".repeat(32)), host), 404, "a wrong secret");
        assert_eq!(post(&format!("{secret}/api/delete"), host), 404, "another path of Ollama");
        assert_eq!(post(&format!("{secret}/api/generate/../delete"), host), 404);
        assert_eq!(post(&format!("{secret}/api/generate"), "evil.example"), 403, "a web page whose name points here");
        let get = agent.get(&format!("{}/api/generate", fwd.url())).call().unwrap();
        assert_eq!(get.status().as_u16(), 405);
        drop((fwd, other));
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
