use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::Duration;

use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager, RunEvent, WindowEvent,
};

const HARK_PORT: u16 = 7865;

struct BackendChild(Mutex<Option<Child>>);

fn is_backend_listening() -> bool {
    TcpStream::connect_timeout(
        &format!("127.0.0.1:{}", HARK_PORT).parse().unwrap(),
        Duration::from_millis(120),
    )
    .is_ok()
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
    None
}

fn spawn_backend() -> Option<Child> {
    if is_backend_listening() {
        return None;
    }
    let script = find_hark_serve()?;
    let workdir = script.parent()?.to_path_buf();
    let mut cmd = Command::new("python");
    cmd.arg(&script)
        .arg("--port")
        .arg(HARK_PORT.to_string())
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
    if let Ok(mut guard) = state.0.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .manage(BackendChild(Mutex::new(None)))
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
        }))
        .setup(|app| {
            let child = spawn_backend();
            if let Ok(mut guard) = app.state::<BackendChild>().0.lock() {
                *guard = child;
            }

            let open_item = MenuItem::with_id(app, "open", "Open HarkOS", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit HarkOS", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::new()
                .tooltip("HarkOS")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main(app),
                    "quit" => {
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
            let _ = tray_builder.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building HarkOS desktop app");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            stop_backend(&app_handle.state::<BackendChild>());
        }
    });
}
