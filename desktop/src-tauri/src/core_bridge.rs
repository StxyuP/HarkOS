use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::Manager;

use crate::ghost_cursor::maybe_trigger_ghost_from_value;

static CORE_SEQ: AtomicU64 = AtomicU64::new(1);
static AUDIO_SESSION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn audio_session_lock() -> &'static Mutex<()> {
    AUDIO_SESSION_LOCK.get_or_init(|| Mutex::new(()))
}

/// Serializes a `CustomEvent` dispatch snippet safely, escaping JS line/paragraph separators (`U+2028`/`U+2029`).
pub fn build_custom_event_js(event_name: &str, detail: &serde_json::Value) -> Option<String> {
    let js_name = serde_json::to_string(event_name).ok()?;
    let js_detail = serde_json::to_string(detail)
        .ok()?
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
        .replace("</", "<\\/");
    Some(format!(
        "window.dispatchEvent(new CustomEvent({js_name}, {{ detail: {js_detail} }}))"
    ))
}

/// Evaluates a safely serialized `CustomEvent` on a target WebView window.
pub fn dispatch_window_event(
    win: &tauri::WebviewWindow,
    event_name: &str,
    detail: &serde_json::Value,
) {
    if let Some(js) = build_custom_event_js(event_name, detail) {
        let _ = win.eval(&js);
    }
}

/// Emits a core status event to the visible Orb window, skipping hidden/suspended headless windows.
pub fn emit_core_event(app: &tauri::AppHandle, detail: &serde_json::Value) {
    if let Some(win) = app.get_webview_window("orb") {
        if win.is_visible().unwrap_or(true) {
            dispatch_window_event(&win, "hark:core-event", detail);
        }
    }
}

pub fn core_call_inner(
    method: String,
    params: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let req = hark_core::pipe::Request {
        v: hark_core::pipe::PROTOCOL_VERSION,
        id: CORE_SEQ.fetch_add(1, Ordering::SeqCst),
        method,
        params: params.unwrap_or(serde_json::Value::Null),
    };
    let res = hark_core::pipe::dispatch(&req);
    if res.ok {
        Ok(res.result.unwrap_or(serde_json::Value::Null))
    } else {
        Err(res.error.unwrap_or_else(|| "core call failed".to_string()))
    }
}

fn receipt_line(receipt: &serde_json::Value) -> String {
    let tool = receipt.get("tool").and_then(|v| v.as_str()).unwrap_or("");
    let action = receipt.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let target = receipt.get("target").and_then(|v| v.as_str()).unwrap_or("");
    let clipped: String = target.chars().take(64).collect();
    format!("{tool} {action} · {clipped}").trim().to_string()
}

/// Collects all unique API keys (explicit param > GEMINI_API_KEY env > keys.json pool) for automatic Live failover.
fn resolve_live_api_keys(params: Option<&serde_json::Value>) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut push_unique = |k: String| {
        let trimmed = k.trim().to_string();
        if !trimmed.is_empty() && !keys.contains(&trimmed) {
            keys.push(trimmed);
        }
    };
    if let Some(k) = params.and_then(|p| p.get("api_key")).and_then(|v| v.as_str()) {
        push_unique(k.to_string());
    }
    if let Ok(env_k) = std::env::var("GEMINI_API_KEY") {
        push_unique(env_k);
    }
    for k in hark_core::tools::vision_grounding::load_api_keys() {
        push_unique(k);
    }
    keys
}

fn is_live_active_now() -> bool {
    hark_core::live::session::global_manager()
        .status()
        .get("active")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn is_dictate_active_now() -> bool {
    hark_core::live::dictate::global_dictate_manager()
        .status()
        .get("active")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn stop_native_dictate_with_ui(app: &tauri::AppHandle, reason: &str) -> serde_json::Value {
    let out = hark_core::live::dictate::global_dictate_manager().stop();
    emit_core_event(
        app,
        &serde_json::json!({
            "kind": "dictate_stopped",
            "status": "idle",
            "detail": reason,
        }),
    );
    out
}

/// Starts the native Gemini Live session with compiled persona prompt, VAD, and screen-stream config.
fn start_native_live_with_ui(
    app: &tauri::AppHandle,
    params: Option<&serde_json::Value>,
) -> Result<serde_json::Value, String> {
    // Atomic mutual exclusion: Live and Dictate cannot run simultaneously (both capture the mic).
    let _audio_guard = audio_session_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if is_dictate_active_now() {
        crate::append_runtime_log("[live] auto-stopping active Dictate before starting Live");
        let _ = stop_native_dictate_with_ui(app, "ปิด Dictate อัตโนมัติเพื่อสลับเป็น Live");
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    let api_keys = resolve_live_api_keys(params);
    let saved = crate::app_settings::current();
    crate::app_settings::apply_env(&saved);
    let saved_stream_mode =
        hark_core::screen_watch::ScreenStreamMode::parse(&saved.screen_stream_mode)
            .unwrap_or(hark_core::screen_watch::ScreenStreamMode::Smart);
    let compiled_instruction = crate::app_settings::compile_persona_instruction(
        &saved.assistant_name,
        &saved.user_call_name,
        &saved.reply_length,
        &saved.persona_preset,
        &saved.persona_traits,
        &saved.system_instruction,
    );
    let mut cfg = hark_core::live::protocol::LiveConfig {
        model: saved.live_model,
        voice: saved.voice,
        google_search: saved.google_search,
        system_instruction: compiled_instruction,
        screen_stream_mode: saved_stream_mode,
        screen_stream_max_width: saved.screen_stream_max_width,
        screen_stream_cooldown_ms: saved.screen_stream_cooldown_ms,
        vad_end_sensitivity: saved.vad_end_sensitivity,
        vad_silence_ms: saved.vad_silence_ms,
        ..Default::default()
    };
    if let Some(p) = params {
        if let Some(m) = p.get("model").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            cfg.model = m.to_string();
        }
        if let Some(v) = p.get("voice").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            cfg.voice = v.to_string();
        }
        if let Some(g) = p.get("google_search").and_then(|v| v.as_bool()) {
            cfg.google_search = g;
        }
        if let Some(s) = p
            .get("system_instruction")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            cfg.system_instruction = s.to_string();
        }
        if let Some(sm) = p.get("screen_stream_mode").and_then(|v| v.as_str()) {
            cfg.screen_stream_mode = hark_core::screen_watch::ScreenStreamMode::parse(sm)?;
        }
        if let Some(mw) = p.get("screen_stream_max_width").and_then(|v| v.as_u64()) {
            cfg.screen_stream_max_width = (mw as u32).clamp(320, 1920);
        }
        if let Some(cd) = p.get("screen_stream_cooldown_ms").and_then(|v| v.as_u64()) {
            cfg.screen_stream_cooldown_ms = cd.clamp(500, 10_000);
        }
        if let Some(vs) = p.get("vad_end_sensitivity").and_then(|v| v.as_str()) {
            cfg.vad_end_sensitivity = crate::app_settings::parse_vad_sensitivity(vs)?.to_string();
        }
        if let Some(ms) = p.get("vad_silence_ms").and_then(|v| v.as_u64()) {
            cfg.vad_silence_ms = (ms as u32).clamp(400, 2500);
        }
    }
    crate::append_runtime_log(&format!(
        "[live] start model={} voice={} search={} persona={} vad={}/{}ms screen_stream={} keys={}",
        cfg.model,
        cfg.voice,
        cfg.google_search,
        saved.persona_preset,
        cfg.vad_end_sensitivity,
        cfg.vad_silence_ms,
        cfg.screen_stream_mode.as_str(),
        api_keys.len()
    ));
    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<hark_core::live::session::LiveEvent>();
    let out = match hark_core::live::session::global_manager()
        .start_with_keys_and_events(api_keys, cfg, Some(ev_tx))
    {
        Ok(v) => v,
        Err(e) => {
            crate::append_runtime_log(&format!("[live] start_error={e}"));
            return Err(e);
        }
    };
    let app_clone = app.clone();
    let _ = std::thread::Builder::new()
        .name("hark-live-ui-bridge".to_string())
        .spawn(move || {
            while let Ok(ev) = ev_rx.recv() {
                let payload = ev.to_orb_json();
                let kind = payload.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                if matches!(kind, "live" | "connected" | "disconnected" | "transcript_in" | "transcript_out" | "tool_start" | "tool_done" | "error") {
                    let detail = payload.get("detail").and_then(|v| v.as_str()).unwrap_or("");
                    if kind == "tool_done" && payload.get("status").and_then(|v| v.as_str()) == Some("error") {
                        let rec = payload.get("receipt");
                        let rec_err = rec
                            .and_then(|r| {
                                r.get("error")
                                    .or_else(|| r.get("summary"))
                                    .or_else(|| r.get("target"))
                            })
                            .map(|v| v.to_string())
                            .unwrap_or_default();
                        let vis_err = rec
                            .and_then(|r| r.get("vision_error"))
                            .map(|v| format!(" vision_error={v}"))
                            .unwrap_or_default();
                        let tried = rec
                            .and_then(|r| r.get("tried"))
                            .map(|v| format!(" tried={v}"))
                            .unwrap_or_default();
                        crate::append_runtime_log(&format!("[live] event={kind} detail={detail} receipt={rec_err}{vis_err}{tried}"));
                    } else {
                        crate::append_runtime_log(&format!("[live] event={kind} detail={detail}"));
                    }
                }
                if let Some(gt) = payload.get("ghost_target") {
                    if gt.is_object() {
                        maybe_trigger_ghost_from_value(&app_clone, gt, "sky");
                    }
                }
                emit_core_event(&app_clone, &payload);
            }
        });
    Ok(out)
}

fn stop_native_live_with_ui(app: &tauri::AppHandle) -> serde_json::Value {
    let out = hark_core::live::session::global_manager().stop();
    if let Some(ss) = out.get("screen_stream") {
        crate::append_runtime_log(&format!("[live] screen_stream_summary={ss}"));
    }
    emit_core_event(
        app,
        &serde_json::json!({
            "kind": "live_stopped",
            "status": "idle",
            "pct": 0,
            "step": "Live stopped",
            "detail": "วางสายแล้ว",
        }),
    );
    out
}

/// Returns the masked pool readiness summary without exposing raw API keys.
#[tauri::command]
pub fn get_key_pool_status() -> serde_json::Value {
    let status = crate::app_settings::list_api_keys();
    let pool_count = status.keys.iter().filter(|k| k.source == "file").count();
    serde_json::json!({
        "ready": status.ready,
        "pool_count": pool_count,
        "env_key": status.env_key,
    })
}

#[tauri::command]
pub fn quit_app(app: tauri::AppHandle) {
    crate::append_runtime_log("[app] quit requested from UI");
    let _ = hark_core::live::session::global_manager().stop();
    let _ = hark_core::live::dictate::global_dictate_manager().stop();
    app.exit(0);
}

#[tauri::command]
pub async fn dictate_status() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        hark_core::live::dictate::global_dictate_manager().status()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Starts native streaming Dictate using saved defaults merged with explicit per-call overrides.
#[tauri::command]
pub async fn dictate_start(
    app: tauri::AppHandle,
    model: Option<String>,
    mode: Option<String>,
    style: Option<String>,
    target_lang: Option<String>,
    auto_type: Option<bool>,
) -> Result<serde_json::Value, String> {
    let keys = resolve_live_api_keys(None);
    let saved = crate::app_settings::current();
    let do_type = auto_type.unwrap_or(saved.dictate_auto_type);
    let mode_str = mode
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(saved.dictate_mode);
    let style_str = style
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(saved.dictate_style);
    let lang_str = target_lang
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(saved.dictate_target_lang);
    let persisted = crate::app_settings::save_dictate_prefs(
        &mode_str,
        Some(&lang_str),
        Some(&style_str),
        auto_type,
    );
    let parsed_mode = hark_core::live::dictate::DictateMode::from_str_loose(&persisted.dictate_mode);
    let parsed_style = hark_core::live::dictate::DictateStyle::from_str_loose(&persisted.dictate_style);
    let cfg = hark_core::live::dictate::DictateConfig {
        model,
        mode: parsed_mode,
        style: parsed_style,
        target_lang: persisted.dictate_target_lang,
        auto_type: do_type,
    };
    tauri::async_runtime::spawn_blocking(move || {
        // Atomic mutual exclusion: Dictate and Live cannot run simultaneously (both capture the mic).
        let _audio_guard = audio_session_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if is_live_active_now() {
            crate::append_runtime_log("[dictate] auto-stopping active Live before starting Dictate");
            let _ = stop_native_live_with_ui(&app);
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        let (ev_tx, ev_rx) =
            std::sync::mpsc::channel::<hark_core::live::dictate::DictateEvent>();
        let out = hark_core::live::dictate::global_dictate_manager()
            .start_with_config(keys, cfg, Some(ev_tx))?;
        let app_clone = app.clone();
        let _ = std::thread::Builder::new()
            .name("hark-dictate-ui-bridge".to_string())
            .spawn(move || {
                while let Ok(ev) = ev_rx.recv() {
                    let payload = ev.to_orb_json();
                    let kind = payload.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    if matches!(
                        kind,
                        "dictate_status"
                            | "dictate_confirmed"
                            | "dictate_learned"
                            | "dictate_error"
                            | "dictate_stopped"
                    ) {
                        let detail = payload.get("detail").and_then(|v| v.as_str()).unwrap_or("");
                        crate::append_runtime_log(&format!("[dictate] event={kind} detail={detail}"));
                    }
                    emit_core_event(&app_clone, &payload);
                }
            });
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn dictate_stop(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _audio_guard = audio_session_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stop_native_dictate_with_ui(&app, "หยุด Dictate แล้ว")
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn live_status() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(|| hark_core::live::session::global_manager().status())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn live_start(
    app: tauri::AppHandle,
    params: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || start_native_live_with_ui(&app, params.as_ref()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn live_stop(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _audio_guard = audio_session_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stop_native_live_with_ui(&app)
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn core_call(
    app: tauri::AppHandle,
    method: String,
    params: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    if method == "live.start" {
        return live_start(app, params).await;
    }
    if method == "live.stop" {
        return live_stop(app).await;
    }
    let method_clone = method.clone();
    let params_clone = params.clone();
    let out = tauri::async_runtime::spawn_blocking(move || core_call_inner(method_clone, params_clone))
        .await
        .map_err(|e| e.to_string())??;

    if method == "tool.call" {
        if let Some(p) = params.as_ref() {
            let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = p.get("args").cloned().unwrap_or(serde_json::Value::Null);
            if let Some(gt) = hark_core::live::session::extract_ghost_target(name, &args, &out) {
                maybe_trigger_ghost_from_value(&app, &gt, "amber");
            }
        }
    }

    if let Some(receipt) = out.get("_receipt") {
        let line = receipt_line(receipt);
        let detail = serde_json::json!({
            "kind": "receipt",
            "step": line,
            "detail": line,
            "status": "done",
            "receipt": receipt,
        });
        emit_core_event(&app, &detail);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_custom_event_js_escapes_js_line_separators_and_script_tags() {
        let payload = serde_json::json!({
            "text": "สวัสดี\u{2028}โลก\u{2029}</script>",
            "ok": true,
        });
        let js = build_custom_event_js("hark:core-event", &payload).expect("js");
        assert!(js.starts_with(r#"window.dispatchEvent(new CustomEvent("hark:core-event", { detail: "#));
        assert!(!js.contains('\u{2028}'), "raw U+2028 must be escaped: {js}");
        assert!(!js.contains('\u{2029}'), "raw U+2029 must be escaped: {js}");
        assert!(!js.contains("</script>"), "closing tag sequence must be escaped: {js}");
        assert!(js.contains("\\u2028") && js.contains("\\u2029") && js.contains("<\\/script>"));
    }
}
