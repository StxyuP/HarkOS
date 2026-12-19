//! `screen` — Screen/OS facts: window (active), list_windows, ui (elements), clipboard, clip_history, do
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! Ported actions: `time` (pure Rust: Win32 local clock + localized zone name),
//! `window`, `list_windows`, `ui`, `clipboard` (Windows PowerShell scripts behind
//! the `_ps_file` bridge, mirroring hark/tools/desktop_input.py), `downloads`
//! (pure std::fs port of win_system.recent_downloads), `clip_history` (ring buffer
//! persisted to `screen_clip_history.json`, the path passed to every helper),
//! `system` (Win32 GlobalMemoryStatusEx / GetDiskFreeSpaceExW / GetTickCount64 /
//! EnumDisplayMonitors + `tasklist` top RAM, mirroring win_system.system_doctor).

use super::Tool;
use super::ps_bridge;
use serde_json::{json, Value};
use std::path::PathBuf;

mod system;
mod time_win;
#[cfg(test)]
mod tests;

pub(crate) use system::*;
pub(crate) use time_win::*;

pub struct Screen;

impl Tool for Screen {
    fn name(&self) -> &'static str {
        "screen"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "screen", "description": "Screen/OS facts: window (active), list_windows (list open windows: มีหน้าต่างอะไรเปิดอยู่; running programs list is act apps), ui (elements), clipboard (check clipboard text: อ่านคลิปบอร์ดให้ที — speaking aloud is read_aloud), clip_history, downloads, system (OS health/RAM/disk/battery), time. Screenshots are look.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["window", "list_windows", "ui", "clipboard", "clip_history", "downloads", "system", "time"]}, "mode": {"type": "STRING", "enum": ["window", "cursor", "desktop", "clipboard"]}, "query": {"type": "STRING"}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Screen and OS facts: window (active), list_windows (open windows: มีหน้าต่างอะไรเปิดอยู่ — 'มีโปรแกรมอะไรเปิดอยู่' is act(apps)), ui, clipboard (inspect clipboard text: อ่านคลิปบอร์ดให้ที — speaking clipboard aloud is read_aloud), clip_history, downloads, system (OS health/RAM/disk/battery — action name is 'system'), time (always call for clock/date). Screenshots are look."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let action = normalize_action(&str_arg(args, "action"));
        const VALID: [&str; 8] = [
            "window",
            "list_windows",
            "ui",
            "clipboard",
            "clip_history",
            "downloads",
            "system",
            "time",
        ];
        if !VALID.contains(&action.as_str()) {
            return Ok(invalid_arg(
                "screen action must be one of: clip_history, clipboard, downloads, list_windows, system, time, ui, window.",
            ));
        }
        // Python `_screen_validate`: a ui limit must be a number, then clamps 5..80.
        let mut ui_limit: Option<i64> = None;
        if action == "ui" {
            if let Some(raw) = args.get("limit") {
                if !raw.is_null() {
                    match raw {
                        Value::Number(n) => {
                            let v = n
                                .as_i64()
                                .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
                                .unwrap_or(40);
                            ui_limit = Some(v.clamp(5, 80));
                        }
                        _ => {
                            return Ok(invalid_arg(
                                "limit must be a number of elements, for example 40.",
                            ));
                        }
                    }
                }
            }
        }
        match action.as_str() {
            "time" => Ok(json!({"status": "ok", "time": current_time_string()})),
            "window" => Ok(window_result()),
            "list_windows" => Ok(list_windows_result(truthy(args.get("include_empty")))),
            "ui" => Ok(ui_result(ui_limit)),
            "clipboard" => Ok(clipboard_result()),
            "downloads" => Ok(recent_downloads(
                safe_int(args.get("limit"), 10),
                &str_arg(args, "query"),
                &home_dir().join("Downloads"),
            )),
            "clip_history" => Ok(get_clip_history_at(
                &default_clip_history_path(),
                safe_int(args.get("limit"), 10),
            )),
            "system" => Ok(system_result(safe_int(args.get("limit"), 8))),
            _ => unreachable!("validated above"),
        }
    }
}

// ---------------------------------------------------------------------------
// argument helpers (Python `_safe_int` / truthiness / `str(x or "")`)
// ---------------------------------------------------------------------------

fn str_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// Python `_safe_int`: None / bool / "" / unparseable strings fall back to the default;
/// numbers truncate toward zero. `int("12.5")` raises in Python, so strings only parse as ints.
fn safe_int(val: Option<&Value>, default: i64) -> i64 {
    match val {
        None | Some(Value::Null) | Some(Value::Bool(_)) => default,
        Some(Value::String(s)) if s.is_empty() => default,
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(default),
        _ => default,
    }
}

/// Python truthiness for `bool(args.get("include_empty", False))`.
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

/// Python `str(value or "")` for the scalar shapes the UI-tree rows carry.
fn py_str_or_empty(val: Option<&Value>) -> String {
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

fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn invalid_arg(msg: &str) -> Value {
    json!({"error": msg, "code": "invalid_arg", "tool": "screen"})
}

/// Python `_SCREEN_ACTION_ALIASES = {"windows": "list_windows"}` on a lowercased, trimmed action.
fn normalize_action(raw: &str) -> String {
    let action = raw.trim().to_lowercase();
    if action == "windows" {
        "list_windows".to_string()
    } else {
        action
    }
}

pub(crate) fn home_dir() -> PathBuf {
    for key in ["USERPROFILE", "HOME"] {
        if let Ok(v) = std::env::var(key) {
            if !v.trim().is_empty() {
                return PathBuf::from(v);
            }
        }
    }
    std::env::temp_dir()
}

