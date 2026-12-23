//! `look` — See the screen or clipboard image (mode=window|cursor|desktop|clipboard)
//!
//! Pure native Windows capture (`win32_bitblt` / `PrintWindow` / `CF_BITMAP` + GDI+ JPEG)
//! with `privacy_mask` redaction and sampled FNV-1a `frame_hash` / `if_changed` change gating.

use super::Tool;
use serde_json::{json, Value};
use std::path::PathBuf;

pub struct Look;

const VALID_MODES: [&str; 5] = ["window", "cursor", "desktop", "clipboard", "region"];
const DEFAULT_MAX_WIDTH: i64 = 1280;
const CURSOR_BOX: (i64, i64) = (800, 600);

impl Tool for Look {
    fn name(&self) -> &'static str {
        "look"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "look", "description": "See the screen or clipboard image (mode=window|cursor|desktop|clipboard|region). Pass optional rect:[l,t,r,b] to crop any region, window title substring for background capture, if_changed=true to skip unchanged frames, or annotate=true for numbered Set-of-Mark UIA badges.", "parameters": {"type": "OBJECT", "properties": {"mode": {"type": "STRING", "enum": ["window", "cursor", "desktop", "clipboard", "region"]}, "rect": {"type": "ARRAY", "items": {"type": "INTEGER"}, "description": "Optional [left, top, right, bottom] screen region crop."}, "window": {"type": "STRING", "description": "Optional window title substring to capture directly via PrintWindow even when occluded in the background."}, "if_changed": {"type": "BOOLEAN", "description": "If true, skips returning base64 pixels when frame_hash matches the previous capture for the same target."}, "annotate": {"type": "BOOLEAN", "description": "Draw numbered Set-of-Mark UIA badges and return marks[]."}}, "required": []}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Capture screen or clipboard pixels (mode=window|cursor|desktop|clipboard, optional window for background PrintWindow capture) when the user asks what is visibly on screen. Pixels only — never call look before clicking, typing, or filling a web form (use act or browser directly)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let mode = normalize_mode(args);
        if !VALID_MODES.contains(&mode.as_str()) {
            return Ok(json!({"error": "mode must be window, cursor, desktop, clipboard, or region."}));
        }
        let max_width = max_width_arg(args);
        let if_changed = args.get("if_changed").and_then(Value::as_bool).unwrap_or(false);
        let annotate = args.get("annotate").and_then(Value::as_bool).unwrap_or(false);
        let custom_rect = match args.get("rect") {
            Some(v) if !v.is_null() => match parse_rect_arg(v) {
                Ok(r) => Some(r),
                Err(msg) => return Ok(json!({"error": msg, "code": "invalid_arg"})),
            },
            _ => None,
        };
        if mode == "region" && custom_rect.is_none() {
            return Ok(json!({
                "error": "look mode='region' requires rect: [left, top, right, bottom].",
                "code": "missing_arg"
            }));
        }
        if mode == "clipboard" && custom_rect.is_none() {
            return Ok(clipboard_image_result(max_width));
        }
        if let Some(rect) = custom_rect {
            return Ok(screen_capture_result_full("region", max_width, if_changed, Some(rect), annotate));
        }
        if let Some(win_q) = args.get("window").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
            return Ok(background_window_capture_result_opts(win_q, max_width, if_changed));
        }
        Ok(screen_capture_result_full(&mode, max_width, if_changed, None, annotate))
    }
}

// ---------------------------------------------------------------------------
// argument helpers
// ---------------------------------------------------------------------------

/// `str(args.get("mode") or settings.get("vision_crop") or "window").strip().lower()`
/// with Python truthiness for the falsy scalar shapes.
fn normalize_mode(args: &Value) -> String {
    let raw = match args.get("mode") {
        Some(Value::String(s)) => s.trim().to_lowercase(),
        Some(Value::Number(n)) => {
            if n.as_f64().map(|f| f == 0.0).unwrap_or(false) {
                String::new()
            } else {
                n.to_string()
            }
        }
        Some(Value::Bool(b)) => {
            if *b {
                "true".to_string()
            } else {
                String::new()
            }
        }
        _ => String::new(),
    };
    if raw.is_empty() {
        "window".to_string()
    } else {
        raw
    }
}

fn max_width_arg(args: &Value) -> i64 {
    let v = match args.get("max_width") {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .unwrap_or(DEFAULT_MAX_WIDTH),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(DEFAULT_MAX_WIDTH),
        _ => DEFAULT_MAX_WIDTH,
    };
    if v == 0 {
        DEFAULT_MAX_WIDTH
    } else {
        v
    }
}

/// `max(320, min(int(max_width or 1280), 2560))` from `capture_clipboard_image`.
#[cfg(test)]
fn clipboard_limit(max_width: i64) -> i64 {
    let v = if max_width == 0 {
        DEFAULT_MAX_WIDTH
    } else {
        max_width
    };
    v.clamp(320, 2560)
}

// ---------------------------------------------------------------------------
// crop geometry (port of hark/tools/vision.py compute_crop_rect)
// ---------------------------------------------------------------------------

/// Parses a `[left, top, right, bottom]` screen rectangle from a JSON array or comma-separated string.
/// Normalizes reversed corners and rejects degenerate rects (< 16x16 px).
pub(crate) fn parse_rect_arg(val: &Value) -> Result<[i64; 4], String> {
    let parse_i64 = |v: &Value| -> Option<i64> {
        match v {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
            Value::String(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        }
    };
    let coords: Vec<i64> = match val {
        Value::Array(items) if items.len() >= 4 => {
            let mut out = Vec::with_capacity(4);
            for item in items.iter().take(4) {
                match parse_i64(item) {
                    Some(n) => out.push(n),
                    None => return Err("rect must be [left, top, right, bottom] integers.".to_string()),
                }
            }
            out
        }
        Value::String(s) => {
            let parts: Vec<&str> = s.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
            if parts.len() != 4 {
                return Err("rect must be [left, top, right, bottom] integers.".to_string());
            }
            let mut out = Vec::with_capacity(4);
            for p in parts {
                match p.parse::<i64>() {
                    Ok(n) => out.push(n),
                    Err(_) => return Err("rect must be [left, top, right, bottom] integers.".to_string()),
                }
            }
            out
        }
        _ => return Err("rect must be [left, top, right, bottom] integers.".to_string()),
    };
    let l = coords[0].min(coords[2]);
    let t = coords[1].min(coords[3]);
    let r = coords[0].max(coords[2]);
    let b = coords[1].max(coords[3]);
    if r - l < 16 || b - t < 16 {
        return Err("rect is too small (minimum 16x16 pixels).".to_string());
    }
    Ok([l, t, r, b])
}

/// Clamps a user-supplied region rectangle into virtual screen bounds.
fn clamp_region_rect(rect: [i64; 4], screen_rect: [i64; 4]) -> [i64; 4] {
    let [sl, st, sr, sb] = screen_rect;
    let l = sl.max(rect[0].min(sr));
    let t = st.max(rect[1].min(sb));
    let r = l.max(rect[2].min(sr));
    let b = t.max(rect[3].min(sb));
    if r - l < 16 || b - t < 16 {
        [sl, st, sr, sb]
    } else {
        [l, t, r, b]
    }
}

/// Compute clamped screen crop geometry `[left, top, right, bottom]` for
/// `window`, `cursor`, or `desktop` mode.
fn compute_crop_rect(
    mode: &str,
    window_rect: Option<[i64; 4]>,
    cursor_pos: Option<(i64, i64)>,
    screen_rect: Option<[i64; 4]>,
    cursor_box: (i64, i64),
) -> [i64; 4] {
    let [sl, st, sr, sb] = screen_rect.unwrap_or([0, 0, 1920, 1080]);
    let sw = (sr - sl).max(1);
    let sh = (sb - st).max(1);
    let m = mode.trim().to_lowercase();
    let m = if m.is_empty() { "window".to_string() } else { m };
    if m == "desktop" {
        return [sl, st, sr, sb];
    }
    if m == "cursor" {
        let (cx, cy) = cursor_pos.unwrap_or((0, 0));
        let bw = sw.min(cursor_box.0.max(64));
        let bh = sh.min(cursor_box.1.max(64));
        let left = sl.max((cx - bw / 2).min(sr - bw));
        let top = st.max((cy - bh / 2).min(sb - bh));
        return [left, top, left + bw, top + bh];
    }
    let [wl, wt, wr, wb] = window_rect.unwrap_or([sl, st, sr, sb]);
    let cl = sl.max(wl.min(sr));
    let ct = st.max(wt.min(sb));
    let cr = cl.max(wr.min(sr));
    let cb = ct.max(wb.min(sb));
    if cr - cl < 32 || cb - ct < 32 {
        [sl, st, sr, sb]
    } else {
        [cl, ct, cr, cb]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Geometry {
    title: String,
    window_rect: [i64; 4],
    cursor: (i64, i64),
    screen: [i64; 4],
}

#[cfg(any(not(windows), test))]
fn json_i64(val: &Value, default: i64) -> i64 {
    match val {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .unwrap_or(default),
        Value::String(s) => s.trim().parse::<i64>().unwrap_or(default),
        _ => default,
    }
}

#[cfg(any(not(windows), test))]
fn int_array4(val: Option<&Value>, default: [i64; 4]) -> [i64; 4] {
    let mut out = default;
    if let Some(Value::Array(items)) = val {
        for (i, item) in items.iter().take(4).enumerate() {
            out[i] = json_i64(item, default[i]);
        }
    }
    out
}

/// Parse the geometry JSON printed by `GEOMETRY_PS` with Python-shaped fallbacks
/// (no foreground window => title "", window rect = screen rect; no cursor => 0,0).
#[cfg(any(not(windows), test))]
fn geometry_from_json(v: &Value) -> Geometry {
    let default_screen = [0, 0, 1920, 1080];
    let screen = int_array4(v.get("screen"), default_screen);
    let window_rect = int_array4(v.get("rect"), screen);
    let title = v
        .get("title")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let cursor = match v.get("cursor") {
        Some(Value::Array(items)) if items.len() >= 2 => {
            (json_i64(&items[0], 0), json_i64(&items[1], 0))
        }
        _ => (0, 0),
    };
    Geometry {
        title,
        window_rect,
        cursor,
        screen,
    }
}

/// Read the PNG IHDR width/height without any image crate.
fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w == 0 || h == 0 {
        None
    } else {
        Some((w, h))
    }
}

/// Read JPEG SOF0/SOF1/SOF2 width/height without any image crate.
fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 11 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 4 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD8 || marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        if matches!(marker, 0xC0 | 0xC1 | 0xC2 | 0xC3) && seg_len >= 7 {
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        }
        i += seg_len;
    }
    None
}

/// Resolve capture dimensions from the script JSON, falling back to PNG/JPEG headers.
fn resolve_dimensions(raw: &Value, bytes: &[u8]) -> Result<(u32, u32), String> {
    if let Some(err) = raw.get("error") {
        let msg = err
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| err.to_string());
        return Err(msg);
    }
    let w = raw.get("width").and_then(|v| v.as_i64()).unwrap_or(0);
    let h = raw.get("height").and_then(|v| v.as_i64()).unwrap_or(0);
    if w > 0 && h > 0 {
        return Ok((w as u32, h as u32));
    }
    png_dimensions(bytes)
        .or_else(|| jpeg_dimensions(bytes))
        .ok_or_else(|| "capture returned no image size".to_string())
}

#[cfg(windows)]
fn read_geometry_native() -> Geometry {
    let (title, window_rect, cursor, screen) = crate::win32_native::screen_geometry();
    Geometry {
        title,
        window_rect,
        cursor,
        screen,
    }
}

fn make_scratch_dir() -> Result<PathBuf, String> {
    super::make_scratch_dir("hark-look")
}

// ---------------------------------------------------------------------------
// handlers
// ---------------------------------------------------------------------------

/// Fast 64-bit FNV-1a sampled hash over encoded image bytes for Skydive-style change gating.
fn fnv1a_frame_hash(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    // Hash length first so different-size JPEGs diverge immediately.
    for b in (bytes.len() as u64).to_le_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let step = (bytes.len() / 4096).max(1);
    let mut i = 0usize;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(0x100000001b3);
        i += step;
    }
    format!("{h:016x}")
}

fn check_and_store_frame_hash(key: &str, hash: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static LAST: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let map = LAST.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    let changed = guard.get(key).map(|prev| prev.as_str() != hash).unwrap_or(true);
    guard.insert(key.to_string(), hash.to_string());
    changed
}

pub(crate) fn screen_capture_result(mode: &str, max_width: i64) -> Value {
    screen_capture_result_full(mode, max_width, false, None, false)
}

pub(crate) fn screen_capture_result_annotated(mode: &str, max_width: i64) -> Value {
    screen_capture_result_full(mode, max_width, false, None, true)
}

pub(crate) fn screen_capture_rect_result(rect: [i64; 4], max_width: i64) -> Value {
    screen_capture_result_full("region", max_width, false, Some(rect), false)
}

fn screen_capture_result_full(
    mode: &str,
    max_width: i64,
    if_changed: bool,
    custom_rect: Option<[i64; 4]>,
    annotate: bool,
) -> Value {
    #[cfg(not(windows))]
    {
        let _ = (mode, max_width, if_changed, custom_rect, annotate);
        return json!({"error": "Screen capture is only available on Windows."});
    }
    #[cfg(windows)]
    {
    let dir = match make_scratch_dir() {
        Ok(d) => d,
        Err(e) => return json!({"error": format!("Could not capture the screen: {e}")}),
    };
    let geom = read_geometry_native();
    let rect = match custom_rect {
        Some(r) => clamp_region_rect(r, geom.screen),
        None => compute_crop_rect(
            mode,
            Some(geom.window_rect),
            Some(geom.cursor),
            Some(geom.screen),
            CURSOR_BOX,
        ),
    };
    let width = (rect[2] - rect[0]).max(1);
    let height = (rect[3] - rect[1]).max(1);
    let out_path = dir.join("shot.jpg");

    let som_marks = if annotate {
        let target_hwnd = crate::win32_native::active_window().map(|w| w.hwnd).unwrap_or(0);
        super::vision_grounding::collect_som_marks(target_hwnd, rect, 48)
    } else {
        Vec::new()
    };
    let som_boxes: Vec<crate::win32_native::SomBox> = som_marks
        .iter()
        .map(|m| crate::win32_native::SomBox { id: m.id, rect: m.rect })
        .collect();

    let cap_t = std::time::Instant::now();
    let native_capture = if !som_boxes.is_empty() {
        crate::win32_native::capture_rect_jpeg_annotated(
            rect[0] as i32,
            rect[1] as i32,
            width as i32,
            height as i32,
            max_width as i32,
            &som_boxes,
            &out_path,
        )
    } else {
        crate::win32_native::capture_rect_jpeg(
            rect[0] as i32,
            rect[1] as i32,
            width as i32,
            height as i32,
            max_width as i32,
            &out_path,
        )
    };
    crate::metrics::note_capture_ms(cap_t.elapsed().as_millis() as u64);

    let raw = match native_capture {
        Ok((nw, nh)) => json!({ "ok": true, "width": nw, "height": nh, "mime": "image/jpeg", "engine": "win32_bitblt" }),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": format!("Could not capture the screen: {e}")});
        }
    };
    if let Some(err) = raw.get("error") {
        let _ = std::fs::remove_dir_all(&dir);
        let msg = err.as_str().map(|s| s.to_string()).unwrap_or_else(|| err.to_string());
        return json!({"error": format!("Could not capture the screen: {msg}")});
    }
    let bytes = match std::fs::read(&out_path) {
        Ok(b) if !b.is_empty() => b,
        Ok(_) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": "Could not capture the screen: screenshot file is empty"});
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": format!("Could not capture the screen: {e}")});
        }
    };
    let (w, h) = match resolve_dimensions(&raw, &bytes) {
        Ok(d) => d,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": format!("Could not capture the screen: {e}")});
        }
    };
    let mime = raw
        .get("mime")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
                "image/jpeg"
            } else {
                "image/png"
            }
        });
    let frame_hash = fnv1a_frame_hash(&bytes);
    let cache_key = format!("screen:{mode}:{}:{}:{}:{}", rect[0], rect[1], rect[2], rect[3]);
    let frame_changed = check_and_store_frame_hash(&cache_key, &frame_hash);
    if if_changed && !frame_changed {
        let _ = std::fs::remove_dir_all(&dir);
        return json!({
            "skipped": true,
            "reason": "unchanged",
            "mode": mode,
            "rect": rect.to_vec(),
            "window": geom.title,
            "frame_hash": frame_hash,
            "frame_changed": false,
        });
    }
    let image = crate::audio::base64_from_bytes(&bytes);
    let mut out = json!({
        "skipped": false,
        "mode": mode,
        "rect": rect.to_vec(),
        "window": geom.title,
        "mime": mime,
        "bytes": bytes.len(),
        "width": w,
        "height": h,
        "max_width": max_width,
        "frame_hash": frame_hash,
        "frame_changed": frame_changed,
        "path": out_path.to_string_lossy(),
        "image": image,
    });
    if !som_marks.is_empty() {
        out["som"] = json!(true);
        out["marks"] = json!(som_marks
            .iter()
            .map(|m| json!({"id": m.id, "role": m.role, "name": m.name, "rect": m.rect}))
            .collect::<Vec<_>>());
    }
    if let Some(ch) = crate::screen_watch::latest_change() {
        out["last_change"] = json!(ch.to_context_line());
        out["last_change_rect"] = json!(ch.union_rect);
    }
    out
    }
}

fn background_window_capture_result_opts(window_query: &str, max_width: i64, if_changed: bool) -> Value {
    #[cfg(not(windows))]
    {
        let _ = (window_query, max_width);
        return json!({"error": "Background window capture is only available on Windows."});
    }
    #[cfg(windows)]
    {
        let wins = match crate::win32_native::list_windows(false) {
            Ok(w) => w,
            Err(e) => return json!({"error": format!("Could not enumerate windows: {e}")}),
        };
        let win_vals: Vec<Value> = wins
            .iter()
            .filter(|w| w.hwnd != 0)
            .map(|w| {
                let proc_name = crate::win32_native::process_name_for_pid(w.pid.max(0) as u32);
                json!({"hwnd": w.hwnd, "title": w.title, "process": proc_name})
            })
            .collect();
        let Some(matched_hwnd) = crate::tools::act::match_window_target(window_query, &win_vals)
            .and_then(|v| v.get("hwnd").and_then(|h| h.as_i64()))
        else {
            return json!({"error": format!("No visible window matching '{window_query}'.")});
        };
        let Some(target) = wins.into_iter().find(|w| w.hwnd == matched_hwnd) else {
            return json!({"error": format!("No visible window matching '{window_query}'.")});
        };
        let dir = match make_scratch_dir() {
            Ok(d) => d,
            Err(e) => return json!({"error": format!("Could not capture window: {e}")}),
        };
        let out_path = dir.join("shot.jpg");
        let cap_t = std::time::Instant::now();
        let (w, h) = match crate::win32_native::capture_window_jpeg(target.hwnd, max_width as i32, &out_path) {
            Ok(dims) => dims,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return json!({"error": format!("Could not capture window '{}': {e}", target.title)});
            }
        };
        crate::metrics::note_capture_ms(cap_t.elapsed().as_millis() as u64);
        let bytes = match std::fs::read(&out_path) {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => {
                let _ = std::fs::remove_dir_all(&dir);
                return json!({"error": "Window capture file is empty."});
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return json!({"error": format!("Could not read window capture: {e}")});
            }
        };
        let frame_hash = fnv1a_frame_hash(&bytes);
        let cache_key = format!("bg:{}", target.hwnd);
        let frame_changed = check_and_store_frame_hash(&cache_key, &frame_hash);
        if if_changed && !frame_changed {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({
                "skipped": true,
                "reason": "unchanged",
                "mode": "window",
                "background": true,
                "rect": target.rect.to_vec(),
                "window": target.title,
                "frame_hash": frame_hash,
                "frame_changed": false,
            });
        }
        let image = crate::audio::base64_from_bytes(&bytes);
        json!({
            "skipped": false,
            "mode": "window",
            "background": true,
            "engine": "win32_printwindow",
            "rect": target.rect.to_vec(),
            "window": target.title,
            "mime": "image/jpeg",
            "bytes": bytes.len(),
            "width": w,
            "height": h,
            "max_width": max_width,
            "frame_hash": frame_hash,
            "frame_changed": frame_changed,
            "path": out_path.to_string_lossy(),
            "image": image,
        })
    }
}

fn clipboard_image_result(_max_width: i64) -> Value {
    if !cfg!(windows) {
        return json!({"error": "Clipboard image capture is only available on Windows."});
    }
    let dir = match make_scratch_dir() {
        Ok(d) => d,
        Err(e) => return json!({"error": format!("Could not read clipboard image: {e}")}),
    };
    let out_path = dir.join("clip.jpg");
    let (w, h) = match crate::win32_native::capture_clipboard_jpeg(&out_path) {
        Ok(dims) => dims,
        Err(msg) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": msg});
        }
    };
    let bytes = match std::fs::read(&out_path) {
        Ok(b) if !b.is_empty() => b,
        Ok(_) | Err(_) => {
            let _ = std::fs::remove_dir_all(&dir);
            return json!({"error": "No image found in the clipboard."});
        }
    };
    let image = crate::audio::base64_from_bytes(&bytes);
    json!({
        "image": image,
        "mime": "image/jpeg",
        "bytes": bytes.len(),
        "width": w,
        "height": h,
        "mode": "clipboard",
        "path": out_path.to_string_lossy(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn mode_defaults_and_invalid_mode_payload() {
        assert_eq!(normalize_mode(&json!({})), "window");
        assert_eq!(normalize_mode(&json!({"mode": null})), "window");
        assert_eq!(normalize_mode(&json!({"mode": ""})), "window");
        assert_eq!(normalize_mode(&json!({"mode": "  "})), "window");
        assert_eq!(normalize_mode(&json!({"mode": false})), "window");
        assert_eq!(normalize_mode(&json!({"mode": 0})), "window");
        assert_eq!(normalize_mode(&json!({"mode": " Cursor "})), "cursor");
        assert_eq!(normalize_mode(&json!({"mode": "DESKTOP"})), "desktop");
        assert_eq!(normalize_mode(&json!({"mode": "clipboard"})), "clipboard");

        let bad = Look.call(&json!({"mode": "screen"})).expect("invalid returns value");
        assert_eq!(bad["error"], "mode must be window, cursor, desktop, clipboard, or region.");
        let bad_num = Look.call(&json!({"mode": 7})).expect("invalid returns value");
        assert_eq!(bad_num["error"], "mode must be window, cursor, desktop, clipboard, or region.");
    }

    #[test]
    fn max_width_and_clipboard_limit_match_python() {
        assert_eq!(max_width_arg(&json!({})), 1280);
        assert_eq!(max_width_arg(&json!({"max_width": 0})), 1280);
        assert_eq!(max_width_arg(&json!({"max_width": 640})), 640);
        assert_eq!(max_width_arg(&json!({"max_width": "800"})), 800);
        assert_eq!(max_width_arg(&json!({"max_width": "big"})), 1280);
        assert_eq!(max_width_arg(&json!({"max_width": 640.9})), 640);

        assert_eq!(clipboard_limit(0), 1280);
        assert_eq!(clipboard_limit(100), 320);
        assert_eq!(clipboard_limit(-5), 320);
        assert_eq!(clipboard_limit(1280), 1280);
        assert_eq!(clipboard_limit(5000), 2560);
        assert_eq!(clipboard_limit(320), 320);
    }

    #[test]
    fn crop_rect_desktop_and_cursor_modes() {
        let screen = Some([0, 0, 1920, 1080]);
        assert_eq!(
            compute_crop_rect("desktop", Some([10, 10, 500, 500]), Some((5, 5)), screen, CURSOR_BOX),
            [0, 0, 1920, 1080]
        );
        // centered cursor box 800x600
        assert_eq!(
            compute_crop_rect("cursor", None, Some((500, 400)), screen, CURSOR_BOX),
            [100, 100, 900, 700]
        );
        // cursor at top-left clamps to screen origin
        assert_eq!(
            compute_crop_rect("cursor", None, Some((0, 0)), screen, CURSOR_BOX),
            [0, 0, 800, 600]
        );
        // cursor at bottom-right clamps to screen edge
        assert_eq!(
            compute_crop_rect("cursor", None, Some((1900, 1070)), screen, CURSOR_BOX),
            [1120, 480, 1920, 1080]
        );
        // a cursor box larger than the screen is capped at screen size
        assert_eq!(
            compute_crop_rect("cursor", None, Some((100, 100)), Some([0, 0, 640, 480]), (800, 600)),
            [0, 0, 640, 480]
        );
    }

    #[test]
    fn crop_rect_window_mode_clamps_and_falls_back() {
        let screen = Some([0, 0, 1920, 1080]);
        // window partly off the top-left edge is clamped
        assert_eq!(
            compute_crop_rect("window", Some([-100, -50, 900, 700]), None, screen, CURSOR_BOX),
            [0, 0, 900, 700]
        );
        // window partly off the bottom-right edge is clamped
        assert_eq!(
            compute_crop_rect("window", Some([1800, 100, 2200, 1500]), None, screen, CURSOR_BOX),
            [1800, 100, 1920, 1080]
        );
        // too-small window (<32px in either axis) falls back to full screen
        assert_eq!(
            compute_crop_rect("window", Some([10, 10, 30, 30]), None, screen, CURSOR_BOX),
            [0, 0, 1920, 1080]
        );
        assert_eq!(
            compute_crop_rect("window", Some([10, 10, 500, 30]), None, screen, CURSOR_BOX),
            [0, 0, 1920, 1080]
        );
        // missing window rect falls back to full screen
        assert_eq!(
            compute_crop_rect("window", None, None, screen, CURSOR_BOX),
            [0, 0, 1920, 1080]
        );
        // empty mode behaves like window
        assert_eq!(
            compute_crop_rect("", Some([100, 100, 700, 500]), None, screen, CURSOR_BOX),
            [100, 100, 700, 500]
        );
    }

    #[test]
    fn parse_and_clamp_region_rect_handles_arrays_strings_and_edges() {
        assert_eq!(parse_rect_arg(&json!([10, 20, 310, 220])).unwrap(), [10, 20, 310, 220]);
        assert_eq!(parse_rect_arg(&json!([300, 400, 100, 200])).unwrap(), [100, 200, 300, 400]);
        assert_eq!(parse_rect_arg(&json!("0, 10, 500, 300")).unwrap(), [0, 10, 500, 300]);
        assert!(parse_rect_arg(&json!([10, 10, 20, 100])).is_err());
        assert!(parse_rect_arg(&json!([1, 2, 3])).is_err());
        assert!(parse_rect_arg(&json!(["a", 2, 300, 400])).is_err());

        assert_eq!(
            clamp_region_rect([-50, -20, 400, 300], [0, 0, 1920, 1080]),
            [0, 0, 400, 300]
        );
        // Tiny off-screen slice falls back to full screen.
        assert_eq!(
            clamp_region_rect([5000, 5000, 5200, 5200], [0, 0, 1920, 1080]),
            [0, 0, 1920, 1080]
        );
        // look(mode='region') without rect fails cleanly.
        let err = Look.call(&json!({"mode": "region"})).unwrap();
        assert_eq!(err["code"], "missing_arg");
    }

    #[test]
    fn geometry_json_parses_with_python_fallbacks() {
        let full = json!({
            "hwnd": 123,
            "title": "  Notepad  ",
            "rect": [10, 20, 810, 620],
            "cursor": [400, 300],
            "screen": [0, 0, 1920, 1080]
        });
        let g = geometry_from_json(&full);
        assert_eq!(g.title, "Notepad");
        assert_eq!(g.window_rect, [10, 20, 810, 620]);
        assert_eq!(g.cursor, (400, 300));
        assert_eq!(g.screen, [0, 0, 1920, 1080]);

        // missing fields: screen defaults, window rect inherits screen, title empty
        let empty = geometry_from_json(&json!({}));
        assert_eq!(empty.title, "");
        assert_eq!(empty.screen, [0, 0, 1920, 1080]);
        assert_eq!(empty.window_rect, [0, 0, 1920, 1080]);
        assert_eq!(empty.cursor, (0, 0));

        // stringified numbers are tolerated, extra array entries ignored
        let loose = geometry_from_json(&json!({
            "title": 5,
            "rect": ["1", 2, 3, 4, 99],
            "cursor": ["7", 8],
            "screen": [0, 0, 800, 600]
        }));
        assert_eq!(loose.title, "");
        assert_eq!(loose.window_rect, [1, 2, 3, 4]);
        assert_eq!(loose.cursor, (7, 8));
    }

    #[test]
    fn png_dimensions_and_capture_result_parsing() {
        // minimal PNG header: signature + IHDR length/type + 800x600 big-endian
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&800u32.to_be_bytes());
        png.extend_from_slice(&600u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        assert_eq!(png_dimensions(&png), Some((800, 600)));
        assert_eq!(png_dimensions(&png[..20]), None);
        assert_eq!(png_dimensions(b"not a png at all, definitely not"), None);

        let ok = json!({"ok": true, "width": 1024, "height": 768});
        assert_eq!(resolve_dimensions(&ok, &png), Ok((1024, 768)));
        // missing dimensions fall back to the PNG header
        assert_eq!(resolve_dimensions(&json!({"ok": true}), &png), Ok((800, 600)));
        // script error wins over the file header
        let err = resolve_dimensions(&json!({"error": "boom"}), &png).unwrap_err();
        assert_eq!(err, "boom");
        // no dimensions anywhere is an error
        assert!(resolve_dimensions(&json!({}), b"junk").is_err());
    }

    #[test]
    fn jpeg_dimensions_parses_sof0_header() {
        // Minimal JPEG: SOI + APP0(4) + SOF0(11) with height=720, width=1280
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        jpg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        jpg.extend_from_slice(&720u16.to_be_bytes());
        jpg.extend_from_slice(&1280u16.to_be_bytes());
        jpg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00]);
        assert_eq!(jpeg_dimensions(&jpg), Some((1280, 720)));
        assert_eq!(resolve_dimensions(&json!({"ok": true}), &jpg), Ok((1280, 720)));
        assert_eq!(jpeg_dimensions(b"not a jpeg"), None);
    }

    #[test]
    fn scratch_dir_is_created_under_a_writable_base() {
        let candidates = super::super::scratch_candidates();
        assert!(candidates
            .iter()
            .any(|p| p.ends_with(Path::new("target").join("tmp"))));
        let dir = make_scratch_dir().expect("scratch dir");
        assert!(dir.is_dir(), "{}", dir.display());
        let probe = dir.join("probe.txt");
        std::fs::write(&probe, b"ok").expect("writable scratch dir");
        assert_eq!(std::fs::read_to_string(&probe).unwrap(), "ok");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn frame_hash_detects_identical_vs_changed_bytes() {
        let a = fnv1a_frame_hash(b"same-frame-bytes-1234");
        let b = fnv1a_frame_hash(b"same-frame-bytes-1234");
        let c = fnv1a_frame_hash(b"diff-frame-bytes-1234");
        assert_eq!(a.len(), 16);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(check_and_store_frame_hash("unit_test_key_1", &a));
        assert!(!check_and_store_frame_hash("unit_test_key_1", &b));
        assert!(check_and_store_frame_hash("unit_test_key_1", &c));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs a live desktop session"]
    fn look_live_captures_desktop_jpeg() {
        let out = Look.call(&json!({"mode": "desktop"})).expect("desktop capture");
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["skipped"], false);
        assert_eq!(out["mode"], "desktop");
        assert_eq!(out["mime"], "image/jpeg");
        assert_eq!(out["rect"].as_array().expect("rect").len(), 4);
        let bytes = out["bytes"].as_u64().expect("bytes");
        assert!(bytes > 100, "jpeg too small: {bytes}");
        let image = out["image"].as_str().expect("image");
        assert!(image.starts_with("/9j/"), "jpeg base64 prefix");
        assert_eq!(out["width"].as_u64().expect("width") > 0, true);
        assert_eq!(out["height"].as_u64().expect("height") > 0, true);
        let path = out["path"].as_str().expect("path");
        assert!(Path::new(path).is_file(), "{path}");
        let _ = std::fs::remove_dir_all(Path::new(path).parent().unwrap_or(Path::new(".")));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs a live desktop session"]
    fn look_live_window_and_cursor_modes_return_jpeg() {
        for mode in ["window", "cursor"] {
            let out = Look.call(&json!({"mode": mode})).expect("capture");
            assert!(out.get("error").is_none(), "{mode}: {out}");
            assert_eq!(out["mode"], mode);
            assert_eq!(out["mime"], "image/jpeg");
            assert_eq!(out["skipped"], false);
            let rect = out["rect"].as_array().expect("rect");
            assert_eq!(rect.len(), 4);
            let w = out["width"].as_u64().expect("width");
            let h = out["height"].as_u64().expect("height");
            assert!(w > 0 && h > 0, "{mode}: {w}x{h}");
            assert!(out["bytes"].as_u64().unwrap_or(0) > 100, "{mode}");
            assert!(out["image"].as_str().unwrap_or("").starts_with("/9j/"));
            assert!(out["window"].is_string());
            let path = out["path"].as_str().expect("path");
            assert!(Path::new(path).is_file(), "{path}");
            let _ = std::fs::remove_dir_all(Path::new(path).parent().unwrap_or(Path::new(".")));
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs a live clipboard image"]
    fn look_live_clipboard_returns_image_or_error() {
        let out = Look.call(&json!({"mode": "clipboard"})).expect("clipboard capture");
        if let Some(err) = out.get("error") {
            assert_eq!(err, "No image found in the clipboard.");
        } else {
            assert_eq!(out["mode"], "clipboard");
            assert_eq!(out["mime"], "image/png");
            assert!(out["bytes"].as_u64().unwrap_or(0) > 0);
            assert!(out["width"].as_u64().unwrap_or(0) > 0);
            assert!(out["height"].as_u64().unwrap_or(0) > 0);
            assert!(out["image"].as_str().unwrap_or("").starts_with("iVBORw0KGgo"));
        }
    }
}
