//! Lightweight real-time screen-change watcher using Windows DXGI Desktop Duplication
//! (`GetFrameDirtyRects`) — zero full-frame CPU polling and zero Vision API calls when idle.
//!
//! Only runs while a Live voice session is active; stops cleanly when the session ends or
//! when DXGI duplication is unavailable (lock screen, RDP, UAC, or headless hosts).

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Minimum fraction of the primary screen that must change to emit a context note.
pub const MIN_CHANGE_PCT: f64 = 1.5;
/// Minimum cooldown between emitted screen-change context notes.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(2000);
/// Minimum width or height (px) for a single dirty rect to count as meaningful UI movement.
pub const MIN_RECT_SIDE_PX: i32 = 32;

/// Summary of the most recent meaningful screen change.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenChange {
    pub pct: f64,
    pub union_rect: [i32; 4],
    pub region: &'static str,
    pub window: String,
    pub rects_count: usize,
}

impl ScreenChange {
    /// Compact silent context note sent to Gemini Live when screen pixels change meaningfully.
    pub fn to_context_line(&self) -> String {
        let [l, t, r, b] = self.union_rect;
        if self.window.is_empty() {
            format!(
                "[Screen changed: {:.0}% {} [{l},{t},{r},{b}]]",
                self.pct.round(),
                self.region
            )
        } else {
            format!(
                "[Screen changed: {:.0}% {} [{l},{t},{r},{b}] in '{}']",
                self.pct.round(),
                self.region,
                self.window
            )
        }
    }
}

fn latest_slot() -> &'static Mutex<Option<(Instant, ScreenChange)>> {
    static SLOT: OnceLock<Mutex<Option<(Instant, ScreenChange)>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Returns the most recent meaningful screen change observed during this session.
pub fn latest_change() -> Option<ScreenChange> {
    latest_slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(_, c)| c.clone()))
}

fn store_change(change: ScreenChange) {
    if let Ok(mut g) = latest_slot().lock() {
        *g = Some((Instant::now(), change));
    }
}

/// Classifies a union rectangle inside `(screen_w, screen_h)` into a coarse screen region label.
pub fn classify_region(rect: [i32; 4], screen_w: i32, screen_h: i32) -> &'static str {
    let sw = screen_w.max(1) as f64;
    let sh = screen_h.max(1) as f64;
    let [l, t, r, b] = rect;
    let rw = (r - l).max(0) as f64;
    let rh = (b - t).max(0) as f64;
    if (rw * rh) / (sw * sh) >= 0.65 {
        return "full-screen";
    }
    let cx = ((l + r) as f64 * 0.5) / sw;
    let cy = ((t + b) as f64 * 0.5) / sh;
    match (cy < 0.36, cy > 0.64, cx < 0.36, cx > 0.64) {
        (true, _, true, _) => "top-left",
        (true, _, _, true) => "top-right",
        (true, _, _, _) => "top",
        (_, true, true, _) => "bottom-left",
        (_, true, _, true) => "bottom-right",
        (_, true, _, _) => "bottom",
        (_, _, true, _) => "left",
        (_, _, _, true) => "right",
        _ => "center",
    }
}

/// Filters tiny caret/clock jitter and summarizes GPU dirty rects into one `ScreenChange`.
pub fn summarize_dirty_rects(
    rects: &[[i32; 4]],
    screen_w: i32,
    screen_h: i32,
    window: &str,
) -> Option<ScreenChange> {
    if rects.is_empty() || screen_w <= 0 || screen_h <= 0 {
        return None;
    }
    let screen_area = (screen_w as i64) * (screen_h as i64);
    let mut area_sum: i64 = 0;
    let mut kept = 0usize;
    let mut u_l = i32::MAX;
    let mut u_t = i32::MAX;
    let mut u_r = i32::MIN;
    let mut u_b = i32::MIN;

    for &[rl, rt, rr, rb] in rects {
        let l = rl.clamp(0, screen_w);
        let t = rt.clamp(0, screen_h);
        let r = rr.clamp(0, screen_w);
        let b = rb.clamp(0, screen_h);
        let w = r - l;
        let h = b - t;
        if w < MIN_RECT_SIDE_PX || h < MIN_RECT_SIDE_PX {
            continue;
        }
        area_sum = area_sum.saturating_add((w as i64) * (h as i64));
        kept += 1;
        u_l = u_l.min(l);
        u_t = u_t.min(t);
        u_r = u_r.max(r);
        u_b = u_b.max(b);
    }
    if kept == 0 {
        return None;
    }
    let pct = ((area_sum as f64) * 100.0 / (screen_area as f64)).min(100.0);
    if pct < MIN_CHANGE_PCT {
        return None;
    }
    let union_rect = [u_l, u_t, u_r, u_b];
    Some(ScreenChange {
        pct,
        union_rect,
        region: classify_region(union_rect, screen_w, screen_h),
        window: crate::cap_chars(window.trim(), 80),
        rects_count: kept,
    })
}

/// Runs the DXGI dirty-rect watcher loop until `stop` turns true or DXGI is unavailable.
/// Calls `on_change` (debounced) with each meaningful non-private screen change.
#[cfg(windows)]
pub fn run_watch_loop(
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    debounce: Duration,
    mut on_change: impl FnMut(ScreenChange),
) {
    use std::sync::atomic::Ordering;
    use windows::core::Interface;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    };
    use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIOutput1, DXGI_OUTDUPL_FRAME_INFO};

    unsafe {
        let mut device = None;
        let mut ctx = None;
        let ok = D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            windows::Win32::Foundation::HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        );
        if ok.is_err() {
            return;
        }
        let Some(dev) = device else { return };
        let Ok(dxgi_dev) = dev.cast::<IDXGIDevice>() else { return };
        let Ok(adapter) = dxgi_dev.GetAdapter() else { return };
        let Ok(output) = adapter.EnumOutputs(0) else { return };
        #[link(name = "user32")]
        extern "system" {
            fn GetSystemMetrics(n_index: i32) -> i32;
        }
        crate::win32_native::ensure_per_monitor_dpi();
        let sw = GetSystemMetrics(0).max(1);
        let sh = GetSystemMetrics(1).max(1);
        let Ok(output1) = output.cast::<IDXGIOutput1>() else { return };
        let Ok(dupl) = output1.DuplicateOutput(&dev) else { return };

        let mut last_emit = Instant::now() - debounce;
        let mut dirty_buf: Vec<RECT> = vec![RECT::default(); 64];

        while !stop.load(Ordering::Relaxed) {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            let hr = dupl.AcquireNextFrame(250, &mut info, &mut res);
            if hr.is_err() {
                // Timeout means screen was completely idle (zero GPU work). Any hard error exits cleanly.
                let code = hr.unwrap_err().code().0 as u32;
                if code == 0x887A_0027 {
                    // DXGI_ERROR_WAIT_TIMEOUT
                    continue;
                }
                break;
            }
            if info.TotalMetadataBufferSize > 0 && last_emit.elapsed() >= debounce {
                let mut needed_bytes: u32 = 0;
                let byte_cap = (dirty_buf.len() * std::mem::size_of::<RECT>()) as u32;
                if dupl
                    .GetFrameDirtyRects(byte_cap, dirty_buf.as_mut_ptr(), &mut needed_bytes)
                    .is_ok()
                {
                    let n = (needed_bytes as usize / std::mem::size_of::<RECT>()).min(dirty_buf.len());
                    if n > 0 {
                        let win_title = crate::win32_native::active_window()
                            .map(|w| w.title)
                            .unwrap_or_default();
                        if !win_title.to_lowercase().contains("harkos")
                            && !crate::privacy_mask::is_window_title_excluded(&win_title)
                        {
                            let raw_rects: Vec<[i32; 4]> = dirty_buf[..n]
                                .iter()
                                .map(|r| [r.left, r.top, r.right, r.bottom])
                                .collect();
                            if let Some(change) = summarize_dirty_rects(&raw_rects, sw, sh, &win_title) {
                                last_emit = Instant::now();
                                store_change(change.clone());
                                on_change(change);
                            }
                        }
                    }
                }
            }
            let _ = dupl.ReleaseFrame();
            // Gentle pacing while screen is actively animating (keeps CPU ~0.1–0.3%).
            std::thread::sleep(Duration::from_millis(120));
        }
    }
}

#[cfg(not(windows))]
pub fn run_watch_loop(
    _stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _debounce: Duration,
    _on_change: impl FnMut(ScreenChange),
) {
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_filters_tiny_cursor_and_clock_jitter() {
        // 16x16 caret blink + 24x24 tray icon hover on 1920x1080
        let jitter = [[100, 100, 116, 116], [1800, 1040, 1824, 1064]];
        assert!(summarize_dirty_rects(&jitter, 1920, 1080, "Notepad").is_none());
        // Single small 80x40 tooltip (< 1.5% of 1920x1080)
        let tiny = [[500, 500, 580, 540]];
        assert!(summarize_dirty_rects(&tiny, 1920, 1080, "Notepad").is_none());
    }

    #[test]
    fn summarize_reports_region_union_and_context_line() {
        let rects = [[1200, 680, 1880, 1020], [1300, 720, 1600, 900]];
        let ch = summarize_dirty_rects(&rects, 1920, 1080, "YouTube - Brave").expect("change");
        assert_eq!(ch.region, "bottom-right");
        assert_eq!(ch.union_rect, [1200, 680, 1880, 1020]);
        assert!(ch.pct > 10.0);
        let line = ch.to_context_line();
        assert!(line.contains("bottom-right") && line.contains("YouTube - Brave"), "{line}");
    }

    #[test]
    fn classify_full_screen_and_empty_rects() {
        assert_eq!(classify_region([0, 0, 1900, 1000], 1920, 1080), "full-screen");
        assert_eq!(classify_region([10, 10, 400, 250], 1920, 1080), "top-left");
        assert!(summarize_dirty_rects(&[], 1920, 1080, "App").is_none());
    }
}
