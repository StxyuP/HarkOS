//! `act` — Universal desktop & OS control (native Win32/COM/UIA/SMTC/vision).
//!
//! Actions: open, apps, focus, click/double_click/right_click, drag, scroll, type,
//! hotkey, media, windows, window (snap/center/max/min/restore/pin/opacity/tile_pair/
//! move_monitor/desktop_*/workspace_*), system (volume/mute/brightness/dark_mode/dnd/
//! lock/sleep/kill/copy/paste/notify/reveal/battery/network/clip_history/empty_trash/
//! capture/brief/screenshot_save/transform_selection/region_ocr/listen_audio),
//! visual_click, visual_point, and chain.

use super::Tool;
use super::{look, screen, vision_grounding};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};


pub(crate) mod input;
mod launcher;
mod system;
mod system_capture;
mod vision;
mod window;
#[cfg(test)]
mod tests;

use input::*;
pub(crate) use launcher::open_url_in_default_browser;
use launcher::*;
use system::*;
pub(crate) use system_capture::clipboard_set_raw;
use system_capture::*;
use vision::*;
pub(crate) use window::match_window_target;
use window::*;

pub struct Act;

impl Tool for Act {
    fn name(&self) -> &'static str {
        "act"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "act", "description": "Desktop & OS control: open, apps, focus, click/double_click/right_click (auto UIA+vision, supports background:true / window:'...' without stealing focus), drag, visual_point (Guide mode: shape=highlight|circle|arrow|point), scroll, type, hotkey, media, window, system, chain (2+ steps in actions:[...]).", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["open", "apps", "focus", "click", "double_click", "right_click", "drag", "scroll", "type", "hotkey", "media", "window", "system", "visual_point", "chain"]}, "actions": {"type": "ARRAY", "items": {"type": "OBJECT"}}, "op": {"type": "STRING", "description": "window: snap_left/right/top/bottom, center, max, min, restore, pin, unpin, opacity, tile_pair, move_monitor, desktop_left/right/new, save/load/list_workspaces, close. system: volume, mute, brightness, dark_mode, dnd, lock, sleep, kill, copy, paste, notify, reveal, battery, network, clip_history, empty_trash, capture, brief, screenshot_save, transform_selection, region_ocr, listen_audio, handoff_pause/status/clear."}, "target": {"type": "STRING"}, "value": {"type": "STRING"}, "rect": {"type": "ARRAY", "items": {"type": "INTEGER"}, "description": "Optional [left,top,right,bottom] for screenshot_save."}, "open": {"type": "BOOLEAN", "description": "If true on screenshot_save, opens the saved image immediately."}, "monitor": {"type": "INTEGER"}, "browser": {"type": "STRING"}, "window": {"type": "STRING"}, "background": {"type": "BOOLEAN"}, "shape": {"type": "STRING", "enum": ["highlight", "circle", "arrow", "point"]}, "duration_ms": {"type": "INTEGER"}, "kind": {"type": "STRING", "enum": ["auto", "app", "music", "url", "search"]}, "site": {"type": "STRING", "enum": ["youtube", "spotify", "google", "web"]}, "media_action": {"type": "STRING", "enum": ["mute", "next", "play_pause", "previous", "stop", "volume_down", "volume_up"]}, "steps": {"type": "INTEGER"}, "name": {"type": "STRING"}, "id": {"type": "STRING"}, "text": {"type": "STRING"}, "keys": {"type": "STRING"}, "direction": {"type": "STRING", "enum": ["up", "down", "left", "right"]}, "amount": {"type": "INTEGER"}, "x": {"type": "INTEGER"}, "y": {"type": "INTEGER"}, "x1": {"type": "INTEGER"}, "y1": {"type": "INTEGER"}, "x2": {"type": "INTEGER"}, "y2": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Desktop & OS control: apps (list/check installed apps), open, focus, window, system, media, type, click/drag, visual_point, chain for 2+ steps."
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

pub(super) const TYPE_TEXT_KEYS: &[&str] = &["text", "value", "content", "query", "message"];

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
        "point" | "guide" | "highlight" | "circle" | "arrow" => "visual_point",
        "snap" => "window",
        "press" | "key" => "hotkey",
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
        if action == "hotkey" {
            if let Some(obj) = out.as_object_mut() {
                if !obj.contains_key("keys") {
                    if let Some(k) = obj.get("key").or_else(|| obj.get("value")).cloned() {
                        obj.insert("keys".to_string(), k);
                    }
                }
            }
        }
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
    if action == "hotkey" && first_truthy_str(&out, &["keys", "target"]).trim().is_empty() {
        return Err(invalid_arg("Hotkey string is empty."));
    }
    if action == "type" {
        if let Some(obj) = out.as_object_mut() {
            let has_text = obj
                .get("text")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            if !has_text {
                for alias in &TYPE_TEXT_KEYS[1..] {
                    if let Some(s) = obj.get(*alias).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        let cloned = s.to_string();
                        obj.insert("text".to_string(), json!(cloned));
                        break;
                    }
                }
            }
        }
        if let Some(Value::String(s)) = out.get("text") {
            if s.is_empty() {
                return Err(invalid_arg("Text is required."));
            }
        } else if out.get("text").map(|v| v.is_null()).unwrap_or(true) {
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

use crate::tools::args::{py_round, truthy};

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

use crate::cap_chars;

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
    } else if action == "open" && !window_changed && !title_changed {
        verified = false;
        warning = Some("Foreground window did not change after open; target may have launched in the background or failed to start.");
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
    let pre_hwnds: Option<std::collections::HashSet<i64>> = if verify_on && action == "open" {
        crate::win32_native::list_windows(false)
            .ok()
            .map(|ws| ws.into_iter().map(|w| w.hwnd).collect())
    } else {
        None
    };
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
        let mut verify = evaluate_post_verify(action, args, before.as_ref(), after.as_ref());
        // If `open(kind=app)` didn't steal foreground focus, check whether a matching new window spawned.
        if action == "open"
            && verify.get("verified").and_then(|v| v.as_bool()) == Some(false)
            && res.get("kind").and_then(|v| v.as_str()) == Some("app")
        {
            if let Some(pre) = &pre_hwnds {
                let app_hint = res
                    .get("app")
                    .or_else(|| res.get("target"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_lowercase();
                for _ in 0..4 {
                    if let Ok(ws) = crate::win32_native::list_windows(false) {
                        if let Some(new_win) = ws.into_iter().find(|w| {
                            !pre.contains(&w.hwnd)
                                && (app_hint.is_empty()
                                    || w.title.to_lowercase().contains(&app_hint)
                                    || u32::try_from(w.pid)
                                        .ok()
                                        .map(|pid| {
                                            crate::win32_native::process_name_for_pid(pid)
                                                .to_lowercase()
                                                .contains(&app_hint)
                                        })
                                        .unwrap_or(false))
                        }) {
                            if let Some(vo) = verify.as_object_mut() {
                                vo.insert("verified".to_string(), json!(true));
                                vo.insert("launched_in_background".to_string(), json!(true));
                                vo.insert("new_window".to_string(), json!(cap_chars(&new_win.title, 120)));
                                vo.insert("new_pid".to_string(), json!(new_win.pid));
                                vo.remove("warning");
                            }
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(120));
                }
            }
        }
        // Surface honest focus status when a `background: true` UIA invoke activates its window.
        let is_bg_invoke = res.get("background").and_then(|v| v.as_bool()) == Some(true)
            && matches!(
                res.get("via").and_then(|v| v.as_str()),
                Some("background_uia_invoke" | "background_uia_toggle")
            );
        if is_bg_invoke && verify.get("window_changed").and_then(|v| v.as_bool()) == Some(true) {
            if let Some(vo) = verify.as_object_mut() {
                vo.insert("focus_preserved".to_string(), json!(false));
                vo.insert(
                    "warning".to_string(),
                    json!("UIA invoke activated target window (focus changed)."),
                );
            }
        }
        // Never let outer window-level post_verify contradict an inner tool's honest `unverified` verdict.
        if res.get("verified").and_then(Value::as_bool) == Some(false)
            || res.get("status").and_then(Value::as_str) == Some("unverified")
        {
            if let Some(vo) = verify.as_object_mut() {
                vo.insert("verified".to_string(), json!(false));
                if let Some(w) = res.get("warning").cloned() {
                    vo.insert("warning".to_string(), w);
                }
            }
        }
        if let Some(obj) = res.as_object_mut() {
            obj.insert("verify".to_string(), verify);
        }
    }
    Ok(res)
}

// ---------------------------------------------------------------------------
// windows: list, resolve, focus, window ops
// ---------------------------------------------------------------------------

