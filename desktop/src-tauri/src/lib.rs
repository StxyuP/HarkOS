mod app_settings;
mod core_bridge;
mod ghost_cursor;
mod orb_window;

use std::path::PathBuf;

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    DragDropEvent, Manager, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

pub(crate) fn ensure_writable_data_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            candidates.push(PathBuf::from(local).join("HarkOS"));
        }
    }
    candidates.push(std::env::temp_dir().join("HarkOS"));
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            candidates.push(PathBuf::from(profile).join("AppData").join("LocalLow").join("HarkOS"));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(".harkos-data"));
        }
    }
    let probe_name = format!(".write_probe_{}", std::process::id());
    for dir in candidates {
        let wv2 = dir.join("wv2_v2");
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

fn runtime_log_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return Some(dir.join("harkos-runtime.log"));
        }
    }
    ensure_writable_data_dir().map(|d| d.join("runtime.log"))
}

pub(crate) fn append_runtime_log(line: &str) {
    if let Some(path) = runtime_log_path() {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            use std::io::Write;
            let _ = writeln!(f, "{line}");
        }
    }
}

#[tauri::command]
fn report_client_diag(event: String, detail: String) {
    append_runtime_log(&format!("[client] {event}: {detail}"));
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if let Some(log_path) = runtime_log_path() {
        let _ = std::fs::write(
            &log_path,
            format!(
                "[boot] pid={} exe={:?} HarkOS starting\n",
                std::process::id(),
                std::env::current_exe().ok()
            ),
        );
    }
    std::panic::set_hook(Box::new(|info| {
        append_runtime_log(&format!("[PANIC] {info}"));
    }));

    if let Some(data_dir) = ensure_writable_data_dir() {
        if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
            let wv2_dir = data_dir.join("wv2_v2");
            let _ = std::fs::create_dir_all(&wv2_dir);
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &wv2_dir);
        }
        append_runtime_log(&format!("[boot] wv2={:?}", std::env::var_os("WEBVIEW2_USER_DATA_FOLDER")));
    } else {
        append_runtime_log("[boot] WARN: no writable data dir found");
    }

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            report_client_diag,
            app_settings::get_app_settings,
            app_settings::save_app_settings,
            orb_window::toggle_native_orb,
            orb_window::set_orb_bounds,
            orb_window::start_orb_drag,
            orb_window::set_stealth_mode,
            orb_window::get_stealth_mode,
            ghost_cursor::ghost_cursor_move,
            ghost_cursor::ghost_cursor_hide,
            core_bridge::get_key_pool_status,
            core_bridge::core_status,
            core_bridge::core_call,
            core_bridge::live_status,
            core_bridge::live_start,
            core_bridge::live_stop,
            core_bridge::get_desktop_runtime,
            core_bridge::quit_app,
            core_bridge::dictate_start,
            core_bridge::dictate_stop,
            core_bridge::dictate_status,
            orb_window::get_orb_space,
            app_settings::test_safety_reviewer
        ])
        .setup(|app| {
            // Primary 2-key global shortcut: Alt+` toggles the Orb Commander
            let sc_res = app.global_shortcut().on_shortcut("Alt+Backquote", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = orb_window::set_window_visible(app, "orb", None, true);
                }
            });
            append_runtime_log(&format!("[setup] shortcut Alt+Backquote: {:?}", sc_res.is_ok()));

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
                                let _ = orb_window::set_window_visible(app, "orb", None, true);
                            }
                            "live" => {
                                if let Some(win) = app.get_webview_window("orb") {
                                    let _ = win.show();
                                    let _ = win.eval("window.dispatchEvent(new CustomEvent('hark:toggle-live'))");
                                }
                            }
                            "stealth" => {
                                orb_window::apply_stealth(app, !orb_window::is_stealth());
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
                                let _ = orb_window::set_window_visible(tray.app_handle(), "orb", None, true);
                            }
                        });

                    if let Some(icon) = app.default_window_icon() {
                        tray_builder = tray_builder.icon(icon.clone());
                    }
                    let _ = tray_builder.build(app);
                }
            }
            let boot_cfg = app_settings::init_on_boot(app.handle());
            append_runtime_log(&format!(
                "[setup] settings live_model={} vision_model={} voice={} stealth={}",
                boot_cfg.live_model, boot_cfg.vision_model, boot_cfg.voice, boot_cfg.stealth
            ));
            orb_window::show_orb_bottom_right(app.handle());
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
        let out = core_bridge::core_call_inner("core.ping".to_string(), None).expect("ping");
        assert_eq!(out["pong"], true);
        assert_eq!(out["protocol"], hark_core::pipe::PROTOCOL_VERSION);
    }

    #[test]
    fn unknown_core_method_is_an_error_not_a_default() {
        let err = core_bridge::core_call_inner("does.not.exist".to_string(), Some(serde_json::json!({}))).unwrap_err();
        assert!(err.contains("unknown method"), "unexpected error: {err}");
    }

    #[test]
    fn tool_call_reaches_rust_tools_in_process() {
        let out = core_bridge::core_call_inner(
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
        let st = core_bridge::get_key_pool_status();
        let text = st.to_string();
        assert!(!text.contains("AIza"), "key pool status must never leak API keys");
        assert!(st.get("ready").and_then(|v| v.as_bool()).is_some());
    }
}
