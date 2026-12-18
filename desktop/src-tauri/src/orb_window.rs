use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{LogicalPosition, LogicalSize, Manager};

use crate::core_bridge::emit_core_event;

static STEALTH_MODE: AtomicBool = AtomicBool::new(false);
static ORB_EXPANDED: AtomicBool = AtomicBool::new(false);

const ORB_COMPACT_W: f64 = 176.0;
const ORB_COMPACT_H: f64 = 176.0;
const ORB_EXPANDED_W: f64 = 460.0;
const ORB_EXPANDED_H: f64 = 388.0;

pub fn is_stealth() -> bool {
    STEALTH_MODE.load(Ordering::SeqCst)
}

pub fn set_window_visible(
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
        let _ = win.set_content_protected(is_stealth());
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

#[cfg(windows)]
fn clear_dwm_border(win: &tauri::WebviewWindow) {
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            dw_attribute: u32,
            pv_attribute: *const std::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_COLOR_NONE: u32 = 0xFFFFFFFE;
    if let Ok(hwnd) = win.hwnd() {
        let color = DWMWA_COLOR_NONE;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd.0 as isize,
                DWMWA_BORDER_COLOR,
                (&color as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[cfg(not(windows))]
fn clear_dwm_border(_win: &tauri::WebviewWindow) {}

pub fn show_orb_bottom_right(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("orb") {
        ORB_EXPANDED.store(false, Ordering::SeqCst);
        let _ = win.set_shadow(false);
        clear_dwm_border(&win);
        let _ = win.set_size(LogicalSize::new(ORB_COMPACT_W, ORB_COMPACT_H));
        if let Ok(Some(mon)) = win.primary_monitor() {
            let pos = mon.position();
            let size = mon.size();
            let scale = mon.scale_factor();
            let logical_x = pos.x as f64 / scale;
            let logical_y = pos.y as f64 / scale;
            let logical_w = size.width as f64 / scale;
            let logical_h = size.height as f64 / scale;
            let target_x = (logical_x + logical_w - ORB_COMPACT_W - 12.0).max(logical_x);
            let target_y = (logical_y + logical_h - ORB_COMPACT_H - 54.0).max(logical_y);
            let _ = win.set_position(LogicalPosition::new(target_x, target_y));
        }
        let _ = win.set_content_protected(is_stealth());
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

pub fn apply_stealth(app: &tauri::AppHandle, enabled: bool) -> bool {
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

/// Resizes the Orb window between compact (176x176) and expanded (460x388) while keeping bottom-right pinned.
#[tauri::command]
pub fn set_orb_bounds(app: tauri::AppHandle, expanded: bool) -> Result<bool, String> {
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
    let mut new_x = (old_pos.0 + old_w - new_w).max(8.0);
    let mut new_y = (old_pos.1 + old_h - new_h).max(8.0);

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

    if expanded {
        let _ = win.set_position(LogicalPosition::new(new_x, new_y));
        let _ = win.set_size(LogicalSize::new(new_w, new_h));
    } else {
        let _ = win.set_size(LogicalSize::new(new_w, new_h));
        let _ = win.set_position(LogicalPosition::new(new_x, new_y));
    }
    Ok(expanded)
}

#[tauri::command]
pub fn start_orb_drag(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("orb") {
        win.start_dragging().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn toggle_native_orb(app: tauri::AppHandle, enabled: Option<bool>) -> Result<bool, String> {
    set_window_visible(&app, "orb", enabled, false)
}

#[tauri::command]
pub fn set_stealth_mode(app: tauri::AppHandle, enabled: Option<bool>) -> bool {
    let next = enabled.unwrap_or_else(|| !is_stealth());
    apply_stealth(&app, next)
}

#[tauri::command]
pub fn get_stealth_mode() -> bool {
    is_stealth()
}
