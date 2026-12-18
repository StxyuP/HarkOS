use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static STEALTH_MODE: AtomicBool = AtomicBool::new(false);
static ORB_EXPANDED: AtomicBool = AtomicBool::new(false);
static CORE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

const ORB_COMPACT_W: f64 = 176.0;
const ORB_COMPACT_H: f64 = 176.0;
const ORB_EXPANDED_W: f64 = 460.0;
const ORB_EXPANDED_H: f64 = 388.0;

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    DragDropEvent, LogicalPosition, LogicalSize, Manager, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

fn ensure_writable_data_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            candidates.push(PathBuf::from(local).join("HarkOS"));
        }
    }
    candidates.push(std::env::temp_dir().join("HarkOS"));
    let probe_name = format!(".write_probe_{}", std::process::id());
    for dir in candidates {
        let wv2 = dir.join("wv2");
        if std::fs::create_dir_all(&wv2).is_ok() {
            let probe = wv2.join(&probe_name);
            if std::fs::write(&probe, b"ok").is_ok() {
                let _ = std::fs::remove_file(&probe);
                return Some(dir);
            }
        }
    }
    None
}

fn set_window_visible(
    app: &tauri::AppHandle,
    label: &str,
    enabled: Option<bool>,
    focus: bool,
) -> Result<bool, String> {
    let win = app
        .get_webview_window(label)
        .ok_or_else(|| format!("{label} window not available"))?;
    let next = match enabled {
        Some(v) => v,
        None => !win.is_visible().unwrap_or(false),
    };
    if next {
        let _ = win.set_content_protected(STEALTH_MODE.load(Ordering::SeqCst));
        let _ = win.unminimize();
        let _ = win.show();
        if focus {
            let _ = win.set_focus();
        }
    } else {
        let _ = win.hide();
    }
    Ok(next)
}

fn show_orb_bottom_right(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("orb") {
        ORB_EXPANDED.store(false, Ordering::SeqCst);
        let _ = win.set_size(LogicalSize::new(ORB_COMPACT_W, ORB_COMPACT_H));
        if let Ok(Some(mon)) = win.primary_monitor() {
            let size = mon.size();
            let scale = mon.scale_factor();
            let logical_w = size.width as f64 / scale;
            let logical_h = size.height as f64 / scale;
            let target_x = (logical_w - ORB_COMPACT_W - 12.0).max(0.0);
            let target_y = (logical_h - ORB_COMPACT_H - 54.0).max(0.0);
            let _ = win.set_position(LogicalPosition::new(target_x, target_y));
        }
        let _ = win.set_content_protected(STEALTH_MODE.load(Ordering::SeqCst));
        let _ = win.show();
    }
}

/// Resizes the Orb window between compact (176x176) and expanded (460x388) while keeping its bottom-right corner pinned.
#[tauri::command]
fn set_orb_bounds(app: tauri::AppHandle, expanded: bool) -> Result<bool, String> {
    let prev = ORB_EXPANDED.swap(expanded, Ordering::SeqCst);
    if prev == expanded {
        return Ok(expanded);
    }
    let win = app
        .get_webview_window("orb")
        .ok_or_else(|| "orb window not available".to_string())?;
    let scale = win.scale_factor().unwrap_or(1.0);
    let old_pos = win
        .outer_position()
        .map(|p| (p.x as f64 / scale, p.y as f64 / scale))
        .unwrap_or((0.0, 0.0));
    let (old_w, old_h) = if prev {
        (ORB_EXPANDED_W, ORB_EXPANDED_H)
    } else {
        (ORB_COMPACT_W, ORB_COMPACT_H)
    };
    let (new_w, new_h) = if expanded {
        (ORB_EXPANDED_W, ORB_EXPANDED_H)
    } else {
        (ORB_COMPACT_W, ORB_COMPACT_H)
    };
    let anchor_right = old_pos.0 + old_w;
    let anchor_bottom = old_pos.1 + old_h;
    let mut new_x = (anchor_right - new_w).max(8.0);
    let mut new_y = (anchor_bottom - new_h).max(8.0);

    if let Ok(Some(mon)) = win.current_monitor().or_else(|_| win.primary_monitor()) {
        let m_pos = mon.position();
        let m_size = mon.size();
        let min_x = m_pos.x as f64 / scale + 8.0;
        let min_y = m_pos.y as f64 / scale + 8.0;
        let max_x = (m_pos.x + m_size.width as i32) as f64 / scale - new_w - 8.0;
        let max_y = (m_pos.y + m_size.height as i32) as f64 / scale - new_h - 8.0;
        new_x = new_x.clamp(min_x, max_x.max(min_x));
        new_y = new_y.clamp(min_y, max_y.max(min_y));
    }

    let _ = win.set_size(LogicalSize::new(new_w, new_h));
    let _ = win.set_position(LogicalPosition::new(new_x, new_y));
    Ok(expanded)
}

#[tauri::command]
fn start_orb_drag(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("orb") {
        win.start_dragging().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn toggle_native_orb(app: tauri::AppHandle, enabled: Option<bool>) -> Result<bool, String> {
    set_window_visible(&app, "orb", enabled, false)
}

fn dispatch_ghost_cursor(
    app: &tauri::AppHandle,
    x: i32,
    y: i32,
    label: &str,
    mood: &str,
    click: bool,
) -> Result<bool, String> {
    let win = app
        .get_webview_window("ghost_cursor")
        .ok_or_else(|| "ghost_cursor window not available".to_string())?;
    let _ = win.set_ignore_cursor_events(true);
    let _ = win.set_content_protected(STEALTH_MODE.load(Ordering::SeqCst));
    let _ = win.show();
    let payload = serde_json::json!({
        "x": x,
        "y": y,
        "label": label,
        "mood": mood,
        "click": click,
    });
    if let Ok(json_str) = serde_json::to_string(&payload) {
        let js = format!(
            "window.dispatchEvent(new CustomEvent('hark:ghost-cursor', {{ detail: {json_str} }}))"
        );
        let _ = win.eval(&js);
    }
    Ok(true)
}

fn maybe_trigger_ghost_from_value(app: &tauri::AppHandle, target: &serde_json::Value, mood: &str) {
    if let (Some(x), Some(y)) = (
        target.get("x").and_then(|v| v.as_i64()),
        target.get("y").and_then(|v| v.as_i64()),
    ) {
        let label = target.get("label").and_then(|v| v.as_str()).unwrap_or("Hark");
        let click = target.get("click").and_then(|v| v.as_bool()).unwrap_or(false);
        let _ = dispatch_ghost_cursor(app, x as i32, y as i32, label, mood, click);
    }
}

#[tauri::command]
fn ghost_cursor_move(
    app: tauri::AppHandle,
    x: i32,
    y: i32,
    label: Option<String>,
    mood: Option<String>,
    click: Option<bool>,
) -> Result<bool, String> {
    dispatch_ghost_cursor(
        &app,
        x,
        y,
        label.as_deref().unwrap_or(""),
        mood.as_deref().unwrap_or("amber"),
        click.unwrap_or(false),
    )
}

#[tauri::command]
fn ghost_cursor_hide(app: tauri::AppHandle) -> Result<bool, String> {
    if let Some(win) = app.get_webview_window("ghost_cursor") {
        let _ = win.set_ignore_cursor_events(true);
        let _ = win.eval("window.dispatchEvent(new CustomEvent('hark:ghost-hide'))");
        let _ = win.hide();
    }
    Ok(true)
}

fn apply_stealth(app: &tauri::AppHandle, enabled: bool) -> bool {
    STEALTH_MODE.store(enabled, Ordering::SeqCst);
    for label in ["orb", "ghost_cursor"] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.set_content_protected(enabled);
        }
    }
    emit_core_event(
        app,
        &serde_json::json!({
            "kind": "stealth_changed",
            "stealth": enabled,
            "detail": if enabled { "Stealth เปิดแล้ว (ซ่อนจากการแชร์จอ)" } else { "Stealth ปิดแล้ว" },
        }),
    );
    enabled
}

#[tauri::command]
fn set_stealth_mode(app: tauri::AppHandle, enabled: Option<bool>) -> bool {
    let next = enabled.unwrap_or_else(|| !STEALTH_MODE.load(Ordering::SeqCst));
    apply_stealth(&app, next)
}

#[tauri::command]
fn get_stealth_mode() -> bool {
    STEALTH_MODE.load(Ordering::SeqCst)
}

#[tauri::command]
fn get_key_pool_status() -> serde_json::Value {
    let env_key = std::env::var("GEMINI_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .is_some();
    let pool_count = hark_core::tools::vision_grounding::load_api_keys().len();
    serde_json::json!({
        "ready": env_key || pool_count > 0,
        "pool_count": pool_count,
        "env_key": env_key,
    })
}

#[tauri::command]
fn get_desktop_runtime() -> serde_json::Value {
    serde_json::json!({
        "native": true,
        "version": env!("CARGO_PKG_VERSION"),
        "transport": "in-process",
        "core": hark_core::pipe::PROTOCOL_VERSION,
    })
}

#[tauri::command]
fn core_status() -> serde_json::Value {
    serde_json::json!({
        "core": "hark-core",
        "protocol": hark_core::pipe::PROTOCOL_VERSION,
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// Every UI call goes straight into hark-core in-process (run on worker pool, never UI thread).
fn core_call_inner(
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

fn emit_core_event(app: &tauri::AppHandle, detail: &serde_json::Value) {
    if let Ok(js_detail) = serde_json::to_string(detail) {
        let js = format!(
            "window.dispatchEvent(new CustomEvent('hark:core-event', {{ detail: {js_detail} }}))"
        );
        if let Some(win) = app.get_webview_window("orb") {
            let _ = win.eval(&js);
        }
    }
}

fn start_native_live_with_ui(
    app: &tauri::AppHandle,
    params: Option<&serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let api_key = params
        .and_then(|p| p.get("api_key"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| std::env::var("GEMINI_API_KEY").ok())
        .or_else(|| hark_core::tools::vision_grounding::load_api_keys().into_iter().next())
        .unwrap_or_default();
    let mut cfg = hark_core::live::protocol::LiveConfig::default();
    if let Some(p) = params {
        if let Some(m) = p.get("model").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            cfg.model = m.to_string();
        }
        if let Some(v) = p.get("voice").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            cfg.voice = v.to_string();
        }
        if let Some(s) = p.get("system_instruction").and_then(|v| v.as_str()) {
            cfg.system_instruction = s.to_string();
        }
    }
    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<hark_core::live::session::LiveEvent>();
    let out = hark_core::live::session::global_manager().start_with_events(api_key, cfg, Some(ev_tx))?;
    let app_clone = app.clone();
    let _ = std::thread::Builder::new()
        .name("hark-live-ui-bridge".to_string())
        .spawn(move || {
            while let Ok(ev) = ev_rx.recv() {
                let payload = ev.to_orb_json();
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

#[tauri::command]
async fn live_status() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(|| hark_core::live::session::global_manager().status())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn live_start(
    app: tauri::AppHandle,
    params: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || start_native_live_with_ui(&app, params.as_ref()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn live_stop(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || stop_native_live_with_ui(&app))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn core_call(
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

    // Auto-trigger AI Ghost Cursor if an `act` call returned screen coordinates.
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
        if let Some(data_dir) = ensure_writable_data_dir() {
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", data_dir.join("wv2"));
        }
    }
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            toggle_native_orb,
            set_orb_bounds,
            start_orb_drag,
            ghost_cursor_move,
            ghost_cursor_hide,
            set_stealth_mode,
            get_stealth_mode,
            get_key_pool_status,
            core_status,
            core_call,
            live_status,
            live_start,
            live_stop,
            get_desktop_runtime
        ])
        .setup(|app| {
            // Native 2-key primary shortcut: Alt+` toggles the Orb Commander
            let _ = app.global_shortcut().on_shortcut("Alt+Backquote", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = set_window_visible(app, "orb", None, true);
                }
            });

            if let Some(ghost) = app.get_webview_window("ghost_cursor") {
                let _ = ghost.set_ignore_cursor_events(true);
            }

            if let (Ok(orb_item), Ok(live_item), Ok(stealth_item), Ok(quit_item)) = (
                MenuItem::with_id(app, "orb", "Toggle Orb Commander (Alt+`)", true, None::<&str>),
                MenuItem::with_id(app, "live", "Toggle Live Commander", true, None::<&str>),
                MenuItem::with_id(app, "stealth", "Toggle Stealth (Hide from Screen Share)", true, None::<&str>),
                MenuItem::with_id(app, "quit", "Quit HarkOS", true, None::<&str>),
            ) {
                if let Ok(menu) = Menu::with_items(app, &[&orb_item, &live_item, &stealth_item, &quit_item]) {
                    let mut tray_builder = TrayIconBuilder::new()
                        .tooltip("HarkOS Orb (Alt+`)")
                        .menu(&menu)
                        .on_menu_event(|app, event| match event.id.as_ref() {
                            "orb" => {
                                let _ = set_window_visible(app, "orb", None, true);
                            }
                            "live" => {
                                if let Some(win) = app.get_webview_window("orb") {
                                    let _ = win.show();
                                    let _ = win.eval("window.dispatchEvent(new CustomEvent('hark:toggle-live'))");
                                }
                            }
                            "stealth" => {
                                let next = !STEALTH_MODE.load(Ordering::SeqCst);
                                apply_stealth(app, next);
                            }
                            "quit" => {
                                let _ = hark_core::live::session::global_manager().stop();
                                app.exit(0);
                            }
                            _ => {}
                        })
                        .on_tray_icon_event(|tray, event| {
                            if let TrayIconEvent::Click {
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                ..
                            } = event
                            {
                                let _ = set_window_visible(tray.app_handle(), "orb", None, true);
                            }
                        });

                    if let Some(icon) = app.default_window_icon() {
                        tray_builder = tray_builder.icon(icon.clone());
                    }
                    let _ = tray_builder.build(app);
                }
            }
            show_orb_bottom_right(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if window.label() == "ghost_cursor" {
                    let _ = window.set_ignore_cursor_events(true);
                }
                let _ = window.hide();
            }
            WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) if window.label() == "orb" => {
                let path_strs: Vec<String> = paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                if let Ok(json_paths) = serde_json::to_string(&path_strs) {
                    if let Some(wv) = window.app_handle().get_webview_window("orb") {
                        let js = format!(
                            "window.dispatchEvent(new CustomEvent('hark:native-drop', {{ detail: {json_paths} }}))"
                        );
                        let _ = wv.eval(&js);
                    }
                }
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("error while building HarkOS desktop app");

    app.run(|_app_handle, _event| {});
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_ping_round_trips_in_process() {
        let out = core_call_inner("core.ping".to_string(), None).expect("ping");
        assert_eq!(out["pong"], true);
        assert_eq!(out["protocol"], hark_core::pipe::PROTOCOL_VERSION);
    }

    #[test]
    fn unknown_core_method_is_an_error_not_a_default() {
        let err = core_call_inner("does.not.exist".to_string(), Some(serde_json::json!({}))).unwrap_err();
        assert!(err.contains("unknown method"), "unexpected error: {err}");
    }

    #[test]
    fn tool_call_reaches_rust_tools_in_process() {
        let out = core_call_inner(
            "tool.call".to_string(),
            Some(serde_json::json!({
                "name": "self_inspect",
                "args": { "action": "status" }
            })),
        )
        .expect("tool.call");
        assert_eq!(out["status"], serde_json::json!("ok"));
    }

    #[test]
    fn key_pool_status_does_not_leak_secrets() {
        let st = get_key_pool_status();
        let text = st.to_string();
        assert!(!text.contains("AIza"), "key pool status must never leak API keys");
        assert!(st.get("ready").and_then(|v| v.as_bool()).is_some());
    }
}
