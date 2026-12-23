mod app_settings;
mod core_bridge;
mod ghost_cursor;
mod native_orb;
mod orb_window;

use std::path::PathBuf;

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    DragDropEvent, Manager, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

/// Resolves and caches the first writable app data directory, honoring `HARK_HOME` for isolated runs.
pub(crate) fn ensure_writable_data_dir() -> Option<PathBuf> {
    static CACHED_DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    CACHED_DIR
        .get_or_init(|| {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Ok(hark_home) = std::env::var("HARK_HOME") {
                if !hark_home.trim().is_empty() {
                    candidates.push(PathBuf::from(hark_home));
                }
            }
            if let Ok(local) = std::env::var("LOCALAPPDATA") {
                if !local.trim().is_empty() {
                    candidates.push(PathBuf::from(local).join("HarkOS"));
                }
            }
            candidates.push(std::env::temp_dir().join("HarkOS"));
            if let Ok(profile) = std::env::var("USERPROFILE") {
                if !profile.trim().is_empty() {
                    candidates.push(
                        PathBuf::from(profile)
                            .join("AppData")
                            .join("LocalLow")
                            .join("HarkOS"),
                    );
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
        })
        .clone()
}

fn runtime_log_path() -> Option<PathBuf> {
    static CACHED_LOG: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    CACHED_LOG
        .get_or_init(|| {
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    return Some(dir.join("harkos-runtime.log"));
                }
            }
            ensure_writable_data_dir().map(|d| d.join("runtime.log"))
        })
        .clone()
}

pub(crate) fn append_runtime_log(line: &str) {
    if let Some(path) = runtime_log_path() {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            use std::io::Write;
            let safe = hark_core::policy::redact_secrets(line);
            let _ = writeln!(f, "{safe}");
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
            app_settings::get_settings_catalog,
            app_settings::preview_persona_prompt,
            app_settings::list_api_keys,
            app_settings::add_api_key,
            app_settings::remove_api_key,
            app_settings::get_privacy_excludes,
            app_settings::save_privacy_excludes,
            orb_window::toggle_native_orb,
            orb_window::set_orb_bounds,
            orb_window::move_orb_by,
            orb_window::orb_ready_show,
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
            app_settings::set_dictate_prefs,
            app_settings::test_safety_reviewer,
            native_orb::start_native_dcomp_orb,
            native_orb::stop_native_dcomp_orb,
            native_orb::set_display_mode,
            native_orb::get_display_mode,
            native_orb::native_dcomp_orb_status
        ])
        .setup(|app| {
            // Primary global shortcut: Alt+Backquote (fallback Ctrl+Alt+H) toggles the Orb Commander
            let orb_sc = app.global_shortcut().on_shortcut("Alt+Backquote", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = orb_window::set_window_visible(app, "orb", None, true);
                }
            });
            let orb_hotkey_label = if orb_sc.is_ok() {
                append_runtime_log("[setup] shortcut Alt+Backquote: ok");
                "Alt+`"
            } else {
                append_runtime_log(&format!("[setup] shortcut Alt+Backquote failed: {:?}", orb_sc.err()));
                let fb = app.global_shortcut().on_shortcut("Ctrl+Alt+H", |app, _shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        let _ = orb_window::set_window_visible(app, "orb", None, true);
                    }
                });
                append_runtime_log(&format!("[setup] shortcut fallback Ctrl+Alt+H: {:?}", fb.is_ok()));
                if fb.is_ok() { "Ctrl+Alt+H" } else { "Tray" }
            };

            // Global Live Dictate shortcut: Alt+Shift+D (fallback Ctrl+Alt+D) — never steals cursor focus
            let dict_sc = app.global_shortcut().on_shortcut("Alt+Shift+D", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    if let Some(win) = app.get_webview_window("orb") {
                        let _ = win.eval("window.dispatchEvent(new CustomEvent('hark:toggle-dictate'))");
                    }
                }
            });
            let dict_hotkey_label = if dict_sc.is_ok() {
                append_runtime_log("[setup] shortcut Alt+Shift+D (dictate): ok");
                "Alt+Shift+D"
            } else {
                append_runtime_log(&format!("[setup] shortcut Alt+Shift+D failed: {:?}", dict_sc.err()));
                let fb = app.global_shortcut().on_shortcut("Ctrl+Alt+D", |app, _shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        if let Some(win) = app.get_webview_window("orb") {
                            let _ = win.eval("window.dispatchEvent(new CustomEvent('hark:toggle-dictate'))");
                        }
                    }
                });
                append_runtime_log(&format!("[setup] shortcut fallback Ctrl+Alt+D (dictate): {:?}", fb.is_ok()));
                if fb.is_ok() { "Ctrl+Alt+D" } else { "Orb" }
            };

            if let Some(ghost) = app.get_webview_window("ghost_cursor") {
                let _ = ghost.set_ignore_cursor_events(true);
            }

            if let (Ok(orb_item), Ok(live_item), Ok(dictate_item), Ok(stealth_item), Ok(quit_item)) = (
                MenuItem::with_id(app, "orb", format!("Toggle Orb Commander ({orb_hotkey_label})"), true, None::<&str>),
                MenuItem::with_id(app, "live", "Toggle Live Commander", true, None::<&str>),
                MenuItem::with_id(app, "dictate", format!("Toggle Live Dictate ({dict_hotkey_label})"), true, None::<&str>),
                MenuItem::with_id(app, "stealth", "Toggle Stealth (Hide from Screen Share)", true, None::<&str>),
                MenuItem::with_id(app, "quit", "Quit HarkOS", true, None::<&str>),
            ) {
                if let Ok(menu) = Menu::with_items(app, &[&orb_item, &live_item, &dictate_item, &stealth_item, &quit_item]) {
                    let mut tray_builder = TrayIconBuilder::new()
                        .tooltip(format!("HarkOS Orb ({orb_hotkey_label})"))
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
                            "dictate" => {
                                if let Some(win) = app.get_webview_window("orb") {
                                    let _ = win.eval("window.dispatchEvent(new CustomEvent('hark:toggle-dictate'))");
                                }
                            }
                            "stealth" => {
                                orb_window::apply_stealth(app, !orb_window::is_stealth());
                            }
                            "quit" => {
                                let _ = hark_core::live::session::global_manager().stop();
                                let _ = hark_core::live::dictate::global_dictate_manager().stop();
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
            let boot_mode = native_orb::DisplayMode::from_str_loose(&boot_cfg.display_mode);
            native_orb::set_mode(boot_mode);
            native_orb::set_stealth(boot_cfg.stealth);
            append_runtime_log(&format!(
                "[setup] settings live_model={} vision_model={} voice={} stealth={} display_mode={}",
                boot_cfg.live_model,
                boot_cfg.vision_model,
                boot_cfg.voice,
                boot_cfg.stealth,
                boot_mode.as_str()
            ));
            orb_window::prepare_orb_bottom_right(app.handle());
            if boot_mode != native_orb::DisplayMode::Headless {
                let fallback_app = app.handle().clone();
                let _ = std::thread::Builder::new()
                    .name("hark-orb-reveal-fallback".to_string())
                    .spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(1200));
                        if let Some(win) = fallback_app.get_webview_window("orb") {
                            if !win.is_visible().unwrap_or(false) {
                                let _ = orb_window::orb_ready_show(fallback_app.clone());
                            }
                        }
                    });
            } else {
                append_runtime_log("[setup] starting in headless tray mode (0% GPU orb)");
            }
            let ev_app = app.handle().clone();
            let ev_rx = hark_core::events::subscribe();
            let _ = std::thread::Builder::new()
                .name("hark-events-ui-bridge".to_string())
                .spawn(move || {
                    while let Ok(ev) = ev_rx.recv() {
                        append_runtime_log(&format!(
                            "[event] kind={} source={} title={}",
                            ev.kind, ev.source, ev.title
                        ));
                        core_bridge::emit_core_event(&ev_app, &ev.to_orb_json());
                    }
                });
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

    app.run(|_app_handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            let _ = hark_core::live::session::global_manager().stop();
            let _ = hark_core::live::dictate::global_dictate_manager().stop();
        }
    });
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
