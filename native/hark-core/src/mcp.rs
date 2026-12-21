//! Local Stdio MCP (Model Context Protocol) Server (`hark-core --mcp` / `hark-core mcp`).
//!
//! Exposes HarkOS's universal Windows desktop, browser, vision, Guide-mode, and memory tools
//! over newline-delimited JSON-RPC 2.0 on stdin/stdout so external agents (Hermes Agent,
//! Gemini CLI, Codex, Claude) can safely control the desktop with HarkOS's privacy mask,
//! physical human-takeover interrupt (`Double-Esc` / mouse move), receipt journal, and
//! 6-clock latency telemetry automatically enforced.

use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::time::Instant;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Curated default MCP tool allowlist (`shell` & `files` stay off unless `HARK_MCP_ALLOW_SHELL=1`
/// so external CLI agents keep their own workspace sandboxes).
fn is_tool_exposed(name: &str) -> bool {
    if matches!(
        name,
        "act"
            | "browser"
            | "look"
            | "screen"
            | "remember"
            | "recall_memory"
            | "dictate"
            | "set_timer"
            | "read_aloud"
            | "self_inspect"
    ) {
        return true;
    }
    if matches!(name, "shell" | "files") {
        return std::env::var("HARK_MCP_ALLOW_SHELL")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
    }
    false
}

/// Recursively lowercases Gemini uppercase JSON Schema `type` values (`OBJECT` -> `object`, etc.)
/// so strict MCP clients (Claude, Codex, Hermes) accept every tool's `inputSchema`.
fn normalize_json_schema_types(val: &mut Value) {
    match val {
        Value::Object(map) => {
            if let Some(Value::String(ty)) = map.get_mut("type") {
                *ty = ty.to_ascii_lowercase();
            }
            for v in map.values_mut() {
                normalize_json_schema_types(v);
            }
        }
        Value::Array(arr) => {
            for v in arr.iter_mut() {
                normalize_json_schema_types(v);
            }
        }
        _ => {}
    }
}

/// Converts a Gemini tool declaration (`{name, description, parameters}`) into an MCP tool descriptor.
fn declaration_to_mcp_tool(decl: Value) -> Value {
    let name = decl.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let description = decl.get("description").and_then(|v| v.as_str()).unwrap_or("");
    let mut input_schema = decl
        .get("parameters")
        .cloned()
        .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
    normalize_json_schema_types(&mut input_schema);
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

/// Handles one parsed JSON-RPC 2.0 request. Returns `None` for notifications that require no reply.
pub fn handle_rpc_request(req: &Value) -> Option<Value> {
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let id = req.get("id").cloned();

    // JSON-RPC notifications have no `id` and must not produce a response frame.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap();

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {
                "tools": { "listChanged": false }
            },
            "serverInfo": {
                "name": "harkos-mcp",
                "version": env!("CARGO_PKG_VERSION"),
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => {
            let tools: Vec<Value> = crate::tools::all()
                .into_iter()
                .filter(|t| is_tool_exposed(t.name()))
                .map(|t| declaration_to_mcp_tool(t.declaration()))
                .collect();
            Ok(json!({ "tools": tools }))
        }
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            if !is_tool_exposed(tool_name) {
                Err((-32602, format!("Tool '{tool_name}' is not exposed by harkos-mcp.")))
            } else {
                let _interrupt_guard = if matches!(tool_name, "act" | "browser" | "shell") {
                    Some(crate::human_interrupt::arm_scope())
                } else {
                    None
                };
                crate::metrics::begin_clock_scope();
                let started = Instant::now();
                let (mut output, ok) = match crate::tools::dispatch(tool_name, &args) {
                    Ok(mut v) => {
                        let is_err = v.get("error").is_some()
                            || v.get("ok").and_then(|b| b.as_bool()) == Some(false)
                            || v.get("refused").and_then(|b| b.as_bool()) == Some(true);
                        if let Some(rec) = crate::receipt::record(tool_name, &args, &v) {
                            if let Some(obj) = v.as_object_mut() {
                                obj.insert("_receipt".to_string(), rec);
                            }
                        }
                        (v, !is_err)
                    }
                    Err(e) => (json!({"error": e}), false),
                };
                // Avoid dumping huge base64 images as raw JSON text if `look` returned one; keep metadata.
                if tool_name == "look" {
                    if let Some(obj) = output.as_object_mut() {
                        if let Some(b64) = obj.get("image").and_then(|v| v.as_str()).map(|s| s.to_string()) {
                            let mime = obj
                                .get("mime")
                                .and_then(|v| v.as_str())
                                .unwrap_or("image/jpeg")
                                .to_string();
                            obj.insert("image".to_string(), json!("[attached as MCP image content]"));
                            let meta_text = serde_json::to_string(&output).unwrap_or_default();
                            crate::metrics::record(
                                tool_name,
                                &args,
                                "mcp",
                                started.elapsed().as_millis() as u64,
                                ok,
                                &output,
                            );
                            return Some(json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [
                                        { "type": "image", "data": b64, "mimeType": mime },
                                        { "type": "text", "text": meta_text }
                                    ],
                                    "isError": !ok,
                                }
                            }));
                        }
                    }
                }
                crate::metrics::record(
                    tool_name,
                    &args,
                    "mcp",
                    started.elapsed().as_millis() as u64,
                    ok,
                    &output,
                );
                let text = serde_json::to_string(&output).unwrap_or_else(|_| "{}".to_string());
                Ok(json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": !ok,
                }))
            }
        }
        other => Err((-32601, format!("Method not found: {other}"))),
    };

    Some(match result {
        Ok(res) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": res,
        }),
        Err((code, msg)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": msg },
        }),
    })
}

/// Runs the blocking newline-delimited JSON-RPC 2.0 MCP server over stdin/stdout until EOF.
pub fn serve_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut out = io::BufWriter::new(stdout.lock());
    let mut buf: Vec<u8> = Vec::with_capacity(4096);

    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let resp = match std::str::from_utf8(&buf) {
            Ok(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(req) => handle_rpc_request(&req),
                    Err(err) => Some(json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("Parse error: {err}") }
                    })),
                }
            }
            Err(err) => Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Invalid UTF-8 on stdin: {err}") }
            })),
        };
        if let Some(reply) = resp {
            serde_json::to_writer(&mut out, &reply).map_err(io::Error::other)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_and_list_tools_expose_safe_desktop_subset() {
        let init = handle_rpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        }))
        .expect("init reply");
        assert_eq!(init["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
        assert_eq!(init["result"]["serverInfo"]["name"], "harkos-mcp");

        let list = handle_rpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }))
        .expect("list reply");
        let tools = list["result"]["tools"].as_array().expect("tools array");
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t.get("name").and_then(|v| v.as_str()))
            .collect();
        assert!(names.contains(&"act"));
        assert!(names.contains(&"browser"));
        assert!(names.contains(&"look"));
        assert!(names.contains(&"screen"));
        assert!(!names.contains(&"shell"));
        // Every exposed MCP tool schema must have lowercase JSON Schema "type": "object".
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object", "{t}");
        }
    }

    #[test]
    fn call_screen_time_and_reject_unexposed_tool() {
        let ok_call = handle_rpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "screen", "arguments": { "action": "time" } }
        }))
        .expect("call reply");
        assert_eq!(ok_call["result"]["isError"], false);
        assert!(ok_call["result"].get("jsonrpc").is_none());
        assert!(ok_call["result"]["content"][0]["text"].is_string());

        let blocked = handle_rpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "shell", "arguments": { "command": "echo hi" } }
        }))
        .expect("blocked reply");
        assert_eq!(blocked["error"]["code"], -32602);
    }
}
