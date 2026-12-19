//! `act` — Desktop input: open/apps/focus/click/double_click/right_click/drag/scroll/type/hotkey/medi
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! Ported actions (Windows PowerShell bridge mirroring `hark/tools/desktop_input.py`
//! `_ps_file`, with scripts copied from desktop_input.py, desktop.py, win_windows.py,
//! win_system.py, desktop_launcher.py):
//!   open (static app allowlist / http(s) url / search / spotify + youtube-search
//!   fallback), apps (Start Menu .lnk scan + PATH builtins), focus, click /
//!   double_click / right_click (screen point or UIA control by name), drag, scroll,
//!   type (clipboard paste), hotkey, media, windows, window (snap/center/max/min/
//!   restore/pin/unpin/move_monitor/close/opacity/tile_pair/desktop_left|right|new/
//!   list/save_workspace/load_workspace/list_workspaces), system (volume/mute/unmute/toggle_mute,
//!   brightness, dark_mode, dnd, lock, sleep, kill, copy, paste, notify, reveal, battery,
//!   clip_history, network, empty_trash, capture, brief, screenshot_save, listen_audio,
//!   transform_selection, region_ocr), visual_click / visual_point (capture + Gemini
//!   bbox grounding in `vision_grounding`), chain. Every enum action is handled.

use super::Tool;
use super::ps_bridge;
use super::{look, screen, vision_grounding};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};


pub(crate) mod input;
mod launcher;
mod ps_scripts;
mod system;
mod system_capture;
mod vision;
mod window;
#[cfg(test)]
mod tests;

use input::*;
use launcher::*;
use ps_scripts::*;
use system::*;
pub(crate) use system_capture::clipboard_set_raw;
use system_capture::*;
use vision::*;
use window::*;

pub struct Act;

impl Tool for Act {
    fn name(&self) -> &'static str {
        "act"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "act", "description": "Desktop input & OS control: open (launch app/URL), apps (list running programs), focus (switch to open app), click/double_click/right_click (click any named or visual button/icon — auto-resolves via UIA with automatic vision grounding fallback, never call look first), drag, visual_point (point/highlight element on screen without clicking), scroll, type (type text into focused app/email field), hotkey, media (play/pause/next/prev/mute music), window (close/min/max/snap/pin/monitor — never hotkey), system (OS volume/brightness/dark_mode/dnd/lock/sleep/kill), chain (ALWAYS use chain with actions:[...] when user asks for 2+ desktop steps in one request, e.g. open app then type, or focus app then press hotkey — never emit only the first step).", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["open", "apps", "focus", "click", "double_click", "right_click", "drag", "scroll", "type", "hotkey", "media", "window", "system", "visual_point", "chain"]}, "actions": {"type": "ARRAY", "items": {"type": "OBJECT"}}, "op": {"type": "STRING"}, "target": {"type": "STRING"}, "value": {"type": "STRING"}, "monitor": {"type": "INTEGER"}, "browser": {"type": "STRING"}, "kind": {"type": "STRING", "enum": ["auto", "app", "music", "url", "search"]}, "site": {"type": "STRING", "enum": ["youtube", "spotify", "google", "web"]}, "media_action": {"type": "STRING", "enum": ["mute", "next", "play_pause", "previous", "stop", "volume_down", "volume_up"]}, "steps": {"type": "INTEGER"}, "name": {"type": "STRING"}, "id": {"type": "STRING"}, "text": {"type": "STRING"}, "keys": {"type": "STRING"}, "direction": {"type": "STRING", "enum": ["up", "down", "left", "right"]}, "amount": {"type": "INTEGER"}, "x": {"type": "INTEGER"}, "y": {"type": "INTEGER"}, "x1": {"type": "INTEGER"}, "y1": {"type": "INTEGER"}, "x2": {"type": "INTEGER"}, "y2": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Desktop & OS: open (launch new app), focus (switch to open app: ไปที่/สลับไปแอป), apps (list running programs/apps: มีโปรแกรมอะไรเปิดอยู่ — windows list is screen(list_windows)), window (close/min/max/snap/pin/monitor — never hotkey), system (OS volume ลดเสียง/เพิ่มเสียง, brightness, dark_mode, lock, sleep), media (music/playback: play/pause/next/prev/ปิดเสียงเพลง), type (type text into focused app/email/search box), click/right_click/double_click/drag (unified UIA + automatic vision fallback for ANY button/icon), visual_point (ชี้จุด/ชี้ตำแหน่ง without clicking), chain (2+ desktop steps in one sentence: e.g. เปิด X แล้วพิมพ์ Y / สลับไป X แล้วกด Ctrl+S — ALWAYS use chain, never just the first action). Never call look first."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        // Python `_act_validate` runs in the pipeline before `v3_act`.
        let norm = match normalize_act_args(args) {
            Ok(v) => v,
            Err(invalid) => return Ok(invalid),
        };
        let action = py_or_empty(norm.get("action")).trim().to_lowercase();
        dispatch_action(&action, &norm)
    }
}

// ---------------------------------------------------------------------------
// action validation (hark_tools._act_validate)
// ---------------------------------------------------------------------------

const VALID_ACTIONS: &[&str] = &[
    "open",
    "apps",
    "focus",
    "click",
    "double_click",
    "right_click",
    "drag",
    "scroll",
    "type",
    "hotkey",
    "media",
    "window",
    "windows",
    "system",
    "visual_click",
    "visual_point",
    "chain",
];

const VALID_ACTIONS_SORTED: &str = "apps, chain, click, double_click, drag, focus, hotkey, media, open, right_click, scroll, system, type, visual_click, visual_point, window, windows";

fn op_as_action(op: &str) -> Option<&'static str> {
    Some(match op {
        "map" | "maximize" | "minimize" | "snap_left" | "snap_right" | "snap_top" | "snap_bottom"
        | "center" | "close" => "window",
        "focus" => "focus",
        "open" => "open",
        "click" => "click",
        "visual_click" | "n" => "visual_click",
        _ => return None,
    })
}

fn action_alias(raw: &str) -> Option<&'static str> {
    Some(match raw {
        "launch" | "start" => "open",
        "n" | "visualclick" | "click_visual" => "visual_click",
        "point" => "visual_point",
        "snap" => "window",
        _ => return None,
    })
}

fn invalid_arg(msg: &str) -> Value {
    json!({"error": msg, "code": "invalid_arg", "tool": "act"})
}

/// `_act_validate`: derive the action from `op` when `action` is missing, apply the
/// aliases, then run the per-action shape checks. Returns the normalized args object
/// or the invalid-arg value the Python pipeline would have returned.
fn normalize_act_args(args: &Value) -> Result<Value, Value> {
    let mut out = match args {
        Value::Object(_) => args.clone(),
        _ => json!({}),
    };
    let mut raw_action = py_or_empty(args.get("action")).trim().to_lowercase();
    if raw_action.is_empty() {
        let raw_op = py_or_empty(args.get("op")).trim().to_lowercase();
        match op_as_action(&raw_op) {
            None => {
                if !raw_op.is_empty() {
                    return Err(invalid_arg(&format!(
                        "Unknown act op '{raw_op}'. Accepted actions: click, close, center, focus, map, maximize, minimize, open, snap_left, snap_right, tab, visual_click. To maximize a window use {{'action': 'window', 'op': 'max', 'target': ...}} or {{'op': 'map', 'target': ...}}."
                    )));
                }
                return Err(invalid_arg(
                    "act requires an action (or an op verb such as 'map'). Accepted keys: action, actions, amount, browser, direction, id, keys, media_action, monitor, name, op, steps, target, text, value, x, y, x1, x2, y1, y2. Valid actions are listed in the tool schema, for example {'action': 'window', 'op': 'max', 'target': 'Brave'}.",
                ));
            }
            Some(verb) => {
                if let Some(obj) = out.as_object_mut() {
                    obj.insert("action".to_string(), json!(verb));
                    if verb == "window" && !obj.contains_key("op") {
                        obj.insert("op".to_string(), json!(raw_op));
                    }
                }
                raw_action = verb.to_string();
            }
        }
    }
    let action: String;
    if raw_action == "volume" || raw_action == "brightness" {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("action".to_string(), json!("system"));
            if !obj.contains_key("op") {
                obj.insert("op".to_string(), json!(raw_action));
            }
        }
        action = "system".to_string();
    } else {
        action = action_alias(&raw_action)
            .unwrap_or(raw_action.as_str())
            .to_string();
        if action != raw_action {
            if let Some(obj) = out.as_object_mut() {
                obj.insert("action".to_string(), json!(action));
            }
        }
    }
    if !VALID_ACTIONS.contains(&action.as_str()) {
        if !raw_action.is_empty() {
            return Err(invalid_arg(&format!(
                "Unknown act action '{raw_action}'. Valid actions: {VALID_ACTIONS_SORTED}."
            )));
        }
        return Err(invalid_arg(&format!(
            "act action must be one of: {VALID_ACTIONS_SORTED}."
        )));
    }
    if matches!(action.as_str(), "click" | "double_click" | "right_click") {
        let label = first_truthy_str(args, &["name", "target", "id"]);
        if label.trim().is_empty() {
            if args.get("x").is_some() || args.get("y").is_some() {
                let ok = is_number(args.get("x")) && is_number(args.get("y"));
                if !ok {
                    return Err(invalid_arg(
                        "x and y must be numbers to click a point; or give the control's visible name or id.",
                    ));
                }
            } else {
                return Err(invalid_arg(
                    "Give the control's visible name or id, or x and y to click a point.",
                ));
            }
        }
    }
    if action == "hotkey" && first_truthy_str(args, &["keys", "target"]).trim().is_empty() {
        return Err(invalid_arg("Hotkey string is empty."));
    }
    if action == "type" {
        if let Some(Value::String(s)) = args.get("text") {
            if s.is_empty() {
                return Err(invalid_arg("Text is required."));
            }
        } else if args.get("text").map(|v| v.is_null()).unwrap_or(true) {
            return Err(invalid_arg("Text is required."));
        }
    }
    if action == "drag" {
        let mut nums = [0i64; 4];
        for (i, k) in ["x1", "y1", "x2", "y2"].iter().enumerate() {
            match args.get(*k).and_then(py_int) {
                Some(n) => nums[i] = n,
                None => return Err(invalid_arg("drag requires x1, y1, x2, y2 numbers.")),
            }
        }
        if nums[0] == nums[2] && nums[1] == nums[3] {
            return Err(invalid_arg("drag start and end point are the same."));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// argument helpers (Python truthiness / `str(x or "")` / `int()` / `float()`)
// ---------------------------------------------------------------------------

fn truthy(val: Option<&Value>) -> bool {
    match val {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Python `str(value or "")` for the scalar shapes tool arguments carry.
fn py_or_empty(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) => String::new(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".to_string()
            } else {
                String::new()
            }
        }
        Some(Value::Number(n)) => {
            if n.as_f64().map(|f| f == 0.0).unwrap_or(false) {
                String::new()
            } else {
                n.to_string()
            }
        }
        Some(Value::String(s)) => s.clone(),
        Some(_) => String::new(),
    }
}

/// Python `str(value or "")` where a falsy value collapses to "" (same as py_or_empty).
fn py_truthy_str(val: Option<&Value>) -> String {
    py_or_empty(val)
}

/// Python `str(value)`.
fn py_str(val: &Value) -> String {
    match val {
        Value::Null => "None".to_string(),
        Value::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// First key whose value is Python-truthy, rendered as a string.
fn first_truthy_str(args: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(v) = args.get(*k) {
            if truthy(Some(v)) {
                return py_or_empty(Some(v));
            }
        }
    }
    String::new()
}

fn is_number(val: Option<&Value>) -> bool {
    matches!(val, Some(Value::Number(_)))
}

/// Python `int(v)`: numbers truncate, bools are 1/0, strings must parse as integers.
fn py_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
        Value::Bool(b) => Some(if *b { 1 } else { 0 }),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// Python `float(v)`.
fn py_float(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// Python `round()` (ties to even).
fn py_round(x: f64) -> i64 {
    let floor = x.floor();
    let diff = x - floor;
    if (diff - 0.5).abs() < 1e-12 {
        let f = floor as i64;
        if f % 2 == 0 {
            f
        } else {
            f + 1
        }
    } else {
        x.round() as i64
    }
}

fn floor_div(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

/// `win_system._clamp_pct`: None / "" -> None; else round(float(v)) clamped 0..100.
fn clamp_pct(val: &Value) -> Option<i64> {
    if val.is_null() {
        return None;
    }
    if let Value::String(s) = val {
        if s.trim().is_empty() {
            return None;
        }
    }
    let f = py_float(val)?;
    Some(py_round(f).clamp(0, 100))
}

fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn ps_file(script_body: &str, payload: &Value, timeout: f64) -> Value {
    ps_bridge::run_ps(script_body, payload, Duration::from_secs_f64(timeout))
        .unwrap_or_else(|e| json!({"error": e}))
}

fn ps_file_try(script_body: &str, payload: &Value, timeout: f64) -> Result<Value, String> {
    ps_bridge::run_ps(script_body, payload, Duration::from_secs_f64(timeout))
}

// ---------------------------------------------------------------------------
// PowerShell scripts
// ---------------------------------------------------------------------------

/// Pointer click at a screen point: SetCursorPos + mouse_event (desktop.desktop_click_point).

fn is_secret_clip(text: &str) -> bool {
    crate::policy::contains_secret_value(text)
}

// ---------------------------------------------------------------------------
// dispatch (v3_act)
// ---------------------------------------------------------------------------

/// Lightweight foreground-window snapshot for sub-millisecond post-action verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WindowSnap {
    pub hwnd: i64,
    pub title: String,
    pub pid: i64,
}

pub(super) fn capture_window_snap() -> Option<WindowSnap> {
    crate::win32_native::active_window().ok().map(|w| WindowSnap {
        hwnd: w.hwnd,
        title: w.title,
        pid: w.pid,
    })
}

/// Evaluates foreground-window transition before/after an action without requiring a live desktop.
pub(super) fn evaluate_post_verify(
    action: &str,
    args: &Value,
    before: Option<&WindowSnap>,
    after: Option<&WindowSnap>,
) -> Value {
    let Some(aft) = after else {
        return json!({"verified": true, "observed": false});
    };
    let window_changed = before.map(|b| b.hwnd != aft.hwnd).unwrap_or(false);
    let title_changed = before.map(|b| b.title != aft.title).unwrap_or(false);
    let mut verified = true;
    let mut warning: Option<&'static str> = None;
    if action == "focus" {
        let target = first_truthy_str(args, &["target", "name"]).trim().to_lowercase();
        let title_matches = !target.is_empty() && aft.title.to_lowercase().contains(&target);
        if !target.is_empty() && !title_matches && !window_changed {
            verified = false;
            warning = Some("Foreground window did not switch to requested target.");
        }
    }
    let mut out = json!({
        "verified": verified,
        "observed": true,
        "window_changed": window_changed,
        "title_changed": title_changed,
        "active_title": cap_chars(&aft.title, 120),
    });
    if let Some(w) = warning {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("warning".to_string(), json!(w));
        }
    }
    out
}

fn should_post_verify(action: &str) -> bool {
    matches!(
        action,
        "focus" | "open" | "click" | "double_click" | "right_click" | "visual_click" | "hotkey" | "window"
    )
}

fn dispatch_action(action: &str, args: &Value) -> Result<Value, String> {
    let verify_on = should_post_verify(action);
    let before = if verify_on { capture_window_snap() } else { None };
    let mut res = match action {
        "open" => open_action(args),
        "media" => media_action(args),
        "apps" => apps_action(args),
        "focus" => focus_action(args),
        "click" | "double_click" | "right_click" => click_action(action, args),
        "drag" => drag_action(args),
        "scroll" => scroll_action(args),
        "type" => type_action(args),
        "hotkey" => hotkey_action(args),
        "windows" => {
            let lw = list_windows_value(false);
            if lw.get("windows").is_none() {
                lw
            } else {
                json!({"status": "ok", "windows": lw["windows"], "count": lw["count"]})
            }
        }
        "window" => window_action(args)?,
        "system" => system_action(args)?,
        "visual_click" => visual_click_action(args)?,
        "visual_point" => visual_point_action(args)?,
        "chain" => chain_action(args)?,
        _ => json!({"error": "act action must be open, apps, focus, click, double_click, right_click, drag, scroll, type, hotkey, media, windows, window, tab, system, visual_click, visual_point, or chain."}),
    };
    if verify_on && res.get("error").is_none() {
        std::thread::sleep(Duration::from_millis(35));
        let after = capture_window_snap();
        let verify = evaluate_post_verify(action, args, before.as_ref(), after.as_ref());
        if let Some(obj) = res.as_object_mut() {
            obj.insert("verify".to_string(), verify);
        }
    }
    Ok(res)
}

// ---------------------------------------------------------------------------
// windows: list, resolve, focus, window ops
// ---------------------------------------------------------------------------

