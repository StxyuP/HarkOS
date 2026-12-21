use tauri::Manager;

use crate::orb_window::is_stealth;

/// Dispatches an animation / Guide-mode annotation update to the fullscreen click-through Ghost Cursor overlay.
/// When `physical` is true (e.g. Win32 `act` coordinates), converts physical pixels to CSS logical pixels via DPI scale factor.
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
    let scale = if physical {
        win.scale_factor().unwrap_or(1.0).max(0.5)
    } else {
        1.0
    };
    let lx = ((x as f64) / scale).round() as i32;
    let ly = ((y as f64) / scale).round() as i32;
    let scaled_rect = rect.map(|[l, t, w, h]| {
        serde_json::json!({
            "left": ((l as f64) / scale).round() as i32,
            "top": ((t as f64) / scale).round() as i32,
            "width": ((w as f64) / scale).round().max(8.0) as i32,
            "height": ((h as f64) / scale).round().max(8.0) as i32,
        })
    });

    let _ = win.set_ignore_cursor_events(true);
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
        let _ = win.set_ignore_cursor_events(true);
        let _ = win.eval("window.dispatchEvent(new CustomEvent('hark:ghost-hide'))");
        let _ = win.hide();
    }
    Ok(true)
}
