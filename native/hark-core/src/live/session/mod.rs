//! Native Gemini Live session runner: streaming mic/speaker, barge-in, async tools, and auto-resume.

use crate::audio::bytes_from_base64;
use crate::audio_io::{
    AudioInputStream, AudioOutputStream, DEFAULT_CHUNK_MS, GEMINI_INPUT_RATE, GEMINI_OUTPUT_RATE,
};
use crate::live::protocol::{
    build_ambient_context_message, build_audio_chunk_message, build_image_frame_message_with_mime,
    build_setup_message, build_silent_context_message, build_tool_response_message,
    default_scheduling, is_non_blocking_tool, live_ws_path, parse_server_message, IncomingToolCall,
    LiveConfig, ServerEvent, ToolCallResult, GEMINI_LIVE_HOST, GEMINI_LIVE_PORT,
};
use crate::live::ws::{connect_tls, WsMessage, WsTransport};
use crate::{receipt, tools, win32_native};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

mod manager;
#[cfg(test)]
mod tests;

pub use manager::{
    clear_persisted_resume_handle, global_manager, start_live_session,
    start_live_session_with_keys, LiveSessionHandle, LiveSessionManager,
};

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

/// Attaches a short, actionable `recovery_hint` to failed tool outputs so the model can
/// self-correct in one turn without guessing or retrying blocked actions.
pub(crate) fn attach_recovery_hint(name: &str, args: &Value, output: &mut Value) {
    let Some(obj) = output.as_object_mut() else {
        return;
    };
    if obj.contains_key("recovery_hint") || obj.contains_key("hint") {
        return;
    }
    let refused = obj.get("refused").and_then(|v| v.as_bool()) == Some(true);
    let err_lower = obj
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();

    let hint: Option<&'static str> = if refused
        || err_lower.contains("secret")
        || err_lower.contains("credential")
        || err_lower.contains("catastrophic")
        || err_lower.contains("blocked by")
        || err_lower.contains("not allowed")
    {
        Some("Do not retry or work around this refusal. Explain briefly to the user that it is blocked by safety policy.")
    } else if name == "browser" {
        if err_lower.contains("not supported in native")
            || err_lower.contains("not focused")
            || err_lower.contains("no open browser window")
        {
            Some("Restore or focus the browser window, or use act(click/type/scroll/hotkey/open) directly on the visible window.")
        } else if err_lower.contains("ref") || err_lower.contains("snapshot") || err_lower.contains("stale") {
            Some("Call browser(action='snapshot') to refresh interactive refs, then retry with the updated ref.")
        } else if err_lower.contains("tab") {
            Some("Call browser(action='tabs') to inspect open tab indices/titles, then retry.")
        } else {
            None
        }
    } else if name == "files"
        && (err_lower.contains("not found")
            || err_lower.contains("no such file")
            || err_lower.contains("cannot find")
            || err_lower.contains("does not exist"))
    {
        Some("Call files(action='find', query='<filename>') to locate the exact path before reading or editing.")
    } else if name == "act" {
        if action == "focus" || action == "window" || err_lower.contains("window") {
            Some("Call screen(action='list_windows') to see exact open window titles, or act(action='open') if the app is not running.")
        } else if action == "open" || err_lower.contains("app") || err_lower.contains("shortcut") {
            Some("Call act(action='apps', query='<name>') to find installed app names.")
        } else if matches!(action.as_str(), "click" | "right_click" | "double_click") {
            Some("Retry act(action='click') with a clearer visible label, or call screen(action='ui') to inspect UI elements.")
        } else {
            None
        }
    } else if name == "read_aloud"
        && (err_lower.contains("not found") || err_lower.contains("file") || err_lower.contains("source"))
    {
        Some("Pass an exact filename/path from files(action='find'), a URL, or 'clipboard' to read_aloud(action='start').")
    } else if name == "shell" {
        if err_lower.contains("timeout") || err_lower.contains("timed out") {
            Some("Command timed out. Narrow the command or increase timeout (max 120) if safe.")
        } else if err_lower.contains("cwd") || err_lower.contains("directory") {
            Some("Verify the working directory path exists before re-running shell.")
        } else {
            None
        }
    } else if err_lower.contains("must be")
        || err_lower.contains("required")
        || err_lower.contains("missing")
        || err_lower.contains("unknown action")
    {
        Some("Check the valid action enum and required parameters in the tool schema, then retry once with corrected arguments.")
    } else {
        None
    };

    if let Some(h) = hint {
        obj.insert("recovery_hint".to_string(), json!(h));
    }
}

/// Runs one tool call through `hark-core`'s dispatch + receipt journal, returning `(output, ok, receipt)`.
pub fn execute_tool_with_receipt(name: &str, args: &Value) -> (Value, bool, Option<Value>) {
    crate::metrics::begin_clock_scope();
    let started = std::time::Instant::now();
    let (mut output, ok, rec) = match tools::dispatch(name, args) {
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
    };
    if !ok {
        attach_recovery_hint(name, args, &mut output);
    }
    crate::metrics::record(
        name,
        args,
        "live",
        started.elapsed().as_millis() as u64,
        ok,
        &output,
    );
    (output, ok, rec)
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

/// Extracts screen coordinates `(x, y, label, click, shape, rect, duration_ms)` from `act` / `browser` outputs for the AI Ghost Cursor & Guide overlay.
pub fn extract_ghost_target(name: &str, args: &Value, output: &Value) -> Option<Value> {
    if !matches!(name, "act" | "browser") {
        return None;
    }
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let is_click = matches!(action, "click" | "double_click" | "right_click" | "drag");
    let label = output
        .get("note")
        .or_else(|| output.get("label"))
        .or_else(|| output.get("target"))
        .or_else(|| args.get("target"))
        .or_else(|| args.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or(action);
    let shape = output
        .get("shape")
        .and_then(|v| v.as_str())
        .unwrap_or(if is_click { "point" } else { "highlight" });
    let duration_ms = output.get("duration_ms").and_then(|v| v.as_i64());

    let mut payload = if let (Some(x), Some(y)) = (
        output.get("x").and_then(|v| v.as_i64()),
        output.get("y").and_then(|v| v.as_i64()),
    ) {
        json!({ "x": x, "y": y, "label": label, "click": is_click, "shape": shape })
    } else if let Some(rect_obj) = output.get("rect").and_then(|v| v.as_object()) {
        if let (Some(cx), Some(cy)) = (
            rect_obj.get("cx").and_then(|v| v.as_i64()),
            rect_obj.get("cy").and_then(|v| v.as_i64()),
        ) {
            json!({ "x": cx, "y": cy, "label": label, "click": is_click, "shape": shape })
        } else {
            return None;
        }
    } else if let Some(arr) = output.get("rect").and_then(|v| v.as_array()) {
        if arr.len() == 4 {
            if let (Some(l), Some(t), Some(r), Some(b)) = (
                arr[0].as_i64(),
                arr[1].as_i64(),
                arr[2].as_i64(),
                arr[3].as_i64(),
            ) {
                json!({
                    "x": (l + r) / 2,
                    "y": (t + b) / 2,
                    "label": label,
                    "click": is_click,
                    "shape": shape,
                    "rect": { "left": l, "top": t, "width": (r - l).max(1), "height": (b - t).max(1) },
                })
            } else {
                return None;
            }
        } else {
            return None;
        }
    } else {
        return None;
    };

    if let Some(obj) = payload.as_object_mut() {
        if !obj.contains_key("rect") {
            if let Some(rect_obj) = output.get("rect").and_then(|v| v.as_object()) {
                if let (Some(l), Some(t), Some(w), Some(h)) = (
                    rect_obj.get("left").and_then(|v| v.as_i64()),
                    rect_obj.get("top").and_then(|v| v.as_i64()),
                    rect_obj.get("width").and_then(|v| v.as_i64()),
                    rect_obj.get("height").and_then(|v| v.as_i64()),
                ) {
                    obj.insert(
                        "rect".to_string(),
                        json!({ "left": l, "top": t, "width": w.max(1), "height": h.max(1) }),
                    );
                }
            }
        }
        if let Some(dur) = duration_ms {
            obj.insert("duration_ms".to_string(), json!(dur));
        }
    }
    Some(payload)
}

/// Synthesizes a soft 40ms PCM16 mono earcon (24 kHz) played when a blocking tool starts.
pub(crate) fn synth_tool_earcon_pcm16() -> Vec<u8> {
    let samples = (GEMINI_OUTPUT_RATE as usize * 40) / 1000;
    let mut out = Vec::with_capacity(samples * 2);
    let freq_hz = 880.0_f32;
    let peak = 2_600.0_f32;
    let attack = (GEMINI_OUTPUT_RATE as usize * 5) / 1000;
    for i in 0..samples {
        let t = i as f32 / GEMINI_OUTPUT_RATE as f32;
        let env = if i < attack {
            i as f32 / attack.max(1) as f32
        } else {
            let decay_t = (i - attack) as f32 / (samples - attack).max(1) as f32;
            (1.0 - decay_t).powi(2)
        };
        let s = (2.0 * std::f32::consts::PI * freq_hz * t).sin() * peak * env;
        out.extend_from_slice(&(s.clamp(i16::MIN as f32, i16::MAX as f32) as i16).to_le_bytes());
    }
    out
}

/// Returns true for tiny leading all-zero PCM glitch frames (<=4 bytes) that cause clicks/TTFA skew.
pub(super) fn is_zero_pcm_glitch(pcm: &[u8]) -> bool {
    pcm.len() <= 4 && pcm.iter().all(|&b| b == 0)
}

/// RAII guard tracking active tool batches so mid-turn `TurnComplete` never resets `LoopGuard`.
struct InFlightToolGuard(Arc<AtomicUsize>);

impl InFlightToolGuard {
    fn enter(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(counter)
    }
}

impl Drop for InFlightToolGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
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
    in_flight_tools: Arc<AtomicUsize>,
    screen_frame_slot: Arc<crate::screen_watch::LatestFrameSlot>,
    screen_activity: Arc<crate::screen_watch::ScreenActivityTracker>,
    screen_telemetry: Arc<crate::screen_watch::ScreenStreamTelemetry>,
    quick_cmd_buf: Mutex<String>,
    last_quick_cmd: Mutex<Option<(String, Instant)>>,
    last_user_intent: Mutex<String>,
    sync_tool_tx: mpsc::Sender<Box<dyn FnOnce() + Send>>,
    non_blocking_enabled: bool,
}

impl<S: SpeakerSink + 'static> LiveEventProcessor<S> {
    /// Creates a live event processor with a dedicated FIFO worker for blocking tool batches.
    pub fn new(
        speaker: Arc<S>,
        out_tx: mpsc::Sender<String>,
        event_tx: Option<mpsc::Sender<LiveEvent>>,
        non_blocking_enabled: bool,
    ) -> Self {
        let (sync_tool_tx, sync_tool_rx) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let _ = thread::Builder::new()
            .name("hark-live-tool-sync".to_string())
            .spawn(move || {
                while let Ok(job) = sync_tool_rx.recv() {
                    job();
                }
            });
        Self {
            speaker,
            out_tx,
            event_tx,
            cancelled: Arc::new(Mutex::new(HashSet::new())),
            resume_handle: Arc::new(Mutex::new(None)),
            collector: Arc::new(super::continuity::CallTranscriptCollector::new("native-live")),
            loop_guard: Arc::new(super::loop_guard::LoopGuard::default()),
            in_flight_tools: Arc::new(AtomicUsize::new(0)),
            screen_frame_slot: Arc::new(crate::screen_watch::LatestFrameSlot::new()),
            screen_activity: Arc::new(crate::screen_watch::ScreenActivityTracker::new()),
            screen_telemetry: Arc::new(crate::screen_watch::ScreenStreamTelemetry::default()),
            quick_cmd_buf: Mutex::new(String::new()),
            last_quick_cmd: Mutex::new(None),
            last_user_intent: Mutex::new(String::new()),
            sync_tool_tx,
            non_blocking_enabled,
        }
    }

    pub fn collector(&self) -> Arc<super::continuity::CallTranscriptCollector> {
        Arc::clone(&self.collector)
    }

    /// Returns the shared single-slot buffer holding the newest passive screen frame.
    pub fn screen_frame_slot(&self) -> Arc<crate::screen_watch::LatestFrameSlot> {
        Arc::clone(&self.screen_frame_slot)
    }

    /// Returns the lock-free tracker recording recent user speech and UI tool activity.
    pub fn screen_activity(&self) -> Arc<crate::screen_watch::ScreenActivityTracker> {
        Arc::clone(&self.screen_activity)
    }

    /// Returns the shared telemetry counters for passive screen frame streaming.
    pub fn screen_telemetry(&self) -> Arc<crate::screen_watch::ScreenStreamTelemetry> {
        Arc::clone(&self.screen_telemetry)
    }

    pub fn latest_resume_handle(&self) -> Option<String> {
        self.resume_handle.lock().ok().and_then(|g| g.clone())
    }

    pub fn clear_resume_handle(&self) {
        if let Ok(mut slot) = self.resume_handle.lock() {
            *slot = None;
        }
    }

    fn emit(&self, ev: LiveEvent) {
        if let Some(tx) = &self.event_tx {
            let _ = tx.send(ev);
        }
    }

    fn clear_quick_cmd_buf(&self) {
        if let Ok(mut buf) = self.quick_cmd_buf.lock() {
            buf.clear();
        }
    }

    /// Rejects ambiguous single-word English tokens (e.g. "dark", "left", "play") that misfire mid-sentence.
    pub(super) fn is_safe_voice_quick_command(candidate: &str) -> bool {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return false;
        }
        // Non-ASCII (Thai) phrases or multi-word commands are safe; single ASCII words are allowlisted.
        if !trimmed.is_ascii() || trimmed.contains(' ') {
            return true;
        }
        matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "mute" | "unmute" | "dnd" | "screenshot" | "battery" | "brief"
        )
    }

    /// Zero-token fast path: executes unambiguous desktop/media commands immediately from `InputTranscript`.
    fn try_intercept_quick_command(&self, chunk: &str) {
        let candidate = {
            let Ok(mut buf) = self.quick_cmd_buf.lock() else {
                return;
            };
            if !buf.is_empty() && !buf.ends_with(' ') && !chunk.starts_with(' ') {
                let last_ascii = buf.chars().last().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false);
                let next_ascii = chunk.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false);
                if last_ascii && next_ascii {
                    buf.push(' ');
                }
            }
            buf.push_str(chunk);
            let trimmed = buf.trim().to_string();
            if trimmed.chars().count() > 220 {
                buf.clear();
                return;
            }
            trimmed
        };
        if !Self::is_safe_voice_quick_command(&candidate) {
            return;
        }
        let has_quick = crate::tools::quick_command::parse_quick_command(&candidate).is_some();
        let active_title = win32_native::active_window().map(|w| w.title).unwrap_or_default();
        let recipe = if has_quick {
            None
        } else {
            crate::tools::recipes::lookup(&active_title, &candidate)
        };
        if !has_quick && recipe.is_none() {
            return;
        }
        // 2.5s dedup guard so streaming transcript updates never double-execute.
        if let Ok(mut last) = self.last_quick_cmd.lock() {
            if let Some((prev, at)) = last.as_ref() {
                if prev.eq_ignore_ascii_case(&candidate) && at.elapsed() < Duration::from_millis(2500) {
                    return;
                }
            }
            *last = Some((candidate.clone(), Instant::now()));
        }
        self.clear_quick_cmd_buf();

        let out_tx = self.out_tx.clone();
        let event_tx = self.event_tx.clone();
        let screen_activity = Arc::clone(&self.screen_activity);
        let cmd_text = candidate.clone();
        let _ = thread::Builder::new()
            .name("hark-quick-cmd".to_string())
            .spawn(move || {
                let (label, tool_name, res) = if let Some(r) = recipe {
                    let (out, call_ok, rec) = execute_tool_with_receipt(&r.tool, &r.args);
                    let verified_ok =
                        call_ok && out.get("verified").and_then(Value::as_bool) != Some(false);
                    crate::tools::recipes::record_outcome(&r.app, &r.intent, verified_ok);
                    let mut wrapped = out;
                    if let Some(ref entry) = rec {
                        if let Some(obj) = wrapped.as_object_mut() {
                            obj.entry("_receipt".to_string()).or_insert_with(|| entry.clone());
                        }
                    }
                    ("Recipe replayed locally", r.tool, Some(wrapped))
                } else {
                    (
                        "Quick command already executed locally (<1ms)",
                        "act".to_string(),
                        crate::tools::quick_command::try_execute_quick_command(&cmd_text),
                    )
                };
                if let Some(res) = res {
                    screen_activity.note_tool_activity();
                    let ok = res.get("error").is_none()
                        && res.pointer("/result/error").is_none()
                        && res.pointer("/result/ok").and_then(|v| v.as_bool()) != Some(false)
                        && res.get("verified").and_then(|v| v.as_bool()) != Some(false);
                    let notice = build_silent_context_message(&format!(
                        "[{label}: '{cmd_text}' -> ok={ok}; do not call tools again for this command.]"
                    ));
                    let _ = out_tx.send(notice.to_string());
                    if let Some(tx) = event_tx {
                        let _ = tx.send(LiveEvent::ToolFinished {
                            id: "quick-local".to_string(),
                            name: tool_name,
                            ok,
                            receipt: res
                                .get("_receipt")
                                .or_else(|| res.pointer("/result/_receipt"))
                                .cloned(),
                            ghost_target: None,
                        });
                    }
                }
            });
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
                if !is_zero_pcm_glitch(&pcm16_le) {
                    self.speaker.push_audio(pcm16_le);
                }
                false
            }
            ServerEvent::Interrupted => {
                self.speaker.clear_barge_in();
                self.loop_guard.reset_turn();
                self.clear_quick_cmd_buf();
                if let Ok(mut intent) = self.last_user_intent.lock() {
                    intent.clear();
                }
                self.emit(LiveEvent::Interrupted);
                false
            }
            ServerEvent::InputTranscript(t) => {
                if self.in_flight_tools.load(Ordering::Acquire) == 0 {
                    crate::human_interrupt::clear();
                    self.loop_guard.reset_if_active();
                }
                self.screen_activity.note_user_activity();
                self.collector.push_user_text(&t);
                if let Ok(mut intent) = self.last_user_intent.lock() {
                    if !intent.is_empty() && !intent.ends_with(' ') && !t.starts_with(' ') {
                        intent.push(' ');
                    }
                    intent.push_str(t.trim());
                }
                self.try_intercept_quick_command(&t);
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
                let idle = self.in_flight_tools.load(Ordering::Acquire) == 0;
                self.collector.complete_turn();
                self.clear_quick_cmd_buf();
                // Intermediate TurnComplete while tools are still running must not wipe loop budgets or pending cancels.
                if idle {
                    crate::human_interrupt::clear();
                    self.loop_guard.reset_turn();
                    if let Ok(mut intent) = self.last_user_intent.lock() {
                        intent.clear();
                    }
                    if let Ok(mut set) = self.cancelled.lock() {
                        set.clear();
                    }
                }
                self.emit(LiveEvent::TurnComplete);
                false
            }
            ServerEvent::ToolCallCancellation(ids) => {
                if let Ok(mut set) = self.cancelled.lock() {
                    if set.len() >= 128 {
                        set.clear();
                    }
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
                    manager::save_persisted_resume_handle(&handle);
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
        let play_earcon = !use_async
            && calls
                .iter()
                .any(|c| matches!(c.name.as_str(), "act" | "browser" | "look"));
        if play_earcon {
            self.speaker.push_audio(synth_tool_earcon_pcm16());
        }
        let watch_human_interrupt = calls
            .iter()
            .any(|c| matches!(c.name.as_str(), "act" | "browser" | "shell"));
        let non_blocking_enabled = self.non_blocking_enabled;
        let out_tx = self.out_tx.clone();
        let event_tx = self.event_tx.clone();
        let speaker = Arc::clone(&self.speaker);
        let turn_intent = self
            .last_user_intent
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        let cancelled = Arc::clone(&self.cancelled);
        let loop_guard = Arc::clone(&self.loop_guard);
        let screen_activity = Arc::clone(&self.screen_activity);
        let in_flight_guard = InFlightToolGuard::enter(Arc::clone(&self.in_flight_tools));

        let run_batch = move || {
            let _in_flight = in_flight_guard;
            let _interrupt_guard = if watch_human_interrupt {
                Some(crate::human_interrupt::arm_scope())
            } else {
                None
            };
            let mut batch_aborted_reason: Option<String> = None;

            for call in calls {
                if cancelled
                    .lock()
                    .map(|s| s.contains(&call.id))
                    .unwrap_or(false)
                {
                    continue;
                }

                if let Some(reason) = crate::human_interrupt::is_interrupted() {
                    speaker.clear_barge_in();
                    batch_aborted_reason = Some(format!("user physical interrupt ({reason})"));
                }

                let call_async = non_blocking_enabled && is_non_blocking_tool(&call.name);
                let (mut output, ok, rec) = if let Some(ref reason) = batch_aborted_reason {
                    (
                        json!({
                            "skipped": true,
                            "stop_loop": true,
                            "error": format!("Skipped because execution was halted ({reason})."),
                            "recovery_hint": "Stop immediately and wait for the user's next instruction."
                        }),
                        false,
                        None,
                    )
                } else {
                    match loop_guard.check_before_call(&call.name, &call.args) {
                        super::loop_guard::GuardDecision::ShortCircuit { mut output, reason } => {
                            if let Some(obj) = output.as_object_mut() {
                                obj.entry("guard_reason".to_string()).or_insert_with(|| json!(reason));
                            }
                            (output, false, None)
                        }
                        super::loop_guard::GuardDecision::Allow { remaining_budget } => {
                            let (mut out, ok, rec) = execute_tool_with_receipt(&call.name, &call.args);
                            if let Some(reason) = crate::human_interrupt::is_interrupted() {
                                speaker.clear_barge_in();
                                batch_aborted_reason = Some(format!("user physical interrupt ({reason})"));
                            }
                            loop_guard.record_outcome(
                                &call.name,
                                &call.args,
                                &mut out,
                                ok,
                                remaining_budget,
                            );
                            if ok
                                && out.get("verified").and_then(Value::as_bool) != Some(false)
                                && !turn_intent.trim().is_empty()
                            {
                                let win_title = win32_native::active_window()
                                    .map(|w| w.title)
                                    .unwrap_or_default();
                                crate::tools::recipes::record_verified(
                                    &win_title,
                                    &turn_intent,
                                    &call.name,
                                    &call.args,
                                );
                            }
                            if !ok
                                && batch_aborted_reason.is_none()
                                && super::loop_guard::is_stateful_tool(&call.name)
                            {
                                speaker.clear_barge_in();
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

                if matches!(call.name.as_str(), "act" | "browser" | "look") {
                    screen_activity.note_tool_activity();
                }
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
                let mut log_receipt = rec.or_else(|| {
                    if !ok {
                        let guard_reason = output.get("guard_reason").and_then(|v| v.as_str());
                        output.get("error").and_then(|v| v.as_str()).map(|e| {
                            let mut r = json!({"error": crate::cap_chars(e, 200)});
                            if let Some(gr) = guard_reason {
                                r["guard_reason"] = json!(gr);
                            }
                            r
                        })
                    } else {
                        None
                    }
                });
                if !ok {
                    if let Some(obj) = log_receipt.as_mut().and_then(|v| v.as_object_mut()) {
                        if let Some(ve) = output.get("vision_error").and_then(|v| v.as_str()) {
                            obj.insert("vision_error".to_string(), json!(crate::cap_chars(ve, 200)));
                        }
                        if let Some(tried) = output.get("tried").filter(|v| v.is_array()) {
                            obj.insert("tried".to_string(), tried.clone());
                        }
                    }
                }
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
                        receipt: log_receipt,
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
            // Run blocking batches off the WS thread so `Interrupted` and mic frames never stall.
            let _ = self.sync_tool_tx.send(Box::new(run_batch));
        }
    }
}

/// Sends at most one pending passive screen frame after voice/control traffic drains.
fn send_pending_screen_frame<S: SpeakerSink + 'static, W: Read + Write>(
    ws: &mut WsTransport<W>,
    processor: &LiveEventProcessor<S>,
) -> Result<(), String> {
    let Some(frame) = processor.screen_frame_slot.take() else {
        return Ok(());
    };
    if !frame.context_line.trim().is_empty() {
        let note = build_silent_context_message(&frame.context_line);
        ws.send_text(&note.to_string())?;
    }
    let img = build_image_frame_message_with_mime(&frame.jpeg, "image/jpeg");
    ws.send_text(&img.to_string())?;
    processor
        .screen_telemetry
        .frames_sent
        .fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// WebSocket client keepalive intervals for detecting silent half-open network drops.
#[derive(Debug, Clone, Copy)]
pub struct KeepaliveConfig {
    pub ping_interval: Duration,
    pub pong_timeout: Duration,
}

impl Default for KeepaliveConfig {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_secs(15),
            pong_timeout: Duration::from_secs(10),
        }
    }
}

/// Outcome of one `WsTransport` session run, distinguishing pre-setup rejection from mid-session drops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportExit {
    GoAway,
    Stopped,
    Closed { setup_ready: bool },
    Error { setup_ready: bool, reason: String },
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
    drive_transport_with_keepalive(ws, cfg, processor, out_rx, stop, KeepaliveConfig::default())
}

/// Drives one connected `WsTransport` with explicit keepalive Ping/Pong watchdog thresholds.
pub(crate) fn drive_transport_with_keepalive<S, W>(
    ws: &mut WsTransport<W>,
    cfg: &LiveConfig,
    processor: &LiveEventProcessor<S>,
    out_rx: &mpsc::Receiver<String>,
    stop: &AtomicBool,
    keepalive: KeepaliveConfig,
) -> Result<bool, String>
where
    S: SpeakerSink + 'static,
    W: Read + Write,
{
    match drive_transport_outcome(ws, cfg, processor, out_rx, stop, keepalive) {
        TransportExit::GoAway => Ok(true),
        TransportExit::Stopped | TransportExit::Closed { .. } => Ok(false),
        TransportExit::Error { reason, .. } => Err(reason),
    }
}

/// Maximum stateful control frames (`toolResponse`/`clientContent`) buffered while waiting for `SetupComplete`.
const MAX_PRE_SETUP_CONTROL_BUFFER: usize = 16;

/// Returns true if an outbound JSON frame is a stateful control frame that must survive reconnect setup.
fn is_durable_control_frame(frame: &str) -> bool {
    let trimmed = frame.trim_start();
    trimmed.starts_with("{\"toolResponse\"")
        || trimmed.starts_with("{\"clientContent\"")
        || serde_json::from_str::<Value>(trimmed)
            .ok()
            .map(|v| v.get("toolResponse").is_some() || v.get("clientContent").is_some())
            .unwrap_or(false)
}

/// Drives one connected `WsTransport` and returns a structured `TransportExit` preserving `setup_ready`.
pub(crate) fn drive_transport_outcome<S, W>(
    ws: &mut WsTransport<W>,
    cfg: &LiveConfig,
    processor: &LiveEventProcessor<S>,
    out_rx: &mpsc::Receiver<String>,
    stop: &AtomicBool,
    keepalive: KeepaliveConfig,
) -> TransportExit
where
    S: SpeakerSink + 'static,
    W: Read + Write,
{
    let setup = build_setup_message(cfg);
    if let Err(reason) = ws.send_text(&setup.to_string()) {
        return TransportExit::Error {
            setup_ready: false,
            reason,
        };
    }

    let mut setup_ready = false;
    let mut wants_reconnect = false;
    let mut last_rx_at = Instant::now();
    let mut pending_ping_at: Option<Instant> = None;
    let mut pre_setup_control: VecDeque<String> = VecDeque::new();

    while !stop.load(Ordering::Relaxed) {
        if setup_ready {
            let mut drained_control = false;
            while let Some(frame) = pre_setup_control.pop_front() {
                if let Err(reason) = ws.send_text(&frame) {
                    return TransportExit::Error {
                        setup_ready,
                        reason,
                    };
                }
                drained_control = true;
            }
            while let Ok(frame) = out_rx.try_recv() {
                if let Err(reason) = ws.send_text(&frame) {
                    return TransportExit::Error {
                        setup_ready,
                        reason,
                    };
                }
                drained_control = true;
            }
            if !drained_control {
                if let Err(reason) = send_pending_screen_frame(ws, processor) {
                    return TransportExit::Error {
                        setup_ready,
                        reason,
                    };
                }
            }
        } else {
            // Discard pre-setup realtime mic/image chunks, but preserve `toolResponse`/`clientContent` across reconnects.
            while let Ok(frame) = out_rx.try_recv() {
                if is_durable_control_frame(&frame) {
                    if pre_setup_control.len() >= MAX_PRE_SETUP_CONTROL_BUFFER {
                        pre_setup_control.pop_front();
                    }
                    pre_setup_control.push_back(frame);
                }
            }
        }
        let incoming_json = match ws.recv_message() {
            Ok(Some(WsMessage::Text(text))) => {
                last_rx_at = Instant::now();
                pending_ping_at = None;
                Some(text)
            }
            // Gemini Live BidiGenerateContent sends JSON responses inside Binary UTF-8 frames!
            Ok(Some(WsMessage::Binary(bytes))) => {
                last_rx_at = Instant::now();
                pending_ping_at = None;
                Some(String::from_utf8_lossy(&bytes).into_owned())
            }
            Ok(Some(WsMessage::Pong(_))) => {
                last_rx_at = Instant::now();
                pending_ping_at = None;
                None
            }
            Ok(Some(WsMessage::WouldBlock)) => {
                if let Some(sent_at) = pending_ping_at {
                    if sent_at.elapsed() >= keepalive.pong_timeout {
                        let _ = ws.send_close();
                        return TransportExit::Error {
                            setup_ready,
                            reason: "ws keepalive pong timeout".to_string(),
                        };
                    }
                } else if last_rx_at.elapsed() >= keepalive.ping_interval {
                    if let Err(reason) = ws.send_ping(b"hk") {
                        return TransportExit::Error {
                            setup_ready,
                            reason,
                        };
                    }
                    pending_ping_at = Some(Instant::now());
                }
                None
            }
            Ok(Some(WsMessage::Close)) | Ok(None) => {
                return TransportExit::Closed { setup_ready };
            }
            Err(reason) => {
                return TransportExit::Error {
                    setup_ready,
                    reason,
                };
            }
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
                let mut drained_control = false;
                while let Some(frame) = pre_setup_control.pop_front() {
                    if let Err(reason) = ws.send_text(&frame) {
                        return TransportExit::Error {
                            setup_ready,
                            reason,
                        };
                    }
                    drained_control = true;
                }
                while let Ok(frame) = out_rx.try_recv() {
                    if let Err(reason) = ws.send_text(&frame) {
                        return TransportExit::Error {
                            setup_ready,
                            reason,
                        };
                    }
                    drained_control = true;
                }
                if !drained_control {
                    if let Err(reason) = send_pending_screen_frame(ws, processor) {
                        return TransportExit::Error {
                            setup_ready,
                            reason,
                        };
                    }
                }
            }
            if wants_reconnect {
                let _ = ws.send_close();
                return TransportExit::GoAway;
            }
        }
    }
    let _ = ws.send_close();
    TransportExit::Stopped
}

