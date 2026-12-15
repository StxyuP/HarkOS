use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
static STEALTH_MODE: AtomicBool = AtomicBool::new(false);
static NATIVE_TOKEN: OnceLock<String> = OnceLock::new();

fn native_token() -> &'static str {
    NATIVE_TOKEN.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();
        let addr = (&nanos as *const u128) as usize;
        let mut h1 = DefaultHasher::new();
        nanos.hash(&mut h1);
        pid.hash(&mut h1);
        let mut h2 = DefaultHasher::new();
        addr.hash(&mut h2);
        (nanos ^ 0x9E37_79B9_7F4A_7C15).hash(&mut h2);
        format!("{:016x}{:016x}", h1.finish(), h2.finish())
    })
}

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    DragDropEvent, Manager, RunEvent, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

const HARK_PORT: u16 = 7865;

struct BackendChild(Mutex<Option<Child>>);

fn is_backend_listening() -> bool {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), HARK_PORT);
    TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok()
}

fn find_hark_serve() -> Option<PathBuf> {
    if let Ok(root) = std::env::var("HARK_ROOT") {
        let p = PathBuf::from(root).join("hark_serve.py");
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().take(6) {
            let candidate = ancestor.join("hark_serve.py");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors().take(4) {
            let candidate = ancestor.join("hark_serve.py");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let ws = PathBuf::from(&profile).join("Workspace").join("hark").join("hark_serve.py");
        if ws.is_file() {
            return Some(ws);
        }
    }
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let bundled = PathBuf::from(&local_app).join("HarkOS").join("backend").join("hark_serve.py");
        if bundled.is_file() {
            return Some(bundled);
        }
    }
    None
}

fn find_bundled_engine() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for candidate in [
                dir.join("hark-engine.exe"),
                dir.join("resources").join("hark-engine.exe"),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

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

fn spawn_backend() -> Option<Child> {
    if is_backend_listening() {
        return None;
    }
    if let Some(engine_exe) = find_bundled_engine() {
        let workdir = engine_exe.parent()?.to_path_buf();
        let mut cmd = Command::new(&engine_exe);
        cmd.arg("--port")
            .arg(HARK_PORT.to_string())
            .arg("--native-app")
            .env("HARK_NATIVE_TOKEN", native_token())
            .current_dir(&workdir);
        if let Some(data_dir) = ensure_writable_data_dir() {
            let tmp_dir = data_dir.join("tmp");
            let env_tmp = if std::fs::create_dir_all(&tmp_dir).is_ok() {
                tmp_dir
            } else {
                data_dir
            };
            cmd.env("TEMP", &env_tmp).env("TMP", &env_tmp);
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Ok(child) = cmd.spawn() {
            return Some(child);
        }
    }
    let script = find_hark_serve()?;
    let workdir = script.parent()?.to_path_buf();
    let mut cmd = Command::new("python");
    cmd.arg(&script)
        .arg("--port")
        .arg(HARK_PORT.to_string())
        .arg("--native-app")
        .env("HARK_NATIVE_TOKEN", native_token())
        .current_dir(&workdir);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.spawn().ok()
}

fn stop_backend(state: &BackendChild) {
    let mut guard = match state.0.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(mut child) = guard.take() {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let pid = child.id().to_string();
            let _ = Command::new("taskkill")
                .args(["/PID", &pid, "/T", "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
        let _ = child.kill();
        let _ = child.wait();
    }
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
fn set_lasso_visible(app: tauri::AppHandle, visible: bool) -> Result<bool, String> {
    let win = app
        .get_webview_window("lasso")
        .ok_or_else(|| "lasso window not available".to_string())?;
    let _ = win.set_ignore_cursor_events(true);
    if visible {
        let _ = win.show();
    } else {
        let _ = win.hide();
    }
    Ok(visible)
}

#[tauri::command]
fn start_region_snip(app: tauri::AppHandle) -> Result<bool, String> {
    let win = app
        .get_webview_window("lasso")
        .ok_or_else(|| "lasso window not available".to_string())?;
    let _ = win.set_ignore_cursor_events(false);
    let _ = win.show();
    let _ = win.set_focus();
    let _ = win.eval("window.dispatchEvent(new CustomEvent('hark:start-snip'))");
    Ok(true)
}

#[tauri::command]
fn end_region_snip(app: tauri::AppHandle) -> Result<bool, String> {
    let win = app
        .get_webview_window("lasso")
        .ok_or_else(|| "lasso window not available".to_string())?;
    let _ = win.set_ignore_cursor_events(true);
    let _ = win.hide();
    Ok(true)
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
    for label in ["main", "orb", "hud", "dictate", "lasso", "quickpill"] {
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
fn get_native_token() -> String {
    native_token().to_string()
}

#[tauri::command]
fn get_desktop_runtime() -> serde_json::Value {
    serde_json::json!({
        "native": true,
        "version": env!("CARGO_PKG_VERSION"),
        "port": HARK_PORT,
        "bundled_engine": find_bundled_engine().is_some()
    })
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
        .manage(BackendChild(Mutex::new(None)))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            show_main_window,
            toggle_native_orb,
            toggle_native_hud,
            toggle_native_dictate,
            toggle_quick_pill,
            set_lasso_visible,
            start_region_snip,
            end_region_snip,
            window_minimize,
            window_toggle_maximize,
            window_hide,
            set_always_on_top,
            set_stealth_mode,
            get_stealth_mode,
            get_native_token,
            get_desktop_runtime,
            get_system_audio_info
        ])
        .setup(|app| {
            let child = spawn_backend();
            if let Ok(mut guard) = app.state::<BackendChild>().0.lock() {
                *guard = child;
            }

            if let Some(lasso) = app.get_webview_window("lasso") {
                let _ = lasso.set_ignore_cursor_events(true);
            }

            // Silent backend watchdog: revive local engine if it exits unexpectedly
            let app_handle_wd = app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(5));
                if SHUTTING_DOWN.load(Ordering::SeqCst) {
                    break;
                }
                if is_backend_listening() {
                    continue;
                }
                let backend_state = app_handle_wd.state::<BackendChild>();
                let mut guard = match backend_state.0.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let needs_restart = match guard.as_mut() {
                    Some(c) => matches!(c.try_wait(), Ok(Some(_))),
                    None => true,
                };
                if needs_restart && !SHUTTING_DOWN.load(Ordering::SeqCst) {
                    *guard = spawn_backend();
                }
            });

            // Native global hotkeys (best-effort; never crash if another app owns a combo)
            let _ = app.global_shortcut().on_shortcut("Ctrl+Shift+H", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    toggle_main_window(app);
                }
            });
            let _ = app.global_shortcut().on_shortcut("Alt+Shift+O", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = set_window_visible(app, "orb", None, false);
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
            let _ = app.global_shortcut().on_shortcut("Alt+Shift+S", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = start_region_snip(app.clone());
                }
            });
            let _ = app.global_shortcut().on_shortcut("Alt+Q", |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let _ = set_window_visible(app, "quickpill", None, true);
                }
            });

            if let (Ok(open_item), Ok(hud_item), Ok(orb_item), Ok(dictate_item), Ok(quickpill_item), Ok(snip_item), Ok(stealth_item), Ok(quit_item)) = (
                MenuItem::with_id(app, "open", "Open HarkOS", true, None::<&str>),
                MenuItem::with_id(app, "hud", "Toggle Mini HUD", true, None::<&str>),
                MenuItem::with_id(app, "orb", "Toggle Floating Orb", true, None::<&str>),
                MenuItem::with_id(app, "dictate", "Toggle Dictate Pill", true, None::<&str>),
                MenuItem::with_id(app, "quickpill", "Quick Actions (Alt+Q)", true, None::<&str>),
                MenuItem::with_id(app, "snip", "Region Snip & OCR (Alt+Shift+S)", true, None::<&str>),
                MenuItem::with_id(app, "stealth", "Toggle Stealth (Hide from Screen Share)", true, None::<&str>),
                MenuItem::with_id(app, "quit", "Quit HarkOS", true, None::<&str>),
            ) {
                if let Ok(menu) = Menu::with_items(app, &[&open_item, &hud_item, &orb_item, &dictate_item, &quickpill_item, &snip_item, &stealth_item, &quit_item]) {
                    let mut tray_builder = TrayIconBuilder::new()
                        .tooltip("HarkOS")
                        .menu(&menu)
                        .on_menu_event(|app, event| match event.id.as_ref() {
                            "open" => show_main(app),
                            "hud" => { let _ = set_window_visible(app, "hud", None, true); }
                            "orb" => { let _ = set_window_visible(app, "orb", None, false); }
                            "dictate" => { let _ = set_window_visible(app, "dictate", None, false); }
                            "quickpill" => { let _ = set_window_visible(app, "quickpill", None, true); }
                            "snip" => { let _ = start_region_snip(app.clone()); }
                            "stealth" => {
                                let next = !STEALTH_MODE.load(Ordering::SeqCst);
                                apply_stealth(app, next);
                            }
                            "quit" => {
                                SHUTTING_DOWN.store(true, Ordering::SeqCst);
                                stop_backend(&app.state::<BackendChild>());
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
                                show_main(tray.app_handle());
                            }
                        });

                    if let Some(icon) = app.default_window_icon() {
                        tray_builder = tray_builder.icon(icon.clone());
                    }
                    let _ = tray_builder.build(app);
                }
            }
            show_main(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if window.label() == "lasso" {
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

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            SHUTTING_DOWN.store(true, Ordering::SeqCst);
            stop_backend(&app_handle.state::<BackendChild>());
        }
    });
}
