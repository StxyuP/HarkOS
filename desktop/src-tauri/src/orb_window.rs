use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use tauri::{LogicalPosition, LogicalSize, Manager};

use crate::core_bridge::emit_core_event;

static STEALTH_MODE: AtomicBool = AtomicBool::new(false);
// 0 = compact (176x176, orb center 88,88), 1 = orbit (420x420, orb center 210,210), 2 = card (488x440, orb center 406,358)
static ORB_MODE: AtomicU8 = AtomicU8::new(0);

const MODE_COMPACT: u8 = 0;
const MODE_ORBIT: u8 = 1;
const MODE_CARD: u8 = 2;

const ORB_COMPACT_W: f64 = 176.0;
const ORB_COMPACT_H: f64 = 176.0;
const ORB_ORBIT_W: f64 = 420.0;
const ORB_ORBIT_H: f64 = 420.0;
const ORB_CARD_W: f64 = 488.0;
const ORB_CARD_H: f64 = 440.0;

fn mode_geometry(mode: u8) -> (f64, f64, f64, f64) {
    match mode {
        MODE_ORBIT => (ORB_ORBIT_W, ORB_ORBIT_H, ORB_ORBIT_W / 2.0, ORB_ORBIT_H / 2.0),
        MODE_CARD => (ORB_CARD_W, ORB_CARD_H, ORB_CARD_W - 16.0 - 66.0, ORB_CARD_H - 16.0 - 66.0),
        _ => (ORB_COMPACT_W, ORB_COMPACT_H, ORB_COMPACT_W / 2.0, ORB_COMPACT_H / 2.0),
    }
}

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
fn clear_dwm_frame(win: &tauri::WebviewWindow) {
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            dw_attribute: u32,
            pv_attribute: *const std::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }
    const DWMWA_NCRENDERING_POLICY: u32 = 2;
    const DWMNCRP_DISABLED: u32 = 1;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_DONOTROUND: u32 = 1;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_COLOR_NONE: u32 = 0xFFFFFFFE;
    if let Ok(hwnd) = win.hwnd() {
        let h = hwnd.0 as isize;
        let ncrp = DWMNCRP_DISABLED;
        let corner = DWMWCP_DONOTROUND;
        let color = DWMWA_COLOR_NONE;
        unsafe {
            let _ = DwmSetWindowAttribute(h, DWMWA_NCRENDERING_POLICY, (&ncrp as *const u32).cast(), 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, (&corner as *const u32).cast(), 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, (&color as *const u32).cast(), 4);
        }
    }
}

#[cfg(not(windows))]
fn clear_dwm_frame(_win: &tauri::WebviewWindow) {}

#[cfg(windows)]
fn set_orb_no_activate(win: &tauri::WebviewWindow, no_activate: bool) {
    #[link(name = "user32")]
    extern "system" {
        fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
        fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    }
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_NOACTIVATE: isize = 0x0800_0000;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;

    if let Ok(hwnd) = win.hwnd() {
        let h = hwnd.0 as isize;
        unsafe {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            let next = if no_activate {
                ex | WS_EX_NOACTIVATE
            } else {
                ex & !WS_EX_NOACTIVATE
            };
            if next != ex {
                let _ = SetWindowLongPtrW(h, GWL_EXSTYLE, next);
                let _ = SetWindowPos(
                    h,
                    0,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }
}

#[cfg(not(windows))]
fn set_orb_no_activate(_win: &tauri::WebviewWindow, _no_activate: bool) {}

/// Positions and configures the Orb window while still hidden so WebView2 never flashes a white box on startup.
pub fn prepare_orb_bottom_right(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("orb") {
        ORB_MODE.store(MODE_COMPACT, Ordering::SeqCst);
        let _ = win.set_shadow(false);
        clear_dwm_frame(&win);
        set_orb_no_activate(&win, true);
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
    }
}

/// Reveals the Orb window cleanly right after frame 1 has painted on the transparent canvas.
#[tauri::command]
pub fn orb_ready_show(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("orb") {
        let _ = win.set_shadow(false);
        clear_dwm_frame(&win);
        set_orb_no_activate(&win, true);
        let _ = win.set_content_protected(is_stealth());
        let _ = win.unminimize();
        let _ = win.show();
    }
    Ok(())
}

pub fn apply_stealth(app: &tauri::AppHandle, enabled: bool) -> bool {
    STEALTH_MODE.store(enabled, Ordering::SeqCst);
    crate::app_settings::set_stealth_pref(enabled);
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

/// Resizes the Orb window between compact (176x176), 360° orbit (420x420), and card (488x440)
/// while keeping the Orb's screen center anchored in place.
#[tauri::command]
pub fn set_orb_bounds(
    app: tauri::AppHandle,
    expanded: Option<bool>,
    mode: Option<String>,
) -> Result<String, String> {
    let next_mode = match mode.as_deref() {
        Some("orbit") => MODE_ORBIT,
        Some("card") => MODE_CARD,
        Some("compact") => MODE_COMPACT,
        _ => if expanded.unwrap_or(false) { MODE_CARD } else { MODE_COMPACT },
    };
    let mode_name = match next_mode {
        MODE_ORBIT => "orbit",
        MODE_CARD => "card",
        _ => "compact",
    };
    let win = app
        .get_webview_window("orb")
        .ok_or_else(|| "orb window not available".to_string())?;
    let prev_mode = ORB_MODE.swap(next_mode, Ordering::SeqCst);
    if prev_mode == next_mode {
        return Ok(mode_name.to_string());
    }
    let scale = win.scale_factor().unwrap_or(1.0);
    let old_pos = win
        .outer_position()
        .map(|p| (p.x as f64 / scale, p.y as f64 / scale))
        .unwrap_or((0.0, 0.0));
    let (old_w, old_h, old_cx, old_cy) = mode_geometry(prev_mode);
    let (new_w, new_h, new_cx, new_cy) = mode_geometry(next_mode);
    let mut new_x = old_pos.0 + old_cx - new_cx;
    let mut new_y = old_pos.1 + old_cy - new_cy;

    if let Some(mon) = win.current_monitor().ok().flatten().or_else(|| win.primary_monitor().ok().flatten()) {
        let m_pos = mon.position();
        let m_size = mon.size();
        let min_x = m_pos.x as f64 / scale + 8.0;
        let min_y = m_pos.y as f64 / scale + 8.0;
        let max_x = (m_pos.x + m_size.width as i32) as f64 / scale - new_w - 8.0;
        let max_y = (m_pos.y + m_size.height as i32) as f64 / scale - new_h - 8.0;
        new_x = new_x.clamp(min_x, max_x.max(min_x));
        new_y = new_y.clamp(min_y, max_y.max(min_y));
    }

    let growing = (new_w * new_h) >= (old_w * old_h);
    if growing {
        let _ = win.set_position(LogicalPosition::new(new_x, new_y));
        let _ = win.set_size(LogicalSize::new(new_w, new_h));
    } else {
        let _ = win.set_size(LogicalSize::new(new_w, new_h));
        let _ = win.set_position(LogicalPosition::new(new_x, new_y));
    }
    // Keep WS_EX_NOACTIVATE enabled in compact & 360° orbit modes so clicking the Orb or
    // radial buttons never steals focus from the user's active typing app; allow focus only in card mode.
    set_orb_no_activate(&win, next_mode != MODE_CARD);
    Ok(mode_name.to_string())
}

#[tauri::command]
pub fn start_orb_drag(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("orb") {
        win.start_dragging().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Moves the Orb window directly via Win32 SetWindowPos (physical pixel delta) without triggering
/// Windows DWM's native modal move loop or rectangular drag/Snap-Assist frame outline.
#[tauri::command]
pub fn move_orb_by(app: tauri::AppHandle, dx: i32, dy: i32) -> Result<(), String> {
    if dx == 0 && dy == 0 {
        return Ok(());
    }
    let Some(win) = app.get_webview_window("orb") else {
        return Ok(());
    };
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Rect { left: i32, top: i32, right: i32, bottom: i32 }
        #[link(name = "user32")]
        extern "system" {
            fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
            fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        }
        const SWP_NOSIZE: u32 = 0x0001;
        const SWP_NOZORDER: u32 = 0x0004;
        const SWP_NOACTIVATE: u32 = 0x0010;
        if let Ok(hwnd) = win.hwnd() {
            let mut rect = Rect { left: 0, top: 0, right: 0, bottom: 0 };
            unsafe {
                if GetWindowRect(hwnd.0 as isize, &mut rect) != 0 {
                    let _ = SetWindowPos(
                        hwnd.0 as isize,
                        0,
                        rect.left + dx,
                        rect.top + dy,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(pos) = win.outer_position() {
            let _ = win.set_position(tauri::PhysicalPosition::new(pos.x + dx, pos.y + dy));
        }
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

/// Reports logical screen space (px) around the Orb window so the radial arc can fan out or collapse into +N.
#[tauri::command]
pub fn get_orb_space(app: tauri::AppHandle) -> serde_json::Value {
    let Some(win) = app.get_webview_window("orb") else {
        return serde_json::json!({ "space_left": 300.0, "space_right": 0.0, "space_top": 300.0, "space_bottom": 0.0 });
    };
    let scale = win.scale_factor().unwrap_or(1.0);
    let pos = win
        .outer_position()
        .map(|p| (p.x as f64 / scale, p.y as f64 / scale))
        .unwrap_or((0.0, 0.0));
    let size = win
        .outer_size()
        .map(|s| (s.width as f64 / scale, s.height as f64 / scale))
        .unwrap_or((ORB_COMPACT_W, ORB_COMPACT_H));
    if let Some(mon) = win.current_monitor().ok().flatten().or_else(|| win.primary_monitor().ok().flatten()) {
        let m_pos = mon.position();
        let m_size = mon.size();
        let left_edge = m_pos.x as f64 / scale;
        let top_edge = m_pos.y as f64 / scale;
        let right_edge = (m_pos.x + m_size.width as i32) as f64 / scale;
        let bottom_edge = (m_pos.y + m_size.height as i32) as f64 / scale;
        let space_left = (pos.0 - left_edge).max(0.0);
        let space_right = (right_edge - (pos.0 + size.0)).max(0.0);
        let space_top = (pos.1 - top_edge).max(0.0);
        let space_bottom = (bottom_edge - (pos.1 + size.1)).max(0.0);
        return serde_json::json!({
            "space_left": space_left,
            "space_right": space_right,
            "space_top": space_top,
            "space_bottom": space_bottom,
        });
    }
    serde_json::json!({ "space_left": 300.0, "space_right": 0.0, "space_top": 300.0, "space_bottom": 0.0 })
}
