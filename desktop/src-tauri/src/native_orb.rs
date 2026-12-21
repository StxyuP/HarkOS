//! Native GPU-accelerated DirectComposition + Direct2D 3D Fibonacci Orb (`WS_EX_NOREDIRECTIONBITMAP`).
//!
//! Runs independently of WebView2 (~0.16 MB code footprint, zero swapchain flash frames,
//! VSync-locked GPU rendering, zero-latency DWM drag, and `WM_NCHITTEST` click-through).
//! Supports three user display modes:
//! - `full`: always-visible floating 3D Orb with breathing corona
//! - `edge_peek`: tucks to left/right monitor edge as a slim luminous bar; expands on hover
//! - `headless`: hidden in System Tray with 0% GPU draw loop

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// User-selectable Orb presentation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    Full,
    EdgePeek,
    Headless,
}

impl DisplayMode {
    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "edge_peek" | "edge" | "peek" | "hybrid" => Self::EdgePeek,
            "headless" | "tray" | "hidden" | "background" => Self::Headless,
            _ => Self::Full,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::EdgePeek => "edge_peek",
            Self::Headless => "headless",
        }
    }

    fn as_code(self) -> u8 {
        match self {
            Self::Full => 0,
            Self::EdgePeek => 1,
            Self::Headless => 2,
        }
    }

    fn from_code(code: u8) -> Self {
        match code {
            1 => Self::EdgePeek,
            2 => Self::Headless,
            _ => Self::Full,
        }
    }
}

/// Which monitor edge an `edge_peek` Orb is snapped against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeSide {
    None,
    Left,
    Right,
}

pub const ORB_WIN_SIZE: i32 = 176;
pub const ORB_HIT_RADIUS: f32 = 54.0;
pub const EDGE_PEEK_VISIBLE_PX: i32 = 14;

static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP_FLAG: AtomicBool = AtomicBool::new(false);
static MODE_CODE: AtomicU8 = AtomicU8::new(0);
static STEALTH_FLAG: AtomicBool = AtomicBool::new(false);

/// Pure hit-test geometry: returns `true` when `(local_x, local_y)` lands inside the Orb circle.
pub fn is_point_in_orb(local_x: f32, local_y: f32, win_w: f32, win_h: f32, radius: f32) -> bool {
    let dx = local_x - win_w * 0.5;
    let dy = local_y - win_h * 0.5;
    dx * dx + dy * dy <= radius * radius
}

/// Pure edge-snap helper for `edge_peek` mode.
/// Returns `(edge_side, snapped_x)` given window bounds and monitor horizontal span.
pub fn compute_edge_snap(
    x: i32,
    win_w: i32,
    mon_left: i32,
    mon_right: i32,
    snap_px: i32,
    tucked: bool,
) -> (EdgeSide, i32) {
    let dist_left = (x - mon_left).abs();
    let dist_right = (mon_right - (x + win_w)).abs();
    if dist_left <= snap_px {
        let sx = if tucked {
            mon_left - (win_w - EDGE_PEEK_VISIBLE_PX)
        } else {
            mon_left + 8
        };
        (EdgeSide::Left, sx)
    } else if dist_right <= snap_px {
        let sx = if tucked {
            mon_right - EDGE_PEEK_VISIBLE_PX
        } else {
            mon_right - win_w - 8
        };
        (EdgeSide::Right, sx)
    } else {
        (EdgeSide::None, x.clamp(mon_left, (mon_right - win_w).max(mon_left)))
    }
}

pub fn current_mode() -> DisplayMode {
    DisplayMode::from_code(MODE_CODE.load(Ordering::Acquire))
}

pub fn is_running() -> bool {
    RUNNING.load(Ordering::Acquire)
}

pub fn set_mode(mode: DisplayMode) {
    MODE_CODE.store(mode.as_code(), Ordering::Release);
}

pub fn set_stealth(enabled: bool) {
    STEALTH_FLAG.store(enabled, Ordering::Release);
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::f32::consts::PI;
    use std::time::{Duration, Instant};
    use tauri::Manager;
    use windows::core::{w, Interface, Result};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush,
        D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
        D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
        D2D1_ROUNDED_RECT,
    };
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    };
    use windows::Win32::Graphics::DirectComposition::{
        DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
        DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
        DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetCursorPos, GetSystemMetrics, GetWindowRect, PeekMessageW, PostQuitMessage,
        RegisterClassW, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage,
        HTCAPTION, HTTRANSPARENT, MSG, PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
        WM_DESTROY, WM_DROPFILES, WM_NCHITTEST, WM_RBUTTONUP, WNDCLASSW, WS_EX_NOACTIVATE,
        WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };
    use windows_numerics::Vector2;

    const PARTICLE_COUNT: usize = 160;
    static APP_HANDLE: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();

    fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r, g, b, a }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCHITTEST => {
                let mut rc = RECT::default();
                let mut wrc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let _ = GetWindowRect(hwnd, &mut wrc);
                let sx = (lparam.0 & 0xFFFF) as i16 as i32;
                let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let lx = (sx - wrc.left) as f32;
                let ly = (sy - wrc.top) as f32;
                let w = (rc.right - rc.left) as f32;
                let h = (rc.bottom - rc.top) as f32;
                // In edge_peek tucked strip mode, allow hover/drag on the whole visible edge slice.
                if is_point_in_orb(lx, ly, w, h, ORB_HIT_RADIUS)
                    || (current_mode() == DisplayMode::EdgePeek && lx >= 0.0 && lx <= w && ly >= 0.0 && ly <= h)
                {
                    LRESULT(HTCAPTION as isize)
                } else {
                    LRESULT(HTTRANSPARENT as isize)
                }
            }
            WM_RBUTTONUP => {
                if let Some(app) = APP_HANDLE.get() {
                    if let Some(win) = app.get_webview_window("orb") {
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                }
                LRESULT(0)
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut _);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                let mut paths = Vec::new();
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, None) as usize;
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; len + 1];
                    DragQueryFileW(hdrop, i, Some(&mut buf));
                    let p = String::from_utf16_lossy(&buf[..len]);
                    if !p.is_empty() {
                        paths.push(p);
                    }
                }
                DragFinish(hdrop);
                if !paths.is_empty() {
                    if let Some(app) = APP_HANDLE.get() {
                        if let Ok(json_paths) = serde_json::to_string(&paths) {
                            let js = format!(
                                "window.dispatchEvent(new CustomEvent('hark:native-drop', {{ detail: {json_paths} }}))"
                            );
                            if let Some(win) = app.get_webview_window("orb") {
                                let _ = win.eval(&js);
                            }
                        }
                    }
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn spawn(app: tauri::AppHandle) -> std::result::Result<(), String> {
        let _ = APP_HANDLE.set(app);
        if RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(());
        }
        STOP_FLAG.store(false, Ordering::Release);
        let spawned = std::thread::Builder::new()
            .name("hark-native-dcomp-orb".to_string())
            .spawn(|| {
                let res = unsafe { run_loop() };
                if let Err(err) = res {
                    crate::append_runtime_log(&format!("[native_orb] error: {err}"));
                }
                RUNNING.store(false, Ordering::Release);
            });
        if let Err(e) = spawned {
            RUNNING.store(false, Ordering::Release);
            return Err(format!("Failed to spawn native orb thread: {e}"));
        }
        Ok(())
    }

    unsafe fn run_loop() -> Result<()> {
        let hinst = GetModuleHandleW(None)?;
        let cls_name = w!("HarkNativeDcompOrb");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let x = (sw - ORB_WIN_SIZE - 24).max(0);
        let y = (sh - ORB_WIN_SIZE - 72).max(0);

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            cls_name,
            w!("HarkOS Native Orb"),
            WS_POPUP,
            x,
            y,
            ORB_WIN_SIZE,
            ORB_WIN_SIZE,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        DragAcceptFiles(hwnd, true);

        let mut d3d_device: Option<ID3D11Device> = None;
        let feature_levels = [D3D_FEATURE_LEVEL_11_0];
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            windows::Win32::Foundation::HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut d3d_device),
            None,
            None,
        )?;
        let d3d_device = d3d_device.expect("d3d11 device");
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: ORB_WIN_SIZE as u32,
            Height: ORB_WIN_SIZE as u32,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };
        let swapchain: IDXGISwapChain1 =
            dxgi_factory.CreateSwapChainForComposition(&d3d_device, &sc_desc, None)?;

        let d2d_factory: ID2D1Factory1 =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2d_device: ID2D1Device = d2d_factory.CreateDevice(&dxgi_device)?;
        let d2d_ctx: ID2D1DeviceContext =
            d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;

        let backbuffer: IDXGISurface = swapchain.GetBuffer(0)?;
        let bmp_props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let target_bmp = d2d_ctx.CreateBitmapFromDxgiSurface(&backbuffer, Some(&bmp_props))?;
        d2d_ctx.SetTarget(&target_bmp);

        let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
        let dcomp_target: IDCompositionTarget = dcomp_device.CreateTargetForHwnd(hwnd, true)?;
        let dcomp_visual: IDCompositionVisual = dcomp_device.CreateVisual()?;
        dcomp_visual.SetContent(&swapchain)?;
        dcomp_target.SetRoot(&dcomp_visual)?;
        dcomp_device.Commit()?;

        let golden = PI * (3.0 - 5.0f32.sqrt());
        let mut pts = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); PARTICLE_COUNT];
        for (i, p) in pts.iter_mut().enumerate() {
            let py = 1.0 - (i as f32 / (PARTICLE_COUNT - 1) as f32) * 2.0;
            let r = (1.0 - py * py).max(0.0).sqrt();
            let a = golden * i as f32;
            *p = (a.cos() * r, py, a.sin() * r, (i as f32 * 0.37) % (2.0 * PI));
        }

        let core_brush: ID2D1SolidColorBrush =
            d2d_ctx.CreateSolidColorBrush(&color(0.03, 0.04, 0.08, 0.96), None)?;
        let rim_brush: ID2D1SolidColorBrush =
            d2d_ctx.CreateSolidColorBrush(&color(0.95, 0.62, 0.24, 0.22), None)?;
        let dot_brush: ID2D1SolidColorBrush =
            d2d_ctx.CreateSolidColorBrush(&color(0.95, 0.62, 0.24, 0.85), None)?;
        let hi_brush: ID2D1SolidColorBrush =
            d2d_ctx.CreateSolidColorBrush(&color(1.0, 0.88, 0.64, 0.92), None)?;

        let mut last_stealth = !STEALTH_FLAG.load(Ordering::Acquire);
        let mut visible = false;
        let mut last_hover_at = Instant::now();
        let mut tucked = false;
        let start = Instant::now();
        let mut msg = MSG::default();

        while !STOP_FLAG.load(Ordering::Acquire) {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let cur_stealth = STEALTH_FLAG.load(Ordering::Acquire);
            if cur_stealth != last_stealth {
                last_stealth = cur_stealth;
                let _ = SetWindowDisplayAffinity(
                    hwnd,
                    if cur_stealth { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE },
                );
            }

            let mode = current_mode();
            if mode == DisplayMode::Headless {
                if visible {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    visible = false;
                }
                std::thread::sleep(Duration::from_millis(120));
                continue;
            }

            if !visible {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                visible = true;
            }

            // Edge Magnetic Peek: tuck to slim luminous edge bar when cursor moves away.
            if mode == DisplayMode::EdgePeek {
                let mut cur = POINT::default();
                let mut wrc = RECT::default();
                if GetCursorPos(&mut cur).is_ok() && GetWindowRect(hwnd, &mut wrc).is_ok() {
                    let near_orb = cur.x >= wrc.left - 18
                        && cur.x <= wrc.right + 18
                        && cur.y >= wrc.top - 18
                        && cur.y <= wrc.bottom + 18;
                    if near_orb {
                        last_hover_at = Instant::now();
                        tucked = false;
                    } else if last_hover_at.elapsed() >= Duration::from_millis(600) {
                        tucked = true;
                    }
                    let (side, sx) = compute_edge_snap(
                        wrc.left,
                        ORB_WIN_SIZE,
                        0,
                        sw,
                        ORB_WIN_SIZE,
                        tucked,
                    );
                    if side != EdgeSide::None && sx != wrc.left {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            sx,
                            wrc.top,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
            } else {
                tucked = false;
            }

            let t = start.elapsed().as_secs_f32();
            let cx = ORB_WIN_SIZE as f32 / 2.0;
            let cy = ORB_WIN_SIZE as f32 / 2.0;
            d2d_ctx.BeginDraw();
            d2d_ctx.Clear(Some(&color(0.0, 0.0, 0.0, 0.0)));

            if mode == DisplayMode::EdgePeek && tucked {
                // Slim luminous peek pill at monitor edge (~0% visual clutter)
                rim_brush.SetOpacity(0.88);
                let pill_x = if {
                    let mut wrc = RECT::default();
                    GetWindowRect(hwnd, &mut wrc).is_ok() && wrc.left < sw / 2
                } {
                    ORB_WIN_SIZE as f32 - 8.0
                } else {
                    4.0
                };
                let rr = D2D1_ROUNDED_RECT {
                    rect: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                        left: pill_x,
                        top: cy - 34.0,
                        right: pill_x + 4.0,
                        bottom: cy + 34.0,
                    },
                    radiusX: 2.0,
                    radiusY: 2.0,
                };
                d2d_ctx.FillRoundedRectangle(&rr, &rim_brush);
            } else {
                let breathe = 1.0 + (t * 1.9).sin() * 0.025;
                let r = 36.0 * breathe;
                let ry = t * 0.65;
                let rx = (t * 0.35).sin() * 0.32;
                let (cry, sry) = (ry.cos(), ry.sin());
                let (crx, srx) = (rx.cos(), rx.sin());

                rim_brush.SetOpacity(0.14);
                d2d_ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { X: cx, Y: cy },
                        radiusX: r * 1.55,
                        radiusY: r * 1.55,
                    },
                    &rim_brush,
                );
                d2d_ctx.FillEllipse(
                    &D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: r, radiusY: r },
                    &core_brush,
                );
                rim_brush.SetOpacity(0.55);
                d2d_ctx.DrawEllipse(
                    &D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: r, radiusY: r },
                    &rim_brush,
                    1.4,
                    None,
                );

                for &(x0, y0, z0, ph) in &pts {
                    let x1 = x0 * cry + z0 * sry;
                    let z1 = -x0 * sry + z0 * cry;
                    let y2 = y0 * crx - z1 * srx;
                    let z2 = y0 * srx + z1 * crx;
                    let pulse = 1.0 + (t * 2.3 + ph).sin() * 0.06;
                    let rad = r * 1.18 * pulse;
                    let depth = (z2 + 1.0) * 0.5;
                    let size = 0.75 + depth * 1.35;
                    let brush = if depth > 0.78 { &hi_brush } else { &dot_brush };
                    brush.SetOpacity(0.22 + depth * 0.68);
                    d2d_ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 { X: cx + x1 * rad, Y: cy + y2 * rad },
                            radiusX: size,
                            radiusY: size,
                        },
                        brush,
                    );
                }
            }

            d2d_ctx.EndDraw(None, None)?;
            let _ = swapchain.Present(1, DXGI_PRESENT(0));
            if mode == DisplayMode::EdgePeek && tucked {
                std::thread::sleep(Duration::from_millis(80));
            }
        }
        let _ = DestroyWindow(hwnd);
        Ok(())
    }
}

#[cfg(not(windows))]
mod win_impl {
    pub fn spawn(_app: tauri::AppHandle) -> std::result::Result<(), String> {
        Err("Native DirectComposition Orb is Windows-only.".to_string())
    }
}

#[tauri::command]
pub fn start_native_dcomp_orb(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    win_impl::spawn(app)?;
    Ok(native_dcomp_orb_status())
}

#[tauri::command]
pub fn stop_native_dcomp_orb() -> serde_json::Value {
    STOP_FLAG.store(true, Ordering::Release);
    serde_json::json!({ "status": "stopping" })
}

#[tauri::command]
pub fn set_display_mode(app: tauri::AppHandle, mode: String) -> serde_json::Value {
    let parsed = DisplayMode::from_str_loose(&mode);
    set_mode(parsed);
    let _ = crate::app_settings::save_display_mode(parsed.as_str());
    if parsed == DisplayMode::Headless {
        let _ = crate::orb_window::set_window_visible(&app, "orb", Some(false), false);
    } else if !is_running() {
        let _ = crate::orb_window::set_window_visible(&app, "orb", Some(true), false);
    }
    native_dcomp_orb_status()
}

#[tauri::command]
pub fn get_display_mode() -> String {
    current_mode().as_str().to_string()
}

#[tauri::command]
pub fn native_dcomp_orb_status() -> serde_json::Value {
    serde_json::json!({
        "running": is_running(),
        "display_mode": current_mode().as_str(),
        "stealth": STEALTH_FLAG.load(Ordering::Acquire),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_mode_parses_aliases_and_defaults_to_full() {
        assert_eq!(DisplayMode::from_str_loose("full"), DisplayMode::Full);
        assert_eq!(DisplayMode::from_str_loose("edge_peek"), DisplayMode::EdgePeek);
        assert_eq!(DisplayMode::from_str_loose("hybrid"), DisplayMode::EdgePeek);
        assert_eq!(DisplayMode::from_str_loose("headless"), DisplayMode::Headless);
        assert_eq!(DisplayMode::from_str_loose("tray"), DisplayMode::Headless);
        assert_eq!(DisplayMode::from_str_loose("bogus"), DisplayMode::Full);
    }

    #[test]
    fn hit_test_accepts_inside_orb_and_passes_through_corners() {
        assert!(is_point_in_orb(88.0, 88.0, 176.0, 176.0, 54.0));
        assert!(is_point_in_orb(130.0, 88.0, 176.0, 176.0, 54.0));
        assert!(!is_point_in_orb(4.0, 4.0, 176.0, 176.0, 54.0));
        assert!(!is_point_in_orb(172.0, 172.0, 176.0, 176.0, 54.0));
    }

    #[test]
    fn edge_snap_tucks_and_expands_on_left_and_right_edges() {
        assert_eq!(
            compute_edge_snap(10, 176, 0, 1920, 28, false),
            (EdgeSide::Left, 8)
        );
        assert_eq!(
            compute_edge_snap(10, 176, 0, 1920, 28, true),
            (EdgeSide::Left, -(176 - EDGE_PEEK_VISIBLE_PX))
        );
        assert_eq!(
            compute_edge_snap(1735, 176, 0, 1920, 28, false),
            (EdgeSide::Right, 1920 - 176 - 8)
        );
        assert_eq!(
            compute_edge_snap(1735, 176, 0, 1920, 28, true),
            (EdgeSide::Right, 1920 - EDGE_PEEK_VISIBLE_PX)
        );
        assert_eq!(
            compute_edge_snap(800, 176, 0, 1920, 28, true),
            (EdgeSide::None, 800)
        );
    }
}
