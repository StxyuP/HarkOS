//! Gemini Live (`BidiGenerateContent`) protocol framing, smart tool routing, and voice output shaping.

use crate::audio::{base64_from_bytes, bytes_from_base64};
use crate::policy::redact_secrets;
use crate::tools;
use serde_json::{json, Map, Value};

/// Default Gemini Live WebSocket host and v1beta BidiGenerateContent path.
pub const GEMINI_LIVE_HOST: &str = "generativelanguage.googleapis.com";
pub const GEMINI_LIVE_PORT: u16 = 443;
pub const GEMINI_LIVE_PATH: &str =
    "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

/// Default character budget per long text field returned to the voice model.
pub const DEFAULT_VOICE_FIELD_CAP: usize = 1200;

/// Builds the WebSocket request path with the API key query parameter.
pub fn live_ws_path(api_key: &str) -> String {
    format!("{GEMINI_LIVE_PATH}?key={}", api_key.trim())
}

/// Session configuration for building the initial Gemini Live `setup` frame.
#[derive(Debug, Clone)]
pub struct LiveConfig {
    pub model: String,
    pub voice: String,
    pub system_instruction: String,
    pub resume_handle: Option<String>,
    pub google_search: bool,
    pub enable_non_blocking: bool,
    pub active_window: Option<String>,
    pub screen_stream_mode: crate::screen_watch::ScreenStreamMode,
    pub screen_stream_max_width: u32,
    pub screen_stream_cooldown_ms: u64,
    pub vad_start_sensitivity: Option<String>,
    pub vad_end_sensitivity: String,
    pub vad_silence_ms: u32,
    pub vad_prefix_padding_ms: u32,
}

impl Default for LiveConfig {
    fn default() -> Self {
        Self {
            model: "gemini-4-live".to_string(),
            voice: "Aoede".to_string(),
            system_instruction: String::new(),
            resume_handle: None,
            google_search: false,
            enable_non_blocking: true,
            active_window: None,
            screen_stream_mode: crate::screen_watch::ScreenStreamMode::Smart,
            screen_stream_max_width: crate::screen_watch::DEFAULT_STREAM_MAX_WIDTH,
            screen_stream_cooldown_ms: crate::screen_watch::DEFAULT_STREAM_COOLDOWN.as_millis() as u64,
            vad_start_sensitivity: None,
            vad_end_sensitivity: "low".to_string(),
            vad_silence_ms: 900,
            vad_prefix_padding_ms: 200,
        }
    }
}

/// How Gemini Live should schedule speaking after a non-blocking tool finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseScheduling {
    Interrupt,
    WhenIdle,
    Silent,
}

impl ResponseScheduling {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Interrupt => "INTERRUPT",
            Self::WhenIdle => "WHEN_IDLE",
            Self::Silent => "SILENT",
        }
    }
}

/// Returns true only for slow read-only/background tools that may run NON_BLOCKING.
/// State-changing desktop/browser actions stay blocking so live models cannot bluff completion before the tool returns.
pub fn is_non_blocking_tool(name: &str) -> bool {
    matches!(name, "ask_web" | "shell" | "read_aloud")
}

/// Picks the voice-friendly scheduling policy for a completed non-blocking tool call.
pub fn default_scheduling(name: &str, is_error: bool) -> ResponseScheduling {
    if is_error {
        return ResponseScheduling::Interrupt;
    }
    match name {
        "remember" | "dictate" => ResponseScheduling::Silent,
        _ => ResponseScheduling::WhenIdle,
    }
}

/// One tool execution result ready to be sent back in a `toolResponse` frame.
#[derive(Debug, Clone)]
pub struct ToolCallResult {
    pub id: String,
    pub name: String,
    pub output: Value,
    pub scheduling: Option<ResponseScheduling>,
}

/// One incoming tool call requested by Gemini Live.
#[derive(Debug, Clone, PartialEq)]
pub struct IncomingToolCall {
    pub id: String,
    pub name: String,
    pub args: Value,
}

/// Typed events parsed from one Gemini Live server JSON message.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerEvent {
    SetupComplete,
    AudioChunk { pcm16_le: Vec<u8>, mime_type: String },
    ModelText(String),
    InputTranscript(String),
    OutputTranscript(String),
    Interrupted,
    TurnComplete,
    ToolCall(Vec<IncomingToolCall>),
    ToolCallCancellation(Vec<String>),
    SessionResumptionUpdate { handle: String, resumable: bool },
    GoAway { time_left: Option<String> },
}

/// Gemini 3+ / 4 / Live-1 models have 0/0 free-tier Search Grounding quota on BidiGenerateContent;
/// sending `{"googleSearch": {}}` causes WebSocket close 1011 ("You exceeded your current quota").
/// Matches Python `hark/core/prompts.py::_live_supports_search`.
pub fn live_supports_search(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    let m = m.strip_prefix("models/").unwrap_or(&m);
    !(m.starts_with("gemini-3") || m.starts_with("gemini-4") || m.starts_with("gemini-live"))
}

/// Builds the `setup` JSON frame from `hark-core`'s live tool catalog and routing hints.
pub fn build_setup_message(cfg: &LiveConfig) -> Value {
    let mut declarations = tools::catalog();
    if cfg.enable_non_blocking {
        for decl in &mut declarations {
            let name = decl.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if is_non_blocking_tool(name) {
                if let Some(obj) = decl.as_object_mut() {
                    obj.insert("behavior".to_string(), json!("NON_BLOCKING"));
                }
            }
        }
    }

    let mut tool_list = vec![json!({"functionDeclarations": declarations})];
    if cfg.google_search && live_supports_search(&cfg.model) {
        tool_list.push(json!({"googleSearch": {}}));
    }

    let mut instruction_parts = Vec::new();
    if !cfg.system_instruction.trim().is_empty() {
        instruction_parts.push(cfg.system_instruction.trim().to_string());
    }
    instruction_parts.push(tools::policy_text());
    instruction_parts.push(
        "Voice rules: keep spoken replies concise and natural; do not read raw JSON, paths, or hashes aloud."
            .to_string(),
    );
    if cfg.screen_stream_mode != crate::screen_watch::ScreenStreamMode::Off {
        instruction_parts.push(
            "Passive screen frames: images pushed automatically during conversation are silent visual context only. Do NOT narrate or comment on screen changes unless the user asks or they directly answer an active request. Never claim exact pixel coordinates from passive frames alone; use act or look for precise clicking."
                .to_string(),
        );
    }
    if let Some(win) = cfg.active_window.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        instruction_parts.push(format_active_window_context(win, false));
    }

    let model_name = if cfg.model.starts_with("models/") {
        cfg.model.clone()
    } else {
        format!("models/{}", cfg.model)
    };

    let resumption = match cfg.resume_handle.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(h) => json!({"handle": h}),
        None => json!({}),
    };

    let end_sensitivity = match cfg.vad_end_sensitivity.trim().to_ascii_lowercase().as_str() {
        "high" | "end_sensitivity_high" => "END_SENSITIVITY_HIGH",
        _ => "END_SENSITIVITY_LOW",
    };
    let silence_ms = cfg.vad_silence_ms.clamp(400, 2500);
    let prefix_padding_ms = cfg.vad_prefix_padding_ms.clamp(0, 500);

    let mut vad_cfg = Map::new();
    // Omit startOfSpeechSensitivity by default so Gemini Live uses its tuned default without phantom triggers.
    if let Some(raw_start) = cfg.vad_start_sensitivity.as_deref() {
        match raw_start.trim().to_ascii_lowercase().as_str() {
            "high" | "start_sensitivity_high" => {
                vad_cfg.insert("startOfSpeechSensitivity".to_string(), json!("START_SENSITIVITY_HIGH"));
            }
            "low" | "start_sensitivity_low" => {
                vad_cfg.insert("startOfSpeechSensitivity".to_string(), json!("START_SENSITIVITY_LOW"));
            }
            _ => {}
        }
    }
    vad_cfg.insert("endOfSpeechSensitivity".to_string(), json!(end_sensitivity));
    vad_cfg.insert("prefixPaddingMs".to_string(), json!(prefix_padding_ms));
    vad_cfg.insert("silenceDurationMs".to_string(), json!(silence_ms));

    json!({
        "setup": {
            "model": model_name,
            "generationConfig": {
                "responseModalities": ["AUDIO"],
                "speechConfig": {
                    "voiceConfig": {
                        "prebuiltVoiceConfig": {
                            "voiceName": cfg.voice
                        }
                    }
                }
            },
            "systemInstruction": {
                "parts": [{"text": instruction_parts.join("\n\n")}]
            },
            "tools": tool_list,
            "inputAudioTranscription": {},
            "outputAudioTranscription": {},
            "contextWindowCompression": {
                "triggerTokens": 25000,
                "slidingWindow": {"targetTokens": 8000}
            },
            "sessionResumption": resumption,
            "realtimeInputConfig": {
                "automaticActivityDetection": Value::Object(vad_cfg),
                "activityHandling": "START_OF_ACTIVITY_INTERRUPTS"
            }
        }
    })
}

/// Builds a `realtimeInput.audio` frame carrying raw PCM16 little-endian microphone bytes.
/// Matches Gemini 4 Live / Live 1 v1beta schema (and Python `hark/agent/dictate_live.py`).
pub fn build_audio_chunk_message(pcm16_le: &[u8], sample_rate: u32) -> Value {
    json!({
        "realtimeInput": {
            "audio": {
                "mimeType": format!("audio/pcm;rate={sample_rate}"),
                "data": base64_from_bytes(pcm16_le)
            }
        }
    })
}

/// Builds a `realtimeInput.video` frame carrying an image screen/camera frame for native multimodal vision.
pub fn build_image_frame_message_with_mime(bytes: &[u8], mime_type: &str) -> Value {
    let mime = if mime_type.trim().is_empty() {
        "image/jpeg"
    } else {
        mime_type.trim()
    };
    json!({
        "realtimeInput": {
            "video": {
                "mimeType": mime,
                "data": base64_from_bytes(bytes)
            }
        }
    })
}

/// Builds a `realtimeInput.video` frame carrying a JPEG screen/camera frame for native multimodal vision.
pub fn build_image_frame_message(jpeg_bytes: &[u8]) -> Value {
    build_image_frame_message_with_mime(jpeg_bytes, "image/jpeg")
}

/// Builds a generic silent `clientContent` context update (`turnComplete: false`).
pub fn build_silent_context_message(text: &str) -> Value {
    json!({
        "clientContent": {
            "turns": [{
                "role": "user",
                "parts": [{"text": text.trim()}]
            }],
            "turnComplete": false
        }
    })
}

/// Returns a one-line interaction tip scoped to the foreground app so weak models skip dead-end calls.
pub fn app_quirk_hint(window_title: &str) -> Option<&'static str> {
    let lo = window_title.to_ascii_lowercase();
    if lo.contains("youtube") {
        Some("Tip: On YouTube use browser(action='search_in_tab', query='...') to search, browser(action='snapshot') + ref to pick videos, 'm' mute, space/k play-pause.")
    } else if lo.contains("spotify") {
        Some("Tip: Spotify media uses act(media) or browser(media_tab).")
    } else if lo.contains("brave") || lo.contains("chrome") || lo.contains("edge") || lo.contains("firefox") {
        Some("Tip: Call browser(snapshot) first and pass its exact ref token (sXXXXXXXX:N).")
    } else if lo.contains("file explorer") || lo.contains("explorer") {
        Some("Tip: Use files tool for read/find/move/edit/undo instead of clicking Explorer.")
    } else if lo.contains("visual studio code") || lo.contains(" - cursor") || lo.ends_with("cursor") {
        Some("Tip: Prefer files tool for reading/editing code instead of typing into the editor.")
    } else {
        None
    }
}

/// Formats active-window context paired with an optional one-line app quirk tip.
fn format_active_window_context(window_title: &str, changed: bool) -> String {
    let header = if changed {
        format!("[Active window changed: {}]", window_title.trim())
    } else {
        format!("[Active window: {}]", window_title.trim())
    };
    match app_quirk_hint(window_title) {
        Some(tip) => format!("{header} {tip}"),
        None => header,
    }
}

/// Builds a silent `clientContent` context update (`turnComplete: false`) for active-window tracking.
pub fn build_ambient_context_message(window_title: &str) -> Value {
    build_silent_context_message(&format_active_window_context(window_title, true))
}

/// Shapes a tool result for voice delivery: strips binary blobs, redacts secrets, caps long text.
pub fn shape_tool_output_for_voice(val: &Value, max_chars: usize) -> Value {
    const BINARY_KEYS: &[&str] = &[
        "image",
        "image_base64",
        "png_base64",
        "jpeg_base64",
        "audio_base64",
        "raw_html",
    ];
    match val {
        Value::String(s) => {
            let clean = redact_secrets(s);
            let char_count = clean.chars().count();
            if char_count > max_chars {
                let head: String = clean.chars().take(max_chars).collect();
                Value::String(format!("{head}... (truncated for voice; {char_count} chars)"))
            } else {
                Value::String(clean)
            }
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .take(40)
                .map(|v| shape_tool_output_for_voice(v, max_chars))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if BINARY_KEYS.contains(&k.as_str()) {
                    out.insert(k.clone(), json!("[omitted binary payload]"));
                    continue;
                }
                out.insert(k.clone(), shape_tool_output_for_voice(v, max_chars));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Marks failed or unverified tool responses so weak/live models do not claim completion.
fn annotate_failed_outcome(output: &mut Value) {
    let Some(obj) = output.as_object_mut() else {
        return;
    };
    let failed = obj.contains_key("error")
        || obj.get("refused").and_then(Value::as_bool) == Some(true)
        || obj.get("ok").and_then(Value::as_bool) == Some(false)
        || obj.get("verified").and_then(Value::as_bool) == Some(false);
    if !failed {
        return;
    }
    obj.entry("do_not_claim_done".to_string())
        .or_insert_with(|| json!(true));
    obj.entry("status_note".to_string()).or_insert_with(|| {
        json!("[FAILED - NOT DONE] Report this failure honestly; do not claim the action succeeded.")
    });
}

/// Builds a `toolResponse` frame with voice-shaped outputs and optional non-blocking scheduling.
pub fn build_tool_response_message(results: &[ToolCallResult]) -> Value {
    let responses: Vec<Value> = results
        .iter()
        .map(|r| {
            let mut shaped = shape_tool_output_for_voice(&r.output, DEFAULT_VOICE_FIELD_CAP);
            annotate_failed_outcome(&mut shaped);
            let mut entry = json!({
                "id": r.id,
                "name": r.name,
                "response": shaped,
            });
            if let Some(sched) = r.scheduling {
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert("scheduling".to_string(), json!(sched.as_str()));
                }
            }
            entry
        })
        .collect();
    json!({
        "toolResponse": {
            "functionResponses": responses
        }
    })
}

/// Parses one JSON message from Gemini Live into zero or more typed `ServerEvent`s.
pub fn parse_server_message(raw: &str) -> Result<Vec<ServerEvent>, String> {
    let root: Value = serde_json::from_str(raw).map_err(|e| format!("invalid live JSON: {e}"))?;
    let mut events = Vec::new();

    if root.get("setupComplete").is_some() {
        events.push(ServerEvent::SetupComplete);
    }

    if let Some(sc) = root.get("serverContent") {
        if sc.get("interrupted").and_then(|v| v.as_bool()).unwrap_or(false) {
            events.push(ServerEvent::Interrupted);
        }
        if let Some(parts) = sc
            .get("modelTurn")
            .and_then(|mt| mt.get("parts"))
            .and_then(|p| p.as_array())
        {
            for part in parts {
                if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                    if !text.is_empty() {
                        events.push(ServerEvent::ModelText(text.to_string()));
                    }
                }
                if let Some(inline) = part.get("inlineData") {
                    let mime = inline
                        .get("mimeType")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if let Some(b64) = inline.get("data").and_then(|v| v.as_str()) {
                        if mime.starts_with("audio/") && !b64.is_empty() {
                            if let Ok(bytes) = bytes_from_base64(b64) {
                                events.push(ServerEvent::AudioChunk {
                                    pcm16_le: bytes,
                                    mime_type: mime,
                                });
                            }
                        }
                    }
                }
            }
        }
        if let Some(txt) = sc
            .get("inputTranscription")
            .and_then(|t| t.get("text"))
            .and_then(|v| v.as_str())
        {
            if !txt.is_empty() {
                events.push(ServerEvent::InputTranscript(txt.to_string()));
            }
        }
        if let Some(txt) = sc
            .get("outputTranscription")
            .and_then(|t| t.get("text"))
            .and_then(|v| v.as_str())
        {
            if !txt.is_empty() {
                events.push(ServerEvent::OutputTranscript(txt.to_string()));
            }
        }
        if sc.get("turnComplete").and_then(|v| v.as_bool()).unwrap_or(false) {
            events.push(ServerEvent::TurnComplete);
        }
    }

    if let Some(calls) = root
        .get("toolCall")
        .and_then(|tc| tc.get("functionCalls"))
        .and_then(|fc| fc.as_array())
    {
        let mut parsed = Vec::with_capacity(calls.len());
        for c in calls {
            let id = c.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let args = c.get("args").cloned().unwrap_or_else(|| json!({}));
            if !name.is_empty() {
                parsed.push(IncomingToolCall { id, name, args });
            }
        }
        if !parsed.is_empty() {
            events.push(ServerEvent::ToolCall(parsed));
        }
    }

    if let Some(ids) = root
        .get("toolCallCancellation")
        .and_then(|tc| tc.get("ids"))
        .and_then(|arr| arr.as_array())
    {
        let cancelled: Vec<String> = ids
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if !cancelled.is_empty() {
            events.push(ServerEvent::ToolCallCancellation(cancelled));
        }
    }

    if let Some(res) = root.get("sessionResumptionUpdate") {
        let handle = res
            .get("newHandle")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let resumable = res.get("resumable").and_then(|v| v.as_bool()).unwrap_or(false);
        if !handle.is_empty() {
            events.push(ServerEvent::SessionResumptionUpdate { handle, resumable });
        }
    }

    if let Some(ga) = root.get("goAway") {
        let time_left = ga.get("timeLeft").and_then(|v| v.as_str()).map(str::to_string);
        events.push(ServerEvent::GoAway { time_left });
    }

    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_message_includes_all_13_tools_non_blocking_tags_and_policy_hints() {
        let cfg = LiveConfig {
            system_instruction: "You are Hark.".to_string(),
            resume_handle: Some("handle-abc".to_string()),
            active_window: Some("VS Code - hark".to_string()),
            ..LiveConfig::default()
        };
        let msg = build_setup_message(&cfg);
        let setup = &msg["setup"];
        assert!(setup["model"].as_str().unwrap().starts_with("models/"));
        assert_eq!(setup["sessionResumption"]["handle"], "handle-abc");
        assert_eq!(setup["tools"].as_array().unwrap().len(), 1, "gemini-4-live must omit googleSearch on free tier");
        let decls = setup["tools"][0]["functionDeclarations"].as_array().unwrap();
        assert_eq!(decls.len(), 13);
        assert!(live_supports_search("gemini-2.5-flash-native-audio-latest"));
        assert!(!live_supports_search("gemini-4-live"));
        assert!(!live_supports_search("gemini-live-1"));

        // Slow read-only/background tools carry NON_BLOCKING; desktop/browser actions stay blocking.
        let ask_web = decls.iter().find(|d| d["name"] == "ask_web").unwrap();
        assert_eq!(ask_web["behavior"], "NON_BLOCKING");
        for blocking_name in ["screen", "act", "browser", "look"] {
            let tool = decls.iter().find(|d| d["name"] == blocking_name).unwrap();
            assert!(
                tool.get("behavior").is_none(),
                "{blocking_name} must stay blocking to prevent premature bluffing"
            );
        }

        let sys_text = setup["systemInstruction"]["parts"][0]["text"].as_str().unwrap();
        assert!(sys_text.contains("Active tools"));
        assert!(sys_text.contains("[Active window: VS Code - hark]"));
        assert!(sys_text.contains("Passive screen frames"));

        let off_cfg = LiveConfig {
            screen_stream_mode: crate::screen_watch::ScreenStreamMode::Off,
            ..LiveConfig::default()
        };
        let off_msg = build_setup_message(&off_cfg);
        let off_text = off_msg["setup"]["systemInstruction"]["parts"][0]["text"].as_str().unwrap();
        assert!(!off_text.contains("Passive screen frames"));
    }

    #[test]
    fn shape_tool_output_strips_binary_redacts_secrets_and_caps_long_strings() {
        let raw = json!({
            "status": "ok",
            "image": "BBBB",
            "image_base64": "AAAA",
            "stdout": format!("token=AIzaSyAbcdefghijklmno12345 {}", "x".repeat(200)),
        });
        let shaped = shape_tool_output_for_voice(&raw, 60);
        assert_eq!(shaped["image"], "[omitted binary payload]");
        assert_eq!(shaped["image_base64"], "[omitted binary payload]");
        let out = shaped["stdout"].as_str().unwrap();
        assert!(!out.contains("AIzaSyAbcdefghijklmno12345"), "secret leaked: {out}");
        assert!(out.contains("truncated for voice"), "{out}");
    }

    #[test]
    fn parse_server_message_handles_audio_barge_in_tools_cancellation_and_resumption() {
        let audio_b64 = base64_from_bytes(&[1, 2, 3, 4]);
        let raw = json!({
            "setupComplete": {},
            "serverContent": {
                "interrupted": true,
                "turnComplete": true,
                "inputTranscription": {"text": "สวัสดี"},
                "outputTranscription": {"text": "ครับพี่โชค"},
                "modelTurn": {
                    "parts": [
                        {"inlineData": {"mimeType": "audio/pcm;rate=24000", "data": audio_b64}}
                    ]
                }
            },
            "toolCall": {
                "functionCalls": [{"id": "c1", "name": "screen", "args": {"action": "window"}}]
            },
            "toolCallCancellation": {"ids": ["c0"]},
            "sessionResumptionUpdate": {"newHandle": "h-next", "resumable": true},
            "goAway": {"timeLeft": "30s"}
        })
        .to_string();

        let events = parse_server_message(&raw).expect("parse");
        assert!(events.contains(&ServerEvent::SetupComplete));
        assert!(events.contains(&ServerEvent::Interrupted));
        assert!(events.contains(&ServerEvent::TurnComplete));
        assert!(events.contains(&ServerEvent::InputTranscript("สวัสดี".to_string())));
        assert!(events.contains(&ServerEvent::OutputTranscript("ครับพี่โชค".to_string())));
        assert!(events.contains(&ServerEvent::AudioChunk {
            pcm16_le: vec![1, 2, 3, 4],
            mime_type: "audio/pcm;rate=24000".to_string(),
        }));
        assert!(events.contains(&ServerEvent::ToolCall(vec![IncomingToolCall {
            id: "c1".to_string(),
            name: "screen".to_string(),
            args: json!({"action": "window"}),
        }])));
        assert!(events.contains(&ServerEvent::ToolCallCancellation(vec!["c0".to_string()])));
        assert!(events.contains(&ServerEvent::SessionResumptionUpdate {
            handle: "h-next".to_string(),
            resumable: true,
        }));
        assert!(events.contains(&ServerEvent::GoAway {
            time_left: Some("30s".to_string()),
        }));
    }

    #[test]
    fn tool_response_and_ambient_context_match_live_schema() {
        let resp = build_tool_response_message(&[ToolCallResult {
            id: "c1".to_string(),
            name: "ask_web".to_string(),
            output: json!({"answer": "ok"}),
            scheduling: Some(default_scheduling("ask_web", false)),
        }]);
        assert_eq!(resp["toolResponse"]["functionResponses"][0]["scheduling"], "WHEN_IDLE");
        assert_eq!(default_scheduling("ask_web", true), ResponseScheduling::Interrupt);
        assert_eq!(default_scheduling("remember", false), ResponseScheduling::Silent);

        let err_resp = build_tool_response_message(&[ToolCallResult {
            id: "c2".to_string(),
            name: "act".to_string(),
            output: json!({"error": "tile_pair requires two window targets"}),
            scheduling: None,
        }]);
        let r2 = &err_resp["toolResponse"]["functionResponses"][0]["response"];
        assert_eq!(r2["do_not_claim_done"], true);
        assert!(r2["status_note"].as_str().unwrap().contains("NOT DONE"));

        let unverified_resp = build_tool_response_message(&[ToolCallResult {
            id: "c3".to_string(),
            name: "act".to_string(),
            output: json!({"status": "unverified", "verified": false}),
            scheduling: None,
        }]);
        assert_eq!(
            unverified_resp["toolResponse"]["functionResponses"][0]["response"]["do_not_claim_done"],
            true
        );

        let ctx = build_ambient_context_message("Chrome - GitHub");
        assert_eq!(ctx["clientContent"]["turnComplete"], false);
        let ctx_text = ctx["clientContent"]["turns"][0]["parts"][0]["text"]
            .as_str()
            .unwrap();
        assert!(ctx_text.contains("Chrome - GitHub"));
        assert!(ctx_text.contains("sXXXXXXXX:N"));
        assert!(app_quirk_hint("Lo-fi Beats - YouTube - Brave").unwrap().contains("search_in_tab"));
        assert!(app_quirk_hint("Downloads - File Explorer").unwrap().contains("files tool"));
        assert!(app_quirk_hint("app.rs - Visual Studio Code").unwrap().contains("files tool"));
        assert!(app_quirk_hint("Calculator").is_none());
    }

    #[test]
    fn setup_message_applies_and_clamps_vad_settings() {
        let high_cfg = LiveConfig {
            vad_start_sensitivity: Some("high".to_string()),
            vad_end_sensitivity: "high".to_string(),
            vad_silence_ms: 100,
            vad_prefix_padding_ms: 999,
            ..LiveConfig::default()
        };
        let high_msg = build_setup_message(&high_cfg);
        let rt_cfg = &high_msg["setup"]["realtimeInputConfig"];
        let vad = &rt_cfg["automaticActivityDetection"];
        assert_eq!(rt_cfg["activityHandling"], "START_OF_ACTIVITY_INTERRUPTS");
        assert_eq!(vad["startOfSpeechSensitivity"], "START_SENSITIVITY_HIGH");
        assert_eq!(vad["endOfSpeechSensitivity"], "END_SENSITIVITY_HIGH");
        assert_eq!(vad["prefixPaddingMs"], 500);
        assert_eq!(vad["silenceDurationMs"], 400);

        let low_cfg = LiveConfig {
            vad_end_sensitivity: "low".to_string(),
            vad_silence_ms: 9999,
            ..LiveConfig::default()
        };
        let low_msg = build_setup_message(&low_cfg);
        let vad2 = &low_msg["setup"]["realtimeInputConfig"]["automaticActivityDetection"];
        assert!(vad2.get("startOfSpeechSensitivity").is_none());
        assert_eq!(vad2["endOfSpeechSensitivity"], "END_SENSITIVITY_LOW");
        assert_eq!(vad2["prefixPaddingMs"], 200);
        assert_eq!(vad2["silenceDurationMs"], 2500);
    }
}
