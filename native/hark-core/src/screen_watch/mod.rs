//! Lightweight real-time screen-change watcher using Windows DXGI Desktop Duplication
//! (`GetFrameDirtyRects`) — zero full-frame CPU polling and zero Vision API calls when idle.
//!
//! Only runs while a Live voice session is active; stops cleanly when the session ends or
//! when DXGI duplication is unavailable (lock screen, RDP, UAC, or headless hosts).

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Minimum fraction of the primary screen that must change to emit a context note.
pub const MIN_CHANGE_PCT: f64 = 1.5;
/// Lower change threshold while user speech or UI tool activity is recent (catches single-line typing).
pub const MIN_CHANGE_PCT_ACTIVE: f64 = 0.4;
/// Minimum cooldown between emitted screen-change context notes.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(2000);
/// Minimum width or height (px) for a single dirty rect to count as meaningful UI movement.
pub const MIN_RECT_SIDE_PX: i32 = 32;

mod dxgi;
mod gate;

pub use dxgi::{run_watch_loop, WatchStreamContext};
pub use gate::{
    downscale_bgra, frame_hash_fnv1a, LatestFrameSlot, PendingScreenFrame, ScreenActivityTracker,
    ScreenStreamConfig, ScreenStreamGate, ScreenStreamMode, ScreenStreamTelemetry,
    ScreenStreamTelemetrySnapshot, DEFAULT_STREAM_COOLDOWN, DEFAULT_STREAM_JPEG_QUALITY,
    DEFAULT_STREAM_MAX_WIDTH,
};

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
    summarize_dirty_rects_with_min(rects, screen_w, screen_h, window, MIN_CHANGE_PCT)
}

/// Summarizes GPU dirty rects using an explicit minimum changed-area percentage `min_pct`.
pub fn summarize_dirty_rects_with_min(
    rects: &[[i32; 4]],
    screen_w: i32,
    screen_h: i32,
    window: &str,
    min_pct: f64,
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
    if pct < min_pct {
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

    #[test]
    fn active_threshold_catches_single_line_typing_that_idle_ignores() {
        // 420x32 typed chat line on 1920x1080 (~0.65% of screen area).
        let chat_line = [[600, 900, 1020, 932]];
        assert!(summarize_dirty_rects(&chat_line, 1920, 1080, "Antigravity").is_none());
        let ch = summarize_dirty_rects_with_min(
            &chat_line,
            1920,
            1080,
            "Antigravity",
            MIN_CHANGE_PCT_ACTIVE,
        )
        .expect("active threshold catches typed line");
        assert!(ch.pct > 0.4 && ch.pct < 1.5, "pct={}", ch.pct);
    }

    #[test]
    fn screen_stream_mode_parse_validates_strictly() {
        assert_eq!(ScreenStreamMode::parse("off").unwrap(), ScreenStreamMode::Off);
        assert_eq!(ScreenStreamMode::parse("smart").unwrap(), ScreenStreamMode::Smart);
        assert_eq!(ScreenStreamMode::parse("LIVE_1FPS").unwrap(), ScreenStreamMode::Live1fps);
        let err = ScreenStreamMode::parse("turbo").unwrap_err();
        assert!(err.contains("screen_stream_mode"), "{err}");
        assert!(err.contains("off"), "{err}");
    }

    #[test]
    fn smart_gate_skips_idle_and_settles_active_changes() {
        let cfg = ScreenStreamConfig {
            mode: ScreenStreamMode::Smart,
            max_width: 768,
            cooldown: Duration::from_millis(1000),
            settle: Duration::from_millis(350),
            max_wait: Duration::from_millis(1500),
            active_user_window: Duration::from_secs(15),
            active_tool_window: Duration::from_secs(5),
        };
        let mut gate = ScreenStreamGate::new(cfg);
        gate.mark_window_emitted("Brave");
        let t0 = Instant::now();

        // Idle user, same window -> no pixel capture requested.
        gate.record_dirty(t0, "Brave");
        assert!(!gate.should_capture(t0 + Duration::from_millis(400), "Brave"));
        assert_eq!(gate.telemetry_snapshot().frames_skipped_idle, 1);

        // User spoke recently -> dirty waits for settle window before capturing.
        gate.note_user_activity(t0 + Duration::from_millis(500));
        gate.record_dirty(t0 + Duration::from_millis(600), "Brave");
        assert!(!gate.should_capture(t0 + Duration::from_millis(800), "Brave"));
        assert!(gate.should_capture(t0 + Duration::from_millis(1000), "Brave"));

        // After emitting, cooldown suppresses rapid back-to-back captures.
        gate.mark_frame_emitted(t0 + Duration::from_millis(1000));
        gate.record_dirty(t0 + Duration::from_millis(1100), "Brave");
        assert!(!gate.should_capture(t0 + Duration::from_millis(1600), "Brave"));
        assert!(gate.should_capture(t0 + Duration::from_millis(2050), "Brave"));
    }

    #[test]
    fn smart_gate_captures_window_switch_even_when_idle_and_flushes_on_max_wait() {
        let cfg = ScreenStreamConfig {
            mode: ScreenStreamMode::Smart,
            ..ScreenStreamConfig::default()
        };
        let mut gate = ScreenStreamGate::new(cfg);
        let t0 = Instant::now();

        // Window switch bypasses idle suppression once settled.
        gate.mark_window_emitted("Brave");
        gate.record_dirty(t0, "VS Code");
        assert!(gate.should_capture(t0 + Duration::from_millis(400), "VS Code"));
        gate.mark_frame_emitted(t0 + Duration::from_millis(400));
        gate.mark_window_emitted("VS Code");

        // Continuous animation keeps resetting dirty_at; max_wait forces a snapshot.
        gate.note_tool_activity(t0 + Duration::from_millis(1500));
        gate.record_dirty(t0 + Duration::from_millis(1500), "VS Code");
        gate.record_dirty(t0 + Duration::from_millis(2000), "VS Code");
        gate.record_dirty(t0 + Duration::from_millis(2500), "VS Code");
        assert!(!gate.should_capture(t0 + Duration::from_millis(2700), "VS Code"));
        assert!(gate.should_capture(t0 + Duration::from_millis(3050), "VS Code"));
    }

    #[test]
    fn live_1fps_ignores_idle_and_off_never_captures() {
        let t0 = Instant::now();
        let mut off_gate = ScreenStreamGate::new(ScreenStreamConfig {
            mode: ScreenStreamMode::Off,
            ..ScreenStreamConfig::default()
        });
        off_gate.note_user_activity(t0);
        off_gate.record_dirty(t0, "New App");
        assert!(!off_gate.should_capture(t0 + Duration::from_secs(5), "New App"));

        let mut always_gate = ScreenStreamGate::new(ScreenStreamConfig {
            mode: ScreenStreamMode::Live1fps,
            ..ScreenStreamConfig::default()
        });
        always_gate.record_dirty(t0, "Brave");
        assert!(always_gate.should_capture(t0 + Duration::from_millis(400), "Brave"));
    }

    #[test]
    fn latest_frame_slot_overwrites_stale_frame_and_downscale_preserves_opaque_alpha() {
        let slot = LatestFrameSlot::new();
        assert!(slot.take().is_none());
        slot.publish(PendingScreenFrame {
            jpeg: vec![1, 2, 3],
            context_line: "old".to_string(),
            frame_hash: 10,
        });
        slot.publish(PendingScreenFrame {
            jpeg: vec![4, 5, 6],
            context_line: "new".to_string(),
            frame_hash: 20,
        });
        let got = slot.take().expect("latest frame");
        assert_eq!(got.jpeg, vec![4, 5, 6]);
        assert_eq!(got.context_line, "new");
        assert!(slot.take().is_none());

        // 4x2 BGRA -> max_width 2 => 2x1 opaque BGRA.
        let src = vec![
            10, 20, 30, 0,  40, 50, 60, 0,  70, 80, 90, 0,  100, 110, 120, 0,
            11, 21, 31, 0,  41, 51, 61, 0,  71, 81, 91, 0,  101, 111, 121, 0,
        ];
        let (dw, dh, out) = downscale_bgra(&src, 4, 2, 2);
        assert_eq!((dw, dh), (2, 1));
        assert_eq!(out.len(), 2 * 1 * 4);
        assert_eq!(out[3], 255);
        assert_eq!(out[7], 255);
        assert_ne!(frame_hash_fnv1a(&out), frame_hash_fnv1a(&src));
    }
}
