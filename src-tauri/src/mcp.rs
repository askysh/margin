//! `margin --mcp --connection <id>`: a read-only MCP server for one folder (D113).
//!
//! A Claude program starts it and talks to it over its input and output, one JSON-RPC
//! message on a line. It opens no window and no port, takes no lock and starts no program.
//! It ends when its input closes. Nothing else may go to the output, so it has no log there.
//!
//! The protocol is MCP 2026-07-28, where each request says its version and there is no
//! handshake. Claude programs from before that revision start with `initialize`, so the
//! server answers that too. Both get the same three tools (mcp_tools.rs).

use crate::mcp_tools::{self, Tools};
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};

pub const FLAG: &str = "--mcp";
pub const CONNECTION_FLAG: &str = "--connection";
const MODERN: &str = "2026-07-28";
/// The revisions that start with `initialize`, the newest first.
const LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// A request of these tools is small. A longer line is not one.
const MAX_LINE: u64 = 1024 * 1024;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const NO_METHOD: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
const INTERNAL: i64 = -32603;
const UNSUPPORTED_VERSION: i64 = -32022;

struct Failure {
    code: i64,
    message: String,
    data: Option<Value>,
}

fn failure(code: i64, message: impl Into<String>) -> Failure {
    Failure { code, message: message.into(), data: None }
}

/// The arguments after `--mcp`. A missing or wrong id still gives a server: every call then
/// says that there is no access.
pub fn run(args: &[String]) -> i32 {
    let connection = args.iter().position(|a| a == CONNECTION_FLAG).and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
    serve(&mut Tools::new(connection), std::io::stdin().lock(), std::io::stdout().lock())
}

fn serve(tools: &mut Tools, mut input: impl BufRead, mut output: impl Write) -> i32 {
    loop {
        let mut line = Vec::new();
        match input.by_ref().take(MAX_LINE + 1).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return 0,
            Ok(_) => {}
        }
        let answer = if line.len() as u64 > MAX_LINE && !line.ends_with(b"\n") {
            drop_rest(&mut input);
            Some(error_answer(Value::Null, failure(INVALID_REQUEST, "The message is too long.")))
        } else {
            answer(tools, &line)
        };
        if let Some(answer) = answer {
            let written = writeln!(output, "{answer}").and_then(|()| output.flush());
            if written.is_err() {
                return 0;
            }
        }
    }
}

fn drop_rest(input: &mut impl BufRead) {
    let mut chunk = Vec::new();
    loop {
        chunk.clear();
        match input.by_ref().take(MAX_LINE).read_until(b'\n', &mut chunk) {
            Ok(n) if n > 0 && !chunk.ends_with(b"\n") => {}
            _ => return,
        }
    }
}

/// The answer to one line, or `None` for a notification.
fn answer(tools: &mut Tools, line: &[u8]) -> Option<Value> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let Ok(message) = serde_json::from_slice::<Value>(line) else {
        return Some(error_answer(Value::Null, failure(PARSE_ERROR, "The message is not JSON.")));
    };
    let bad = || Some(error_answer(Value::Null, failure(INVALID_REQUEST, "The message is not a JSON-RPC request.")));
    let Some(object) = message.as_object() else { return bad() };
    let method = object.get("method").and_then(Value::as_str);
    let id = object.get("id");
    let Some(method) = method else {
        // An answer to a request. This server sends none, so there is nothing to do.
        return (!object.contains_key("result") && !object.contains_key("error")).then(bad).flatten();
    };
    let id = id?;
    if !(id.is_string() || id.is_number()) {
        return bad();
    }
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    let handled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(tools, method, &params)))
        .unwrap_or_else(|_| Err(failure(INTERNAL, "Margin could not answer this request.")));
    Some(match handled {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => error_answer(id.clone(), error),
    })
}

fn error_answer(id: Value, failure: Failure) -> Value {
    let mut error = json!({ "code": failure.code, "message": failure.message });
    if let Some(data) = failure.data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

/// The version that the request names, for the revisions that name one in each request.
fn modern(params: &Value) -> Result<bool, Failure> {
    let meta = &params["_meta"];
    let Some(version) = meta.get("io.modelcontextprotocol/protocolVersion") else { return Ok(false) };
    let Some(version) = version.as_str() else { return Err(failure(INVALID_PARAMS, "The protocol version must be text.")) };
    if LEGACY.contains(&version) {
        return Ok(false);
    }
    if version != MODERN {
        let supported: Vec<&str> = [MODERN].iter().chain(LEGACY).copied().collect();
        return Err(Failure { data: Some(json!({ "supported": supported, "requested": version })), ..failure(UNSUPPORTED_VERSION, "Unsupported protocol version") });
    }
    if !meta["io.modelcontextprotocol/clientCapabilities"].is_object() {
        return Err(failure(INVALID_PARAMS, "The request has no client capabilities."));
    }
    Ok(true)
}

fn server_info() -> Value {
    json!({ "name": "margin", "title": "Margin meetings", "version": env!("CARGO_PKG_VERSION") })
}

fn handle(tools: &mut Tools, method: &str, params: &Value) -> Result<Value, Failure> {
    let modern = modern(params)?;
    let mut result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = if LEGACY.contains(&asked) { asked } else { LEGACY[0] };
            json!({ "protocolVersion": version, "capabilities": { "tools": {} }, "serverInfo": server_info(), "instructions": tools.instructions() })
        }
        "server/discover" => json!({
            "supportedVersions": [MODERN], "capabilities": { "tools": {} }, "instructions": tools.instructions(),
            "ttlMs": 0, "cacheScope": "private", "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
        }),
        "ping" => json!({}),
        "tools/list" => {
            let mut list = json!({ "tools": mcp_tools::definitions() });
            if modern {
                list["ttlMs"] = json!(0);
                list["cacheScope"] = json!("private");
            }
            list
        }
        "tools/call" => {
            let name = params["name"].as_str().ok_or_else(|| failure(INVALID_PARAMS, "The call names no tool."))?;
            let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let answer = tools.call(name, &arguments).ok_or_else(|| failure(INVALID_PARAMS, format!("Unknown tool: {name}")))?;
            let (text, is_error) = match answer {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
        }
        _ => return Err(failure(NO_METHOD, "Method not found")),
    };
    if modern || method == "server/discover" {
        result["resultType"] = json!("complete");
    }
    Ok(result)
}
