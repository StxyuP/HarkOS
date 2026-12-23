use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use tauri::{LogicalPosition, LogicalSize, Manager};

use crate::core_bridge::emit_core_event;

static STEALTH_MODE: AtomicBool = AtomicBool::new(false);
// 0 = compact (176x176, orb 88,88), 1 = orbit (420x420, orb 210,210), 2 = card (488x440, orb 406,358), 3 = settings (628x552, orb 546,470)
static ORB_MODE: AtomicU8 = AtomicU8::new(0);

const MODE_COMPACT: u8 = 0;
const MODE_ORBIT: u8 = 1;
const MODE_CARD: u8 = 2;
const MODE_SETTINGS: u8 = 3;

const ORB_COMPACT_W: f64 = 176.0;
const ORB_COMPACT_H: f64 = 176.0;
const ORB_ORBIT_W: f64 = 420.0;
const ORB_ORBIT_H: f64 = 420.0;
const ORB_CARD_W: f64 = 488.0;
const ORB_CARD_H: f64 = 440.0;
const ORB_SETTINGS_W: f64 = 628.0;
const ORB_SETTINGS_H: f64 = 552.0;

/// Returns `(width, height, orb_center_x, orb_center_y)` in logical pixels for a window mode code.
fn mode_geometry(mode: u8) -> (f64, f64, f64, f64) {
    match mode {
        MODE_ORBIT => (ORB_ORBIT_W, ORB_ORBIT_H, ORB_ORBIT_W / 2.0, ORB_ORBIT_H / 2.0),
        MODE_CARD => (ORB_CARD_W, ORB_CARD_H, ORB_CARD_W - 16.0 - 66.0, ORB_CARD_H - 16.0 - 66.0),
        MODE_SETTINGS => (
            ORB_SETTINGS_W,
            ORB_SETTINGS_H,
            ORB_SETTINGS_W - 16.0 - 66.0,
            ORB_SETTINGS_H - 16.0 - 66.0,
        ),
        _ => (ORB_COMPACT_W, ORB_COMPACT_H, ORB_COMPACT_W / 2.0, ORB_COMPACT_H / 2.0),
    }
}

/// Clamps window origin `(px, py)` so a window of `(pw, ph)` stays inside monitor bounds with `pad`.
#[allow(clippy::too_many_arguments)]
fn clamp_window_origin(
    px: i32,
    py: i32,
    pw: i32,
    ph: i32,
    mon_x: i32,
    mon_y: i32,
    mon_w: i32,
    mon_h: i32,
    pad: i32,
) -> (i32, i32) {
    let min_x = mon_x + pad;
    let min_y = mon_y + pad;
    let max_x = mon_x + mon_w - pw - pad;
    let max_y = mon_y + mon_h - ph - pad;
    (px.clamp(min_x, max_x.max(min_x)), py.clamp(min_y, max_y.max(min_y)))
}

pub fn is_stealth() -> bool {
    STEALTH_MODE.load(Ordering::SeqCst)
}

#[cfg(windows)]
pub fn suspend_webview(win: &tauri::WebviewWindow) {
    let label = win.label().to_string();
    let _ = win.with_webview(move |platform_wv| {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use webview2_com::TrySuspendCompletedHandler;
        use windows::core::Interface;
        unsafe {
            let Ok(core) = platform_wv.controller().CoreWebView2() else { return };
            let Ok(wv3) = core.cast::<ICoreWebView2_3>() else { return };
            let lbl = label.clone();
            let handler = TrySuspendCompletedHandler::create(Box::new(move |hr, ok| {
                crate::append_runtime_log(&format!(
                    "[wv2] TrySuspend({lbl}): hr={hr:?} ok={ok}"
                ));
                Ok(())
            }));
            let _ = wv3.TrySuspend(&handler);
        }
    });
}

#[cfg(not(windows))]
pub fn suspend_webview(_win: &tauri::WebviewWindow) {}

#[cfg(windows)]
pub fn resume_webview(win: &tauri::WebviewWindow) {
    let _ = win.with_webview(|platform_wv| {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use windows::core::Interface;
        unsafe {
            let Ok(core) = platform_wv.controller().CoreWebView2() else { return };
            let Ok(wv3) = core.cast::<ICoreWebView2_3>() else { return };
            let _ = wv3.Resume();
        }
    });
}

#[cfg(not(windows))]
pub fn resume_webview(_win: &tauri::WebviewWindow) {}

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
        resume_webview(&win);
        let _ = win.set_content_protected(is_stealth());
        let _ = win.unminimize();
        let _ = win.show();
        if focus {
            let _ = win.set_focus();
        }
    } else {
        let _ = win.hide();
        // WebView2 requires the window to be hidden before TrySuspend() succeeds.
        suspend_webview(&win);
    }
    Ok(next)
}

#[cfg(windows)]
mod frameless_guard {
    use std::sync::atomic::{AtomicBool, Ordering};

    const SUBCLASS_ID: usize = 0x4841_524B; // "HARK"
    const WM_ERASEBKGND: u32 = 0x0014;
    const WM_NCCALCSIZE: u32 = 0x0083;
    const WM_NCPAINT: u32 = 0x0085;
    const WM_NCACTIVATE: u32 = 0x0086;

    #[repr(C)]
    struct Margins {
        left: i32,
        right: i32,
        top: i32,
        bottom: i32,
    }

    #[link(name = "comctl32")]
    extern "system" {
        fn SetWindowSubclass(
            hwnd: isize,
            pfn_subclass: unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize,
            u_id_subclass: usize,
            dw_ref_data: usize,
        ) -> i32;
        fn DefSubclassProc(hwnd: isize, u_msg: u32, w_param: usize, l_param: isize) -> isize;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmExtendFrameIntoClientArea(hwnd: isize, margins: *const Margins) -> i32;
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
        _id: usize,
        _data: usize,
    ) -> isize {
        match msg {
            // Stop user32!DefWindowProcW from painting the opaque white "HarkOS Orb" caption bar
            // when clicking outside, activating, or resizing a transparent frameless window.
            WM_NCACTIVATE => 1,
            // Never paint any non-client border or frame.
            WM_NCPAINT => 0,
            // Entire window rect is client area (zero caption offset).
            WM_NCCALCSIZE => 0,
            // Never erase background to white before WebView2 composites.
            WM_ERASEBKGND => 1,
            _ => DefSubclassProc(hwnd, msg, wparam, lparam),
        }
    }

    static INSTALLED: AtomicBool = AtomicBool::new(false);

    pub fn install(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            // Microsoft-documented way to make the entire HWND a transparent DWM composition surface.
            let m = Margins { left: -1, right: -1, top: -1, bottom: -1 };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
            if INSTALLED
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let _ = SetWindowSubclass(hwnd, subclass_proc, SUBCLASS_ID, 0);
            }
        }
    }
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
    #[link(name = "user32")]
    extern "system" {
        fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
    }
    const GWL_STYLE: i32 = -16;
    const WS_CAPTION: isize = 0x00C0_0000;
    const WS_THICKFRAME: isize = 0x0004_0000;
    const WS_BORDER: isize = 0x0080_0000;
    const WS_DLGFRAME: isize = 0x0040_0000;
    const WS_SYSMENU: isize = 0x0008_0000;
    const STRIP_FRAME: isize = WS_CAPTION | WS_THICKFRAME | WS_BORDER | WS_DLGFRAME | WS_SYSMENU;
    const DWMWA_NCRENDERING_POLICY: u32 = 2;
    const DWMNCRP_ENABLED: u32 = 2;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_DONOTROUND: u32 = 1;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_COLOR_NONE: u32 = 0xFFFFFFFE;
    if let Ok(hwnd) = win.hwnd() {
        let h = hwnd.0 as isize;
        frameless_guard::install(h);
        let ncrp = DWMNCRP_ENABLED;
        let corner = DWMWCP_DONOTROUND;
        let color = DWMWA_COLOR_NONE;
        unsafe {
            let style = GetWindowLongPtrW(h, GWL_STYLE);
            let clean = style & !STRIP_FRAME;
            if clean != style {
                let _ = SetWindowLongPtrW(h, GWL_STYLE, clean);
            }
            let _ = DwmSetWindowAttribute(h, DWMWA_NCRENDERING_POLICY, (&ncrp as *const u32).cast(), 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, (&corner as *const u32).cast(), 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, (&color as *const u32).cast(), 4);
        }
    }
    let _ = win.with_webview(|platform_wv| {
        use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Controller2, COREWEBVIEW2_COLOR};
        use windows::core::Interface;
        unsafe {
            if let Ok(c2) = platform_wv.controller().cast::<ICoreWebView2Controller2>() {
                let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 });
            }
        }
    });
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
    crate::native_orb::set_stealth(enabled);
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

/// Resizes the Orb window between compact, orbit, card, and settings modes while keeping the Orb anchored.
#[tauri::command]
pub fn set_orb_bounds(
    app: tauri::AppHandle,
    expanded: Option<bool>,
    mode: Option<String>,
) -> Result<String, String> {
    let next_mode = match mode.as_deref() {
        Some("orbit") => MODE_ORBIT,
        Some("card") => MODE_CARD,
        Some("settings") => MODE_SETTINGS,
        Some("compact") => MODE_COMPACT,
        _ => if expanded.unwrap_or(false) { MODE_CARD } else { MODE_COMPACT },
    };
    let mode_name = match next_mode {
        MODE_ORBIT => "orbit",
        MODE_CARD => "card",
        MODE_SETTINGS => "settings",
        _ => "compact",
    };
    let win = app
        .get_webview_window("orb")
        .ok_or_else(|| "orb window not available".to_string())?;
    let prev_mode = ORB_MODE.load(Ordering::SeqCst);
    let scale = win.scale_factor().unwrap_or(1.0);
    let (old_w, old_h, old_cx, old_cy) = mode_geometry(prev_mode);
    let (new_w, new_h, new_cx, new_cy) = mode_geometry(next_mode);
    let pw = (new_w * scale).round() as i32;
    let ph = (new_h * scale).round() as i32;

    #[cfg(windows)]
    {
        #[repr(C)]
        struct WinRect { left: i32, top: i32, right: i32, bottom: i32 }
        #[link(name = "user32")]
        extern "system" {
            fn GetWindowRect(hwnd: isize, rect: *mut WinRect) -> i32;
            fn GetClientRect(hwnd: isize, rect: *mut WinRect) -> i32;
            fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        }
        const SWP_NOZORDER: u32 = 0x0004;
        const SWP_NOACTIVATE: u32 = 0x0010;
        let _ = (old_w, old_h);

        let h = win.hwnd().map(|hw| hw.0 as isize).unwrap_or(0);
        if h == 0 {
            return Err("orb hwnd not available".to_string());
        }

        let mut cur_client = WinRect { left: 0, top: 0, right: 0, bottom: 0 };
        let has_client = unsafe { GetClientRect(h, &mut cur_client) != 0 };
        let cur_cw = cur_client.right - cur_client.left;
        let cur_ch = cur_client.bottom - cur_client.top;
        let size_matches = has_client && (cur_cw - pw).abs() <= 2 && (cur_ch - ph).abs() <= 2;

        if prev_mode == next_mode && size_matches {
            return Ok(mode_name.to_string());
        }

        let mut cur_win = WinRect { left: 0, top: 0, right: 0, bottom: 0 };
        let (old_px, old_py) = if unsafe { GetWindowRect(h, &mut cur_win) != 0 } {
            (cur_win.left, cur_win.top)
        } else {
            win.outer_position().map(|p| (p.x, p.y)).unwrap_or((0, 0))
        };

        let mut px = old_px + ((old_cx - new_cx) * scale).round() as i32;
        let mut py = old_py + ((old_cy - new_cy) * scale).round() as i32;

        if let Some(mon) = win.current_monitor().ok().flatten().or_else(|| win.primary_monitor().ok().flatten()) {
            let m_pos = mon.position();
            let m_size = mon.size();
            let pad = (8.0 * scale).round() as i32;
            (px, py) = clamp_window_origin(
                px,
                py,
                pw,
                ph,
                m_pos.x,
                m_pos.y,
                m_size.width as i32,
                m_size.height as i32,
                pad,
            );
        }

        ORB_MODE.store(next_mode, Ordering::SeqCst);
        let swp_ok = unsafe {
            SetWindowPos(h, 0, px, py, pw, ph, SWP_NOZORDER | SWP_NOACTIVATE) != 0
        };
        let mut after_client = WinRect { left: 0, top: 0, right: 0, bottom: 0 };
        let _ = unsafe { GetClientRect(h, &mut after_client) };
        let actual_cw = after_client.right - after_client.left;
        let actual_ch = after_client.bottom - after_client.top;
        let cw = if actual_cw > 0 { actual_cw } else { pw };
        let ch = if actual_ch > 0 { actual_ch } else { ph };

        // Synchronously push new client bounds to WebView2 (don't wait for async WM_SIZE / SWP_ASYNCWINDOWPOS).
        let _ = win.with_webview(move |platform_wv| {
            use windows::Win32::Foundation::{HWND, RECT};
            unsafe {
                let ctrl = platform_wv.controller();
                let hr = ctrl.SetBounds(RECT { left: 0, top: 0, right: cw, bottom: ch });
                let mut child = HWND::default();
                if ctrl.ParentWindow(&mut child).is_ok() && !child.0.is_null() {
                    let _ = SetWindowPos(child.0 as isize, 0, 0, 0, cw, ch, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                let prev_name = match prev_mode {
                    MODE_ORBIT => "orbit",
                    MODE_CARD => "card",
                    MODE_SETTINGS => "settings",
                    _ => "compact",
                };
                crate::append_runtime_log(&format!(
                    "[bounds] {prev_name}->{mode_name} scale={scale:.2} req={pw}x{ph}@({px},{py}) swp={swp_ok} client={cw}x{ch} wv={hr:?}"
                ));
            }
        });
    }
    #[cfg(not(windows))]
    {
        if prev_mode == next_mode {
            return Ok(mode_name.to_string());
        }
        ORB_MODE.store(next_mode, Ordering::SeqCst);
        let old_pos = win
            .outer_position()
            .map(|p| (p.x as f64 / scale, p.y as f64 / scale))
            .unwrap_or((0.0, 0.0));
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
    }
    // Allow window focus in card and settings modes so text inputs receive keyboard events.
    set_orb_no_activate(&win, !matches!(next_mode, MODE_CARD | MODE_SETTINGS));
    Ok(mode_name.to_string())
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
                    let w = rect.right - rect.left;
                    let h = rect.bottom - rect.top;
                    let mut nx = rect.left + dx;
                    let mut ny = rect.top + dy;
                    if let Ok(Some(mon)) = win.current_monitor().or_else(|_| win.primary_monitor()) {
                        let mp = mon.position();
                        let ms = mon.size();
                        let min_x = mp.x - w / 3;
                        let min_y = mp.y;
                        let max_x = mp.x + ms.width as i32 - (w * 2) / 3;
                        let max_y = mp.y + ms.height as i32 - h / 2;
                        nx = nx.clamp(min_x, max_x.max(min_x));
                        ny = ny.clamp(min_y, max_y.max(min_y));
                    }
                    let _ = SetWindowPos(
                        hwnd.0 as isize,
                        0,
                        nx,
                        ny,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_mode_geometry_preserves_bottom_right_orb_offset() {
        assert_eq!(mode_geometry(MODE_CARD), (488.0, 440.0, 406.0, 358.0));
        assert_eq!(mode_geometry(MODE_SETTINGS), (628.0, 552.0, 546.0, 470.0));
    }

    #[test]
    fn clamp_window_origin_keeps_window_inside_primary_and_secondary_monitors() {
        assert_eq!(clamp_window_origin(-20, -10, 628, 552, 0, 0, 1920, 1080, 8), (8, 8));
        assert_eq!(clamp_window_origin(1500, 700, 628, 552, 0, 0, 1920, 1080, 8), (1284, 520));
        assert_eq!(clamp_window_origin(-2000, 100, 628, 552, -1920, 0, 1920, 1080, 8), (-1912, 100));
        assert_eq!(clamp_window_origin(-100, 100, 628, 552, -1920, 0, 1920, 1080, 8), (-636, 100));
    }
}

