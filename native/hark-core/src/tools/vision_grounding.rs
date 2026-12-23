//! Universal visual grounding — Gemini bbox → screen coordinates.
//!
//! Port of `hark/tools/visual_grounding.py`: capture a window, ask Gemini for the
//! normalized `[ymin, xmin, ymax, xmax]` box (0..1000) of a described UI target,
//! and convert it to absolute screen pixels. The handler stays here; the click and
//! type primitives live in `act`.
//!
//! Keys come from the same place the Python build reads: `HARK_KEYS_PATH`, else
//! the resolved user profile's `keys.json`, else the legacy
//! `~/.config/gemini-api/keys.json`; `GEMINI_API_KEY` / `GOOGLE_API_KEY` are a
//! last-resort fallback. A missing key is reported, never guessed.

use crate::policy::redact_secrets;
use fancy_regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const API_ROOT: &str = "https://generativelanguage.googleapis.com";
const MODEL_LADDER: [&str; 4] = [
    "gemini-2.5-flash",
    "gemini-2.5-flash-lite",
    "gemini-3.5-flash-lite",
    "gemini-4-hydrogen",
];

fn resolved_model_ladder() -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    if let Ok(custom) = std::env::var("HARK_VISION_MODEL") {
        let trimmed = custom.trim().to_string();
        if !trimmed.is_empty() {
            list.push(trimmed);
        }
    }
    for m in MODEL_LADDER {
        if !list.iter().any(|x| x == m) {
            list.push(m.to_string());
        }
    }
    list
}

const BBOX_PROMPT: &str = "You are a precise desktop UI vision grounder. Locate the clickable UI element described as: '{target}'.\n\
Distinguish navigation tabs/buttons carefully from media thumbnails:\n\
- If '{target}' names a tab or section (e.g. 'วิดีโอ'/'Videos' tab next to 'หน้าแรก'/'Home', 'แท็บ', 'Shorts', 'Live', 'Playlists', 'Posts'), locate the SMALL TEXT TAB in the horizontal navigation bar — NOT a video thumbnail below it.\n\
- Only pick a video thumbnail when '{target}' explicitly asks for a clip/video item (e.g. 'คลิปแรก'/'วิดีโอแรก'/'first video' or a specific video title).\n\
- For 'ช่องแชท'/'ช่องค้นหา', locate the text input box. For 'ปุ่มเล่น', locate the play button.\n\
Return ONLY a JSON object with keys: \
{{\"found\": true, \"box_2d\": [ymin, xmin, ymax, xmax], \"label\": \"short label\"}} \
where coordinates are integers normalized to 0..1000 relative to the image, tightly framing the exact clickable target.\n\
If the element is genuinely not visible in the image, return {{\"found\": false, \"reason\": \"not visible\"}}.";

fn py_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn py_round_i64(f: f64) -> i64 {
    f.round_ties_even() as i64
}

use crate::cap_chars;

fn bbox_fence_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)```(?:json)?\s*(\{.*?\})\s*```").expect("bbox fence regex"))
}

fn bbox_obj_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)\{.*\}").expect("bbox object regex"))
}

/// Extract `{found, box_2d, label, reason}` from a Gemini JSON/markdown response.
pub fn parse_bbox_response(text: &str) -> Option<Value> {
    let raw = text.trim();
    if raw.is_empty() {
        return None;
    }
    let fenced = bbox_fence_re()
        .captures(raw)
        .ok()
        .flatten()
        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
    let mut candidate = fenced.unwrap_or_else(|| raw.to_string());
    if !candidate.starts_with('{') {
        let found = bbox_obj_re()
            .find(&candidate)
            .ok()
            .flatten()
            .map(|m| m.as_str().to_string());
        candidate = found?;
    }
    let data: Value = serde_json::from_str(&candidate).ok()?;
    if !data.is_object() {
        return None;
    }
    if !py_truthy(data.get("found")) {
        let reason = data
            .get("reason")
            .filter(|v| py_truthy(Some(v)))
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_else(|| "target not visible".to_string());
        return Some(json!({"found": false, "reason": reason}));
    }
    let box_2d = data.get("box_2d")?.as_array()?;
    if box_2d.len() != 4 {
        return None;
    }
    let mut nums = [0i64; 4];
    for (i, v) in box_2d.iter().enumerate() {
        let f = match v {
            Value::Number(n) => n.as_f64()?,
            Value::String(s) => s.trim().parse::<f64>().ok()?,
            _ => return None,
        };
        nums[i] = py_round_i64(f).clamp(0, 1000);
    }
    let (mut ymin, mut xmin, mut ymax, mut xmax) = (nums[0], nums[1], nums[2], nums[3]);
    if ymax < ymin {
        std::mem::swap(&mut ymin, &mut ymax);
    }
    if xmax < xmin {
        std::mem::swap(&mut xmin, &mut xmax);
    }
    let label = data
        .get("label")
        .filter(|v| py_truthy(Some(v)))
        .map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default();
    Some(json!({
        "found": true,
        "box_2d": [ymin, xmin, ymax, xmax],
        "label": cap_chars(&label, 80),
    }))
}

fn int4(rect: &[i64]) -> [i64; 4] {
    [rect[0], rect[1], rect[2], rect[3]]
}

/// Normalized `[ymin, xmin, ymax, xmax]` + window rect → pixel `{x, y, w, h, cx, cy}`.
pub fn bbox_to_screen_rect(box_2d: &[i64], rect: &[i64]) -> Value {
    let [ymin, xmin, ymax, xmax] = int4(box_2d);
    let [left, top, right, bottom] = int4(rect);
    let win_w = (right - left).max(1) as f64;
    let win_h = (bottom - top).max(1) as f64;
    let x = py_round_i64(left as f64 + (xmin as f64 / 1000.0) * win_w);
    let y = py_round_i64(top as f64 + (ymin as f64 / 1000.0) * win_h);
    let w = 16.max(py_round_i64(((xmax - xmin) as f64 / 1000.0) * win_w));
    let h = 16.max(py_round_i64(((ymax - ymin) as f64 / 1000.0) * win_h));
    json!({"x": x, "y": y, "w": w, "h": h, "cx": x + w / 2, "cy": y + h / 2})
}

/// Normalized box center + window rect → absolute `(x, y)`.
pub fn bbox_to_screen_point(box_2d: &[i64], rect: &[i64]) -> (i64, i64) {
    let [ymin, xmin, ymax, xmax] = int4(box_2d);
    let [left, top, right, bottom] = int4(rect);
    let width = (right - left).max(1) as f64;
    let height = (bottom - top).max(1) as f64;
    let x = py_round_i64(left as f64 + ((xmin + xmax) as f64 / 2000.0) * width);
    let y = py_round_i64(top as f64 + ((ymin + ymax) as f64 / 2000.0) * height);
    (x, y)
}

// ---------------------------------------------------------------------------
// key pool resolution (hark/core/paths.py + hark/llm/pool.load_pool_keys)
// ---------------------------------------------------------------------------

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn legacy_profile_exists(root: &Path) -> bool {
    const MARKERS: [&str; 10] = [
        "config.json",
        "keys.json",
        "sessions.jsonl",
        "dictionary.json",
        "vectors.sqlite",
        "profile.yaml",
        "timers.json",
        "evolution",
        "snapshots",
        "hark",
    ];
    root.is_dir() && MARKERS.iter().any(|m| root.join(m).exists())
}

pub(crate) fn user_root() -> PathBuf {
    if let Some(home) = env_nonempty("HARK_HOME") {
        return PathBuf::from(home);
    }
    let home = home_dir();
    let legacy = home.join(".hark");
    if legacy_profile_exists(&legacy) {
        return legacy;
    }
    if cfg!(windows) {
        let base = env_nonempty("LOCALAPPDATA")
            .or_else(|| env_nonempty("APPDATA"))
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        base.join("Hark")
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support").join("Hark")
    } else {
        env_nonempty("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("share"))
            .join("hark")
    }
}

/// Resolves the Gemini API `keys.json` path (`HARK_KEYS_PATH`, profile dir, or legacy fallback).
pub fn api_keys_path() -> PathBuf {
    if let Some(path) = env_nonempty("HARK_KEYS_PATH") {
        return PathBuf::from(path);
    }
    let preferred = user_root().join("keys.json");
    let legacy = home_dir().join(".config").join("gemini-api").join("keys.json");
    if !preferred.is_file() && legacy.is_file() {
        return legacy;
    }
    preferred
}

/// Unique non-empty keys from `keys.json`, then env fallbacks.
pub fn load_api_keys() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |raw: &str| {
        let v = raw.trim();
        if !v.is_empty() && !out.iter().any(|k| k == v) {
            out.push(v.to_string());
        }
    };
    if let Ok(text) = std::fs::read_to_string(api_keys_path()) {
        if let Ok(data) = serde_json::from_str::<Value>(&text) {
            let items = match &data {
                Value::Object(obj) => obj.get("keys").cloned().unwrap_or(Value::Null),
                Value::Array(_) => data.clone(),
                _ => Value::Null,
            };
            if let Value::Array(list) = items {
                for item in list {
                    match item {
                        Value::String(s) => push(&s),
                        Value::Object(obj) => {
                            let s = obj
                                .get("key")
                                .or_else(|| obj.get("api_key"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            push(s);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    for name in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
        if let Some(key) = env_nonempty(name) {
            push(&key);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Gemini call
// ---------------------------------------------------------------------------

fn extract_text(resp: &Value) -> String {
    let parts = resp
        .get("candidates")
        .and_then(|v| v.get(0))
        .and_then(|v| v.get("content"))
        .and_then(|v| v.get("parts"))
        .and_then(|v| v.as_array());
    let Some(parts) = parts else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns a process-wide pooled `ureq::Agent` with persistent TLS and HTTP keep-alive.
pub(crate) fn shared_gemini_agent() -> Result<&'static ureq::Agent, String> {
    static AGENT: OnceLock<Result<ureq::Agent, String>> = OnceLock::new();
    AGENT
        .get_or_init(|| {
            let tls = native_tls::TlsConnector::new()
                .map_err(|e| format!("TLS init error: {e}"))?;
            Ok(ureq::AgentBuilder::new()
                .tls_connector(std::sync::Arc::new(tls))
                .timeout_connect(Duration::from_secs(8))
                .build())
        })
        .as_ref()
        .map_err(|e| e.clone())
}

fn post_gemini(url: &str, key: &str, payload: &Value, timeout_s: u64) -> Result<Value, (u16, String)> {
    let agent = shared_gemini_agent().map_err(|e| (0, e))?;
    match agent
        .post(url)
        .timeout(Duration::from_secs(timeout_s.max(1)))
        .set("Content-Type", "application/json")
        .set("x-goog-api-key", key)
        .send_string(&payload.to_string())
    {
        Ok(resp) => {
            let body = resp.into_string().unwrap_or_default();
            serde_json::from_str(&body)
                .map_err(|e| (0, redact_secrets(&format!("bad JSON from Gemini: {e}: {}", cap_chars(&body, 300)))))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err((code, redact_secrets(&cap_chars(&body, 300))))
        }
        Err(e) => Err((0, redact_secrets(&format!("Network error: {e}")))),
    }
}

/// Call Gemini `generateContent` with arbitrary parts through the same model ladder
/// and key list (`pool.generate_multimodal`). Returns `{model, text}` or `{error}`.
pub fn generate_multimodal(
    parts: Vec<Value>,
    temperature: f64,
    max_tokens: i64,
    response_mime_type: &str,
    timeout_s: u64,
) -> Value {
    let keys = load_api_keys();
    if keys.is_empty() {
        return json!({
            "error": format!(
                "No Gemini API key configured. Add one to {} or set GEMINI_API_KEY.",
                api_keys_path().display()
            )
        });
    }
    let mut gen_cfg = json!({
        "temperature": temperature,
        "maxOutputTokens": max_tokens,
    });
    if !response_mime_type.is_empty() {
        gen_cfg["responseMimeType"] = json!(response_mime_type);
    }
    let payload = json!({
        "contents": [{"role": "user", "parts": parts}],
        "generationConfig": gen_cfg,
    });
    let mut last_error = String::new();
    let models = resolved_model_ladder();
    for model_owned in &models {
        let model = model_owned.as_str();
        let url = format!("{API_ROOT}/v1beta/models/{model}:generateContent");
        for key in &keys {
            match post_gemini(&url, key, &payload, timeout_s) {
                Ok(resp) => {
                    return json!({"model": model, "text": extract_text(&resp)});
                }
                Err((code, body)) => {
                    last_error = if code == 0 {
                        body
                    } else {
                        format!("{model} HTTP {code}: {body}")
                    };
                    // 404/400 is model/request-specific: skip to the next model in the ladder.
                    if code == 404 || code == 400 {
                        break;
                    }
                    // 401/403/429/5xx may be key-specific or transient: try the next key.
                }
            }
        }
    }
    json!({"error": if last_error.is_empty() { "Gemini call failed".to_string() } else { last_error }})
}

const SOM_PROMPT: &str = "You are a precise desktop UI grounder using Set-of-Mark (SoM) overlays.\n\
Interactive UI controls in the screenshot are outlined with numbered badges [1], [2], [3]...\n\
Badge legend:\n{legend}\n\n\
Target to locate: '{target}'\n\
Rules:\n\
- PREFER picking the matching numbered badge: {{\"found\": true, \"mark\": <number>, \"label\": \"short label\"}}\n\
- Distinguish navigation tabs/buttons carefully from thumbnails (e.g. 'วิดีโอ'/'Videos' tab is the small tab in the nav bar, NOT a video thumbnail).\n\
- ONLY if the target is NOT covered by any numbered badge (e.g. pure canvas/image/unlabelled icon), return {{\"found\": true, \"box_2d\": [ymin, xmin, ymax, xmax], \"label\": \"short label\"}} normalized to 0..1000.\n\
- If the target is genuinely not visible, return {{\"found\": false, \"reason\": \"not visible\"}}.\n\
Return ONLY the JSON object.";

/// One Set-of-Mark (`SoM`) interactive UIA mark clipped to a capture rectangle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SomMark {
    pub id: u32,
    pub role: String,
    pub name: String,
    pub rect: [i32; 4],
}

fn som_role_priority(role: &str) -> u8 {
    match role {
        // Open popup/context menu items MUST always beat background sidebar links under the mark cap.
        "menuitem" => 4,
        "tab" | "button" | "link" => 3,
        "input" | "select" | "checkbox" | "radio" | "slider" | "listitem" | "treeitem" => 2,
        _ => 1,
    }
}

/// Computes a relevance priority boost when a UIA control name matches the requested target query.
fn som_target_boost(node_name: &str, target_hint: Option<&str>) -> u8 {
    let Some(raw_target) = target_hint else {
        return 0;
    };
    let target_lo = raw_target.trim().to_lowercase();
    let name_lo = node_name.trim().to_lowercase();
    if target_lo.is_empty() || name_lo.is_empty() {
        return 0;
    }
    if name_lo == target_lo || name_lo.contains(&target_lo) {
        return 20;
    }
    if name_lo.chars().count() >= 2 && target_lo.contains(&name_lo) {
        return 16;
    }
    let hits = target_lo
        .split_whitespace()
        .filter(|tok| tok.chars().count() >= 2 && name_lo.contains(tok))
        .count();
    (hits.saturating_mul(6)).min(18) as u8
}

/// Filters raw UIA nodes into clean, non-overlapping Set-of-Mark (`SoM`) badges inside `crop_rect`.
pub fn filter_som_marks(
    nodes: &[crate::win_com::BrowserUiNode],
    crop_rect: [i64; 4],
    max_marks: usize,
) -> Vec<SomMark> {
    filter_som_marks_for_target(nodes, crop_rect, max_marks, None)
}

/// Returns true when `outer` strictly encloses `inner` and is at least twice its area.
fn rect_wraps_smaller(outer: [i32; 4], inner: [i32; 4]) -> bool {
    let [ol, ot, or, ob] = outer;
    let [il, it, ir, ib] = inner;
    if ol > il || ot > it || or < ir || ob < ib {
        return false;
    }
    let oa = ((or - ol).max(0) as i64) * ((ob - ot).max(0) as i64);
    let ia = ((ir - il).max(1) as i64) * ((ib - it).max(1) as i64);
    oa >= ia.saturating_mul(2)
}

/// Filters UIA nodes into `SoM` badges, boosting controls whose names match `target_hint` above the mark cap.
pub fn filter_som_marks_for_target(
    nodes: &[crate::win_com::BrowserUiNode],
    crop_rect: [i64; 4],
    max_marks: usize,
    target_hint: Option<&str>,
) -> Vec<SomMark> {
    let [cl, ct, cr, cb] = crop_rect;
    let crop_area = ((cr - cl).max(1) as f64) * ((cb - ct).max(1) as f64);
    let mut cands: Vec<(u8, &crate::win_com::BrowserUiNode)> = nodes
        .iter()
        .filter_map(|n| {
            // Skip passive Group/region wrappers in SoM so badges go strictly to interactive controls.
            if n.role == "region" {
                return None;
            }
            // Drop unlabeled decorative nodes (except editable inputs/sliders) so badges stay meaningful.
            if n.name.trim().is_empty()
                && n.value.trim().is_empty()
                && !matches!(n.role.as_str(), "input" | "slider")
            {
                return None;
            }
            let [l, t, r, b] = [n.rect[0] as i64, n.rect[1] as i64, n.rect[2] as i64, n.rect[3] as i64];
            let w = r - l;
            let h = b - t;
            if w < 8 || h < 8 {
                return None;
            }
            let cx = (l + r) / 2;
            let cy = (t + b) / 2;
            if cx < cl || cx > cr || cy < ct || cy > cb {
                return None;
            }
            let area = (w as f64) * (h as f64);
            // Skip oversized wrapper containers so real clickable buttons remain legible.
            if area > crop_area * 0.65 {
                return None;
            }
            let score = som_role_priority(&n.role).saturating_add(som_target_boost(&n.name, target_hint));
            Some((score, n))
        })
        .collect();
    // Prune container wrappers (`listitem`/`treeitem`) that enclose direct interactive children.
    let leaf_rects: Vec<[i32; 4]> = cands
        .iter()
        .filter(|(_, n)| matches!(n.role.as_str(), "button" | "link" | "menuitem" | "tab" | "input"))
        .map(|(_, n)| n.rect)
        .collect();
    cands.retain(|(_, n)| {
        if !matches!(n.role.as_str(), "listitem" | "treeitem") {
            return true;
        }
        !leaf_rects.iter().any(|&child| rect_wraps_smaller(n.rect, child))
    });
    cands.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut kept: Vec<SomMark> = Vec::with_capacity(max_marks.min(cands.len()));
    for (_, n) in cands {
        if kept.len() >= max_marks {
            break;
        }
        let cx = (n.rect[0] + n.rect[2]) / 2;
        let cy = (n.rect[1] + n.rect[3]) / 2;
        if kept.iter().any(|k| {
            let kx = (k.rect[0] + k.rect[2]) / 2;
            let ky = (k.rect[1] + k.rect[3]) / 2;
            (cx - kx).abs() <= 10 && (cy - ky).abs() <= 10
        }) {
            continue;
        }
        kept.push(SomMark {
            id: (kept.len() + 1) as u32,
            role: n.role.clone(),
            name: n.name.clone(),
            rect: n.rect,
        });
    }
    kept
}

/// Collects target-prioritized `SoM` badges from any visible HWND via native UIA.
pub fn collect_som_marks_for_target(
    hwnd: i64,
    crop_rect: [i64; 4],
    max_marks: usize,
    target_hint: Option<&str>,
) -> Vec<SomMark> {
    if hwnd == 0 || max_marks == 0 {
        return Vec::new();
    }
    let Ok((_, nodes)) = crate::win_com::browser_snapshot_hwnd(hwnd, 120) else {
        return Vec::new();
    };
    filter_som_marks_for_target(&nodes, crop_rect, max_marks, target_hint)
}

pub fn format_som_legend(marks: &[SomMark]) -> String {
    marks
        .iter()
        .map(|m| format!("{}: {} \"{}\"", m.id, m.role, cap_chars(&m.name.replace('"', "'"), 48)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parses either a `{"found": true, "mark": N}` SoM selection or a fallback `box_2d` response.
pub fn parse_som_or_bbox_response(text: &str, max_mark_id: u32) -> Option<Value> {
    let raw = text.trim();
    if raw.is_empty() {
        return None;
    }
    let fenced = bbox_fence_re()
        .captures(raw)
        .ok()
        .flatten()
        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
    let mut candidate = fenced.unwrap_or_else(|| raw.to_string());
    if !candidate.starts_with('{') {
        let found = bbox_obj_re()
            .find(&candidate)
            .ok()
            .flatten()
            .map(|m| m.as_str().to_string());
        candidate = found?;
    }
    if let Ok(data) = serde_json::from_str::<Value>(&candidate) {
        if data.is_object() && py_truthy(data.get("found")) {
            let mark_id = data.get("mark").and_then(|v| match v {
                Value::Number(n) => n.as_u64(),
                Value::String(s) => s.trim().parse::<u64>().ok(),
                _ => None,
            });
            if let Some(mid) = mark_id {
                if mid >= 1 && mid <= max_mark_id as u64 {
                    let label = data
                        .get("label")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    return Some(json!({
                        "found": true,
                        "mark": mid as u32,
                        "label": cap_chars(&label, 80),
                    }));
                }
            }
        }
    }
    parse_bbox_response(text)
}

/// Asks Gemini to pick a numbered SoM badge (preferred) or fall back to normalized `box_2d`.
pub fn locate_target_som_or_bbox(
    image_b64: &str,
    mime: &str,
    target: &str,
    marks: &[SomMark],
    timeout_s: u64,
) -> Value {
    if marks.is_empty() {
        return locate_target_bbox(image_b64, mime, target, timeout_s);
    }
    let prompt = SOM_PROMPT
        .replace("{legend}", &format_som_legend(marks))
        .replace("{target}", &target.replace('\'', "\\'"));
    let mime_type = if mime.trim().is_empty() { "image/jpeg" } else { mime };
    let resp = generate_multimodal(
        vec![
            json!({"inlineData": {"mimeType": mime_type, "data": image_b64}}),
            json!({"text": prompt}),
        ],
        0.0,
        128,
        "application/json",
        timeout_s,
    );
    if resp.get("error").is_some() {
        return resp;
    }
    let model = resp.get("model").and_then(|v| v.as_str()).unwrap_or("gemini");
    let text = resp.get("text").and_then(|v| v.as_str()).unwrap_or("");
    match parse_som_or_bbox_response(text, marks.len() as u32) {
        Some(parsed) => {
            let mut out = json!({"model": model});
            if let Value::Object(obj) = parsed {
                for (k, v) in obj {
                    out[&k] = v;
                }
            }
            out
        }
        None => json!({
            "error": format!(
                "Could not parse SoM/bbox response from {model}: {}",
                cap_chars(text, 120)
            )
        }),
    }
}

/// Ask Gemini for the normalized box of `target`; retries the model ladder and keys.
pub fn locate_target_bbox(image_b64: &str, mime: &str, target: &str, timeout_s: u64) -> Value {
    let prompt = BBOX_PROMPT.replace("{target}", &target.replace('\'', "\\'"));
    let mime_type = if mime.trim().is_empty() { "image/jpeg" } else { mime };
    let resp = generate_multimodal(
        vec![
            json!({"inlineData": {"mimeType": mime_type, "data": image_b64}}),
            json!({"text": prompt}),
        ],
        0.0,
        128,
        "application/json",
        timeout_s,
    );
    if resp.get("error").is_some() {
        return resp;
    }
    let model = resp.get("model").and_then(|v| v.as_str()).unwrap_or("gemini");
    let text = resp.get("text").and_then(|v| v.as_str()).unwrap_or("");
    match parse_bbox_response(text) {
        Some(parsed) => {
            let mut out = json!({"model": model});
            if let Value::Object(obj) = parsed {
                for (k, v) in obj {
                    out[&k] = v;
                }
            }
            out
        }
        None => json!({
            "error": format!(
                "Could not parse visual bounding box from {model}: {}",
                cap_chars(text, 120)
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bbox_parses_plain_fenced_and_reason_responses() {
        let plain = parse_bbox_response(
            r#"{"found": true, "box_2d": [100.4, 200.6, 300, 400], "label": "Save button"}"#,
        )
        .expect("plain");
        assert_eq!(plain["found"], true);
        assert_eq!(plain["box_2d"], json!([100, 201, 300, 400]));
        assert_eq!(plain["label"], "Save button");

        let fenced = parse_bbox_response(
            "```json\n{\"found\": true, \"box_2d\": [300, 400, 100, 200], \"label\": \"x\"}\n```",
        )
        .expect("fenced");
        assert_eq!(fenced["box_2d"], json!([100, 200, 300, 400]), "reversed box is normalized");

        let missing = parse_bbox_response(r#"{"found": false}"#).expect("missing");
        assert_eq!(missing, json!({"found": false, "reason": "target not visible"}));
        let reason = parse_bbox_response(r#"{"found": false, "reason": "covered by a dialog"}"#)
            .expect("reason");
        assert_eq!(reason["reason"], "covered by a dialog");

        assert!(parse_bbox_response("no json here").is_none());
        assert!(parse_bbox_response(r#"{"found": true, "box_2d": [1,2,3]}"#).is_none());
        assert!(parse_bbox_response(r#"{"found": true, "box_2d": ["a",2,3,4]}"#).is_none());
    }

    #[test]
    fn bbox_coordinates_match_python_rounding_and_floor() {
        let rect = [100, 50, 1100, 850];
        let rect_px = bbox_to_screen_rect(&[100, 200, 300, 400], &rect);
        assert_eq!(rect_px["x"], 300);
        assert_eq!(rect_px["y"], 130);
        assert_eq!(rect_px["w"], 200);
        assert_eq!(rect_px["h"], 160);
        assert_eq!(rect_px["cx"], 400);
        assert_eq!(rect_px["cy"], 210);

        let (x, y) = bbox_to_screen_point(&[100, 200, 300, 400], &rect);
        assert_eq!((x, y), (400, 210));

        // a zero-size box still yields the 16px minimum, like the Python helper
        let tiny = bbox_to_screen_rect(&[500, 500, 500, 500], &rect);
        assert_eq!(tiny["w"], 16);
        assert_eq!(tiny["h"], 16);
    }

    #[test]
    fn keys_load_from_hark_keys_path_and_ignore_blanks() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("vision-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _guard = keys_env_lock();
        let path = dir.join("keys.json");
        std::fs::write(
            &path,
            r#"{"keys": [{"key": "AIzaTESTKEY000000000000000000000"}, "AIzaTESTKEY000000000000000000000", {"api_key": " "}]}"#,
        )
        .unwrap();
        let prev = std::env::var_os("HARK_KEYS_PATH");
        std::env::set_var("HARK_KEYS_PATH", &path);
        let keys = load_api_keys();
        match prev {
            Some(v) => std::env::set_var("HARK_KEYS_PATH", v),
            None => std::env::remove_var("HARK_KEYS_PATH"),
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(keys, vec!["AIzaTESTKEY000000000000000000000"]);
    }

    fn keys_env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn missing_key_is_reported_not_guessed() {
        let _guard = keys_env_lock();
        let prev = std::env::var_os("HARK_KEYS_PATH");
        std::env::set_var("HARK_KEYS_PATH", "Z:/definitely/missing/keys.json");
        let out = locate_target_bbox("", "image/png", "Save", 1);
        match prev {
            Some(v) => std::env::set_var("HARK_KEYS_PATH", v),
            None => std::env::remove_var("HARK_KEYS_PATH"),
        }
        let err = out["error"].as_str().unwrap_or("");
        assert!(err.contains("No Gemini API key configured"), "{err}");
    }

    #[test]
    fn som_parser_accepts_valid_mark_rejects_out_of_range_and_falls_back_to_bbox() {
        let m = parse_som_or_bbox_response(r#"{"found": true, "mark": 3, "label": "Videos"}"#, 10)
            .expect("valid mark");
        assert_eq!(m["mark"], 3);
        assert_eq!(m["label"], "Videos");

        // Hallucinated mark beyond max_mark_id must not pass as a mark.
        assert!(parse_som_or_bbox_response(r#"{"found": true, "mark": 99}"#, 10).is_none());

        // Fallback box_2d still works seamlessly inside the SoM parser.
        let b = parse_som_or_bbox_response(r#"{"found": true, "box_2d": [10, 20, 30, 40], "label": "icon"}"#, 10)
            .expect("fallback bbox");
        assert_eq!(b["box_2d"], json!([10, 20, 30, 40]));
    }

    #[test]
    fn som_filter_prioritizes_controls_skips_containers_and_dedups_centers() {
        let nodes = vec![
            crate::win_com::BrowserUiNode { role: "region".into(), name: "Page".into(), value: String::new(), rect: [0, 0, 1000, 800] },
            crate::win_com::BrowserUiNode { role: "region".into(), name: "Card".into(), value: String::new(), rect: [100, 100, 160, 140] },
            crate::win_com::BrowserUiNode { role: "button".into(), name: "Save".into(), value: String::new(), rect: [102, 102, 158, 138] },
            crate::win_com::BrowserUiNode { role: "tab".into(), name: "Videos".into(), value: String::new(), rect: [200, 20, 280, 50] },
            crate::win_com::BrowserUiNode { role: "button".into(), name: "Tiny".into(), value: String::new(), rect: [10, 10, 14, 14] },
        ];
        let marks = filter_som_marks(&nodes, [0, 0, 1000, 800], 20);
        let names: Vec<&str> = marks.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["Save", "Videos"]);
        assert_eq!(marks[0].id, 1);
        assert_eq!(marks[1].id, 2);
    }

    #[test]
    fn model_ladder_excludes_dropped_gemma_model() {
        assert!(!MODEL_LADDER.contains(&"gemma-4-31b-it"));
    }

    #[test]
    fn shared_gemini_agent_reuses_same_pool_instance() {
        let a = shared_gemini_agent().expect("first agent init");
        let b = shared_gemini_agent().expect("second agent lookup");
        assert!(std::ptr::eq(a, b), "expected cached OnceLock agent pointer");
    }

    #[test]
    fn som_filter_target_boost_keeps_late_dom_target_inside_mark_cap() {
        let mut nodes = Vec::new();
        for i in 0..60 {
            let x = (i % 10) * 90 + 10;
            let y = (i / 10) * 60 + 10;
            let name = if i == 57 {
                "Export CSV".to_string()
            } else {
                format!("Item {i}")
            };
            nodes.push(crate::win_com::BrowserUiNode {
                role: "button".into(),
                name,
                value: String::new(),
                rect: [x, y, x + 70, y + 36],
            });
        }
        // Without target hint, cap 48 drops DOM item #57.
        let untargeted = filter_som_marks(&nodes, [0, 0, 1200, 800], 48);
        assert_eq!(untargeted.len(), 48);
        assert!(!untargeted.iter().any(|m| m.name == "Export CSV"));

        // With target hint, "Export CSV" is promoted to mark #1 inside the 48-mark cap.
        let targeted = filter_som_marks_for_target(&nodes, [0, 0, 1200, 800], 48, Some("Export CSV"));
        assert_eq!(targeted.len(), 48);
        assert_eq!(targeted[0].name, "Export CSV");
        assert_eq!(targeted[0].id, 1);
    }

    #[test]
    fn som_filter_prunes_wrapper_listitems_and_unlabeled_buttons() {
        let nodes = vec![
            // YouTube-like card wrapper listitem enclosing an Action menu button and video link.
            crate::win_com::BrowserUiNode { role: "listitem".into(), name: "Video Card".into(), value: String::new(), rect: [100, 100, 460, 340] },
            crate::win_com::BrowserUiNode { role: "link".into(), name: "Rust Tutorial".into(), value: String::new(), rect: [110, 260, 380, 300] },
            crate::win_com::BrowserUiNode { role: "button".into(), name: "Action menu".into(), value: String::new(), rect: [410, 260, 446, 296] },
            // Standalone listitem without interactive children is preserved.
            crate::win_com::BrowserUiNode { role: "listitem".into(), name: "Plain Option".into(), value: String::new(), rect: [500, 100, 700, 140] },
            // Unlabeled decorative button is dropped.
            crate::win_com::BrowserUiNode { role: "button".into(), name: "   ".into(), value: String::new(), rect: [720, 100, 760, 140] },
        ];
        let marks = filter_som_marks(&nodes, [0, 0, 1200, 800], 20);
        let names: Vec<&str> = marks.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"Rust Tutorial"), "{names:?}");
        assert!(names.contains(&"Action menu"), "{names:?}");
        assert!(names.contains(&"Plain Option"), "{names:?}");
        assert!(!names.contains(&"Video Card"), "wrapper listitem should be pruned: {names:?}");
        assert_eq!(marks.len(), 3);
    }
}
