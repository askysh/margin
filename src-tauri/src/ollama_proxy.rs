//! A local forwarder for every Ollama call core makes.
//!
//! Core's Ollama calls set neither `keep_alive` nor `think`. Models that think first, such as
//! qwen3, spend most of the time limit on hidden reasoning, so the summary fails. Ollama turns this off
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

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The only paths that are forwarded.
const MODEL_PATHS: &[&str] = &["/api/generate", "/api/chat"];

/// The largest request that is read. Core sends parts of 16,000 bytes.
const MAX_BODY: usize = 16 * 1024 * 1024;

/// How long Ollama keeps the brain model in memory after a call (D210, D225). One meeting
/// makes up to three calls within minutes (summary, title, a Summarize click). The model holds
/// several GB, so it goes earlier when a recording starts (`let_go_while_recording`).
pub const KEEP_ALIVE: &str = "10m";

/// Core gives up on an Ollama call after `summarization.ollama_timeout_secs`. Ollama stops
/// generating only when its client disconnects, so the forwarder gives up a little earlier,
/// and a timed-out summary does not leave the model busy for the next try.
pub fn upstream_timeout(core_secs: u64) -> Duration {
    Duration::from_secs(core_secs.saturating_sub(5).max(5))
}

/// The smallest context window asked of Ollama (D217, D225). Core sends no `num_ctx`, so Ollama
/// ran qwen3.5:4b at 4096 tokens and read about 2050 tokens of each part of a meeting.
pub const NUM_CTX: u64 = 8192;
/// A larger window grows in these steps, because each new size makes Ollama load the model again.
const NUM_CTX_STEP: u64 = 2048;
/// Room for the answer to one part.
const ANSWER_TOKENS: u64 = 1024;
/// Room for the hidden reasoning, which is in the same window. Not measured.
const THINKING_TOKENS: u64 = 4096;

/// The window that `request` needs. Ollama drops what does not fit and says nothing, so this
/// guesses high. Core cuts a part at 16,000 bytes. In English that is about 5,700 tokens. In
/// Devanagari it is 5,300 characters, and a small model can need two tokens for each.
///
/// Measured: 2.9 characters for each token of an English transcript with speaker labels (D217).
/// Not measured: the 2 tokens for each other character.
fn window_for(request: &serde_json::Map<String, serde_json::Value>) -> u64 {
    let messages = request.get("messages").and_then(|m| m.as_array()).into_iter().flatten().filter_map(|m| m.get("content"));
    let texts = ["system", "prompt"].iter().filter_map(|key| request.get(*key)).chain(messages).filter_map(|text| text.as_str());
    let (ascii, other) = texts.flat_map(str::chars).fold((0u64, 0u64), |(ascii, other), c| if c.is_ascii() { (ascii + 1, other) } else { (ascii, other + 1) });
    let answer = request.get("options").and_then(|o| o.get("num_predict")).and_then(|n| n.as_u64()).unwrap_or(ANSWER_TOKENS);
    let thinking = if request.get("think") == Some(&false.into()) { 0 } else { THINKING_TOKENS };
    (ascii * 10 / 28 + other * 2 + answer + thinking).div_ceil(NUM_CTX_STEP).saturating_mul(NUM_CTX_STEP).max(NUM_CTX)
}

/// The `num_ctx` that the user gave the model in its Modelfile, from Ollama's `/api/show`.
fn window_of_modelfile(show: &serde_json::Value) -> Option<u64> {
    show["parameters"].as_str()?.lines().find_map(|line| line.trim().strip_prefix("num_ctx")?.trim().parse().ok())
}

/// The window that the model has in memory now, from `/api/ps`. An older Ollama does not say it.
fn window_in_memory(ps: &serde_json::Value, model: &str) -> Option<u64> {
    let full = |name: &str| if name.contains(':') { name.to_string() } else { format!("{name}:latest") };
    ps["models"].as_array()?.iter().find(|m| m["name"].as_str().is_some_and(|name| full(name) == full(model)))?["context_length"].as_u64()
}

/// The window for each model, as large as any request of this forwarder needed. A smaller last
/// part must not make Ollama load the model again.
struct Windows {
    upstream: String,
    largest: Mutex<HashMap<String, u64>>,
}

impl Windows {
    fn window(&self, request: &serde_json::Map<String, serde_json::Value>) -> u64 {
        let model = request.get("model").and_then(|m| m.as_str()).unwrap_or_default();
        let mut largest = self.largest.lock().unwrap_or_else(|e| e.into_inner());
        let window = largest.entry(model.to_string()).or_insert_with(|| self.window_at_ollama(model));
        *window = window_for(request).max(*window);
        *window
    }

    fn window_at_ollama(&self, model: &str) -> u64 {
        let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(2))).build().new_agent();
        let show = agent.post(&format!("{}/api/show", self.upstream)).send_json(serde_json::json!({ "model": model })).ok().and_then(|mut a| a.body_mut().read_json().ok());
        let ps = agent.get(&format!("{}/api/ps", self.upstream)).call().ok().and_then(|mut a| a.body_mut().read_json().ok());
        let known = [show.as_ref().and_then(window_of_modelfile), ps.as_ref().and_then(|ps| window_in_memory(ps, model))];
        known.into_iter().flatten().max().unwrap_or(0)
    }
}

/// The Ollama and the model that this process used last.
static USED: Mutex<Option<(String, String)>> = Mutex::new(None);

/// A run is about to use the brain model of `cfg`.
pub fn note_use(cfg: &minutes_core::config::Config) {
    if cfg.summarization.engine == "ollama" {
        *USED.lock().unwrap_or_else(|e| e.into_inner()) = Some((cfg.summarization.ollama_url.clone(), cfg.summarization.ollama_model.clone()));
    }
}

/// While a recording runs, the memory is for the recording (D225). So the brain model that
/// Margin used leaves the memory, when the runs that still need it are over. Call this when a
/// recording starts and when a run ends.
pub fn let_go_while_recording(runs: fn() -> bool) {
    static WAITS: AtomicBool = AtomicBool::new(false);
    let recording = || crate::recorder::recorder().is_recording();
    if !recording() || USED.lock().unwrap_or_else(|e| e.into_inner()).is_none() || WAITS.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("margin-ollama-release".into()).spawn(move || {
        // The title comes right after the summary, so one quiet moment is not the end.
        loop {
            std::thread::sleep(Duration::from_secs(2));
            if !runs() {
                break;
            }
        }
        WAITS.store(false, Ordering::SeqCst);
        if !recording() {
            return;
        }
        let used = USED.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some((url, model)) = used {
            unload(&url, &model);
        }
    });
    if spawned.is_err() {
        WAITS.store(false, Ordering::SeqCst);
    }
}

/// Ollama unloads a model when a request with no prompt has a `keep_alive` of 0.
fn unload(url: &str, model: &str) {
    let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().new_agent();
    match agent.post(&format!("{}/api/generate", url.trim_end_matches('/'))).send_json(serde_json::json!({ "model": model, "keep_alive": 0 })) {
        Ok(_) => tracing::info!(model, "a recording runs, so Ollama let go of the model"),
        Err(error) => tracing::info!(%error, model, "Ollama did not let go of the model"),
    }
}

/// A running forwarder. It stops when dropped.
pub struct Forwarder {
    url: String,
    failure: Arc<Mutex<Option<String>>>,
    server: Arc<tiny_http::Server>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Forwarder {
    /// The base URL to give core in place of the real Ollama URL.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The last failure that core got, as `HTTP <status>: <reason>`. Core only logs it.
    pub fn failure(&self) -> Option<String> {
        self.failure.lock().unwrap_or_else(|e| e.into_inner()).clone()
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
    // For tests/wall.rs. Debug builds only.
    let short = std::env::var("MARGIN_OLLAMA_PART_MS").ok().and_then(|ms| ms.parse().ok()).filter(|_| cfg!(debug_assertions));
    let time = short.map_or_else(|| upstream_timeout(cfg.summarization.ollama_timeout_secs), Duration::from_millis);
    match start(&cfg.summarization.ollama_url, think_off, time) {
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
pub fn rewrite(body: &[u8], think_off: bool, window: impl FnOnce(&serde_json::Map<String, serde_json::Value>) -> u64) -> Vec<u8> {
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
            let own_options = map.get("options").is_some_and(|options| !options.is_object() || options.get("num_ctx").is_some());
            if !own_options {
                let window = window(&map);
                map.entry("options").or_insert_with(|| serde_json::json!({}))["num_ctx"] = window.into();
                changed = true;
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
    let windows = Arc::new(Windows { upstream: upstream.clone(), largest: Mutex::default() });
    let failure = Arc::new(Mutex::new(None));
    let (listener, last_failure) = (Arc::clone(&server), Arc::clone(&failure));
    let thread = std::thread::Builder::new()
        .name("margin-ollama-forwarder".into())
        .spawn(move || {
            for request in listener.incoming_requests() {
                let (agent, base, upstream, windows, last_failure) = (agent.clone(), base.clone(), upstream.clone(), Arc::clone(&windows), Arc::clone(&last_failure));
                // One thread per request, also for a refusal: `respond` waits for the rest of a
                // body, so a caller that never sends it would block all others.
                std::thread::spawn(move || {
                    if request.body_length().is_some_and(|length| length > MAX_BODY) {
                        return refuse_unread(request);
                    }
                    match admit(&base, &request) {
                        Ok(path) => forward(&agent, &format!("{upstream}{path}"), think_off, &windows, &last_failure, request),
                        Err(status) => drop(request.respond(tiny_http::Response::empty(status))),
                    }
                });
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Forwarder { url, failure, server, thread: Some(thread) })
}

/// Core asks again after a 502, a lost connection. It does not ask again after a 504: the model
/// was too slow, and a second try takes as long.
fn failed(error: &ureq::Error) -> (u16, Vec<u8>) {
    let too_slow = matches!(error, ureq::Error::Timeout(_)) || matches!(error, ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut);
    let body = format!("{{\"error\":{}}}", serde_json::Value::String(error.to_string()));
    (if too_slow { 504 } else { 502 }, body.into_bytes())
}

/// tiny_http allocates memory for all of an unread body when the request goes away, and a wrong
/// length can end Margin there. So the connection is never dropped. It costs one open socket.
fn refuse_unread(request: tiny_http::Request) {
    std::mem::forget(request.upgrade("none", tiny_http::Response::empty(413)));
}

fn forward(agent: &ureq::Agent, url: &str, think_off: bool, windows: &Windows, last_failure: &Mutex<Option<String>>, mut request: tiny_http::Request) {
    use std::io::Read;
    let mut body = Vec::new();
    // A chunked body has no length to refuse before.
    match request.as_reader().take(MAX_BODY as u64 + 1).read_to_end(&mut body) {
        Ok(length) if length > MAX_BODY => return drop(request.respond(tiny_http::Response::empty(413))),
        Ok(_) => {}
        Err(error) => return drop(request.respond(tiny_http::Response::from_string(error.to_string()).with_status_code(400))),
    }
    let result = agent.post(url).header("Content-Type", "application/json").send(&rewrite(&body, think_off, |request| windows.window(request))[..]);
    let (status, answer) = match result {
        Ok(mut answer) => {
            let status = answer.status().as_u16();
            match answer.body_mut().with_config().limit(256 * 1024 * 1024).read_to_vec() {
                Ok(bytes) => (status, bytes),
                Err(error) => failed(&error),
            }
        }
        Err(error) => failed(&error),
    };
    if status >= 400 {
        let said: serde_json::Value = serde_json::from_slice(&answer).unwrap_or_default();
        // Before the answer, because core can end its run right after it.
        *last_failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("HTTP {status}: {}", said["error"].as_str().unwrap_or("no reason")));
    }
    let response = tiny_http::Response::from_data(answer).with_status_code(status);
    let header = tiny_http::Header::from_bytes("Content-Type", "application/json").expect("static header");
    let _ = request.respond(response.with_header(header));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_adds_keep_alive_and_think_false() {
        let generate = rewrite(br#"{"model":"qwen3.5:4b","prompt":"hi","stream":false}"#, true, window_for);
        let v: serde_json::Value = serde_json::from_slice(&generate).unwrap();
        assert_eq!(v["think"], false);
        assert_eq!(v["keep_alive"], KEEP_ALIVE);
        assert_eq!(v["model"], "qwen3.5:4b");
        assert_eq!(v["options"]["num_ctx"], NUM_CTX);
        let chat: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"model":"m","messages":[]}"#, true, window_for)).unwrap();
        assert_eq!(chat["think"], false);
        assert_eq!(chat["keep_alive"], KEEP_ALIVE);
        let kept: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"think":true,"keep_alive":"1m"}"#, true, window_for)).unwrap();
        assert_eq!(kept["think"], true, "a caller's own choice stays");
        assert_eq!(kept["keep_alive"], "1m", "a caller's own choice stays");
        assert_eq!(rewrite(b"not json", true, window_for), b"not json".to_vec());
        assert_eq!(rewrite(b"[1,2]", true, window_for), b"[1,2]".to_vec());
    }

    #[test]
    fn with_thinking_allowed_think_is_not_added() {
        let v: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"model":"m"}"#, false, window_for)).unwrap();
        assert_eq!(v["keep_alive"], KEEP_ALIVE);
        assert_eq!(v["options"]["num_ctx"], NUM_CTX);
        assert!(v.get("think").is_none(), "the model may think first");
        let body = br#"{"model":"m","keep_alive":"5m","options":{"num_ctx":8192}}"#;
        assert_eq!(rewrite(body, false, window_for), body.to_vec(), "nothing to add leaves the bytes as they were");
    }

    #[test]
    fn num_ctx_joins_the_callers_options_and_never_replaces_its_own() {
        let v: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"model":"m","options":{"temperature":0.2}}"#, true, window_for)).unwrap();
        assert_eq!(v["options"]["num_ctx"], NUM_CTX);
        assert_eq!(v["options"]["temperature"], 0.2, "the caller's other options stay");
        let own: serde_json::Value = serde_json::from_slice(&rewrite(br#"{"model":"m","options":{"num_ctx":4096}}"#, true, window_for)).unwrap();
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

    /// A caller says how long its body is, and never sends it.
    #[test]
    fn a_body_that_never_comes_blocks_nobody() {
        use std::io::{Read, Write};
        let (upstream, handle, server) = echo_server();
        let fwd = start(&upstream, true, Duration::from_secs(60)).unwrap();
        let (host, secret) = fwd.url().strip_prefix("http://").unwrap().split_once('/').unwrap();
        let ask = |secret: &str, length: usize| {
            let mut caller = std::net::TcpStream::connect(host).unwrap();
            write!(caller, "POST /{secret}/api/generate HTTP/1.1\r\nHost: {host}\r\nContent-Length: {length}\r\n\r\n").unwrap();
            caller
        };
        let too_long = [usize::MAX, isize::MAX as usize, 1 << 40];
        let mut open: Vec<_> = [2000].iter().chain(&too_long).flat_map(|length| [ask("wrong", *length), ask(secret, *length)]).collect();
        std::thread::sleep(Duration::from_millis(300));
        let agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(60))).build().new_agent();
        let answer = agent.post(&format!("{}/api/generate", fwd.url())).send(&b"{}"[..]).unwrap();
        assert_eq!(answer.status().as_u16(), 200, "another caller gets its answer");
        for refused in &mut open[2..] {
            let mut start = [0; 12];
            refused.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
            refused.read_exact(&mut start).unwrap();
            assert_eq!(&start, b"HTTP/1.1 413");
        }
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(fwd);
            done.send(()).unwrap();
        });
        ended.recv_timeout(Duration::from_secs(60)).expect("the forwarder ends");
        drop(open);
        // Time for a wrong length to do its harm after the callers are gone.
        std::thread::sleep(Duration::from_millis(300));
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

    fn asks(prompt: &str) -> serde_json::Map<String, serde_json::Value> {
        serde_json::json!({ "model": "m", "prompt": prompt, "think": false }).as_object().unwrap().clone()
    }

    /// Core cuts a part at 16,000 bytes, and puts about 3,000 characters of instructions first.
    #[test]
    fn a_full_part_fits_in_english_and_in_hindi() {
        let instructions = "i".repeat(3000);
        assert_eq!(window_for(&asks("hi")), 8192);
        assert_eq!(window_for(&asks(&format!("{instructions}{}", "e".repeat(16_000)))), 8192);
        let hindi = "\u{915}".repeat(16_000 / 3);
        assert!(window_for(&asks(&format!("{instructions}{hindi}"))) >= 1072 + 2 * 5333 + 1024, "2 tokens for each character, and room for the answer");
        let chat = serde_json::json!({ "think": false, "messages": [{ "content": hindi }], "options": { "num_predict": 4096 } });
        assert_eq!(window_for(chat.as_object().unwrap()), 16_384, "10,666 + 4,096, in steps of 2,048");
        let mut thinks = asks(&format!("{instructions}{}", "e".repeat(16_000)));
        thinks.remove("think");
        assert_eq!(window_for(&thinks), 12_288, "the hidden reasoning is in the same window");
    }

    /// A stand-in for Ollama with a model in memory. It keeps the bodies that `/api/generate` got.
    fn ollama(show: &'static str, ps: &'static str) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", server.server_addr().to_ip().unwrap().port());
        let got = Arc::new(Mutex::new(Vec::new()));
        let all = got.clone();
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let answer = match request.url() {
                    "/api/show" => show,
                    "/api/ps" => ps,
                    _ => {
                        all.lock().unwrap().push(serde_json::from_reader(request.as_reader()).unwrap());
                        r#"{"response":"ok"}"#
                    }
                };
                let _ = request.respond(tiny_http::Response::from_string(answer));
            }
        });
        (url, got)
    }

    fn windows_asked(show: &'static str, ps: &'static str, prompts: &[&str]) -> Vec<u64> {
        let (url, got) = ollama(show, ps);
        let forwarder = start(&url, true, Duration::from_secs(5)).unwrap();
        for prompt in prompts {
            ureq::post(&format!("{}/api/generate", forwarder.url())).send_json(asks(prompt)).unwrap();
        }
        let got = got.lock().unwrap();
        got.iter().map(|body| body["options"]["num_ctx"].as_u64().unwrap()).collect()
    }

    #[test]
    fn a_larger_window_of_the_modelfile_wins() {
        assert_eq!(windows_asked(r#"{"parameters":"stop \"x\"\nnum_ctx                        32768"}"#, "{}", &["hi"]), [32_768]);
        assert_eq!(windows_asked(r#"{"parameters":"num_ctx 2048"}"#, "{}", &["hi"]), [8192], "a smaller one cuts the meeting");
        assert_eq!(windows_asked("no JSON", "{}", &["hi"]), [8192]);
    }

    #[test]
    fn the_window_does_not_shrink_so_the_model_loads_once() {
        let hindi = "\u{915}".repeat(16_000 / 3);
        let asked = windows_asked("{}", "{}", &[&hindi, "a short last part"]);
        assert_eq!(asked[0], asked[1]);
        let title = windows_asked("{}", r#"{"models":[{"name":"m:latest","context_length":12288}]}"#, &["a title"]);
        assert_eq!(title, [12_288], "the summary before it loaded the model with this window");
    }

    #[test]
    fn a_slow_answer_is_a_504_and_a_lost_connection_a_502() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", server.server_addr().to_ip().unwrap().port());
        let slow = start(&url, true, Duration::from_millis(300)).unwrap();
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().new_agent();
        let body = r#"{"model":"m","options":{"num_ctx":8192}}"#;
        assert_eq!(agent.post(&format!("{}/api/generate", slow.url())).send(body).unwrap().status().as_u16(), 504);
        drop(server);
        let gone = start(&url, true, Duration::from_secs(5)).unwrap();
        assert_eq!(agent.post(&format!("{}/api/generate", gone.url())).send(body).unwrap().status().as_u16(), 502);
    }

    #[test]
    fn to_let_go_of_a_model_asks_for_no_answer() {
        let (url, got) = ollama("{}", "{}");
        unload(&url, "m");
        assert_eq!(*got.lock().unwrap(), [serde_json::json!({ "model": "m", "keep_alive": 0 })]);
    }
}
