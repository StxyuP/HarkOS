use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static STEALTH_MODE: AtomicBool = AtomicBool::new(false);
static CORE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    DragDropEvent, Manager, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

fn ensure_writable_data_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            candidates.push(PathBuf::from(local).join("HarkOS"));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("data"));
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

fn show_main(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_content_protected(STEALTH_MODE.load(Ordering::SeqCst));
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn toggle_main_window(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        if win.is_visible().unwrap_or(false) {
            let _ = win.hide();
        } else {
            show_main(app);
        }
    }
}

fn set_window_visible(app: &tauri::AppHandle, label: &str, enabled: Option<bool>, focus: bool) -> Result<bool, String> {
    let win = app
        .get_webview_window(label)
        .ok_or_else(|| format!("{} window not available", label))?;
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

#[tauri::command]
fn show_main_window(app: tauri::AppHandle) {
    show_main(&app);
}

#[tauri::command]
fn toggle_native_orb(app: tauri::AppHandle, enabled: Option<bool>) -> Result<bool, String> {
    set_window_visible(&app, "orb", enabled, false)
}

#[tauri::command]
fn toggle_native_hud(app: tauri::AppHandle, enabled: Option<bool>) -> Result<bool, String> {
    set_window_visible(&app, "hud", enabled, true)
}

#[tauri::command]
fn toggle_native_dictate(app: tauri::AppHandle, enabled: Option<bool>) -> Result<bool, String> {
    set_window_visible(&app, "dictate", enabled, false)
}

#[tauri::command]
fn toggle_quick_pill(app: tauri::AppHandle, enabled: Option<bool>) -> Result<bool, String> {
    set_window_visible(&app, "quickpill", enabled, true)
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
    let win = app
        .get_webview_window("ghost_cursor")
        .ok_or_else(|| "ghost_cursor window not available".to_string())?;
    let _ = win.set_ignore_cursor_events(true);
    let _ = win.set_content_protected(STEALTH_MODE.load(Ordering::SeqCst));
    let _ = win.show();
    let payload = serde_json::json!({
        "x": x,
        "y": y,
        "label": label.unwrap_or_default(),
        "mood": mood.unwrap_or_else(|| "amber".to_string()),
        "click": click.unwrap_or(false),
    });
    if let Ok(json_str) = serde_json::to_string(&payload) {
        let js = format!("window.dispatchEvent(new CustomEvent('hark:ghost-cursor', {{ detail: {json_str} }}))");
        let _ = win.eval(&js);
    }
    Ok(true)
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

fn show_orb_bottom_right(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("orb") {
        if let Ok(Some(mon)) = win.primary_monitor() {
            let size = mon.size();
            let scale = mon.scale_factor();
            let logical_w = size.width as f64 / scale;
            let logical_h = size.height as f64 / scale;
            let target_x = (logical_w - 468.0).max(0.0);
            let target_y = (logical_h - 428.0).max(0.0);
            let _ = win.set_position(tauri::LogicalPosition::new(target_x, target_y));
        }
        let _ = win.set_content_protected(STEALTH_MODE.load(Ordering::SeqCst));
        let _ = win.show();
    }
}

#[tauri::command]
fn window_minimize(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        win.minimize().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn window_toggle_maximize(app: tauri::AppHandle) -> Result<bool, String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "main window not available".to_string())?;
    let is_max = win.is_maximized().unwrap_or(false);
    if is_max {
        win.unmaximize().map_err(|e| e.to_string())?;
    } else {
        win.maximize().map_err(|e| e.to_string())?;
    }
    Ok(!is_max)
}

#[tauri::command]
fn window_hide(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        win.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn set_always_on_top(app: tauri::AppHandle, enabled: bool) -> Result<bool, String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "main window not available".to_string())?;
    win.set_always_on_top(enabled).map_err(|e| e.to_string())?;
    Ok(enabled)
}

fn apply_stealth(app: &tauri::AppHandle, enabled: bool) -> bool {
    STEALTH_MODE.store(enabled, Ordering::SeqCst);
    for label in ["main", "orb", "hud", "dictate", "ghost_cursor", "quickpill"] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.set_content_protected(enabled);
        }
    }
    if let Some(hud) = app.get_webview_window("hud") {
        let js = format!(
            "window.dispatchEvent(new CustomEvent('hark:stealth-changed', {{ detail: {} }}))",
            enabled
        );
        let _ = hud.eval(&js);
    }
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

/// Every UI call goes straight into the core; there is no socket and no child process.
fn core_call_inner(method: String, params: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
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

/// One-line receipt summary for the orb pill.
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
            "window.dispatchEvent(new CustomEvent('hark:core-event', {{ detail: {} }}))",
            js_detail
        );
        for label in ["orb", "main"] {
            if let Some(win) = app.get_webview_window(label) {
                let _ = win.eval(&js);
            }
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
                emit_core_event(&app_clone, &ev.to_orb_json());
            }
        });
    Ok(out)
}

#[tauri::command]
fn live_status() -> serde_json::Value {
    hark_core::live::session::global_manager().status()
}

#[tauri::command]
fn live_start(
    app: tauri::AppHandle,
    params: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    start_native_live_with_ui(&app, params.as_ref())
}

#[tauri::command]
fn live_stop(app: tauri::AppHandle) -> serde_json::Value {
    let out = hark_core::live::session::global_manager().stop();
    emit_core_event(
        &app,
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
fn core_call(
    app: tauri::AppHandle,
    method: String,
    params: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    if method == "live.start" {
        return start_native_live_with_ui(&app, params.as_ref());
    }
    if method == "live.stop" {
        return Ok(live_stop(app));
    }
    let out = core_call_inner(method, params)?;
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

#[tauri::command]
fn get_system_audio_info() -> serde_json::Value {
    serde_json::json!({
        "supported": true,
        "platform": "windows",
        "loopback": "wasapi"
    })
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
            show_main_window,
            toggle_native_orb,
            toggle_native_hud,
            toggle_native_dictate,
            toggle_quick_pill,
            ghost_cursor_move,
            ghost_cursor_hide,
            window_minimize,
            window_toggle_maximize,
            window_hide,
            set_always_on_top,
            set_stealth_mode,
            get_stealth_mode,
            core_status,
            core_call,
            live_status,
            live_start,
            live_stop,
            get_desktop_runtime,
            get_system_audio_info
        ])
        .setup(|app| {
            // Native 2-key primary shortcut: Alt+` toggles the Orb Commander
            let _ = app.global_shortcut().on_shortcut("Alt+Backquote", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = set_window_visible(app, "orb", None, true);
                }
            });
            let _ = app.global_shortcut().on_shortcut("Ctrl+Shift+H", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    toggle_main_window(app);
                }
            });
            let _ = app.global_shortcut().on_shortcut("Alt+Space", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = set_window_visible(app, "hud", None, true);
                }
            });
            let _ = app.global_shortcut().on_shortcut("Alt+Shift+D", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = set_window_visible(app, "dictate", None, false);
                }
            });
            let _ = app.global_shortcut().on_shortcut("Alt+Q", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = set_window_visible(app, "quickpill", None, true);
                }
            });

            if let Some(ghost) = app.get_webview_window("ghost_cursor") {
                let _ = ghost.set_ignore_cursor_events(true);
            }

            if let (Ok(orb_item), Ok(open_item), Ok(hud_item), Ok(dictate_item), Ok(quickpill_item), Ok(stealth_item), Ok(quit_item)) = (
                MenuItem::with_id(app, "orb", "Toggle Orb Commander (Alt+`)", true, None::<&str>),
                MenuItem::with_id(app, "open", "Open Full Window", true, None::<&str>),
                MenuItem::with_id(app, "hud", "Toggle Mini HUD", true, None::<&str>),
                MenuItem::with_id(app, "dictate", "Toggle Dictate Pill", true, None::<&str>),
                MenuItem::with_id(app, "quickpill", "Quick Actions (Alt+Q)", true, None::<&str>),
                MenuItem::with_id(app, "stealth", "Toggle Stealth (Hide from Screen Share)", true, None::<&str>),
                MenuItem::with_id(app, "quit", "Quit HarkOS", true, None::<&str>),
            ) {
                if let Ok(menu) = Menu::with_items(app, &[&orb_item, &open_item, &hud_item, &dictate_item, &quickpill_item, &stealth_item, &quit_item]) {
                    let mut tray_builder = TrayIconBuilder::new()
                        .tooltip("HarkOS Orb (Alt+`)")
                        .menu(&menu)
                        .on_menu_event(|app, event| match event.id.as_ref() {
                            "orb" => { let _ = set_window_visible(app, "orb", None, true); }
                            "open" => show_main(app),
                            "hud" => { let _ = set_window_visible(app, "hud", None, true); }
                            "dictate" => { let _ = set_window_visible(app, "dictate", None, false); }
                            "quickpill" => { let _ = set_window_visible(app, "quickpill", None, true); }
                            "stealth" => {
                                let next = !STEALTH_MODE.load(Ordering::SeqCst);
                                apply_stealth(app, next);
                            }
                            "quit" => {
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
            // Orb-as-Commander startup: show only the floating Orb at bottom-right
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
            WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. })
                if window.label() == "main" || window.label() == "orb" =>
            {
                let path_strs: Vec<String> = paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                if let Ok(json_paths) = serde_json::to_string(&path_strs) {
                    if let Some(wv) = window.app_handle().get_webview_window(window.label()) {
                        let js = format!(
                            "window.dispatchEvent(new CustomEvent('hark:native-drop', {{ detail: {} }}))",
                            json_paths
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
}
