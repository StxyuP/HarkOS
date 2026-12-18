//! Native Gemini Live session runner: streaming mic/speaker, barge-in, async tools, and auto-resume.

use crate::audio::bytes_from_base64;
use crate::audio_io::{
    AudioInputStream, AudioOutputStream, DEFAULT_CHUNK_MS, GEMINI_INPUT_RATE, GEMINI_OUTPUT_RATE,
};
use crate::live::protocol::{
    build_ambient_context_message, build_audio_chunk_message, build_image_frame_message_with_mime,
    build_setup_message, build_tool_response_message, default_scheduling, is_non_blocking_tool,
    live_ws_path, parse_server_message, IncomingToolCall, LiveConfig, ServerEvent, ToolCallResult,
    GEMINI_LIVE_HOST, GEMINI_LIVE_PORT,
};
use crate::live::ws::{connect_tls, WsMessage, WsTransport};
use crate::{receipt, tools, win32_native};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// Structured UI/runtime event emitted by an active native Gemini Live session.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveEvent {
    Connected { resumed: bool },
    InputTranscript(String),
    OutputTranscript(String),
    ModelText(String),
    Interrupted,
    TurnComplete,
    ToolStarted { id: String, name: String },
    ToolFinished {
        id: String,
        name: String,
        ok: bool,
        receipt: Option<Value>,
        ghost_target: Option<Value>,
    },
    ToolCancelled(Vec<String>),
    ResumptionHandle(String),
    GoAway { time_left: Option<String> },
    Disconnected { reason: String },
}

impl LiveEvent {
    /// Converts one live runtime event into the `hark:core-event` JSON payload for Orb/Main UI.
    pub fn to_orb_json(&self) -> Value {
        match self {
            Self::Connected { resumed } => json!({
                "kind": "live",
                "status": "listening",
                "pct": 100,
                "step": if *resumed { "Resumed" } else { "Live connected" },
                "detail": if *resumed { "ต่อสายเดิมแล้ว · Resumed" } else { "เชื่อมต่อเสียงแล้ว · พร้อมฟัง" },
            }),
            Self::InputTranscript(t) => json!({
                "kind": "transcript_in",
                "status": "listening",
                "pct": 65,
                "step": t,
                "detail": t,
            }),
            Self::OutputTranscript(t) | Self::ModelText(t) => json!({
                "kind": "transcript_out",
                "status": "speaking",
                "pct": 80,
                "step": t,
                "detail": t,
            }),
            Self::Interrupted => json!({
                "kind": "barge_in",
                "status": "listening",
                "pct": 40,
                "step": "Barge-in",
                "detail": "ฟังอยู่ครับ…",
            }),
            Self::TurnComplete => json!({
                "kind": "turn_complete",
                "status": "listening",
                "pct": 100,
                "step": "Ready",
                "detail": "พร้อมฟังต่อ",
            }),
            Self::ToolStarted { id, name } => json!({
                "kind": "tool_start",
                "status": "working",
                "pct": 45,
                "id": id,
                "step": name,
                "detail": format!("กำลังรัน {name}…"),
            }),
            Self::ToolFinished { id, name, ok, receipt, ghost_target } => json!({
                "kind": "tool_done",
                "status": if *ok { "done" } else { "error" },
                "pct": 100,
                "id": id,
                "step": name,
                "detail": if *ok { format!("เสร็จแล้ว · {name}") } else { format!("ผิดพลาด · {name}") },
                "receipt": receipt,
                "ghost_target": ghost_target,
            }),
            Self::ToolCancelled(ids) => json!({
                "kind": "tool_cancelled",
                "status": "idle",
                "pct": 0,
                "ids": ids,
                "step": "Cancelled",
                "detail": "ยกเลิกคำสั่งแล้ว",
            }),
            Self::ResumptionHandle(_) => json!({
                "kind": "resumption",
                "status": "listening",
                "pct": 100,
            }),
            Self::GoAway { time_left } => json!({
                "kind": "reconnecting",
                "status": "working",
                "pct": 50,
                "step": "Reconnecting",
                "detail": format!("กำลังต่อสายใหม่… {}", time_left.as_deref().unwrap_or("")),
            }),
            Self::Disconnected { reason } => json!({
                "kind": "disconnected",
                "status": "error",
                "pct": 100,
                "step": "Disconnected",
                "detail": reason,
            }),
        }
    }
}

/// Sink for speaker audio (real `AudioOutputStream` in prod, mock in unit tests).
pub trait SpeakerSink: Send + Sync {
    fn push_audio(&self, pcm16_le: Vec<u8>);
    fn clear_barge_in(&self);
}

impl SpeakerSink for AudioOutputStream {
    fn push_audio(&self, pcm16_le: Vec<u8>) {
        self.push_pcm16_le(pcm16_le);
    }

    fn clear_barge_in(&self) {
        self.clear();
    }
}

/// Runs one tool call through `hark-core`'s dispatch + receipt journal, returning `(output, ok, receipt)`.
pub fn execute_tool_with_receipt(name: &str, args: &Value) -> (Value, bool, Option<Value>) {
    match tools::dispatch(name, args) {
        Ok(mut result) => {
            let is_err = result.get("error").is_some()
                || result.get("ok").and_then(|v| v.as_bool()) == Some(false)
                || result.get("refused").and_then(|v| v.as_bool()) == Some(true);
            let rec = receipt::record(name, args, &result);
            if let Some(ref entry) = rec {
                if let Some(obj) = result.as_object_mut() {
                    obj.insert("_receipt".to_string(), entry.clone());
                }
            }
            (result, !is_err, rec)
        }
        Err(err) => (json!({"error": err}), false, None),
    }
}

/// Extracts raw image bytes and MIME type from a `look` tool output if present, for native multimodal injection.
/// Matches `tools/look.rs` (`"image"` + `"mime"`), plus legacy `"jpeg_base64"` and file `"path"`.
fn extract_look_image(name: &str, output: &Value) -> Option<(Vec<u8>, String)> {
    if name != "look" {
        return None;
    }
    let mime = output
        .get("mime")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "image/png".to_string());
    if let Some(b64) = output
        .get("image")
        .or_else(|| output.get("jpeg_base64"))
        .and_then(|v| v.as_str())
    {
        if let Ok(bytes) = bytes_from_base64(b64) {
            if !bytes.is_empty() {
                let detected = if output.get("image").is_some() {
                    mime
                } else {
                    "image/jpeg".to_string()
                };
                return Some((bytes, detected));
            }
        }
    }
    if let Some(path) = output.get("path").and_then(|v| v.as_str()) {
        let lower = path.to_lowercase();
        let file_mime = if lower.ends_with(".png") {
            Some("image/png")
        } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
            Some("image/jpeg")
        } else {
            None
        };
        if let Some(m) = file_mime {
            if let Ok(bytes) = std::fs::read(path) {
                if !bytes.is_empty() {
                    return Some((bytes, m.to_string()));
                }
            }
        }
    }
    None
}

/// Extracts screen coordinates `(x, y, label, click)` from `act` outputs for the AI Ghost Cursor overlay.
pub fn extract_ghost_target(name: &str, args: &Value, output: &Value) -> Option<Value> {
    if name != "act" {
        return None;
    }
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let is_click = matches!(action, "click" | "double_click" | "right_click" | "visual_click" | "drag");
    let label = output
        .get("label")
        .or_else(|| output.get("target"))
        .or_else(|| args.get("target"))
        .or_else(|| args.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or(action);

    if let (Some(x), Some(y)) = (
        output.get("x").and_then(|v| v.as_i64()),
        output.get("y").and_then(|v| v.as_i64()),
    ) {
        return Some(json!({ "x": x, "y": y, "label": label, "click": is_click }));
    }
    if let Some(arr) = output.get("rect").and_then(|v| v.as_array()) {
        if arr.len() == 4 {
            if let (Some(l), Some(t), Some(r), Some(b)) = (
                arr[0].as_i64(),
                arr[1].as_i64(),
                arr[2].as_i64(),
                arr[3].as_i64(),
            ) {
                return Some(json!({
                    "x": (l + r) / 2,
                    "y": (t + b) / 2,
                    "label": label,
                    "click": is_click,
                }));
            }
        }
    }
    None
}

/// Event-driven core that processes parsed `ServerEvent`s, dispatches tools, handles barge-in & cancellation.
pub struct LiveEventProcessor<S: SpeakerSink + 'static> {
    speaker: Arc<S>,
    out_tx: mpsc::Sender<String>,
    event_tx: Option<mpsc::Sender<LiveEvent>>,
    cancelled: Arc<Mutex<HashSet<String>>>,
    resume_handle: Arc<Mutex<Option<String>>>,
    collector: Arc<super::continuity::CallTranscriptCollector>,
    loop_guard: Arc<super::loop_guard::LoopGuard>,
    non_blocking_enabled: bool,
}

impl<S: SpeakerSink + 'static> LiveEventProcessor<S> {
    pub fn new(
        speaker: Arc<S>,
        out_tx: mpsc::Sender<String>,
        event_tx: Option<mpsc::Sender<LiveEvent>>,
        non_blocking_enabled: bool,
    ) -> Self {
        Self {
            speaker,
            out_tx,
            event_tx,
            cancelled: Arc::new(Mutex::new(HashSet::new())),
            resume_handle: Arc::new(Mutex::new(None)),
            collector: Arc::new(super::continuity::CallTranscriptCollector::new("native-live")),
            loop_guard: Arc::new(super::loop_guard::LoopGuard::default()),
            non_blocking_enabled,
        }
    }

    pub fn collector(&self) -> Arc<super::continuity::CallTranscriptCollector> {
        Arc::clone(&self.collector)
    }

    pub fn latest_resume_handle(&self) -> Option<String> {
        self.resume_handle.lock().ok().and_then(|g| g.clone())
    }

    fn emit(&self, ev: LiveEvent) {
        if let Some(tx) = &self.event_tx {
            let _ = tx.send(ev);
        }
    }

    /// Processes one parsed `ServerEvent`. Returns `true` if `GoAway` requested a graceful reconnect.
    pub fn handle_event(&self, event: ServerEvent) -> bool {
        match event {
            ServerEvent::SetupComplete => {
                let resumed = self.latest_resume_handle().is_some();
                self.emit(LiveEvent::Connected { resumed });
                false
            }
            ServerEvent::AudioChunk { pcm16_le, .. } => {
                self.speaker.push_audio(pcm16_le);
                false
            }
            ServerEvent::Interrupted => {
                self.speaker.clear_barge_in();
                self.loop_guard.reset_turn();
                self.emit(LiveEvent::Interrupted);
                false
            }
            ServerEvent::InputTranscript(t) => {
                self.loop_guard.reset_if_active();
                self.collector.push_user_text(&t);
                self.emit(LiveEvent::InputTranscript(t));
                false
            }
            ServerEvent::OutputTranscript(t) => {
                self.collector.push_model_text(&t);
                self.emit(LiveEvent::OutputTranscript(t));
                false
            }
            ServerEvent::ModelText(t) => {
                self.collector.push_model_text(&t);
                self.emit(LiveEvent::ModelText(t));
                false
            }
            ServerEvent::TurnComplete => {
                self.collector.complete_turn();
                self.loop_guard.reset_turn();
                self.emit(LiveEvent::TurnComplete);
                false
            }
            ServerEvent::ToolCallCancellation(ids) => {
                if let Ok(mut set) = self.cancelled.lock() {
                    for id in &ids {
                        set.insert(id.clone());
                    }
                }
                self.emit(LiveEvent::ToolCancelled(ids));
                false
            }
            ServerEvent::SessionResumptionUpdate { handle, resumable } => {
                if resumable && !handle.is_empty() {
                    if let Ok(mut slot) = self.resume_handle.lock() {
                        *slot = Some(handle.clone());
                    }
                    self.emit(LiveEvent::ResumptionHandle(handle));
                }
                false
            }
            ServerEvent::GoAway { time_left } => {
                self.emit(LiveEvent::GoAway { time_left });
                true
            }
            ServerEvent::ToolCall(calls) => {
                self.dispatch_tool_batch(calls);
                false
            }
        }
    }

    fn dispatch_tool_batch(&self, calls: Vec<IncomingToolCall>) {
        if calls.is_empty() {
            return;
        }
        for call in &calls {
            self.collector.note_tool(&call.name, &call.args);
            self.emit(LiveEvent::ToolStarted {
                id: call.id.clone(),
                name: call.name.clone(),
            });
        }

        let use_async = self.non_blocking_enabled
            && calls.iter().any(|c| is_non_blocking_tool(&c.name));
        let non_blocking_enabled = self.non_blocking_enabled;
        let out_tx = self.out_tx.clone();
        let event_tx = self.event_tx.clone();
        let cancelled = Arc::clone(&self.cancelled);
        let loop_guard = Arc::clone(&self.loop_guard);

        let run_batch = move || {
            let mut batch_aborted_reason: Option<String> = None;

            for call in calls {
                if cancelled
                    .lock()
                    .map(|s| s.contains(&call.id))
                    .unwrap_or(false)
                {
                    continue;
                }

                let call_async = non_blocking_enabled && is_non_blocking_tool(&call.name);
                let (mut output, ok, rec) = if let Some(ref reason) = batch_aborted_reason {
                    (
                        json!({
                            "skipped": true,
                            "stop_loop": true,
                            "error": format!("Skipped because an earlier stateful step in this batch failed ({reason})."),
                            "recovery_hint": "Address the failed earlier step before retrying remaining actions."
                        }),
                        false,
                        None,
                    )
                } else {
                    match loop_guard.check_before_call(&call.name, &call.args) {
                        super::loop_guard::GuardDecision::ShortCircuit { output, .. } => {
                            (output, false, None)
                        }
                        super::loop_guard::GuardDecision::Allow { remaining_budget } => {
                            let (mut out, ok, rec) = execute_tool_with_receipt(&call.name, &call.args);
                            loop_guard.record_outcome(
                                &call.name,
                                &call.args,
                                &mut out,
                                ok,
                                remaining_budget,
                            );
                            if !ok && super::loop_guard::is_stateful_tool(&call.name) {
                                let err_msg = out
                                    .get("error")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("step failed")
                                    .to_string();
                                batch_aborted_reason = Some(err_msg);
                            }
                            (out, ok, rec)
                        }
                    }
                };

                // Check cancellation again before sending toolResponse back over WebSocket.
                if cancelled
                    .lock()
                    .map(|mut s| s.remove(&call.id))
                    .unwrap_or(false)
                {
                    continue;
                }

                // If `look` captured an image, also push it into `realtimeInput` so the model sees it natively.
                if let Some((img_bytes, mime)) = extract_look_image(&call.name, &output) {
                    let img_msg = build_image_frame_message_with_mime(&img_bytes, &mime);
                    let _ = out_tx.send(img_msg.to_string());
                }

                // Remove raw base64 `image` after multimodal injection so it never bloats logs/state.
                if let Some(obj) = output.as_object_mut() {
                    if obj.contains_key("image") && call.name == "look" {
                        obj.insert("image".to_string(), json!("[sent via realtimeInput]"));
                    }
                }

                let scheduling = if call_async {
                    Some(default_scheduling(&call.name, !ok))
                } else {
                    None
                };

                let ghost_target = if ok {
                    extract_ghost_target(&call.name, &call.args, &output)
                } else {
                    None
                };
                let resp_msg = build_tool_response_message(&[ToolCallResult {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    output,
                    scheduling,
                }]);
                let _ = out_tx.send(resp_msg.to_string());

                if let Some(ref tx) = event_tx {
                    let _ = tx.send(LiveEvent::ToolFinished {
                        id: call.id,
                        name: call.name,
                        ok,
                        receipt: rec,
                        ghost_target,
                    });
                }
            }
        };

        if use_async {
            let _ = thread::Builder::new()
                .name("hark-live-tool".to_string())
                .spawn(run_batch);
        } else {
            run_batch();
        }
    }
}

/// Drives one connected `WsTransport` until closed, stopped, or `GoAway` is received.
pub fn drive_transport<S, W>(
    ws: &mut WsTransport<W>,
    cfg: &LiveConfig,
    processor: &LiveEventProcessor<S>,
    out_rx: &mpsc::Receiver<String>,
    stop: &AtomicBool,
) -> Result<bool, String>
where
    S: SpeakerSink + 'static,
    W: Read + Write,
{
    let setup = build_setup_message(cfg);
    ws.send_text(&setup.to_string())?;

    let mut setup_ready = false;
    let mut wants_reconnect = false;
    while !stop.load(Ordering::Relaxed) {
        if setup_ready {
            while let Ok(frame) = out_rx.try_recv() {
                ws.send_text(&frame)?;
            }
        } else {
            // Discard pre-setup mic chunks so Gemini receives `setup` cleanly first.
            while out_rx.try_recv().is_ok() {}
        }
        let incoming_json = match ws.recv_message()? {
            Some(WsMessage::Text(text)) => Some(text),
            // Gemini Live BidiGenerateContent sends JSON responses inside Binary UTF-8 frames!
            Some(WsMessage::Binary(bytes)) => {
                Some(String::from_utf8_lossy(&bytes).into_owned())
            }
            Some(WsMessage::WouldBlock) => None,
            Some(WsMessage::Close) | None => return Ok(false),
        };
        if let Some(text) = incoming_json {
            if let Ok(events) = parse_server_message(&text) {
                for ev in events {
                    if matches!(ev, ServerEvent::SetupComplete) {
                        setup_ready = true;
                    }
                    if processor.handle_event(ev) {
                        wants_reconnect = true;
                    }
                }
            }
            if setup_ready {
                while let Ok(frame) = out_rx.try_recv() {
                    ws.send_text(&frame)?;
                }
            }
            if wants_reconnect {
                let _ = ws.send_close();
                return Ok(true);
            }
        }
    }
    let _ = ws.send_close();
    Ok(false)
}

/// Handle to a running background native Gemini Live session.
pub struct LiveSessionHandle {
    stop: Arc<AtomicBool>,
    model: String,
    voice: String,
    resume_handle: Arc<Mutex<Option<String>>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl LiveSessionHandle {
    pub fn is_running(&self) -> bool {
        !self.stop.load(Ordering::Relaxed)
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn voice(&self) -> &str {
        &self.voice
    }

    pub fn has_resume_handle(&self) -> bool {
        self.resume_handle
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

impl Drop for LiveSessionHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts a full native Gemini Live voice session with a single API key.
pub fn start_live_session(
    api_key: String,
    cfg: LiveConfig,
    event_tx: Option<mpsc::Sender<LiveEvent>>,
) -> Result<LiveSessionHandle, String> {
    let keys = if api_key.trim().is_empty() {
        Vec::new()
    } else {
        vec![api_key]
    };
    start_live_session_with_keys(keys, cfg, event_tx)
}

/// Starts a full native Gemini Live voice session with automatic key-pool rotation on connect/upgrade failure.
pub fn start_live_session_with_keys(
    api_keys: Vec<String>,
    mut cfg: LiveConfig,
    event_tx: Option<mpsc::Sender<LiveEvent>>,
) -> Result<LiveSessionHandle, String> {
    let api_keys: Vec<String> = api_keys
        .into_iter()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .collect();
    if api_keys.is_empty() {
        return Err("GEMINI_API_KEY is required to start a live session.".to_string());
    }
    let speaker = Arc::new(AudioOutputStream::open(GEMINI_OUTPUT_RATE)?);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    let model = cfg.model.clone();
    let voice = cfg.voice.clone();

    if cfg.active_window.is_none() {
        if let Ok(win) = win32_native::active_window() {
            if !win.title.is_empty() && !win.title.to_lowercase().contains("harkos") {
                cfg.active_window = Some(win.title);
            }
        }
    }

    // Inject compact Call Continuity from the last 3 calls into system_instruction.
    let continuity_ctx = super::continuity::build_default_call_context(3, "native-live");
    if !continuity_ctx.is_empty() {
        if cfg.system_instruction.trim().is_empty() {
            cfg.system_instruction = continuity_ctx;
        } else {
            cfg.system_instruction = format!("{}\n\n{}", cfg.system_instruction.trim(), continuity_ctx);
        }
    }

    let (out_tx, out_rx) = mpsc::channel::<String>();
    let (mic_tx, mic_rx) = mpsc::channel::<Vec<u8>>();
    let _mic = AudioInputStream::start(GEMINI_INPUT_RATE, DEFAULT_CHUNK_MS, mic_tx)?;

    let processor = LiveEventProcessor::new(
        Arc::clone(&speaker),
        out_tx.clone(),
        event_tx.clone(),
        cfg.enable_non_blocking,
    );
    let resume_slot = Arc::clone(&processor.resume_handle);
    let collector_mic = processor.collector();
    let collector_ws = processor.collector();
    if let Some(ref w) = cfg.active_window {
        collector_mic.note_window(w);
    }

    // Forward mic chunks + periodic ambient active-window changes into `out_tx`.
    let stop_mic = Arc::clone(&stop);
    let out_tx_mic = out_tx.clone();
    let initial_win = cfg.active_window.clone().unwrap_or_default();
    let _ = thread::Builder::new()
        .name("hark-live-mic-pump".to_string())
        .spawn(move || {
            let _keep_mic_alive = _mic;
            let mut last_win = initial_win;
            let mut last_win_check = Instant::now();
            while !stop_mic.load(Ordering::Relaxed) {
                match mic_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(pcm) => {
                        let msg = build_audio_chunk_message(&pcm, GEMINI_INPUT_RATE);
                        if out_tx_mic.send(msg.to_string()).is_err() {
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if last_win_check.elapsed() >= Duration::from_millis(1500) {
                    last_win_check = Instant::now();
                    if let Ok(win) = win32_native::active_window() {
                        if !win.title.is_empty()
                            && !win.title.to_lowercase().contains("harkos")
                            && win.title != last_win
                        {
                            last_win = win.title.clone();
                            collector_mic.note_window(&last_win);
                            let ctx = build_ambient_context_message(&last_win);
                            let _ = out_tx_mic.send(ctx.to_string());
                        }
                    }
                }
            }
        });

    let worker = thread::Builder::new()
        .name("hark-live-ws".to_string())
        .spawn(move || {
            let mut key_idx: usize = 0;
            let mut consecutive_failures: usize = 0;
            while !stop_c.load(Ordering::Relaxed) {
                if let Some(h) = processor.latest_resume_handle() {
                    cfg.resume_handle = Some(h);
                }
                let path = live_ws_path(&api_keys[key_idx]);
                let mut ws = match connect_tls(
                    GEMINI_LIVE_HOST,
                    GEMINI_LIVE_PORT,
                    &path,
                    &[],
                    Duration::from_secs(15),
                ) {
                    Ok(c) => {
                        consecutive_failures = 0;
                        c
                    }
                    Err(err) => {
                        consecutive_failures += 1;
                        if consecutive_failures < api_keys.len() && !stop_c.load(Ordering::Relaxed) {
                            key_idx = (key_idx + 1) % api_keys.len();
                            continue;
                        }
                        if let Some(tx) = &event_tx {
                            let _ = tx.send(LiveEvent::Disconnected { reason: err });
                        }
                        break;
                    }
                };
                match drive_transport(&mut ws, &cfg, &processor, &out_rx, &stop_c) {
                    Ok(true) => continue, // GoAway -> auto-reconnect with resume_handle
                    Ok(false) => {
                        if !stop_c.load(Ordering::Relaxed) {
                            if let Some(tx) = &event_tx {
                                let _ = tx.send(LiveEvent::Disconnected {
                                    reason: "เซิร์ฟเวอร์ Gemini Live ปิดการเชื่อมต่อ".to_string(),
                                });
                            }
                        }
                        break;
                    }
                    Err(err) => {
                        consecutive_failures += 1;
                        if consecutive_failures < api_keys.len() && !stop_c.load(Ordering::Relaxed) {
                            key_idx = (key_idx + 1) % api_keys.len();
                            continue;
                        }
                        if let Some(tx) = &event_tx {
                            let _ = tx.send(LiveEvent::Disconnected { reason: err });
                        }
                        break;
                    }
                }
            }
            let _ = collector_ws.finish_and_record();
            stop_c.store(true, Ordering::Relaxed);
        })
        .map_err(|e| format!("spawn live-ws thread: {e}"))?;

    Ok(LiveSessionHandle {
        stop,
        model,
        voice,
        resume_handle: resume_slot,
        worker: Some(worker),
    })
}

/// Process-wide manager holding at most one active native Gemini Live voice session.
pub struct LiveSessionManager {
    active: Mutex<Option<LiveSessionHandle>>,
}

impl LiveSessionManager {
    fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }

    pub fn status(&self) -> Value {
        let guard = self.active.lock().ok();
        let active_ref = guard.as_ref().and_then(|g| g.as_ref());
        match active_ref {
            Some(h) if h.is_running() => json!({
                "active": true,
                "model": h.model(),
                "voice": h.voice(),
                "resume_handle_present": h.has_resume_handle(),
                "input_rate": GEMINI_INPUT_RATE,
                "output_rate": GEMINI_OUTPUT_RATE,
            }),
            _ => json!({
                "active": false,
                "input_rate": GEMINI_INPUT_RATE,
                "output_rate": GEMINI_OUTPUT_RATE,
            }),
        }
    }

    pub fn start(&self, api_key: String, cfg: LiveConfig) -> Result<Value, String> {
        self.start_with_events(api_key, cfg, None)
    }

    pub fn start_with_events(
        &self,
        api_key: String,
        cfg: LiveConfig,
        event_tx: Option<mpsc::Sender<LiveEvent>>,
    ) -> Result<Value, String> {
        let keys = if api_key.trim().is_empty() {
            Vec::new()
        } else {
            vec![api_key]
        };
        self.start_with_keys_and_events(keys, cfg, event_tx)
    }

    pub fn start_with_keys_and_events(
        &self,
        api_keys: Vec<String>,
        cfg: LiveConfig,
        event_tx: Option<mpsc::Sender<LiveEvent>>,
    ) -> Result<Value, String> {
        let mut guard = self
            .active
            .lock()
            .map_err(|_| "live session manager lock poisoned".to_string())?;
        if let Some(mut old) = guard.take() {
            old.stop();
        }
        let handle = start_live_session_with_keys(api_keys, cfg, event_tx)?;
        let out = json!({
            "started": true,
            "model": handle.model(),
            "voice": handle.voice(),
        });
        *guard = Some(handle);
        Ok(out)
    }

    pub fn stop(&self) -> Value {
        if let Ok(mut guard) = self.active.lock() {
            if let Some(mut h) = guard.take() {
                h.stop();
                return json!({"stopped": true});
            }
        }
        json!({"stopped": false})
    }
}

/// Returns the process-wide `LiveSessionManager` used by `pipe.rs` and Tauri in-process calls.
pub fn global_manager() -> &'static LiveSessionManager {
    static MGR: OnceLock<LiveSessionManager> = OnceLock::new();
    MGR.get_or_init(LiveSessionManager::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::base64_from_bytes;
    use std::io::Cursor;

    struct MockSpeaker {
        chunks: Mutex<Vec<Vec<u8>>>,
        clears: Mutex<usize>,
    }

    impl MockSpeaker {
        fn new() -> Self {
            Self {
                chunks: Mutex::new(Vec::new()),
                clears: Mutex::new(0),
            }
        }
    }

    impl SpeakerSink for MockSpeaker {
        fn push_audio(&self, pcm16_le: Vec<u8>) {
            self.chunks.lock().unwrap().push(pcm16_le);
        }
        fn clear_barge_in(&self) {
            *self.clears.lock().unwrap() += 1;
        }
    }

    struct DuplexMem {
        rx: Cursor<Vec<u8>>,
        tx: Vec<u8>,
    }

    impl Read for DuplexMem {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.rx.read(buf)
        }
    }

    impl Write for DuplexMem {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.tx.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn server_text_frame(text: &str) -> Vec<u8> {
        let payload = text.as_bytes();
        let mut f = vec![0x81];
        if payload.len() < 126 {
            f.push(payload.len() as u8);
        } else {
            f.push(126);
            f.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        f.extend_from_slice(payload);
        f
    }

    #[test]
    fn session_processor_handles_barge_in_blocking_tool_and_cancellation() {
        let speaker = Arc::new(MockSpeaker::new());
        let (out_tx, out_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, Some(ev_tx), true);

        // 1. Audio arrives -> speaker plays; Interrupted -> speaker clears immediately.
        proc.handle_event(ServerEvent::AudioChunk {
            pcm16_le: vec![10, 20, 30, 40],
            mime_type: "audio/pcm;rate=24000".to_string(),
        });
        assert_eq!(speaker.chunks.lock().unwrap().len(), 1);
        proc.handle_event(ServerEvent::Interrupted);
        assert_eq!(*speaker.clears.lock().unwrap(), 1);

        // 2. Fast blocking tool (`screen` action=time) executes inline and sends toolResponse.
        proc.handle_event(ServerEvent::ToolCall(vec![IncomingToolCall {
            id: "call-time-1".to_string(),
            name: "screen".to_string(),
            args: json!({"action": "time"}),
        }]));
        let sent = out_rx.try_recv().expect("toolResponse frame");
        let parsed: Value = serde_json::from_str(&sent).expect("valid json");
        assert_eq!(parsed["toolResponse"]["functionResponses"][0]["id"], "call-time-1");
        assert_eq!(
            parsed["toolResponse"]["functionResponses"][0]["response"]["status"],
            "ok"
        );

        // 3. Cancelled tool id is dropped before execution.
        proc.handle_event(ServerEvent::ToolCallCancellation(vec![
            "call-cancelled".to_string(),
        ]));
        proc.handle_event(ServerEvent::ToolCall(vec![IncomingToolCall {
            id: "call-cancelled".to_string(),
            name: "screen".to_string(),
            args: json!({"action": "time"}),
        }]));
        assert!(out_rx.try_recv().is_err(), "cancelled call must not emit toolResponse");

        // 4. Resumption handle + GoAway triggers reconnect signal (`true`).
        proc.handle_event(ServerEvent::SessionResumptionUpdate {
            handle: "resume-xyz".to_string(),
            resumable: true,
        });
        assert_eq!(proc.latest_resume_handle().as_deref(), Some("resume-xyz"));
        assert!(proc.handle_event(ServerEvent::GoAway {
            time_left: Some("10s".to_string()),
        }));

        let events: Vec<LiveEvent> = ev_rx.try_iter().collect();
        assert!(events.contains(&LiveEvent::Interrupted));
        assert!(events.contains(&LiveEvent::ResumptionHandle("resume-xyz".to_string())));
    }

    #[test]
    fn drive_transport_sends_setup_plays_audio_and_requests_reconnect_on_go_away() {
        let audio_b64 = base64_from_bytes(&[1, 0, 2, 0]);
        let mut wire = Vec::new();
        wire.extend(server_text_frame(&json!({"setupComplete": {}}).to_string()));
        wire.extend(server_text_frame(
            &json!({
                "serverContent": {
                    "modelTurn": {
                        "parts": [{"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": audio_b64}}]
                    }
                }
            })
            .to_string(),
        ));
        wire.extend(server_text_frame(
            &json!({"goAway": {"timeLeft": "5s"}}).to_string(),
        ));

        let mut ws = WsTransport::new(DuplexMem {
            rx: Cursor::new(wire),
            tx: Vec::new(),
        });
        let speaker = Arc::new(MockSpeaker::new());
        let (out_tx, out_rx) = mpsc::channel();
        let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, None, true);
        let stop = AtomicBool::new(false);

        let reconnect =
            drive_transport(&mut ws, &LiveConfig::default(), &proc, &out_rx, &stop).expect("drive");
        assert!(reconnect, "GoAway must request graceful reconnect");
        assert_eq!(speaker.chunks.lock().unwrap().as_slice(), &[vec![1, 0, 2, 0]]);
    }

    fn server_binary_frame(payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![0x82];
        if payload.len() < 126 {
            frame.push(payload.len() as u8);
        } else {
            frame.push(126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    #[test]
    fn drive_transport_decodes_binary_json_setup_and_audio_frames() {
        let audio_b64 = base64_from_bytes(&[9, 0, 8, 0]);
        let mut wire = Vec::new();
        wire.extend(server_binary_frame(json!({"setupComplete": {}}).to_string().as_bytes()));
        wire.extend(server_binary_frame(
            json!({
                "serverContent": {
                    "outputTranscription": { "text": "สวัสดีครับ" },
                    "modelTurn": {
                        "parts": [{"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": audio_b64}}]
                    }
                }
            })
            .to_string()
            .as_bytes(),
        ));
        wire.extend(server_binary_frame(
            json!({"goAway": {"timeLeft": "3s"}}).to_string().as_bytes(),
        ));

        let mut ws = WsTransport::new(DuplexMem {
            rx: Cursor::new(wire),
            tx: Vec::new(),
        });
        let speaker = Arc::new(MockSpeaker::new());
        let (out_tx, out_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, Some(ev_tx), true);
        let stop = AtomicBool::new(false);

        let reconnect =
            drive_transport(&mut ws, &LiveConfig::default(), &proc, &out_rx, &stop).expect("drive");
        assert!(reconnect, "Binary GoAway frame must request reconnect");
        assert_eq!(speaker.chunks.lock().unwrap().as_slice(), &[vec![9, 0, 8, 0]]);
        let events: Vec<LiveEvent> = ev_rx.try_iter().collect();
        assert!(events.contains(&LiveEvent::Connected { resumed: false }));
        assert!(events.contains(&LiveEvent::OutputTranscript("สวัสดีครับ".to_string())));
    }

    #[test]
    fn session_processor_dedups_repeated_call_and_aborts_dependent_batch_on_stateful_error() {
        let speaker = Arc::new(MockSpeaker::new());
        let (out_tx, out_rx) = mpsc::channel();
        let proc = LiveEventProcessor::new(Arc::clone(&speaker), out_tx, None, false);

        // 1. Exact duplicate call in the same turn is short-circuited by LoopGuard.
        proc.handle_event(ServerEvent::ToolCall(vec![IncomingToolCall {
            id: "dup-1".to_string(),
            name: "screen".to_string(),
            args: json!({"action": "time"}),
        }]));
        let first: Value = serde_json::from_str(&out_rx.try_recv().unwrap()).unwrap();
        assert_eq!(first["toolResponse"]["functionResponses"][0]["response"]["status"], "ok");

        proc.handle_event(ServerEvent::ToolCall(vec![IncomingToolCall {
            id: "dup-2".to_string(),
            name: "screen".to_string(),
            args: json!({"action": "time"}),
        }]));
        let second: Value = serde_json::from_str(&out_rx.try_recv().unwrap()).unwrap();
        assert_eq!(
            second["toolResponse"]["functionResponses"][0]["response"]["duplicate_call"],
            true
        );
        assert_eq!(
            second["toolResponse"]["functionResponses"][0]["response"]["stop_loop"],
            true
        );

        // 2. TurnComplete resets LoopGuard; a failing stateful batch aborts step 2 cleanly.
        proc.handle_event(ServerEvent::TurnComplete);
        proc.handle_event(ServerEvent::ToolCall(vec![
            IncomingToolCall {
                id: "batch-1".to_string(),
                name: "act".to_string(),
                args: json!({"action": "type"}), // invalid_arg: missing text
            },
            IncomingToolCall {
                id: "batch-2".to_string(),
                name: "act".to_string(),
                args: json!({"action": "hotkey", "keys": "ctrl+s"}),
            },
        ]));
        let r1: Value = serde_json::from_str(&out_rx.try_recv().unwrap()).unwrap();
        let r2: Value = serde_json::from_str(&out_rx.try_recv().unwrap()).unwrap();
        assert_eq!(r1["toolResponse"]["functionResponses"][0]["id"], "batch-1");
        assert!(r1["toolResponse"]["functionResponses"][0]["response"]["recovery_hint"].is_string());
        assert_eq!(r2["toolResponse"]["functionResponses"][0]["id"], "batch-2");
        assert_eq!(r2["toolResponse"]["functionResponses"][0]["response"]["skipped"], true);
    }
}
