//! Versioned in-process / Named Pipe RPC protocol for `hark-core`.
//!
//! Framing: 4-byte little-endian length, then one JSON object.
//! Request  `{ "v": 1, "id": <u64>, "method": "<name>", "params": {…} }`
//! Response `{ "v": 1, "id": <u64>, "ok": true,  "result": {…} }`
//!          `{ "v": 1, "id": <u64>, "ok": false, "error": "<text>" }`
//!
//! A version mismatch is answered with `ok: false` rather than a silent close,
//! so a stale shell learns why it is talking to the wrong core.

use std::io;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

/// Pipe the shell connects to; the `-v1` suffix is the protocol version.
pub const PIPE_NAME: &str = r"\\.\pipe\hark-core-v1";

/// Protocol version both sides must agree on.
pub const PROTOCOL_VERSION: u32 = 1;

/// Largest frame accepted. A longer one is a framing error, not a slow client.
const MAX_FRAME: usize = 8 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct Request {
    pub v: u32,
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub v: u32,
    pub id: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Response {
    fn ok(id: u64, result: serde_json::Value) -> Self {
        Self { v: PROTOCOL_VERSION, id, ok: true, result: Some(result), error: None }
    }

    fn err(id: u64, error: impl Into<String>) -> Self {
        Self { v: PROTOCOL_VERSION, id, ok: false, result: None, error: Some(error.into()) }
    }
}

/// Routes one request. Every failure carries its reason; nothing returns a bare default.
pub fn dispatch(req: &Request) -> Response {
    if req.v != PROTOCOL_VERSION {
        return Response::err(
            req.id,
            format!("protocol v{} unsupported, core speaks v{PROTOCOL_VERSION}", req.v),
        );
    }
    match req.method.as_str() {
        "core.ping" => Response::ok(
            req.id,
            serde_json::json!({
                "pong": true,
                "protocol": PROTOCOL_VERSION,
                "tools": crate::tools::all().len(),
            }),
        ),
        "tool.call" => {
            let Some(name) = req.params.get("name").and_then(|v| v.as_str()) else {
                return Response::err(
                    req.id,
                    "tool.call requires params.name (the tool to invoke)".to_string(),
                );
            };
            if name.trim().is_empty() {
                return Response::err(req.id, "tool.call params.name must not be empty".to_string());
            }
            let tool_name = name.trim();
            let args = req.params.get("args").cloned().unwrap_or_else(|| serde_json::json!({}));
            let _interrupt_guard = if matches!(tool_name, "act" | "browser" | "shell") {
                Some(crate::human_interrupt::arm_scope())
            } else {
                None
            };
            crate::metrics::begin_clock_scope();
            let started = std::time::Instant::now();
            match crate::tools::dispatch(tool_name, &args) {
                Ok(mut result) => {
                    let is_err = result.get("error").is_some()
                        || result.get("ok").and_then(|v| v.as_bool()) == Some(false)
                        || result.get("refused").and_then(|v| v.as_bool()) == Some(true);
                    crate::metrics::record(
                        name.trim(),
                        &args,
                        "rpc",
                        started.elapsed().as_millis() as u64,
                        !is_err,
                        &result,
                    );
                    if let Some(entry) = crate::receipt::record(name.trim(), &args, &result) {
                        if let Some(obj) = result.as_object_mut() {
                            obj.insert("_receipt".to_string(), entry);
                        }
                    }
                    Response::ok(req.id, result)
                }
                Err(e) => {
                    let err_val = serde_json::json!({"error": e});
                    crate::metrics::record(
                        name.trim(),
                        &args,
                        "rpc",
                        started.elapsed().as_millis() as u64,
                        false,
                        &err_val,
                    );
                    Response::err(req.id, e)
                }
            }
        }
        "quick.command" => {
            let text = req
                .params
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            match crate::tools::quick_command::try_execute_quick_command(text) {
                Some(res) => Response::ok(req.id, res),
                None => Response::ok(req.id, serde_json::json!({ "matched": false })),
            }
        }
        "receipt.recent" => {
            let limit = req
                .params
                .get("limit")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            Response::ok(
                req.id,
                serde_json::json!({
                    "journal": crate::receipt::journal_path().display().to_string(),
                    "receipts": crate::receipt::recent(limit),
                }),
            )
        }
        "metrics.summary" => {
            let limit = req
                .params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(200) as usize;
            Response::ok(req.id, crate::metrics::summarize(limit))
        }
        "events.list" => {
            let limit = req
                .params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(20) as usize;
            let unread_only = req
                .params
                .get("unread_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            Response::ok(
                req.id,
                serde_json::json!({
                    "inbox": crate::events::inbox_path().display().to_string(),
                    "events": crate::events::recent_events(limit, unread_only),
                }),
            )
        }
        "events.ack" => {
            let id = req.params.get("id").and_then(|v| v.as_str());
            let acked = crate::events::ack_event(id);
            Response::ok(req.id, serde_json::json!({ "acked": acked }))
        }
        "audio.devices" => {
            let inputs: Vec<serde_json::Value> = crate::audio_io::list_input_devices()
                .into_iter()
                .map(|d| serde_json::json!({"id": d.id, "name": d.name, "channels": d.channels}))
                .collect();
            let outputs: Vec<serde_json::Value> = crate::audio_io::list_output_devices()
                .into_iter()
                .map(|d| serde_json::json!({"id": d.id, "name": d.name, "channels": d.channels}))
                .collect();
            Response::ok(
                req.id,
                serde_json::json!({
                    "inputs": inputs,
                    "outputs": outputs,
                    "input_rate": crate::audio_io::GEMINI_INPUT_RATE,
                    "output_rate": crate::audio_io::GEMINI_OUTPUT_RATE,
                }),
            )
        }
        "live.status" => Response::ok(req.id, crate::live::session::global_manager().status()),
        "live.start" => {
            let api_key = req
                .params
                .get("api_key")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or_else(|| std::env::var("GEMINI_API_KEY").ok())
                .or_else(|| crate::tools::vision_grounding::load_api_keys().into_iter().next())
                .unwrap_or_default();
            let mut cfg = crate::live::protocol::LiveConfig::default();
            if let Some(m) = req
                .params
                .get("model")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                cfg.model = m.to_string();
            }
            if let Some(v) = req
                .params
                .get("voice")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                cfg.voice = v.to_string();
            }
            if let Some(s) = req.params.get("system_instruction").and_then(|v| v.as_str()) {
                cfg.system_instruction = s.to_string();
            }
            if let Some(sm) = req.params.get("screen_stream_mode").and_then(|v| v.as_str()) {
                match crate::screen_watch::ScreenStreamMode::parse(sm) {
                    Ok(mode) => cfg.screen_stream_mode = mode,
                    Err(err) => return Response::err(req.id, err),
                }
            }
            if let Some(mw) = req.params.get("screen_stream_max_width").and_then(|v| v.as_u64()) {
                cfg.screen_stream_max_width = (mw as u32).clamp(320, 1920);
            }
            if let Some(cd) = req.params.get("screen_stream_cooldown_ms").and_then(|v| v.as_u64()) {
                cfg.screen_stream_cooldown_ms = cd.clamp(500, 10_000);
            }
            match crate::live::session::global_manager().start(api_key, cfg) {
                Ok(val) => Response::ok(req.id, val),
                Err(err) => Response::err(req.id, err),
            }
        }
        "live.stop" => Response::ok(req.id, crate::live::session::global_manager().stop()),
        other => Response::err(req.id, format!("unknown method: {other}")),
    }
}

async fn read_frame<R: AsyncReadExt + Unpin>(r: &mut R) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let n = u32::from_le_bytes(len) as usize;
    if n > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {n} bytes exceeds the {MAX_FRAME}-byte limit"),
        ));
    }
    let mut body = vec![0u8; n];
    r.read_exact(&mut body).await?;
    Ok(body)
}

async fn write_frame<W: AsyncWriteExt + Unpin>(w: &mut W, body: &[u8]) -> io::Result<()> {
    if body.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("frame of {} bytes exceeds the {MAX_FRAME}-byte limit", body.len()),
        ));
    }
    w.write_all(&(body.len() as u32).to_le_bytes()).await?;
    w.write_all(body).await?;
    w.flush().await
}

/// Builds a local-only Named Pipe server instance rejecting remote SMB clients.
fn create_pipe_server_on(pipe_name: &str, first_instance: bool) -> io::Result<NamedPipeServer> {
    ServerOptions::new()
        .first_pipe_instance(first_instance)
        .reject_remote_clients(true)
        .create(pipe_name)
}

async fn handle(mut server: NamedPipeServer) -> io::Result<()> {
    loop {
        let body = match read_frame(&mut server).await {
            Ok(b) => b,
            // A closed pipe is how a client normally leaves; not an error.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };
        let response = match serde_json::from_slice::<Request>(&body) {
            Ok(req) => {
                let req_id = req.id;
                match tokio::task::spawn_blocking(move || dispatch(&req)).await {
                    Ok(resp) => resp,
                    Err(e) => Response::err(req_id, format!("dispatch worker failed: {e}")),
                }
            }
            Err(e) => Response::err(0, format!("bad request frame: {e}")),
        };
        let out = serde_json::to_vec(&response).map_err(io::Error::other)?;
        write_frame(&mut server, &out).await?;
    }
}

/// Serves until the process is killed.
///
/// The next instance is created *before* the current one is handled, so a client
/// arriving mid-conversation finds a free instance instead of ERROR_PIPE_BUSY.
pub async fn serve() -> io::Result<()> {
    let mut next = create_pipe_server_on(PIPE_NAME, true)?;
    loop {
        next.connect().await?;
        let current = next;
        // Created while `current` is still serving, so there is always one free instance.
        next = create_pipe_server_on(PIPE_NAME, false)?;
        tokio::spawn(async move {
            if let Err(e) = handle(current).await {
                eprintln!("pipe connection ended: {e}");
            }
        });
    }
}

/// One request/response round trip, used by the tests and by tooling.
pub async fn call(method: &str, params: serde_json::Value) -> io::Result<Response> {
    let mut client = ClientOptions::new().open(PIPE_NAME)?;
    let req = serde_json::json!({
        "v": PROTOCOL_VERSION,
        "id": 1,
        "method": method,
        "params": params,
    });
    let body = serde_json::to_vec(&req).map_err(io::Error::other)?;
    write_frame(&mut client, &body).await?;
    let resp = read_frame(&mut client).await?;
    serde_json::from_slice(&resp).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_frame_rejects_oversized_payload() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let oversized = vec![0u8; MAX_FRAME + 1];
        let mut sink = Vec::new();
        let err = rt.block_on(write_frame(&mut sink, &oversized)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(sink.is_empty(), "oversized frame must write zero bytes");
    }

    #[test]
    fn read_and_write_frame_round_trip() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let payload = br#"{"v":1,"id":7,"ok":true}"#;
        let mut buf = Vec::new();
        rt.block_on(write_frame(&mut buf, payload)).expect("write");
        let mut cursor = std::io::Cursor::new(buf);
        let read = rt.block_on(read_frame(&mut cursor)).expect("read");
        assert_eq!(read, payload);
    }

    #[test]
    fn pipe_server_creates_local_only_instance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let name = format!(r"\\.\pipe\hark-core-test-local-{}", std::process::id());
        let server = rt.block_on(async { create_pipe_server_on(&name, true) });
        assert!(server.is_ok(), "local-only pipe server must bind cleanly: {server:?}");
    }
}
