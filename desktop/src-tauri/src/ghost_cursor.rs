use std::sync::atomic::{AtomicBool, Ordering};
use tauri::Manager;

use crate::orb_window::is_stealth;

static GHOST_IGNORE_CURSOR_SET: AtomicBool = AtomicBool::new(false);

/// Applies `set_ignore_cursor_events(true)` once per process to avoid redundant Win32 style mutations (`tauri#15947`).
fn ensure_ignore_cursor_once(win: &tauri::WebviewWindow) {
    if should_apply_ignore_cursor(&GHOST_IGNORE_CURSOR_SET) {
        let _ = win.set_ignore_cursor_events(true);
    }
}

/// Returns `true` only on the first call for a given guard flag, deduplicating redundant OS calls.
fn should_apply_ignore_cursor(flag: &AtomicBool) -> bool {
    flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

/// Converts a physical screen point `(x, y)` into CSS logical coordinates relative to a window's physical origin.
pub fn physical_to_window_logical(
    x: i32,
    y: i32,
    win_origin_x: i32,
    win_origin_y: i32,
    scale: f64,
) -> (i32, i32) {
    let s = scale.max(0.5);
    let lx = (((x - win_origin_x) as f64) / s).round() as i32;
    let ly = (((y - win_origin_y) as f64) / s).round() as i32;
    (lx, ly)
}

/// Converts a physical screen rect `[left, top, width, height]` into CSS logical rect relative to window origin.
pub fn scale_rect_to_window_logical(
    rect: [i32; 4],
    win_origin_x: i32,
    win_origin_y: i32,
    scale: f64,
) -> [i32; 4] {
    let s = scale.max(0.5);
    let [l, t, w, h] = rect;
    [
        (((l - win_origin_x) as f64) / s).round() as i32,
        (((t - win_origin_y) as f64) / s).round() as i32,
        ((w as f64) / s).round().max(8.0) as i32,
        ((h as f64) / s).round().max(8.0) as i32,
    ]
}

/// Dispatches an animation / Guide-mode annotation update to the fullscreen click-through Ghost Cursor overlay.
/// When `physical` is true (e.g. Win32 `act` coordinates), converts physical pixels relative to window origin via DPI scale.
pub fn dispatch_ghost_guide(
    app: &tauri::AppHandle,
    x: i32,
    y: i32,
    label: &str,
    mood: &str,
    click: bool,
    physical: bool,
    shape: &str,
    rect: Option<[i32; 4]>,
    duration_ms: Option<i64>,
) -> Result<bool, String> {
    let win = app
        .get_webview_window("ghost_cursor")
        .ok_or_else(|| "ghost_cursor window not available".to_string())?;
    let (win_x, win_y, scale) = if physical {
        let (ox, oy) = win.outer_position().map(|p| (p.x, p.y)).unwrap_or((0, 0));
        let sc = win.scale_factor().unwrap_or(1.0).max(0.5);
        (ox, oy, sc)
    } else {
        (0, 0, 1.0)
    };
    let (lx, ly) = physical_to_window_logical(x, y, win_x, win_y, scale);
    let scaled_rect = rect.map(|r| {
        let [rl, rt, rw, rh] = scale_rect_to_window_logical(r, win_x, win_y, scale);
        serde_json::json!({
            "left": rl,
            "top": rt,
            "width": rw,
            "height": rh,
        })
    });

    ensure_ignore_cursor_once(&win);
    let _ = win.set_content_protected(is_stealth());
    let _ = win.show();
    let mut payload = serde_json::json!({
        "x": lx,
        "y": ly,
        "label": label,
        "mood": mood,
        "click": click,
        "shape": shape,
    });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(r) = scaled_rect {
            obj.insert("rect".to_string(), r);
        }
        if let Some(dur) = duration_ms {
            obj.insert("duration_ms".to_string(), serde_json::json!(dur));
        }
    }
    if let Ok(json_str) = serde_json::to_string(&payload) {
        let js = format!(
            "window.dispatchEvent(new CustomEvent('hark:ghost-cursor', {{ detail: {json_str} }}))"
        );
        let _ = win.eval(&js);
    }
    Ok(true)
}

pub fn dispatch_ghost_cursor(
    app: &tauri::AppHandle,
    x: i32,
    y: i32,
    label: &str,
    mood: &str,
    click: bool,
    physical: bool,
) -> Result<bool, String> {
    dispatch_ghost_guide(app, x, y, label, mood, click, physical, "point", None, None)
}

/// Triggers the Ghost Cursor or Guide overlay automatically when a Win32 `act` tool returns physical screen coordinates.
pub fn maybe_trigger_ghost_from_value(
    app: &tauri::AppHandle,
    target: &serde_json::Value,
    mood: &str,
) {
    if let (Some(x), Some(y)) = (
        target.get("x").and_then(|v| v.as_i64()),
        target.get("y").and_then(|v| v.as_i64()),
    ) {
        let label = target.get("label").and_then(|v| v.as_str()).unwrap_or("Hark");
        let click = target.get("click").and_then(|v| v.as_bool()).unwrap_or(false);
        let shape = target
            .get("shape")
            .and_then(|v| v.as_str())
            .unwrap_or(if click { "point" } else { "highlight" });
        let rect = target.get("rect").and_then(|r| {
            let l = r.get("left")?.as_i64()? as i32;
            let t = r.get("top")?.as_i64()? as i32;
            let w = r.get("width")?.as_i64()? as i32;
            let h = r.get("height")?.as_i64()? as i32;
            Some([l, t, w, h])
        });
        let duration_ms = target.get("duration_ms").and_then(|v| v.as_i64());
        let _ = dispatch_ghost_guide(
            app,
            x as i32,
            y as i32,
            label,
            mood,
            click,
            true,
            shape,
            rect,
            duration_ms,
        );
    }
}

#[tauri::command]
pub fn ghost_cursor_move(
    app: tauri::AppHandle,
    x: i32,
    y: i32,
    label: Option<String>,
    mood: Option<String>,
    click: Option<bool>,
    physical: Option<bool>,
) -> Result<bool, String> {
    dispatch_ghost_cursor(
        &app,
        x,
        y,
        label.as_deref().unwrap_or(""),
        mood.as_deref().unwrap_or("amber"),
        click.unwrap_or(false),
        physical.unwrap_or(false),
    )
}

#[tauri::command]
pub fn ghost_cursor_hide(app: tauri::AppHandle) -> Result<bool, String> {
    if let Some(win) = app.get_webview_window("ghost_cursor") {
        ensure_ignore_cursor_once(&win);
        let _ = win.eval("window.dispatchEvent(new CustomEvent('hark:ghost-hide'))");
        let _ = win.hide();
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_to_window_logical_handles_negative_origin_and_dpi() {
        // Primary monitor (0,0) at 1.5x DPI
        assert_eq!(physical_to_window_logical(1500, 750, 0, 0, 1.5), (1000, 500));
        // Secondary monitor to the left (-1920, 0) at 1.25x DPI
        assert_eq!(physical_to_window_logical(-920, 500, -1920, 0, 1.25), (800, 400));
    }

    #[test]
    fn scale_rect_to_window_logical_clamps_min_size_and_offsets_origin() {
        assert_eq!(
            scale_rect_to_window_logical([-1420, 200, 4, 250], -1920, 0, 1.25),
            [400, 160, 8, 200]
        );
    }

    #[test]
    fn ignore_cursor_guard_deduplicates_redundant_calls() {
        let guard = AtomicBool::new(false);
        assert!(should_apply_ignore_cursor(&guard));
        assert!(!should_apply_ignore_cursor(&guard));
        assert!(!should_apply_ignore_cursor(&guard));
    }
}
