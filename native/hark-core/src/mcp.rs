//! Local Stdio MCP (Model Context Protocol) Server (`hark-core --mcp` / `hark-core mcp`).
//!
//! Exposes HarkOS's universal Windows desktop, browser, vision, Guide-mode, and memory tools
//! over newline-delimited JSON-RPC 2.0 on stdin/stdout so external agents (Hermes Agent,
//! Gemini CLI, Codex, Claude) can safely control the desktop with HarkOS's privacy mask,
//! physical human-takeover interrupt (`Double-Esc` / mouse move), receipt journal, and
//! 6-clock latency telemetry automatically enforced.

use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::time::Instant;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
const MAX_MCP_LINE: usize = 4 * 1024 * 1024;

/// Negotiates the MCP protocol version against supported revisions, defaulting to `2024-11-05`.
fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested.map(str::trim) {
        if let Some(&matched) = SUPPORTED_PROTOCOL_VERSIONS.iter().find(|&&v| v == req) {
            return matched;
        }
    }
    MCP_PROTOCOL_VERSION
}

/// Returns MCP tool behavior annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`).
fn tool_annotations(name: &str) -> Value {
    let read_only = matches!(name, "look" | "screen" | "desktop_point");
    let destructive = matches!(name, "desktop_system" | "desktop_window" | "desktop_chain" | "shell" | "files");
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": read_only,
        "openWorldHint": !read_only,
    })
}

/// Curated default MCP tool allowlist (`act`/`browser` are replaced by 15 intent-scoped tools;
/// `HARK_MCP_ALLOW_SHELL=1` unlocks both `shell` and `files`, which stay off by default so external agents keep their sandboxes).
fn is_tool_exposed(name: &str) -> bool {
    if matches!(name, "look" | "screen") {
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
        "annotations": tool_annotations(name),
    })
}

/// Returns the 15 intent-scoped MCP tool descriptors replacing flat `act` and `browser`.
fn scoped_tool_descriptors() -> Vec<Value> {
    vec![
        json!({
            "name": "desktop_app",
            "description": "Open an app/URL/search, list installed apps, or focus (and restore) a window.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["open", "apps", "focus"] },
                    "target": { "type": "string" },
                    "name": { "type": "string" },
                    "kind": { "type": "string", "enum": ["auto", "app", "music", "url", "search"] },
                    "site": { "type": "string", "enum": ["youtube", "spotify", "google", "web"] },
                    "browser": { "type": "string" }
                },
                "required": ["op"]
            }
        }),
        json!({
            "name": "desktop_click",
            "description": "Click, double-click, or right-click a UIA target or screen coordinate (x, y). Supports background:true with window title substring.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["click", "double_click", "right_click"] },
                    "target": { "type": "string" },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "window": { "type": "string" },
                    "background": { "type": "boolean" }
                },
                "required": ["op"]
            }
        }),
        json!({
            "name": "desktop_drag",
            "description": "Press left mouse button at (x1, y1), drag smoothly to (x2, y2), and release.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "x1": { "type": "integer" },
                    "y1": { "type": "integer" },
                    "x2": { "type": "integer" },
                    "y2": { "type": "integer" },
                    "duration_ms": { "type": "integer" }
                },
                "required": ["x1", "y1", "x2", "y2"]
            }
        }),
        json!({
            "name": "desktop_scroll",
            "description": "Scroll wheel at current cursor or optional (x, y).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                    "amount": { "type": "integer" },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "desktop_type",
            "description": "Type Unicode text (Thai/English/symbols) into the currently focused field.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" }
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "desktop_hotkey",
            "description": "Send a keyboard shortcut chord (e.g., ctrl+c, alt+tab, enter, backspace).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "keys": { "type": "string" }
                },
                "required": ["keys"]
            }
        }),
        json!({
            "name": "desktop_window",
            "description": "Manage a window: minimize, maximize, restore, snap_left/right/top/bottom, center, close, pin/unpin, move_monitor, opacity, workspaces.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string" },
                    "target": { "type": "string" },
                    "window": { "type": "string" },
                    "monitor": { "type": "integer" },
                    "value": { "type": "string" }
                },
                "required": ["op"]
            }
        }),
        json!({
            "name": "desktop_system",
            "description": "OS system controls: volume, mute, brightness, dark_mode, dnd, lock, sleep, kill, notify, battery, network, empty_trash.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string" },
                    "target": { "type": "string" },
                    "value": { "type": "string" }
                },
                "required": ["op"]
            }
        }),
        json!({
            "name": "desktop_media",
            "description": "Send hardware media keys (volume_up/down, mute, play_pause, next, previous, stop).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "media_action": { "type": "string", "enum": ["mute", "next", "play_pause", "previous", "stop", "volume_down", "volume_up"] },
                    "steps": { "type": "integer" }
                },
                "required": ["media_action"]
            }
        }),
        json!({
            "name": "desktop_point",
            "description": "Guide-mode visual overlay pointer (highlight, circle, arrow, point) at a target or (x, y).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string" },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "shape": { "type": "string", "enum": ["highlight", "circle", "arrow", "point"] },
                    "duration_ms": { "type": "integer" },
                    "window": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "desktop_chain",
            "description": "Execute 2 to 10 sequential act steps in one call.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "actions": { "type": "array", "items": { "type": "object" } }
                },
                "required": ["actions"]
            }
        }),
        json!({
            "name": "browser_tabs",
            "description": "List, switch (by index or keyword), open, or close browser tabs (native Win32 UIA).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["tabs", "switch_tab", "close_tab", "new_tab"] },
                    "tab": { "type": "string" },
                    "index": { "type": "integer" },
                    "url": { "type": "string" }
                },
                "required": ["op"]
            }
        }),
        json!({
            "name": "browser_page",
            "description": "Navigate, read, snapshot interactive refs, scroll, go back/forward, reload, or detach the browser page.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["open", "read", "snapshot", "scroll", "back", "forward", "reload", "close"] },
                    "url": { "type": "string" },
                    "direction": { "type": "string", "enum": ["up", "down", "top", "bottom"] },
                    "amount": { "type": "integer" },
                    "limit": { "type": "integer" }
                },
                "required": ["op"]
            }
        }),
        json!({
            "name": "browser_interact",
            "description": "Interact with snapshot refs in the active browser window via native Win32 UIA (click, fill, type, press).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["click", "fill", "type", "press", "select", "check", "hover", "drag"] },
                    "ref": { "type": "string", "description": "e.g. s00000001:3" },
                    "target_ref": { "type": "string" },
                    "text": { "type": "string" },
                    "key": { "type": "string" },
                    "query": { "type": "string" }
                },
                "required": ["op"]
            }
        }),
        json!({
            "name": "browser_media",
            "description": "Control active browser media playback via native WinRT SMTC (status, toggle, play/pause, next/prev, seek, volume, tracks).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "media_action": { "type": "string", "enum": ["list_tracks", "mute", "next", "pause", "pick_track", "play", "previous", "search_in_tab", "seek", "status", "toggle", "unmute", "volume_down", "volume_up"] },
                    "site": { "type": "string", "enum": ["youtube", "spotify", "auto"] },
                    "query": { "type": "string" },
                    "seek": { "type": "string" },
                    "index": { "type": "integer" }
                },
                "required": ["media_action"]
            }
        }),
    ]
}

/// Maps an intent-scoped MCP tool call into `(legacy_tool_name, mapped_args)`.
/// Returns `Ok(Some((target, args)))` for scoped tools, `Ok(None)` for non-scoped names,
/// or `Err((code, msg))` for invalid `op`.
fn map_scoped_call(tool_name: &str, args: &Value) -> Result<Option<(&'static str, Value)>, (i64, String)> {
    let mut mapped = args.as_object().cloned().unwrap_or_default();
    let take_op = |obj: &mut serde_json::Map<String, Value>, allowed: &[&str], label: &str| -> Result<String, (i64, String)> {
        let op = obj
            .remove("op")
            .and_then(|v| v.as_str().map(|s| s.trim().to_ascii_lowercase()))
            .unwrap_or_default();
        if op.is_empty() || !allowed.contains(&op.as_str()) {
            return Err((
                -32602,
                format!("{label} requires op in [{}].", allowed.join(", ")),
            ));
        }
        Ok(op)
    };
    let res = match tool_name {
        "desktop_app" => {
            let op = take_op(&mut mapped, &["open", "apps", "focus"], "desktop_app")?;
            mapped.insert("action".to_string(), json!(op));
            ("act", Value::Object(mapped))
        }
        "desktop_click" => {
            let op = take_op(&mut mapped, &["click", "double_click", "right_click"], "desktop_click")?;
            mapped.insert("action".to_string(), json!(op));
            ("act", Value::Object(mapped))
        }
        "desktop_drag" => {
            mapped.insert("action".to_string(), json!("drag"));
            ("act", Value::Object(mapped))
        }
        "desktop_scroll" => {
            mapped.insert("action".to_string(), json!("scroll"));
            ("act", Value::Object(mapped))
        }
        "desktop_type" => {
            mapped.insert("action".to_string(), json!("type"));
            ("act", Value::Object(mapped))
        }
        "desktop_hotkey" => {
            mapped.insert("action".to_string(), json!("hotkey"));
            ("act", Value::Object(mapped))
        }
        "desktop_window" => {
            mapped.insert("action".to_string(), json!("window"));
            ("act", Value::Object(mapped))
        }
        "desktop_system" => {
            mapped.insert("action".to_string(), json!("system"));
            ("act", Value::Object(mapped))
        }
        "desktop_media" => {
            mapped.insert("action".to_string(), json!("media"));
            ("act", Value::Object(mapped))
        }
        "desktop_point" => {
            mapped.insert("action".to_string(), json!("visual_point"));
            ("act", Value::Object(mapped))
        }
        "desktop_chain" => {
            mapped.insert("action".to_string(), json!("chain"));
            ("act", Value::Object(mapped))
        }
        "browser_tabs" => {
            let op = take_op(&mut mapped, &["tabs", "switch_tab", "close_tab", "new_tab"], "browser_tabs")?;
            mapped.insert("action".to_string(), json!(op));
            ("browser", Value::Object(mapped))
        }
        "browser_page" => {
            let op = take_op(
                &mut mapped,
                &["open", "read", "snapshot", "scroll", "back", "forward", "reload", "close"],
                "browser_page",
            )?;
            mapped.insert("action".to_string(), json!(op));
            ("browser", Value::Object(mapped))
        }
        "browser_interact" => {
            let op = take_op(
                &mut mapped,
                &["click", "fill", "type", "press", "select", "check", "hover", "drag"],
                "browser_interact",
            )?;
            mapped.insert("action".to_string(), json!(op));
            ("browser", Value::Object(mapped))
        }
        "browser_media" => {
            mapped.insert("action".to_string(), json!("media_tab"));
            ("browser", Value::Object(mapped))
        }
        _ => return Ok(None),
    };
    Ok(Some(res))
}

/// Handles one parsed JSON-RPC 2.0 request using the intent-scoped MCP tool schema.
pub fn handle_rpc_request(req: &Value) -> Option<Value> {
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let id = req.get("id").cloned();

    // JSON-RPC notifications have no `id` and must not produce a response frame.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap();

    let result = match method {
        "initialize" => {
            let requested = req
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .and_then(|v| v.as_str());
            Ok(json!({
                "protocolVersion": negotiate_protocol_version(requested),
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "harkos-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                }
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => {
            let mut tools: Vec<Value> = crate::tools::all()
                .into_iter()
                .filter(|t| is_tool_exposed(t.name()))
                .map(|t| declaration_to_mcp_tool(t.declaration()))
                .collect();
            for mut desc in scoped_tool_descriptors() {
                if let Some(obj) = desc.as_object_mut() {
                    let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    obj.insert("annotations".to_string(), tool_annotations(&name));
                }
                tools.push(desc);
            }
            Ok(json!({ "tools": tools }))
        }
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let mapped_res: Result<(&str, Value), (i64, String)> = match map_scoped_call(tool_name, &args) {
                Ok(Some((target, mapped_args))) => Ok((target, mapped_args)),
                Ok(None) if matches!(tool_name, "act" | "browser") => Err((
                    -32602,
                    format!("Tool '{tool_name}' was replaced by intent-scoped desktop_*/browser_* tools."),
                )),
                Ok(None) if is_tool_exposed(tool_name) => Ok((tool_name, args.clone())),
                Ok(None) => Err((-32602, format!("Tool '{tool_name}' is not exposed by harkos-mcp."))),
                Err(e) => Err(e),
            };

            match mapped_res {
                Err(e) => Err(e),
                Ok((dispatch_name, dispatch_args)) => {
                    let _interrupt_guard = if matches!(dispatch_name, "act" | "browser" | "shell") {
                        Some(crate::human_interrupt::arm_scope())
                    } else {
                        None
                    };
                    crate::metrics::begin_clock_scope();
                    let started = Instant::now();
                    let (mut output, ok) = match crate::tools::dispatch(dispatch_name, &dispatch_args) {
                        Ok(mut v) => {
                            let is_err = v.get("error").is_some()
                                || v.get("ok").and_then(|b| b.as_bool()) == Some(false)
                                || v.get("refused").and_then(|b| b.as_bool()) == Some(true);
                            if let Some(rec) = crate::receipt::record(dispatch_name, &dispatch_args, &v) {
                                if let Some(obj) = v.as_object_mut() {
                                    obj.insert("_receipt".to_string(), rec);
                                }
                            }
                            (v, !is_err)
                        }
                        Err(e) => (json!({"error": e}), false),
                    };
                    // Avoid dumping huge base64 images as raw JSON text if `look` returned one; keep metadata.
                    if dispatch_name == "look" {
                        if let Some(obj) = output.as_object_mut() {
                            if let Some(b64) = obj.get("image").and_then(|v| v.as_str()).map(|s| s.to_string()) {
                                let mime = obj
                                    .get("mime")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("image/jpeg")
                                    .to_string();
                                obj.insert("image".to_string(), json!("[attached as MCP image content]"));
                                let meta_text = crate::policy::redact_secrets(
                                    &serde_json::to_string(&output).unwrap_or_default(),
                                );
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
                    let raw_text = serde_json::to_string(&output).unwrap_or_else(|_| "{}".to_string());
                    let text = crate::policy::redact_secrets(&raw_text);
                    Ok(json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": !ok,
                    }))
                }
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

#[derive(Debug, PartialEq, Eq)]
enum LineRead {
    Eof,
    Line,
    Oversized,
}

/// Reads one newline-delimited frame up to `max_bytes`, discarding the remainder of any oversized line.
fn read_bounded_line<R: BufRead>(reader: &mut R, buf: &mut Vec<u8>, max_bytes: usize) -> io::Result<LineRead> {
    buf.clear();
    let n = reader.by_ref().take((max_bytes + 1) as u64).read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(LineRead::Eof);
    }
    if buf.len() > max_bytes && !buf.ends_with(b"\n") {
        // Drain the rest of the oversized line until newline or EOF without buffering it.
        let mut sink = Vec::new();
        loop {
            sink.clear();
            let drained = reader.by_ref().take(8192).read_until(b'\n', &mut sink)?;
            if drained == 0 || sink.ends_with(b"\n") {
                break;
            }
        }
        buf.clear();
        return Ok(LineRead::Oversized);
    }
    if buf.len() > max_bytes {
        buf.clear();
        return Ok(LineRead::Oversized);
    }
    Ok(LineRead::Line)
}

/// Runs the blocking newline-delimited JSON-RPC 2.0 MCP server over stdin/stdout until EOF.
pub fn serve_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut out = io::BufWriter::new(stdout.lock());
    let mut buf: Vec<u8> = Vec::with_capacity(4096);

    loop {
        let status = read_bounded_line(&mut reader, &mut buf, MAX_MCP_LINE)?;
        let resp = match status {
            LineRead::Eof => break,
            LineRead::Oversized => Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": format!("Request line exceeds {MAX_MCP_LINE}-byte limit") }
            })),
            LineRead::Line => match std::str::from_utf8(&buf) {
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
            },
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
    fn initialize_and_list_tools_expose_scoped_desktop_subset() {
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
        assert!(!names.contains(&"act"));
        assert!(!names.contains(&"browser"));
        for removed in [
            "remember",
            "recall_memory",
            "set_timer",
            "dictate",
            "read_aloud",
            "self_inspect",
            "ask_web",
        ] {
            assert!(!names.contains(&removed), "redundant tool should not be exposed: {removed}");
        }
        assert_eq!(names.len(), 17, "expected 15 scoped + look + screen, got: {names:?}");
        assert!(names.contains(&"desktop_click"));
        assert!(names.contains(&"browser_tabs"));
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

    #[test]
    fn scoped_schema_replaces_god_tools_with_strict_intent_tools() {
        let list = handle_rpc_request(&json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list" }))
            .expect("scoped list reply");
        let tools = list["result"]["tools"].as_array().expect("tools array");
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t.get("name").and_then(|v| v.as_str()))
            .collect();
        assert!(!names.contains(&"act"));
        assert!(!names.contains(&"browser"));
        for removed in [
            "remember",
            "recall_memory",
            "set_timer",
            "dictate",
            "read_aloud",
            "self_inspect",
            "ask_web",
        ] {
            assert!(!names.contains(&removed), "redundant tool should not be exposed: {removed}");
        }
        assert_eq!(names.len(), 17, "expected 15 scoped + look + screen, got: {names:?}");
        for expected in [
            "desktop_app",
            "desktop_click",
            "desktop_drag",
            "desktop_scroll",
            "desktop_type",
            "desktop_hotkey",
            "desktop_window",
            "desktop_system",
            "desktop_media",
            "desktop_point",
            "desktop_chain",
            "browser_tabs",
            "browser_page",
            "browser_interact",
            "browser_media",
            "look",
            "screen",
        ] {
            assert!(names.contains(&expected), "missing scoped tool: {expected}");
        }
        // desktop_scroll must not duplicate `steps` alongside `amount`.
        let scroll = tools
            .iter()
            .find(|t| t["name"] == "desktop_scroll")
            .expect("desktop_scroll");
        assert!(scroll["inputSchema"]["properties"].get("steps").is_none());
        assert!(scroll["inputSchema"]["properties"].get("amount").is_some());
        // desktop_drag requires all 4 coordinates.
        let drag = tools
            .iter()
            .find(|t| t["name"] == "desktop_drag")
            .expect("desktop_drag");
        assert_eq!(drag["inputSchema"]["required"], json!(["x1", "y1", "x2", "y2"]));
        // browser_interact uses snapshot string ref tokens and omits removed upload op.
        let interact = tools
            .iter()
            .find(|t| t["name"] == "browser_interact")
            .expect("browser_interact");
        let ops = interact["inputSchema"]["properties"]["op"]["enum"]
            .as_array()
            .expect("op enum");
        assert!(!ops.iter().any(|v| v == "upload"));
        assert_eq!(interact["inputSchema"]["properties"]["ref"]["type"], "string");
        assert_eq!(interact["inputSchema"]["properties"]["target_ref"]["type"], "string");
    }

    #[test]
    fn scoped_call_maps_and_rejects_legacy_god_tools() {
        let rejected = handle_rpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": "act", "arguments": { "action": "click", "x": 1, "y": 1 } }
        }))
        .expect("rejected legacy act");
        assert_eq!(rejected["error"]["code"], -32602);

        let bad_op = handle_rpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": { "name": "desktop_click", "arguments": { "op": "bogus" } }
        }))
        .expect("bad op");
        assert_eq!(bad_op["error"]["code"], -32602);

        let (t, m) = map_scoped_call("browser_media", &json!({"media_action": "status"}))
            .expect("ok")
            .expect("mapped");
        assert_eq!(t, "browser");
        assert_eq!(m["action"], "media_tab");
        assert_eq!(m["media_action"], "status");

        let (t2, m2) = map_scoped_call("desktop_window", &json!({"op": "minimize", "window": "Notepad"}))
            .expect("ok")
            .expect("mapped");
        assert_eq!(t2, "act");
        assert_eq!(m2["action"], "window");
        assert_eq!(m2["op"], "minimize");

        // Zero-side-effect real dispatch check through scoped `browser_media(status)`.
        let media = handle_rpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": { "name": "browser_media", "arguments": { "media_action": "status" } }
        }))
        .expect("scoped browser_media reply");
        assert!(media.get("result").is_some(), "{media}");
    }

    #[test]
    fn negotiates_supported_protocol_versions_and_attaches_tool_annotations() {
        let v25 = handle_rpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "initialize",
            "params": { "protocolVersion": "2025-11-25" }
        }))
        .expect("v25 init");
        assert_eq!(v25["result"]["protocolVersion"], "2025-11-25");

        let unknown = handle_rpc_request(&json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "initialize",
            "params": { "protocolVersion": "2099-01-01" }
        }))
        .expect("fallback init");
        assert_eq!(unknown["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);

        let list = handle_rpc_request(&json!({ "jsonrpc": "2.0", "id": 22, "method": "tools/list" }))
            .expect("list");
        let tools = list["result"]["tools"].as_array().expect("tools");
        for t in tools {
            assert!(t["annotations"].is_object(), "missing annotations on {t}");
        }
        let look = tools.iter().find(|t| t["name"] == "look").expect("look");
        assert_eq!(look["annotations"]["readOnlyHint"], true);
        assert_eq!(look["annotations"]["destructiveHint"], false);
        let sys = tools.iter().find(|t| t["name"] == "desktop_system").expect("desktop_system");
        assert_eq!(sys["annotations"]["readOnlyHint"], false);
        assert_eq!(sys["annotations"]["destructiveHint"], true);
    }

    #[test]
    fn read_bounded_line_rejects_oversized_frame_and_continues_cleanly() {
        let input = b"0123456789abcdef\n{\"ok\":true}\n";
        let mut cursor = io::BufReader::new(&input[..]);
        let mut buf = Vec::new();
        assert_eq!(read_bounded_line(&mut cursor, &mut buf, 8).unwrap(), LineRead::Oversized);
        assert!(buf.is_empty());
        assert_eq!(read_bounded_line(&mut cursor, &mut buf, 32).unwrap(), LineRead::Line);
        assert_eq!(std::str::from_utf8(&buf).unwrap().trim(), r#"{"ok":true}"#);
        assert_eq!(read_bounded_line(&mut cursor, &mut buf, 32).unwrap(), LineRead::Eof);
    }
}
