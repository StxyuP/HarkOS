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
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
const POINT_CLICK_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkPoint {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
}
"@
$btn = ([string]$cfg.button).ToLower()
if ($btn -eq 'right') { $down = [uint32]0x0008; $up = [uint32]0x0010 }
elseif ($btn -eq 'middle') { $down = [uint32]0x0020; $up = [uint32]0x0040 }
else { $btn = 'left'; $down = [uint32]0x0002; $up = [uint32]0x0004 }
$count = [int]$cfg.clicks
if ($count -lt 1) { $count = 1 }
if ($count -gt 3) { $count = 3 }
[HarkPoint]::SetCursorPos([int]$cfg.x, [int]$cfg.y) | Out-Null
for ($i = 0; $i -lt $count; $i++) {
  [HarkPoint]::mouse_event($down, 0, 0, 0, [UIntPtr]::Zero)
  [HarkPoint]::mouse_event($up, 0, 0, 0, [UIntPtr]::Zero)
}
@{ status = 'clicked'; x = [int]$cfg.x; y = [int]$cfg.y; button = $btn; clicks = $count } | ConvertTo-Json -Compress
"#;

/// Verbatim copy of hark/tools/desktop_input.py `_CLICK_PS`: resolve a visible control in
/// the focused window by accessible name/role and invoke it (or click its bounds).
const CLICK_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkInput {
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
}
"@
if ($cfg.x -ne $null -and $cfg.y -ne $null) {
  [HarkInput]::SetCursorPos([int]$cfg.x, [int]$cfg.y) | Out-Null
  [HarkInput]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
  [HarkInput]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
  @{ status = 'clicked'; via = 'point'; x = [int]$cfg.x; y = [int]$cfg.y } | ConvertTo-Json -Compress
  exit 0
}
$hwnd = [HarkInput]::GetForegroundWindow()
if ($hwnd -eq [IntPtr]::Zero) { @{ error = 'no foreground window' } | ConvertTo-Json -Compress; exit 0 }
$root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
if ($null -eq $root) { @{ error = 'window has no accessibility tree' } | ConvertTo-Json -Compress; exit 0 }
$all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
$want = [string]$cfg.name
$wantRole = [string]$cfg.role
$found = New-Object System.Collections.Generic.List[object]
$exact = New-Object System.Collections.Generic.List[object]
$prefix = New-Object System.Collections.Generic.List[object]
$loose = New-Object System.Collections.Generic.List[object]
foreach ($el in $all) {
  try {
    $cur = $el.Current
    if ($cur.IsOffscreen -or $cur.IsPassword) { continue }
    $role = $cur.ControlType.ProgrammaticName -replace '^ControlType\.',''
    $nm = [string]$cur.Name
    if ([string]::IsNullOrWhiteSpace($nm)) { continue }
    if ($wantRole -and $role -ne $wantRole) { continue }
    if (-not $want) { $loose.Add($el); continue }
    $nm = $nm.Trim()
    if ([string]::Equals($nm, $want, [StringComparison]::OrdinalIgnoreCase)) { $exact.Add($el) }
    elseif ($nm.StartsWith($want, [StringComparison]::OrdinalIgnoreCase)) { $prefix.Add($el) }
    elseif ($nm.IndexOf($want, [StringComparison]::OrdinalIgnoreCase) -ge 0) { $loose.Add($el) }
  } catch {}
}
# Exact label first, then prefix, then a loose substring: "File" must not resolve to "Profiles".
foreach ($bucket in @($exact, $prefix, $loose)) {
  foreach ($el in $bucket) { $found.Add($el) }
}
if ($found.Count -eq 0) {
  @{ error = "no visible control matched name='$want' role='$wantRole'"; matched = 0 } | ConvertTo-Json -Compress
  exit 0
}
$idx = [int]$cfg.index
if ($idx -lt 0 -or $idx -ge $found.Count) { $idx = 0 }
$target = $found[$idx]
# Read identity before acting: Invoke() often destroys the element, so reading after gives ''.
$cur = $target.Current
$hitName = [string]$cur.Name
$hitRole = $cur.ControlType.ProgrammaticName -replace '^ControlType\.',''
$via = ''
try {
  $pat = $target.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
  $pat.Invoke()
  $via = 'invoke'
} catch {
  try {
    $sel = $target.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $sel.Select()
    $via = 'select'
  } catch {
    $r = $cur.BoundingRectangle
    if ($r.IsEmpty -or $r.Width -le 0 -or $r.Height -le 0) {
      @{ error = 'control has no invoke pattern and no clickable bounds' } | ConvertTo-Json -Compress
      exit 0
    }
    $cx = [int]($r.X + $r.Width / 2)
    $cy = [int]($r.Y + $r.Height / 2)
    [HarkInput]::SetCursorPos($cx, $cy) | Out-Null
    [HarkInput]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
    [HarkInput]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
    $via = 'mouse'
  }
}
@{ status = 'clicked'; via = $via; name = $hitName; role = $hitRole; matched = $found.Count } | ConvertTo-Json -Compress
"#;

/// Verbatim copy of hark/tools/desktop_input.py `_SCROLL_PS`.
const SCROLL_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkWheel {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
}
"@
if ($cfg.x -ne $null -and $cfg.y -ne $null) { [HarkWheel]::SetCursorPos([int]$cfg.x, [int]$cfg.y) | Out-Null }
$dir = ([string]$cfg.direction).ToLower()
$notches = [int]$cfg.amount
if ($notches -lt 1) { $notches = 3 }
if ($notches -gt 50) { $notches = 50 }
if ($dir -eq 'up') { $data = 120 * $notches }
elseif ($dir -eq 'down') { $data = -120 * $notches }
elseif ($dir -eq 'left') { $data = 120 * $notches }
elseif ($dir -eq 'right') { $data = -120 * $notches }
else { @{ error = "direction must be up, down, left, or right" } | ConvertTo-Json -Compress; exit 0 }
$flag = 0x0800
if ($dir -eq 'left' -or $dir -eq 'right') { $flag = 0x01000 }
[HarkWheel]::mouse_event($flag, 0, 0, $data, [UIntPtr]::Zero)
@{ status = 'scrolled'; direction = $dir; amount = $notches } | ConvertTo-Json -Compress
"#;

/// Left-button drag from (x1,y1) to (x2,y2) in 10 interpolated steps (desktop.desktop_drag).
const DRAG_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkDrag {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int data, UIntPtr extra);
}
"@
$x1 = [double]$cfg.x1; $y1 = [double]$cfg.y1; $x2 = [double]$cfg.x2; $y2 = [double]$cfg.y2
[HarkDrag]::SetCursorPos([int]$x1, [int]$y1) | Out-Null
[HarkDrag]::mouse_event([uint32]0x0002, 0, 0, 0, [UIntPtr]::Zero)
$n = 10
for ($i = 1; $i -le $n; $i++) {
  $nx = [int][Math]::Round($x1 + ($x2 - $x1) * ($i / $n))
  $ny = [int][Math]::Round($y1 + ($y2 - $y1) * ($i / $n))
  [HarkDrag]::SetCursorPos($nx, $ny) | Out-Null
  Start-Sleep -Milliseconds 12
}
[HarkDrag]::mouse_event([uint32]0x0004, 0, 0, 0, [UIntPtr]::Zero)
@{ status = 'dragged'; from = @([int]$cfg.x1, [int]$cfg.y1); to = @([int]$cfg.x2, [int]$cfg.y2) } | ConvertTo-Json -Compress
"#;

/// Clipboard-preserving Unicode paste (desktop.desktop_type): save the clipboard text,
/// set it to the payload, send ctrl+v, wait 80 ms, restore the clipboard.
const TYPE_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkKeys {
  [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
}
"@
$payload = [string]$cfg.text
$saved = $null
$got = $false
for ($i = 0; $i -lt 5; $i++) {
  try { $saved = [System.Windows.Forms.Clipboard]::GetText(); $got = $true; break } catch { if ($i -lt 4) { Start-Sleep -Milliseconds 25 } }
}
if (-not $got) { @{ error = 'Could not open Windows clipboard.' } | ConvertTo-Json -Compress; exit 0 }
$set = $false
for ($i = 0; $i -lt 5; $i++) {
  try {
    if ($payload -eq '') { [System.Windows.Forms.Clipboard]::Clear() } else { [System.Windows.Forms.Clipboard]::SetText($payload) }
    $set = $true
    break
  } catch { if ($i -lt 4) { Start-Sleep -Milliseconds 25 } }
}
if (-not $set) { @{ error = 'Could not open Windows clipboard.' } | ConvertTo-Json -Compress; exit 0 }
try {
  [HarkKeys]::keybd_event(0x11, 0, 0, [UIntPtr]::Zero)
  [HarkKeys]::keybd_event(0x56, 0, 0, [UIntPtr]::Zero)
  [HarkKeys]::keybd_event(0x56, 0, 2, [UIntPtr]::Zero)
  [HarkKeys]::keybd_event(0x11, 0, 2, [UIntPtr]::Zero)
  Start-Sleep -Milliseconds 80
} finally {
  if ($saved -ne $null) {
    try {
      if ($saved -eq '') { [System.Windows.Forms.Clipboard]::Clear() } else { [System.Windows.Forms.Clipboard]::SetText($saved) }
    } catch {}
  }
}
@{ status = 'typed'; clipboard_restored = ($saved -ne $null) } | ConvertTo-Json -Compress
"#;

/// Set the clipboard to a payload (win_system copy op).
const COPY_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Windows.Forms
$payload = [string]$cfg.text
$ok = $false
for ($i = 0; $i -lt 5; $i++) {
  try {
    if ($payload -eq '') { [System.Windows.Forms.Clipboard]::Clear() } else { [System.Windows.Forms.Clipboard]::SetText($payload) }
    $ok = $true
    break
  } catch { if ($i -lt 4) { Start-Sleep -Milliseconds 25 } }
}
@{ ok = $ok } | ConvertTo-Json -Compress
"#;

/// keybd_event sender for both `hotkey` (down in order, up in reverse) and `media`
/// (repeat press+release), mirroring desktop.desktop_hotkey / desktop_launcher._send_media_key.
const KEY_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkKeySend {
  [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
}
"@
$codes = @($cfg.vk_codes | ForEach-Object { [int]$_ })
$mode = [string]$cfg.mode
$repeat = [int]$cfg.repeat
if ($repeat -lt 1) { $repeat = 1 }
if ($mode -eq 'media') {
  for ($i = 0; $i -lt $repeat; $i++) {
    foreach ($vk in $codes) { [HarkKeySend]::keybd_event([byte]$vk, 0, 0, [UIntPtr]::Zero) }
    foreach ($vk in $codes) { [HarkKeySend]::keybd_event([byte]$vk, 0, 2, [UIntPtr]::Zero) }
  }
} else {
  foreach ($vk in $codes) { [HarkKeySend]::keybd_event([byte]$vk, 0, 0, [UIntPtr]::Zero) }
  [array]::Reverse($codes)
  foreach ($vk in $codes) { [HarkKeySend]::keybd_event([byte]$vk, 0, 2, [UIntPtr]::Zero) }
}
@{ status = 'sent' } | ConvertTo-Json -Compress
"#;

/// Visible top-level windows with process image name (desktop.list_windows +
/// win_windows._proc_name_by_pid), fields `hwnd,title,pid,process,rect`.
const LIST_WINDOWS_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$includeEmpty = [bool]$cfg.include_empty
Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class HarkWinScan {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextLengthW(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern bool QueryFullProcessImageNameW(IntPtr h, uint flags, StringBuilder sb, ref uint size);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  public static string ProcName(uint pid) {
    IntPtr h = OpenProcess(0x1000, false, pid);
    if (h == IntPtr.Zero) return "";
    try {
      var sb = new StringBuilder(512);
      uint size = 512;
      if (QueryFullProcessImageNameW(h, 0, sb, ref size)) {
        string p = sb.ToString();
        int i = p.LastIndexOf('\\');
        return i >= 0 ? p.Substring(i + 1) : p;
      }
      return "";
    } finally { CloseHandle(h); }
  }
  public static List<string> List(bool includeEmpty) {
    var rows = new List<string>();
    EnumWindows(delegate(IntPtr hWnd, IntPtr lParam) {
      if (!IsWindowVisible(hWnd)) return true;
      int n = GetWindowTextLengthW(hWnd);
      if (n <= 0 && !includeEmpty) return true;
      var sb = new StringBuilder(n + 1);
      if (n > 0) GetWindowTextW(hWnd, sb, n + 1);
      string title = sb.ToString().Trim();
      if (title.Length == 0 && !includeEmpty) return true;
      RECT r;
      GetWindowRect(hWnd, out r);
      uint pid;
      GetWindowThreadProcessId(hWnd, out pid);
      rows.Add(hWnd.ToInt64().ToString() + "\t" + pid.ToString() + "\t" + ProcName(pid) + "\t" + r.Left.ToString() + "\t" + r.Top.ToString() + "\t" + r.Right.ToString() + "\t" + r.Bottom.ToString() + "\t" + title);
      return true;
    }, IntPtr.Zero);
    return rows;
  }
}
"@
$rows = [HarkWinScan]::List($includeEmpty)
$out = New-Object System.Collections.Generic.List[object]
foreach ($line in $rows) {
  $parts = $line -split "`t", 8
  $out.Add([pscustomobject]@{ hwnd = [long]$parts[0]; title = $parts[7]; pid = [int]$parts[1]; process = $parts[2]; rect = @([int]$parts[3], [int]$parts[4], [int]$parts[5], [int]$parts[6]) })
}
@{ windows = @($out.ToArray()); count = $out.Count } | ConvertTo-Json -Compress -Depth 4
"#;

/// Foreground window with process image name (vision.get_active_window_info shape).
const ACTIVE_WINDOW_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class HarkActFore {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextLengthW(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern bool QueryFullProcessImageNameW(IntPtr h, uint flags, StringBuilder sb, ref uint size);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  public static string ProcName(uint pid) {
    IntPtr h = OpenProcess(0x1000, false, pid);
    if (h == IntPtr.Zero) return "";
    try {
      var sb = new StringBuilder(512);
      uint size = 512;
      if (QueryFullProcessImageNameW(h, 0, sb, ref size)) {
        string p = sb.ToString();
        int i = p.LastIndexOf('\\');
        return i >= 0 ? p.Substring(i + 1) : p;
      }
      return "";
    } finally { CloseHandle(h); }
  }
  public static string[] Active() {
    IntPtr hwnd = GetForegroundWindow();
    if (hwnd == IntPtr.Zero) return new string[] { "0", "", "", "0", "0", "0", "0" };
    int n = GetWindowTextLengthW(hwnd);
    var sb = new StringBuilder(n + 1);
    if (n > 0) GetWindowTextW(hwnd, sb, n + 1);
    RECT r;
    GetWindowRect(hwnd, out r);
    uint pid;
    GetWindowThreadProcessId(hwnd, out pid);
    return new string[] { hwnd.ToInt64().ToString(), sb.ToString().Trim(), ProcName(pid), r.Left.ToString(), r.Top.ToString(), r.Right.ToString(), r.Bottom.ToString() };
  }
}
"@
$r = [HarkActFore]::Active()
@{ hwnd = [long]$r[0]; title = $r[1]; process = $r[2]; rect = @([int]$r[3], [int]$r[4], [int]$r[5], [int]$r[6]) } | ConvertTo-Json -Compress
"#;

/// Bring a window to the foreground (desktop.focus_window): restore if iconic, then
/// SetForegroundWindow.
const FOCUS_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkFocus {
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
  public static bool Focus(long h) {
    IntPtr hwnd = new IntPtr(h);
    if (IsIconic(hwnd)) ShowWindow(hwnd, 9);
    return SetForegroundWindow(hwnd);
  }
}
"@
$ok = [HarkFocus]::Focus([long]$cfg.hwnd)
@{ ok = [bool]$ok } | ConvertTo-Json -Compress
"#;

/// Window ops (win_windows.manage_window): move/max/min/restore/pin/unpin/close/opacity.
const WINOP_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkWinOp {
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr hWnd, int X, int Y, int W, int H, bool repaint);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int X, int Y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern int GetWindowLongW(IntPtr hWnd, int idx);
  [DllImport("user32.dll")] public static extern int SetWindowLongW(IntPtr hWnd, int idx, int val);
  [DllImport("user32.dll")] public static extern bool SetLayeredWindowAttributes(IntPtr hWnd, uint key, byte alpha, uint flags);
  public static bool Do(string op, long h, int x, int y, int w, int hh, int alpha) {
    IntPtr hwnd = new IntPtr(h);
    switch (op) {
      case "max": return ShowWindow(hwnd, 3);
      case "min": return ShowWindow(hwnd, 6);
      case "restore": return ShowWindow(hwnd, 9);
      case "move": ShowWindow(hwnd, 9); return MoveWindow(hwnd, x, y, w, hh, true);
      case "pin": return SetWindowPos(hwnd, new IntPtr(-1), 0, 0, 0, 0, 0x0003);
      case "unpin": return SetWindowPos(hwnd, new IntPtr(-2), 0, 0, 0, 0, 0x0003);
      case "close": return PostMessageW(hwnd, 0x0010, IntPtr.Zero, IntPtr.Zero);
      case "opacity": {
        int ex = GetWindowLongW(hwnd, -20);
        SetWindowLongW(hwnd, -20, ex | 0x00080000);
        return SetLayeredWindowAttributes(hwnd, 0, (byte)alpha, 0x00000002);
      }
    }
    return false;
  }
}
"@
$r = [HarkWinOp]::Do([string]$cfg.op, [long]$cfg.hwnd, [int]$cfg.x, [int]$cfg.y, [int]$cfg.w, [int]$cfg.h, [int]$cfg.alpha)
@{ ok = [bool]$r } | ConvertTo-Json -Compress
"#;

/// Active display monitors (win_windows.list_monitors).
const MONITORS_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class HarkMonitors {
  public delegate bool EnumProc(IntPtr hmon, IntPtr hdc, IntPtr rect, IntPtr data);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct MONITORINFO { public int cbSize; public RECT rcMonitor; public RECT rcWork; public uint dwFlags; }
  [DllImport("user32.dll")] public static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr clip, EnumProc cb, IntPtr data);
  [DllImport("user32.dll")] public static extern bool GetMonitorInfoW(IntPtr hmon, ref MONITORINFO mi);
  public static List<int[]> All() {
    var rows = new List<int[]>();
    EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, delegate(IntPtr hmon, IntPtr hdc, IntPtr rect, IntPtr d) {
      MONITORINFO mi = new MONITORINFO();
      mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
      if (GetMonitorInfoW(hmon, ref mi)) {
        rows.Add(new int[] { (mi.dwFlags & 1) != 0 ? 1 : 0, mi.rcMonitor.Left, mi.rcMonitor.Top, mi.rcMonitor.Right, mi.rcMonitor.Bottom, mi.rcWork.Left, mi.rcWork.Top, mi.rcWork.Right, mi.rcWork.Bottom });
      }
      return true;
    }, IntPtr.Zero);
    return rows;
  }
}
"@
$rows = [HarkMonitors]::All()
$out = New-Object System.Collections.Generic.List[object]
foreach ($r in $rows) {
  $out.Add([pscustomobject]@{ primary = ($r[0] -eq 1); bounds = @([int]$r[1], [int]$r[2], [int]$r[3], [int]$r[4]); work = @([int]$r[5], [int]$r[6], [int]$r[7], [int]$r[8]); width = [int]($r[3] - $r[1]); height = [int]($r[4] - $r[2]) })
}
@{ monitors = @($out.ToArray()) } | ConvertTo-Json -Compress -Depth 5
"#;

/// Core Audio master / per-app volume and mute (win_system._CORE_AUDIO_CS verbatim).
const AUDIO_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -TypeDefinition @"
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;

public static class HarkAudio {
    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    private class MMDeviceEnumerator {}

    [Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDeviceEnumerator {
        int NotImpl1();
        int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice ppDevice);
    }

    [Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IMMDevice {
        int Activate(ref Guid iid, int dwClsCtx, IntPtr pActivationParams, [MarshalAs(UnmanagedType.IUnknown)] out object ppInterface);
    }

    [Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioEndpointVolume {
        int _0(); int _1(); int _2(); int _3();
        int SetMasterVolumeLevelScalar(float fLevel, ref Guid pguidEventContext);
        int _5();
        int GetMasterVolumeLevelScalar(out float pfLevel);
        int _7(); int _8(); int _9(); int _10();
        int SetMute([MarshalAs(UnmanagedType.Bool)] bool bMute, ref Guid pguidEventContext);
        int GetMute(out bool pbMute);
    }

    [Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionManager2 {
        int _0(); int _1();
        int GetSessionEnumerator(out IAudioSessionEnumerator SessionEnum);
    }

    [Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionEnumerator {
        int GetCount(out int SessionCount);
        int GetSession(int SessionCount, out IAudioSessionControl Session);
    }

    [Guid("F4B1A599-7266-4319-A2CA-E70A79F08758"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionControl {
        int _0(); int _1(); int _2(); int _3(); int _4(); int _5(); int _6(); int _7(); int _8();
    }

    [Guid("bfb7ff88-7239-4fc9-8fa2-07c950be9c6d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IAudioSessionControl2 {
        int _0(); int _1(); int _2(); int _3(); int _4(); int _5(); int _6(); int _7(); int _8();
        int _9(); int _10();
        int GetProcessId(out uint pRetVal);
    }

    [Guid("87CE5498-68D6-44E5-9215-6DA47EF883D8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISimpleAudioVolume {
        int SetMasterVolume(float fLevel, ref Guid EventContext);
        int GetMasterVolume(out float pfLevel);
        int SetMute([MarshalAs(UnmanagedType.Bool)] bool bMute, ref Guid EventContext);
        int GetMute(out bool pbMute);
    }

    private static IMMDevice DefaultRender() {
        var enumr = (IMMDeviceEnumerator)(new MMDeviceEnumerator());
        IMMDevice dev;
        Marshal.ThrowExceptionForHR(enumr.GetDefaultAudioEndpoint(0, 1, out dev));
        return dev;
    }

    public static string MasterOp(int pct, int muteMode) {
        var iid = typeof(IAudioEndpointVolume).GUID;
        object obj;
        Marshal.ThrowExceptionForHR(DefaultRender().Activate(ref iid, 23, IntPtr.Zero, out obj));
        var vol = (IAudioEndpointVolume)obj;
        var g = Guid.Empty;
        if (pct >= 0) vol.SetMasterVolumeLevelScalar(Math.Max(0, Math.Min(100, pct)) / 100.0f, ref g);
        bool curMute;
        vol.GetMute(out curMute);
        if (muteMode == 1) { vol.SetMute(true, ref g); curMute = true; }
        else if (muteMode == 0) { vol.SetMute(false, ref g); curMute = false; }
        else if (muteMode == 2) { curMute = !curMute; vol.SetMute(curMute, ref g); }
        float level;
        vol.GetMasterVolumeLevelScalar(out level);
        return ((int)Math.Round(level * 100.0f)) + "|" + (curMute ? "1" : "0");
    }

    public static string AppOp(string app, int pct, int muteMode) {
        var iid = typeof(IAudioSessionManager2).GUID;
        object obj;
        Marshal.ThrowExceptionForHR(DefaultRender().Activate(ref iid, 23, IntPtr.Zero, out obj));
        var mgr = (IAudioSessionManager2)obj;
        IAudioSessionEnumerator en;
        mgr.GetSessionEnumerator(out en);
        int count = 0;
        en.GetCount(out count);
        string needle = (app ?? "").Trim().ToLowerInvariant().Replace(".exe", "");
        var g = Guid.Empty;
        int matched = 0;
        int lastPct = -1;
        bool lastMute = false;
        for (int i = 0; i < count; i++) {
            IAudioSessionControl ctl;
            en.GetSession(i, out ctl);
            var ctl2 = ctl as IAudioSessionControl2;
            if (ctl2 == null) continue;
            uint pid = 0;
            ctl2.GetProcessId(out pid);
            if (pid == 0) continue;
            string pname = "";
            try { pname = Process.GetProcessById((int)pid).ProcessName.ToLowerInvariant(); } catch {}
            if (string.IsNullOrEmpty(pname) || !pname.Contains(needle)) continue;
            var sav = ctl as ISimpleAudioVolume;
            if (sav == null) continue;
            matched++;
            if (pct >= 0) sav.SetMasterVolume(Math.Max(0, Math.Min(100, pct)) / 100.0f, ref g);
            bool m;
            sav.GetMute(out m);
            if (muteMode == 1) { sav.SetMute(true, ref g); m = true; }
            else if (muteMode == 0) { sav.SetMute(false, ref g); m = false; }
            else if (muteMode == 2) { m = !m; sav.SetMute(m, ref g); }
            float lv;
            sav.GetMasterVolume(out lv);
            lastPct = (int)Math.Round(lv * 100.0f);
            lastMute = m;
        }
        return matched + "|" + lastPct + "|" + (lastMute ? "1" : "0");
    }
}
"@
$app = [string]$cfg.app
if ($app -ne '') { $r = [HarkAudio]::AppOp($app, [int]$cfg.pct, [int]$cfg.mute_mode) }
else { $r = [HarkAudio]::MasterOp([int]$cfg.pct, [int]$cfg.mute_mode) }
@{ out = $r } | ConvertTo-Json -Compress
"#;

/// Brightness via WMI (win_system.os_control brightness); pct < 0 reads the current level.
const BRIGHTNESS_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$pct = [int]$cfg.pct
if ($pct -lt 0) {
  $b = Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightness -ErrorAction Stop
  $cur = [int]($b | Select-Object -First 1).CurrentBrightness
  @{ brightness = $cur } | ConvertTo-Json -Compress
} else {
  $m = Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightnessMethods -ErrorAction Stop
  foreach ($i in $m) { $i.WmiSetBrightness(1, $pct) | Out-Null }
  @{ brightness = $pct } | ConvertTo-Json -Compress
}
"#;

/// Registry toggle (win_system._registry_toggle): HKCU DWORD value(s), active_is_zero=true.
const REGISTRY_TOGGLE_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$subkey = [string]$cfg.subkey
$want = [string]$cfg.want
$names = @($cfg.names)
$activeIsZero = [bool]$cfg.active_is_zero
if ([string]::IsNullOrWhiteSpace($subkey) -or $names.Count -eq 0) { @{ ok = $false; message = 'Registry path and value names are required.' } | ConvertTo-Json -Compress; exit 0 }
try {
  $full = "HKCU:\" + $subkey
  if (-not (Test-Path -Path $full)) { New-Item -Path $full -Force | Out-Null }
  $curOn = $false
  try {
    $curRaw = (Get-ItemProperty -Path $full -Name $names[0] -ErrorAction Stop).($names[0])
    $curInt = [int]$curRaw
    if ($activeIsZero) { $curOn = ($curInt -eq 0) } else { $curOn = ($curInt -ne 0) }
  } catch { $curOn = $false }
  if ($want -eq 'on') { $nextOn = $true }
  elseif ($want -eq 'off') { $nextOn = $false }
  else { $nextOn = -not $curOn }
  if ($activeIsZero) { if ($nextOn) { $regVal = 0 } else { $regVal = 1 } }
  else { if ($nextOn) { $regVal = 1 } else { $regVal = 0 } }
  foreach ($n in $names) { Set-ItemProperty -Path $full -Name $n -Value $regVal -Type DWord }
  @{ ok = $true; next_on = [bool]$nextOn } | ConvertTo-Json -Compress
} catch {
  @{ ok = $false; message = $_.Exception.Message } | ConvertTo-Json -Compress
}
"#;

/// Lock workstation / sleep (win_system.os_control lock|sleep).
const LOCK_SLEEP_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkPowerOp {
  [DllImport("user32.dll")] public static extern bool LockWorkStation();
  [DllImport("powrprof.dll")] public static extern bool SetSuspendState(bool hibernate, bool forceCritical, bool disableWakeEvent);
  public static bool Do(string op) {
    if (op == "lock") return LockWorkStation();
    return SetSuspendState(false, false, false);
  }
}
"@
$r = [HarkPowerOp]::Do([string]$cfg.op)
@{ ok = [bool]$r } | ConvertTo-Json -Compress
"#;

/// Balloon notification (win_system.os_control notify).
const NOTIFY_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
$n = New-Object System.Windows.Forms.NotifyIcon
$n.Icon = [System.Drawing.SystemIcons]::Information
$n.Visible = $true
$n.ShowBalloonTip(4000, [string]$cfg.title, [string]$cfg.message, [System.Windows.Forms.ToolTipIcon]::Info)
Start-Sleep -Milliseconds 300
$n.Dispose()
@{ ok = $true } | ConvertTo-Json -Compress
"#;

/// Battery / AC status (win_system._get_battery_status via GetSystemPowerStatus).
const BATTERY_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkPowerStatus {
  [StructLayout(LayoutKind.Sequential)] public struct SPS { public byte ACLineStatus; public byte BatteryFlag; public byte BatteryLifePercent; public byte SystemStatusFlag; public uint BatteryLifeTime; public uint BatteryFullLifeTime; }
  [DllImport("kernel32.dll")] public static extern bool GetSystemPowerStatus(out SPS s);
  public static int[] Get() {
    SPS s;
    if (!GetSystemPowerStatus(out s)) return null;
    return new int[] { (int)s.ACLineStatus, (int)s.BatteryFlag, (int)s.BatteryLifePercent };
  }
}
"@
$r = [HarkPowerStatus]::Get()
if ($null -eq $r) { @{ error = 'GetSystemPowerStatus failed.' } | ConvertTo-Json -Compress; exit 0 }
@{ ac = [int]$r[0]; flag = [int]$r[1]; pct = [int]$r[2] } | ConvertTo-Json -Compress
"#;

/// ShellExecute-style launcher (os.startfile / webbrowser.open / subprocess.Popen).
const LAUNCH_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Start-Process -FilePath ([string]$cfg.target)
@{ ok = $true } | ConvertTo-Json -Compress
"#;

fn is_secret_clip(text: &str) -> bool {
    crate::policy::contains_secret_value(text)
}

// ---------------------------------------------------------------------------
// dispatch (v3_act)
// ---------------------------------------------------------------------------

fn dispatch_action(action: &str, args: &Value) -> Result<Value, String> {
    match action {
        "open" => Ok(open_action(args)),
        "media" => Ok(media_action(args)),
        "apps" => Ok(apps_action(args)),
        "focus" => Ok(focus_action(args)),
        "click" | "double_click" | "right_click" => Ok(click_action(action, args)),
        "drag" => Ok(drag_action(args)),
        "scroll" => Ok(scroll_action(args)),
        "type" => Ok(type_action(args)),
        "hotkey" => Ok(hotkey_action(args)),
        "windows" => {
            let lw = list_windows_value(false);
            if lw.get("windows").is_none() {
                return Ok(lw);
            }
            Ok(json!({"status": "ok", "windows": lw["windows"], "count": lw["count"]}))
        }
        "window" => window_action(args),
        "system" => system_action(args),
        "visual_click" => visual_click_action(args),
        "visual_point" => visual_point_action(args),
        "chain" => chain_action(args),
        _ => Ok(json!({"error": "act action must be open, apps, focus, click, double_click, right_click, drag, scroll, type, hotkey, media, windows, window, tab, system, visual_click, visual_point, or chain."})),
    }
}

// ---------------------------------------------------------------------------
// windows: list, resolve, focus, window ops
// ---------------------------------------------------------------------------

fn rect4(v: Option<&Value>) -> [i64; 4] {
    let mut out = [0i64; 4];
    if let Some(Value::Array(a)) = v {
        for (i, item) in a.iter().take(4).enumerate() {
            out[i] = py_int(item).unwrap_or(0);
        }
    }
    out
}

/// Normalize the PS window list into `{hwnd,title,pid,process,rect}` rows.
fn normalize_windows(val: Option<&Value>) -> Vec<Value> {
    let rows: Vec<&Value> = match val {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(v @ Value::Object(_)) => vec![v],
        _ => Vec::new(),
    };
    rows.iter()
        .map(|w| {
            let rect = rect4(w.get("rect"));
            json!({
                "hwnd": w.get("hwnd").and_then(py_int).unwrap_or(0),
                "title": py_or_empty(w.get("title")),
                "pid": w.get("pid").and_then(py_int).unwrap_or(0),
                "process": py_or_empty(w.get("process")),
                "rect": rect.to_vec(),
            })
        })
        .collect()
}

fn list_windows_value(include_empty: bool) -> Value {
    let raw = ps_file(LIST_WINDOWS_PS, &json!({"include_empty": include_empty}), 15.0);
    if raw.get("windows").is_none() {
        return json!({"error": py_or_empty(raw.get("error"))});
    }
    let wins = normalize_windows(raw.get("windows"));
    json!({"windows": wins, "count": wins.len()})
}

fn active_window_value() -> Result<Value, String> {
    let v = ps_file_try(ACTIVE_WINDOW_PS, &json!({}), 15.0)?;
    if v.get("hwnd").is_none() {
        return Err(py_or_empty(v.get("error")));
    }
    let rect = rect4(v.get("rect"));
    Ok(json!({
        "hwnd": v.get("hwnd").and_then(py_int).unwrap_or(0),
        "title": py_or_empty(v.get("title")),
        "process": py_or_empty(v.get("process")),
        "rect": rect.to_vec(),
    }))
}

fn available_titles(wins: &[Value], limit: usize) -> Vec<String> {
    wins.iter()
        .map(|w| py_or_empty(w.get("title")))
        .filter(|t| !t.trim().is_empty())
        .take(limit)
        .collect()
}

fn window_title_lower(w: &Value) -> String {
    py_or_empty(w.get("title")).to_lowercase()
}

fn window_process_lower(w: &Value) -> String {
    py_or_empty(w.get("process")).to_lowercase()
}

/// Python `removesuffix(".exe")` on a lowercased string.
fn strip_exe(s: &str) -> String {
    let low = s.trim().to_lowercase();
    if low.ends_with(".exe") {
        low[..low.len() - 4].to_string()
    } else {
        low
    }
}

/// desktop.focus_window matching: exact title, then prefix, then substring.
fn find_window_by_title(windows: &[Value], query: &str) -> Option<Value> {
    let ql = query.trim().to_lowercase();
    if ql.is_empty() {
        return None;
    }
    if let Some(w) = windows.iter().find(|w| window_title_lower(w) == ql) {
        return Some(w.clone());
    }
    if let Some(w) = windows
        .iter()
        .find(|w| window_title_lower(w).starts_with(&ql))
    {
        return Some(w.clone());
    }
    windows
        .iter()
        .find(|w| window_title_lower(w).contains(&ql))
        .cloned()
}

/// win_windows._WIN_TARGET_ALIASES.
const WIN_TARGET_ALIASES: &[(&str, &[&str])] = &[
    ("เบรฟ", &["brave"]),
    ("โน้ตแพด", &["notepad", "แผ่นจดบันทึก"]),
    ("โน๊ตแพด", &["notepad", "แผ่นจดบันทึก"]),
    ("แผ่นจดบันทึก", &["notepad", "แผ่นจดบันทึก"]),
    ("เอดจ์", &["msedge", "edge"]),
    ("โครม", &["chrome"]),
    ("วีเอสโค้ด", &["code", "visual studio code"]),
    ("vscode", &["code", "visual studio code"]),
    ("เทอร์มินัล", &["windowsterminal", "terminal", "wt"]),
    ("แอนตี้กราวิตี้", &["antigravity"]),
];

/// win_windows._resolve_target_window matching over windows that carry `process`.
fn match_window_target(target: &str, windows: &[Value]) -> Option<Value> {
    let q = target.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let mut queries: Vec<String> = vec![q.clone()];
    for (k, vs) in WIN_TARGET_ALIASES {
        if *k == q {
            for v in vs.iter() {
                queries.push(v.to_string());
            }
        }
    }
    for cand in &queries {
        let c = cand.to_lowercase();
        let c_stem = strip_exe(&c);
        if let Some(w) = windows.iter().find(|w| {
            window_title_lower(w) == c || strip_exe(&window_process_lower(w)) == c_stem
        }) {
            return Some(w.clone());
        }
        if let Some(w) = windows.iter().find(|w| {
            window_title_lower(w).starts_with(&c) || window_process_lower(w).starts_with(&c)
        }) {
            return Some(w.clone());
        }
        if let Some(w) = windows.iter().find(|w| {
            window_title_lower(w).contains(&c) || window_process_lower(w).contains(&c)
        }) {
            return Some(w.clone());
        }
    }
    None
}

/// Resolve `target` (or the foreground window when empty) for manage_window.
fn resolve_window_target(target: &str) -> Result<Value, Value> {
    let lw = list_windows_value(false);
    let wins: Vec<Value> = lw
        .get("windows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if !target.trim().is_empty() {
        if let Some(w) = match_window_target(target, &wins) {
            return Ok(w);
        }
        return Err(json!({
            "error": format!("No visible window matched '{}'.", target),
            "code": "not_found",
            "available_windows": available_titles(&wins, 30),
        }));
    }
    match active_window_value() {
        Ok(w) if w.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0) != 0 => Ok(w),
        Ok(_) => Err(json!({
            "error": "No active window found.",
            "code": "not_found",
            "available_windows": available_titles(&wins, 30),
        })),
        Err(e) => Err(json!({
            "error": e,
            "code": "not_found",
            "available_windows": available_titles(&wins, 30),
        })),
    }
}

fn focus_action(args: &Value) -> Value {
    let query = first_truthy_str(args, &["target", "title", "name"])
        .trim()
        .to_string();
    if query.is_empty() {
        return json!({"error": "focus needs target=<part of the window title>. Call screen(action='list_windows') to list open windows, then pass the title."});
    }
    let lw = list_windows_value(false);
    let wins: Vec<Value> = match lw.get("windows").and_then(|v| v.as_array()) {
        Some(a) => a.clone(),
        None => return json!({"error": py_or_empty(lw.get("error"))}),
    };
    match find_window_by_title(&wins, &query) {
        None => json!({
            "error": format!("No visible window matched '{}'.", query),
            "code": "not_found",
            "available_windows": available_titles(&wins, 30),
        }),
        Some(w) => {
            let hwnd = w.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
            let v = ps_file(FOCUS_PS, &json!({"hwnd": hwnd}), 15.0);
            if v.get("ok").is_none() {
                return json!({"error": py_or_empty(v.get("error"))});
            }
            json!({
                "status": "focused",
                "hwnd": hwnd,
                "title": py_or_empty(w.get("title")),
                "rect": rect4(w.get("rect")).to_vec(),
            })
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Monitor {
    index: i64,
    primary: bool,
    bounds: [i64; 4],
    work: [i64; 4],
}

/// Sort primary-first then left-to-right and number from 1 (win_windows.list_monitors).
fn normalize_monitors(raw: Option<&Value>) -> Vec<Monitor> {
    let rows: Vec<&Value> = match raw {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(v @ Value::Object(_)) => vec![v],
        _ => Vec::new(),
    };
    let mut out: Vec<Monitor> = rows
        .iter()
        .map(|r| Monitor {
            index: 0,
            primary: truthy(r.get("primary")),
            bounds: rect4(r.get("bounds")),
            work: rect4(r.get("work")),
        })
        .collect();
    out.sort_by(|a, b| {
        let pa = if a.primary { 0 } else { 1 };
        let pb = if b.primary { 0 } else { 1 };
        (pa, a.bounds[0], a.bounds[1]).cmp(&(pb, b.bounds[0], b.bounds[1]))
    });
    for (i, m) in out.iter_mut().enumerate() {
        m.index = i as i64 + 1;
    }
    out
}

fn list_monitors() -> Vec<Monitor> {
    let raw = ps_file(MONITORS_PS, &json!({}), 15.0);
    normalize_monitors(raw.get("monitors"))
}

fn default_monitors() -> Vec<Monitor> {
    vec![Monitor {
        index: 1,
        primary: true,
        bounds: [0, 0, 1920, 1080],
        work: [0, 0, 1920, 1040],
    }]
}

/// win_windows._current_monitor_index.
fn current_monitor_index(win_rect: Option<[i64; 4]>, monitors: &[Monitor]) -> i64 {
    if monitors.is_empty() {
        return 1;
    }
    let wr = match win_rect {
        Some(r) => r,
        None => return monitors[0].index,
    };
    let cx = (wr[0] + wr[2]) as f64 / 2.0;
    let cy = (wr[1] + wr[3]) as f64 / 2.0;
    for m in monitors {
        let l = m.bounds[0] as f64;
        let t = m.bounds[1] as f64;
        let r = m.bounds[2] as f64;
        let b = m.bounds[3] as f64;
        if l <= cx && cx < r && t <= cy && cy < b {
            return m.index;
        }
    }
    let mut best = &monitors[0];
    let mut best_d = f64::MAX;
    for m in monitors {
        let d = (cx - (m.bounds[0] + m.bounds[2]) as f64 / 2.0).abs()
            + (cy - (m.bounds[1] + m.bounds[3]) as f64 / 2.0).abs();
        if d < best_d {
            best_d = d;
            best = m;
        }
    }
    best.index
}

/// win_windows.compute_window_rect: (x, y, w, h) inside a work area.
fn compute_window_rect(op: &str, work: [i64; 4]) -> Option<[i64; 4]> {
    let left = work[0];
    let top = work[1];
    let right = work[2];
    let bottom = work[3];
    let w = (right - left).max(1);
    let h = (bottom - top).max(1);
    let norm = op.trim().to_lowercase();
    match norm.as_str() {
        "snap_left" => Some([left, top, w / 2, h]),
        "snap_right" => {
            let half = w / 2;
            Some([left + half, top, w - half, h])
        }
        "snap_top" => Some([left, top, w, h / 2]),
        "snap_bottom" => {
            let half = h / 2;
            Some([left, top + half, w, h - half])
        }
        "center" => {
            let cw = 200.max(py_round(w as f64 * 0.75));
            let ch = 150.max(py_round(h as f64 * 0.80));
            let cx = left + floor_div(w - cw, 2);
            let cy = top + floor_div(h - ch, 2);
            Some([cx, cy, cw, ch])
        }
        _ => None,
    }
}

const WINDOW_OPS: &[&str] = &[
    "snap_left",
    "snap_right",
    "snap_top",
    "snap_bottom",
    "center",
    "max",
    "maximize",
    "min",
    "minimize",
    "restore",
    "pin",
    "unpin",
    "move_monitor",
    "close",
    "opacity",
    "tile_pair",
    "desktop_left",
    "desktop_right",
    "desktop_new",
    "save_workspace",
    "load_workspace",
    "list_workspaces",
];

const WIN_OP_ALIAS_KEYS: &[&str] = &[
    "maximize",
    "map",
    "full",
    "fullscreen",
    "unmaximize",
    "un_maximize",
    "minimize",
    "minimise",
    "hide",
    "left",
    "half_left",
    "right",
    "half_right",
    "top",
    "bottom",
    "always_on_top",
    "topmost",
    "transparent",
    "alpha",
    "split",
    "side_by_side",
    "prev_desktop",
    "next_desktop",
    "new_desktop",
    "workspace_save",
    "workspace_load",
    "workspaces",
];

fn win_op_alias(op: &str) -> Option<&'static str> {
    Some(match op {
        "maximize" | "map" | "full" | "fullscreen" => "max",
        "unmaximize" | "un_maximize" => "restore",
        "minimize" | "minimise" | "hide" => "min",
        "left" | "half_left" => "snap_left",
        "right" | "half_right" => "snap_right",
        "top" => "snap_top",
        "bottom" => "snap_bottom",
        "always_on_top" | "topmost" => "pin",
        "transparent" | "alpha" => "opacity",
        "split" | "side_by_side" => "tile_pair",
        "prev_desktop" => "desktop_left",
        "next_desktop" => "desktop_right",
        "new_desktop" => "desktop_new",
        "workspace_save" => "save_workspace",
        "workspace_load" => "load_workspace",
        "workspaces" => "list_workspaces",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// window workspaces (win_windows.save_workspace / load_workspace / list_workspaces)
// ---------------------------------------------------------------------------

fn default_workspace_path() -> PathBuf {
    match std::env::var_os("HARK_HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join("workspaces.json"),
        _ => std::env::temp_dir().join("hark").join("workspaces.json"),
    }
}

fn load_workspace_store(path: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn now_stamp_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn clean_workspace_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn save_workspace_at(path: &Path, name: &str, wins: &[Value]) -> Value {
    let clean = clean_workspace_name(name);
    if clean.is_empty() {
        return json!({"error": "save_workspace requires a profile name, e.g. 'coding'."});
    }
    let mut entries: Vec<Value> = Vec::new();
    for w in wins {
        let Some(rect) = w.get("rect").and_then(|r| r.as_array()) else { continue };
        if rect.len() != 4 {
            continue;
        }
        let mut nums = [0i64; 4];
        let mut ok = true;
        for (i, item) in rect.iter().enumerate() {
            if let Some(n) = py_int(item) {
                nums[i] = n;
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        if (nums[2] - nums[0]) < 80 || (nums[3] - nums[1]) < 60 {
            continue;
        }
        let proc_name = py_or_empty(w.get("process"));
        let title: String = py_or_empty(w.get("title")).chars().take(120).collect();
        entries.push(json!({
            "process": proc_name,
            "title": title,
            "rect": nums.to_vec(),
        }));
    }
    let mut data = load_workspace_store(path);
    data.insert(
        clean.clone(),
        json!({
            "saved_at": now_stamp_utc(),
            "windows": entries,
        }),
    );
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(body) = serde_json::to_string_pretty(&Value::Object(data)) {
        let _ = std::fs::write(path, format!("{body}\n"));
    }
    let count = entries.len();
    json!({
        "status": "ok",
        "op": "save_workspace",
        "name": clean,
        "count": count,
        "path": path.display().to_string(),
    })
}

fn list_workspaces_at(path: &Path) -> Value {
    let data = load_workspace_store(path);
    let mut summary = serde_json::Map::new();
    for (k, v) in data.iter() {
        if let Some(obj) = v.as_object() {
            let count = obj
                .get("windows")
                .and_then(|w| w.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            summary.insert(k.clone(), json!(count));
        }
    }
    let count = summary.len();
    json!({
        "status": "ok",
        "op": "list_workspaces",
        "count": count,
        "workspaces": Value::Object(summary),
    })
}

fn load_workspace_at<F>(
    path: &Path,
    name: &str,
    wins: &[Value],
    mut mover: F,
) -> Value
where
    F: FnMut(i64, i64, i64, i64, i64) -> Result<(), String>,
{
    let clean = clean_workspace_name(name);
    if clean.is_empty() {
        return json!({"error": "load_workspace requires a profile name."});
    }
    let data = load_workspace_store(path);
    let key = data
        .keys()
        .find(|k| k.to_lowercase() == clean.to_lowercase())
        .cloned();
    let Some(key) = key else {
        let mut available: Vec<String> = data.keys().cloned().collect();
        available.sort();
        return json!({
            "error": format!("Workspace '{clean}' not found."),
            "available": available,
        });
    };
    let saved = data
        .get(&key)
        .and_then(|v| v.get("windows"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut used: Vec<i64> = Vec::new();
    let mut restored = 0usize;
    let mut missing: Vec<String> = Vec::new();
    for item in saved {
        let proc_q = py_or_empty(item.get("process")).to_lowercase();
        let proc_q = proc_q.strip_suffix(".exe").unwrap_or(&proc_q).to_string();
        let title_q = py_or_empty(item.get("title")).to_lowercase();
        let title_prefix: String = title_q.chars().take(24).collect();
        let mut hit: Option<Value> = None;
        for w in wins {
            let h = w.get("hwnd").and_then(py_int).unwrap_or(0);
            if h == 0 || used.contains(&h) {
                continue;
            }
            let wp_raw = py_or_empty(w.get("process")).to_lowercase();
            let wp = wp_raw.strip_suffix(".exe").unwrap_or(&wp_raw);
            let wt = py_or_empty(w.get("title")).to_lowercase();
            if (!proc_q.is_empty() && wp == proc_q)
                || (!title_q.is_empty() && wt.contains(&title_prefix))
            {
                hit = Some(w.clone());
                break;
            }
        }
        let Some(hit) = hit else {
            let label = {
                let p = py_or_empty(item.get("process"));
                if !p.is_empty() {
                    p
                } else {
                    let t = py_or_empty(item.get("title"));
                    if t.is_empty() { "unknown".to_string() } else { t }
                }
            };
            missing.push(label);
            continue;
        };
        let Some(raw_rect) = item.get("rect").and_then(|v| v.as_array()) else { continue };
        if raw_rect.len() != 4 {
            continue;
        }
        let mut nums = [0i64; 4];
        let mut ok = true;
        for (i, v) in raw_rect.iter().enumerate() {
            if let Some(n) = py_int(v) {
                nums[i] = n;
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let hwnd = hit.get("hwnd").and_then(py_int).unwrap_or(0);
        used.push(hwnd);
        let _ = mover(hwnd, nums[0], nums[1], (nums[2] - nums[0]).max(200), (nums[3] - nums[1]).max(150));
        restored += 1;
    }
    json!({
        "status": "ok",
        "op": "load_workspace",
        "name": key,
        "restored": restored,
        "missing": missing,
    })
}

fn winop(op: &str, hwnd: i64, x: i64, y: i64, w: i64, h: i64, alpha: i64) -> Result<(), String> {
    let payload = json!({"op": op, "hwnd": hwnd, "x": x, "y": y, "w": w, "h": h, "alpha": alpha});
    let v = ps_file_try(WINOP_PS, &payload, 15.0)?;
    if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
        return Err(err.to_string());
    }
    Ok(())
}

fn parse_monitor_arg(monitor: &Value, monitors: &[Monitor]) -> Result<i64, Value> {
    let idx = match py_int(monitor) {
        Some(i) => i,
        None => return Err(json!({"error": "monitor must be an integer monitor index (starting at 1)."})),
    };
    if idx < 1 || idx > monitors.len() as i64 {
        return Err(json!({"error": format!("Monitor {} not found ({} active).", py_str(monitor), monitors.len())}));
    }
    Ok(idx)
}

fn tile_pair_action(target: &str, monitor_arg: &Value) -> Result<Value, String> {
    let parts: Vec<&str> = target
        .split(|c| c == ',' || c == '+' || c == '|')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 2 {
        return Ok(json!({"error": "tile_pair requires two window targets separated by a comma, e.g. 'Brave, Code'."}));
    }
    let w_left = match resolve_window_target(parts[0]) {
        Ok(w) => w,
        Err(e) => return Ok(e),
    };
    let w_right = match resolve_window_target(parts[1]) {
        Ok(w) => w,
        Err(e) => return Ok(e),
    };
    let mut monitors = list_monitors();
    if monitors.is_empty() {
        monitors = default_monitors();
    }
    let target_mon_idx = if !monitor_arg.is_null() {
        match parse_monitor_arg(monitor_arg, &monitors) {
            Ok(i) => i,
            Err(e) => return Ok(e),
        }
    } else {
        1
    };
    let work = monitors[(target_mon_idx - 1) as usize].work;
    let l_rect = compute_window_rect("snap_left", work).expect("snap_left rect");
    let r_rect = compute_window_rect("snap_right", work).expect("snap_right rect");
    let lh = w_left.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let rh = w_right.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    if let Err(e) = winop("move", lh, l_rect[0], l_rect[1], l_rect[2], l_rect[3], 0) {
        return Ok(json!({"error": e}));
    }
    if let Err(e) = winop("move", rh, r_rect[0], r_rect[1], r_rect[2], r_rect[3], 0) {
        return Ok(json!({"error": e}));
    }
    Ok(json!({
        "status": "ok",
        "op": "tile_pair",
        "monitor": target_mon_idx,
        "left": {"hwnd": lh, "title": py_or_empty(w_left.get("title")), "rect": l_rect.to_vec()},
        "right": {"hwnd": rh, "title": py_or_empty(w_right.get("title")), "rect": r_rect.to_vec()},
    }))
}

fn window_action(args: &Value) -> Result<Value, String> {
    let op_raw = {
        let s = first_truthy_str(args, &["op", "direction", "kind"]);
        let s = if s.trim().is_empty() {
            "center".to_string()
        } else {
            s
        };
        s.trim().to_lowercase()
    };
    let target = first_truthy_str(args, &["target", "name", "title"]);
    let monitor_arg = args.get("monitor").cloned().unwrap_or(Value::Null);
    let value = if let Some(v) = args.get("value") {
        v.clone()
    } else {
        args.get("amount").cloned().unwrap_or(Value::Null)
    };

    if op_raw == "list" {
        let lw = list_windows_value(false);
        if lw.get("windows").is_none() {
            return Ok(lw);
        }
        return Ok(json!({"status": "ok", "windows": lw["windows"], "count": lw["count"]}));
    }
    let norm = win_op_alias(&op_raw)
        .unwrap_or(op_raw.as_str())
        .to_string();
    if !WINDOW_OPS.contains(&norm.as_str()) {
        let mut ops: Vec<String> = WINDOW_OPS
            .iter()
            .chain(WIN_OP_ALIAS_KEYS.iter())
            .map(|s| s.to_string())
            .collect();
        ops.sort();
        ops.dedup();
        ops.truncate(40);
        return Ok(json!({
            "error": format!("Unknown window op '{}'. Valid ops: {}. To maximize a window use op='max' (or 'map').", op_raw, ops.join(", ")),
            "code": "invalid_arg",
            "valid_ops": ops,
        }));
    }
    if norm == "list_workspaces" {
        return Ok(list_workspaces_at(&default_workspace_path()));
    }
    if norm == "save_workspace" {
        let clean = clean_workspace_name(&target);
        if clean.is_empty() {
            return Ok(json!({"error": "save_workspace requires a profile name, e.g. 'coding'."}));
        }
        let lw = list_windows_value(false);
        let wins = lw
            .get("windows")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        return Ok(save_workspace_at(&default_workspace_path(), &clean, &wins));
    }
    if norm == "load_workspace" {
        let clean = clean_workspace_name(&target);
        if clean.is_empty() {
            return Ok(json!({"error": "load_workspace requires a profile name."}));
        }
        let path = default_workspace_path();
        let data = load_workspace_store(&path);
        let key = data
            .keys()
            .find(|k| k.to_lowercase() == clean.to_lowercase())
            .cloned();
        if key.is_none() {
            let mut available: Vec<String> = data.keys().cloned().collect();
            available.sort();
            return Ok(json!({
                "error": format!("Workspace '{clean}' not found."),
                "available": available,
            }));
        }
        let lw = list_windows_value(false);
        let wins = lw
            .get("windows")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        return Ok(load_workspace_at(&path, &clean, &wins, |hwnd, x, y, w, h| {
            winop("move", hwnd, x, y, w, h, 0)
        }));
    }
    if matches!(norm.as_str(), "desktop_left" | "desktop_right" | "desktop_new") {
        let hk = match norm.as_str() {
            "desktop_left" => "win+ctrl+left",
            "desktop_right" => "win+ctrl+right",
            _ => "win+ctrl+d",
        };
        let res = hotkey_send(hk);
        if res.get("error").is_some() {
            return Ok(res);
        }
        return Ok(json!({"status": "ok", "op": norm, "hotkey": hk}));
    }
    if norm == "tile_pair" {
        return tile_pair_action(&target, &monitor_arg);
    }

    let win = match resolve_window_target(&target) {
        Ok(w) => w,
        Err(e) => return Ok(e),
    };
    let hwnd = win.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let title = py_or_empty(win.get("title"));
    let win_rect: Option<[i64; 4]> = win.get("rect").and_then(|v| v.as_array()).map(|_| rect4(win.get("rect")));
    let mut monitors = list_monitors();
    if monitors.is_empty() {
        monitors = default_monitors();
    }
    let cur_idx = current_monitor_index(win_rect, &monitors);
    let mut target_mon_idx = cur_idx;
    if !monitor_arg.is_null() {
        match parse_monitor_arg(&monitor_arg, &monitors) {
            Ok(i) => target_mon_idx = i,
            Err(e) => return Ok(e),
        }
    } else if norm == "move_monitor" {
        if monitors.len() < 2 {
            return Ok(json!({"error": "Only 1 active monitor detected; cannot move to another monitor."}));
        }
        target_mon_idx = (cur_idx % monitors.len() as i64) + 1;
    }
    let work = monitors[(target_mon_idx - 1) as usize].work;
    let mut out_rect: Option<[i64; 4]> = None;

    match norm.as_str() {
        "snap_left" | "snap_right" | "snap_top" | "snap_bottom" | "center" => {
            let rect = match compute_window_rect(&norm, work) {
                Some(r) => r,
                None => return Ok(json!({"error": format!("Cannot compute rect for '{}'.", norm)})),
            };
            if let Err(e) = winop("move", hwnd, rect[0], rect[1], rect[2], rect[3], 0) {
                return Ok(json!({"error": e}));
            }
            out_rect = Some(rect);
        }
        "max" | "min" | "restore" | "pin" | "unpin" | "close" => {
            if let Err(e) = winop(&norm, hwnd, 0, 0, 0, 0, 0) {
                return Ok(json!({"error": e}));
            }
        }
        "move_monitor" => {
            let mut rect = compute_window_rect("center", work);
            if let Some(cur_r) = win_rect {
                let ww = 320.max((cur_r[2] - cur_r[0]).min(work[2] - work[0]));
                let hh = 240.max((cur_r[3] - cur_r[1]).min(work[3] - work[1]));
                let x = work[0] + floor_div((work[2] - work[0]) - ww, 2);
                let y = work[1] + floor_div((work[3] - work[1]) - hh, 2);
                rect = Some([x, y, ww, hh]);
            }
            if let Some(r) = rect {
                if let Err(e) = winop("move", hwnd, r[0], r[1], r[2], r[3], 0) {
                    return Ok(json!({"error": e}));
                }
                out_rect = Some(r);
            }
        }
        "opacity" => {
            let pct: i64;
            if value.is_null() || py_str(&value).trim().is_empty() {
                pct = 80;
            } else {
                match py_float(&value) {
                    Some(f) => pct = py_round(f).clamp(20, 100),
                    None => {
                        return Ok(json!({"error": "opacity requires a percentage between 20 and 100."}))
                    }
                }
            }
            let alpha = py_round(pct as f64 * 255.0 / 100.0);
            if let Err(e) = winop("opacity", hwnd, 0, 0, 0, 0, alpha) {
                return Ok(json!({"error": e}));
            }
            return Ok(json!({
                "status": "ok",
                "op": "opacity",
                "hwnd": hwnd,
                "title": title,
                "opacity": pct,
                "monitor": target_mon_idx,
            }));
        }
        _ => {}
    }

    let mut out = json!({
        "status": "ok",
        "op": norm,
        "hwnd": hwnd,
        "title": title,
        "monitor": target_mon_idx,
    });
    if let Some(r) = out_rect {
        out["rect"] = json!(r.to_vec());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// click / drag / scroll / type / hotkey / media
// ---------------------------------------------------------------------------

fn click_action(action: &str, args: &Value) -> Value {
    let x = args.get("x");
    let y = args.get("y");
    if is_number(x) && is_number(y) {
        let btn = if action == "right_click" { "right" } else { "left" };
        let clicks = if action == "double_click" { 2 } else { 1 };
        let payload = json!({
            "x": x.and_then(py_int).unwrap_or(0),
            "y": y.and_then(py_int).unwrap_or(0),
            "button": btn,
            "clicks": clicks,
        });
        let v = ps_file(POINT_CLICK_PS, &payload, 15.0);
        if v.get("status").is_none() {
            return json!({"error": py_or_empty(v.get("error"))});
        }
        return v;
    }
    // Unified click: try fast Win32 UIA control resolution first, then fall back to
    // vision_grounding automatically when UIA cannot find the control (e.g. canvas/icon).
    let raw_name = first_truthy_str(args, &["name", "target"]);
    let name = cap_chars(raw_name.trim(), 120);
    let role = cap_chars(py_or_empty(args.get("role")).trim(), 30);
    let element_id = cap_chars(py_or_empty(args.get("id")).trim(), 80);
    if name.is_empty() && element_id.is_empty() {
        return json!({"error": "Give the control's visible name or id, or x and y to click a point."});
    }
    let index: i64 = match args.get("index") {
        Some(v) if truthy(Some(v)) => py_int(v).unwrap_or(0),
        _ => 0,
    };
    let payload = json!({"name": name, "role": role, "index": index, "id": element_id});
    let uia_res = ps_file(CLICK_PS, &payload, 15.0);
    if uia_res.get("error").is_none() {
        return uia_res;
    }
    // Automatic vision-grounding fallback when UIA misses a named/visual target.
    let skip_vision = args.get("no_vision").and_then(|v| v.as_bool()).unwrap_or(false);
    if !skip_vision && !name.is_empty() {
        let op = match action {
            "right_click" => "right",
            "double_click" => "double",
            _ => "",
        };
        let mut vis_args = json!({ "target": name, "op": op });
        if let Some(browser) = args.get("browser").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            vis_args["browser"] = json!(browser);
        }
        if let Ok(mut vis_res) = visual_click_action(&vis_args) {
            if vis_res.get("error").is_none() {
                if let Some(obj) = vis_res.as_object_mut() {
                    obj.insert("fallback".to_string(), json!("vision"));
                }
                return vis_res;
            }
        }
    }
    uia_res
}

fn drag_action(args: &Value) -> Value {
    let mut nums = [0i64; 4];
    for (i, k) in ["x1", "y1", "x2", "y2"].iter().enumerate() {
        match args.get(*k).and_then(py_int) {
            Some(n) => nums[i] = n,
            None => return json!({"error": "drag requires integer x1, y1, x2, y2."}),
        }
    }
    let payload = json!({"x1": nums[0], "y1": nums[1], "x2": nums[2], "y2": nums[3]});
    let v = ps_file(DRAG_PS, &payload, 15.0);
    if v.get("status").is_none() {
        return json!({"error": py_or_empty(v.get("error"))});
    }
    v
}

fn scroll_action(args: &Value) -> Value {
    let direction_raw = {
        let s = first_truthy_str(args, &["direction"]);
        if s.trim().is_empty() {
            "down".to_string()
        } else {
            s
        }
    };
    let direction = direction_raw.trim().to_lowercase();
    let clicks: i64 = {
        let base = match args.get("amount") {
            Some(v) if truthy(Some(v)) => v.clone(),
            _ => json!(3),
        };
        match py_float(&base) {
            Some(f) => (f as i64).clamp(1, 30),
            None => {
                return json!({"error": "scroll amount must be a number of wheel steps, for example 3."})
            }
        }
    };
    if !["up", "down", "left", "right"].contains(&direction.as_str()) {
        return json!({"error": format!("Invalid direction '{}'.", direction_raw)});
    }
    let mut payload = json!({"direction": direction, "amount": clicks});
    if let (Some(x), Some(y)) = (args.get("x"), args.get("y")) {
        if is_number(Some(x)) && is_number(Some(y)) {
            payload["x"] = json!(py_int(x).unwrap_or(0));
            payload["y"] = json!(py_int(y).unwrap_or(0));
        }
    }
    let v = ps_file(SCROLL_PS, &payload, 15.0);
    if v.get("status").is_none() {
        return json!({"error": py_or_empty(v.get("error"))});
    }
    json!({"status": "scrolled", "direction": direction, "amount": clicks})
}

fn type_action(args: &Value) -> Value {
    let text = py_truthy_str(args.get("text"));
    type_text(&text)
}

fn type_text(text: &str) -> Value {
    if text.is_empty() {
        return json!({"error": "Text is required."});
    }
    let v = ps_file(TYPE_PS, &json!({"text": text}), 20.0);
    if v.get("status").is_none() {
        return json!({"error": py_or_empty(v.get("error"))});
    }
    json!({
        "status": "typed",
        "chars": text.chars().count(),
        "clipboard_restored": truthy(v.get("clipboard_restored")),
    })
}

/// desktop._VK_MAP.
fn vk_code(name: &str) -> Option<i64> {
    Some(match name {
        "ctrl" | "control" => 0x11,
        "alt" => 0x12,
        "shift" => 0x10,
        "win" | "meta" => 0x5B,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "backspace" => 0x08,
        "delete" | "del" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "f1" => 0x70,
        "f2" => 0x71,
        "f3" => 0x72,
        "f4" => 0x73,
        "f5" => 0x74,
        "f6" => 0x75,
        "f7" => 0x76,
        "f8" => 0x77,
        "f9" => 0x78,
        "f10" => 0x79,
        "f11" => 0x7A,
        "f12" => 0x7B,
        "0" => 0x30,
        "1" => 0x31,
        "2" => 0x32,
        "3" => 0x33,
        "4" => 0x34,
        "5" => 0x35,
        "6" => 0x36,
        "7" => 0x37,
        "8" => 0x38,
        "9" => 0x39,
        _ => {
            let chars: Vec<char> = name.chars().collect();
            if chars.len() == 1 && chars[0].is_ascii_alphabetic() {
                chars[0].to_ascii_uppercase() as i64
            } else {
                return None;
            }
        }
    })
}

/// desktop.parse_hotkey: "ctrl+shift+esc" -> VK codes; unknown names raise.
fn parse_hotkey(keys: &str) -> Result<Vec<i64>, String> {
    let parts: Vec<String> = keys
        .split('+')
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("Hotkey string is empty.".to_string());
    }
    let mut codes = Vec::with_capacity(parts.len());
    for p in &parts {
        match vk_code(p) {
            Some(vk) => codes.push(vk),
            None => return Err(format!("Unknown key name: '{}'", p)),
        }
    }
    Ok(codes)
}

fn hotkey_action(args: &Value) -> Value {
    let keys = first_truthy_str(args, &["keys", "target"]);
    hotkey_send(&keys)
}

fn hotkey_send(keys: &str) -> Value {
    let codes = match parse_hotkey(keys) {
        Ok(c) => c,
        Err(e) => return json!({"error": e}),
    };
    let payload = json!({"mode": "hotkey", "vk_codes": codes, "repeat": 1});
    let v = ps_file(KEY_PS, &payload, 15.0);
    if v.get("status").is_none() {
        return json!({"error": py_or_empty(v.get("error"))});
    }
    json!({"status": "sent", "keys": keys, "vk_codes": codes})
}

const WIN_MEDIA_KEYS: &[(&str, i64)] = &[
    ("play_pause", 0xB3),
    ("next", 0xB0),
    ("previous", 0xB1),
    ("stop", 0xB2),
    ("volume_up", 0xAF),
    ("volume_down", 0xAE),
    ("mute", 0xAD),
];

const WIN_MEDIA_KEYS_SORTED: &str = "mute, next, play_pause, previous, stop, volume_down, volume_up";

fn media_alias(raw: &str) -> Option<&'static str> {
    Some(match raw {
        "play" | "pause" | "toggle" => "play_pause",
        "prev" => "previous",
        "vol_up" => "volume_up",
        "vol_down" => "volume_down",
        _ => return None,
    })
}

fn media_action(args: &Value) -> Value {
    let raw = first_truthy_str(args, &["media_action", "command", "target"])
        .trim()
        .to_lowercase();
    let action = media_alias(&raw).unwrap_or(raw.as_str()).to_string();
    let vk = match WIN_MEDIA_KEYS.iter().find(|(k, _)| *k == action) {
        Some((_, v)) => *v,
        None => {
            return json!({
                "error": format!("Unknown action. Choose one of: {}.", WIN_MEDIA_KEYS_SORTED),
                "code": "invalid_arg",
            })
        }
    };
    let mut steps: i64 = match args.get("steps") {
        Some(v) if truthy(Some(v)) => match py_int(v) {
            Some(i) => i,
            None => {
                return json!({
                    "error": "steps must be a whole number of key presses, for example 3.",
                    "code": "invalid_arg",
                })
            }
        },
        _ => 1,
    };
    steps = steps.clamp(1, 10);
    if action != "volume_up" && action != "volume_down" {
        steps = 1;
    }
    let payload = json!({"mode": "media", "vk_codes": [vk], "repeat": steps});
    let v = ps_file(KEY_PS, &payload, 15.0);
    if v.get("status").is_none() {
        return json!({"error": format!("Could not control media: {}", py_or_empty(v.get("error")))});
    }
    json!({"status": "ok", "action": action, "steps": steps})
}

// ---------------------------------------------------------------------------
// apps (Start Menu .lnk scan + PATH builtins; app_discovery.AppCatalog.search)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct AppEntry {
    id: String,
    name: String,
    launch_kind: String,
    target: String,
    source: String,
    aliases: Vec<String>,
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// app_discovery._norm.
fn norm_text(s: &str) -> String {
    collapse_ws(s).to_lowercase()
}

/// app_discovery._slug.
fn slug(text: &str) -> String {
    let norm = norm_text(text);
    let mut out = String::new();
    let mut last_us = false;
    for c in norm.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed
    }
}

/// app_discovery._build_aliases.
fn build_aliases(name: &str) -> Vec<String> {
    let norm_name = norm_text(name);
    let mut candidates: Vec<String> = vec![
        name.to_string(),
        slug(name),
        norm_name.replace(' ', ""),
    ];
    if !norm_name.is_empty() {
        let parts: Vec<&str> = norm_name
            .split(|c| c == ' ' || c == '-' || c == '_')
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() > 1 {
            candidates.push(parts[0].to_string());
            candidates.push(parts.concat());
            for prefix in ["adobe ", "microsoft ", "mozilla ", "google "] {
                if let Some(rest) = norm_name.strip_prefix(prefix) {
                    candidates.push(rest.trim().to_string());
                }
            }
        }
    }
    let mut seen: Vec<String> = Vec::new();
    for item in candidates {
        let n = norm_text(&item);
        if !n.is_empty() && !seen.contains(&n) {
            seen.push(n);
        }
    }
    seen
}

const BLOCKED_APP_TOKENS: &[&str] = &[
    "powershell",
    "pwsh",
    "cmd",
    "command prompt",
    "windows powershell",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "regedit",
    "msiexec",
    "certutil",
    "bitsadmin",
    "schtasks",
    "taskkill",
    "diskpart",
    "format",
    "bcdedit",
    "netsh",
    "sc",
    "wmic",
    "bash",
    "sh",
    "wsl",
    "python",
    "pythonw",
    "node",
    "perl",
    "ruby",
    "control panel",
    "registry editor",
];

const BLOCKED_SUBSTRINGS: &[&str] = &["powershell", "command prompt", "registry editor"];

const STRICT_BLOCK_TOKENS: &[&str] = &[
    "powershell",
    "pwsh",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "regedit",
    "msiexec",
    "certutil",
    "bitsadmin",
    "schtasks",
    "taskkill",
    "diskpart",
    "bcdedit",
    "netsh",
    "wmic",
    "bash",
    "wsl",
    "python",
    "pythonw",
];

/// app_discovery.is_blocked_app.
fn is_blocked_app(text: &str) -> bool {
    is_blocked_app_target(text, "")
}

fn is_blocked_app_target(text: &str, target: &str) -> bool {
    for raw in [text, target] {
        let norm = norm_text(raw);
        if norm.is_empty() {
            continue;
        }
        if BLOCKED_SUBSTRINGS.iter().any(|s| norm.contains(s)) {
            return true;
        }
        if BLOCKED_APP_TOKENS.contains(&norm.as_str()) {
            return true;
        }
        let trimmed = norm.trim_matches(|c| c == '"' || c == '\'');
        let stem = Path::new(trimmed)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(trimmed)
            .to_string();
        if BLOCKED_APP_TOKENS.contains(&stem.as_str()) {
            return true;
        }
        let tokens: Vec<&str> = norm
            .split(|c| matches!(c, ' ' | '\\' | '/' | ':' | '.' | '_' | '-'))
            .filter(|t| t.len() >= 3)
            .collect();
        if tokens.iter().any(|t| BLOCKED_APP_TOKENS.contains(t))
            && tokens.iter().any(|t| STRICT_BLOCK_TOKENS.contains(t))
        {
            return true;
        }
    }
    false
}

const SKIP_NAME_TOKENS: &[&str] = &[
    "uninstall",
    "readme",
    "help",
    "manual",
    "website",
    "license",
    "release notes",
    "changelog",
    "check for updates",
    "documentation",
    "faqs",
];

/// app_discovery._should_skip_shortcut.
fn should_skip_shortcut(stem: &str) -> bool {
    let low = norm_text(stem);
    if low.is_empty() {
        return true;
    }
    if SKIP_NAME_TOKENS.iter().any(|t| low.contains(t)) {
        return true;
    }
    if low
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w == "update")
    {
        return true;
    }
    is_blocked_app(stem)
}

/// app_discovery.default_start_menu_roots.
fn default_start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for env_key in ["ProgramData", "APPDATA"] {
        if let Some(base) = std::env::var_os(env_key) {
            let mut cand = PathBuf::from(base);
            if cand.as_os_str().is_empty() {
                continue;
            }
            for part in ["Microsoft", "Windows", "Start Menu", "Programs"] {
                cand.push(part);
            }
            if cand.is_dir() {
                roots.push(cand);
            }
        }
    }
    roots
}

/// app_discovery.scan_start_menu.
fn scan_start_menu(roots: &[PathBuf]) -> Vec<AppEntry> {
    let mut entries = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let rd = match std::fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(_) => continue,
            };
            for ent in rd.flatten() {
                let path = ent.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let fname = ent.file_name().to_string_lossy().to_string();
                if !fname.to_lowercase().ends_with(".lnk") {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if should_skip_shortcut(&stem) {
                    continue;
                }
                entries.push(AppEntry {
                    id: slug(&stem),
                    name: stem.clone(),
                    launch_kind: "lnk".to_string(),
                    target: path.to_string_lossy().to_string(),
                    source: "start_menu".to_string(),
                    aliases: build_aliases(&stem),
                });
            }
        }
    }
    entries
}

const BUILTIN_PATH_APPS: &[(&str, &str, &[&str])] = &[
    ("notepad", "Notepad", &["notepad"]),
    ("calc", "Calculator", &["calc", "calculator"]),
    ("mspaint", "Paint", &["paint", "mspaint"]),
    ("explorer", "File Explorer", &["explorer", "file explorer"]),
    ("wt", "Windows Terminal", &["wt", "terminal", "windows terminal"]),
    ("msedge", "Microsoft Edge", &["edge", "msedge", "microsoft edge"]),
    ("chrome", "Google Chrome", &["chrome", "google chrome"]),
    ("brave", "Brave", &["brave", "brave browser"]),
    ("code", "Visual Studio Code", &["code", "vscode", "visual studio code"]),
];

fn which_exe(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names = [exe.to_string(), format!("{}.exe", exe)];
    for dir in std::env::split_paths(&path) {
        for n in &names {
            let cand = dir.join(n);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// app_discovery.scan_path_builtins.
fn scan_path_builtins() -> Vec<AppEntry> {
    let mut entries = Vec::new();
    for (exe_name, display, extra) in BUILTIN_PATH_APPS {
        let found = match which_exe(exe_name) {
            Some(p) => p,
            None => continue,
        };
        let found_s = found.to_string_lossy().to_string();
        if is_blocked_app_target(display, &found_s) {
            continue;
        }
        let mut aliases = build_aliases(display);
        for a in std::iter::once(*exe_name).chain(extra.iter().copied()) {
            let n = norm_text(a);
            if !n.is_empty() && !aliases.contains(&n) {
                aliases.push(n);
            }
        }
        entries.push(AppEntry {
            id: slug(display),
            name: display.to_string(),
            launch_kind: "exe".to_string(),
            target: found_s,
            source: "builtin".to_string(),
            aliases,
        });
    }
    entries
}

fn collect_app_entries() -> Vec<AppEntry> {
    let mut entries = scan_start_menu(&default_start_menu_roots());
    for e in scan_path_builtins() {
        if !entries
            .iter()
            .any(|x| x.id == e.id || norm_text(&x.name) == norm_text(&e.name))
        {
            entries.push(e);
        }
    }
    entries
}

/// AppCatalog.search without the difflib fuzzy pass (substring over name + aliases).
fn search_apps(entries: &[AppEntry], query: &str, limit: i64) -> Vec<Value> {
    let q = norm_text(query);
    let lim = if limit == 0 { 40 } else { limit };
    let cap = lim.clamp(1, 200) as usize;
    let chosen: Vec<&AppEntry> = if q.is_empty() {
        entries.iter().take(cap).collect()
    } else {
        entries
            .iter()
            .filter(|e| {
                norm_text(&e.name).contains(&q) || e.aliases.iter().any(|a| a.contains(&q))
            })
            .take(cap)
            .collect()
    };
    chosen
        .iter()
        .map(|e| json!({"id": e.id, "name": e.name, "source": e.source}))
        .collect()
}

fn apps_action(args: &Value) -> Value {
    let query = first_truthy_str(args, &["target", "name"]).trim().to_string();
    let limit = match args.get("amount") {
        Some(v) if truthy(Some(v)) => py_int(v).unwrap_or(40),
        _ => 40,
    };
    let entries = collect_app_entries();
    let rows = search_apps(&entries, &query, limit);
    json!({"status": "ok", "count": rows.len(), "apps": rows})
}

// ---------------------------------------------------------------------------
// open (desktop_launcher.desktop_open)
// ---------------------------------------------------------------------------

const APP_CATALOG: &[(&str, &str)] = &[
    ("spotify", "spotify:"),
    ("chrome", "chrome"),
    ("edge", "msedge"),
    ("firefox", "firefox"),
    ("vscode", "code"),
    ("obsidian", "obsidian://"),
    ("notepad", "notepad"),
    ("calculator", "calc"),
    ("explorer", "explorer"),
    ("terminal", "wt"),
    ("discord", "discord:"),
    ("line", "line:"),
    ("notion", "notion:"),
];

const APP_CATALOG_IDS: &str = "calculator, chrome, discord, edge, explorer, firefox, line, notepad, notion, obsidian, spotify, terminal, vscode";

/// desktop_launcher._APP_ALIASES.
fn app_alias(key: &str) -> Option<&'static str> {
    Some(match key {
        "สปอติฟาย" | "เพลง" => "spotify",
        "โครม" | "กูเกิลโครม" | "google chrome" => "chrome",
        "เอดจ์" | "msedge" => "edge",
        "ไฟร์ฟอกซ์" => "firefox",
        "วีเอสโค้ด" | "vs code" | "code" => "vscode",
        "ออบซิเดียน" => "obsidian",
        "โน้ตแพด" | "โน๊ตแพด" => "notepad",
        "เครื่องคิดเลข" | "calc" => "calculator",
        "ไฟล์" | "โฟลเดอร์" | "finder" => "explorer",
        "เทอร์มินัล" | "wt" => "terminal",
        "ดิสคอร์ด" => "discord",
        "ไลน์" => "line",
        "โนชั่น" => "notion",
        _ => return None,
    })
}

/// Resolve an app name to (id, launch target): static allowlist + aliases, then the
/// discovered Start Menu / PATH entries.
fn resolve_app_launch(raw: &str) -> Option<(String, String)> {
    if is_blocked_app(raw) {
        return None;
    }
    let key = collapse_ws(raw).to_lowercase();
    if let Some((id, cmd)) = APP_CATALOG.iter().find(|(id, _)| *id == key) {
        return Some((id.to_string(), cmd.to_string()));
    }
    if let Some(id) = app_alias(&key) {
        if let Some((_, cmd)) = APP_CATALOG.iter().find(|(cid, _)| *cid == id) {
            return Some((id.to_string(), cmd.to_string()));
        }
    }
    let entries = collect_app_entries();
    let q = norm_text(&key);
    entries
        .iter()
        .find(|e| norm_text(&e.name) == q || e.aliases.iter().any(|a| *a == q))
        .map(|e| (e.id.clone(), e.target.clone()))
}

fn validate_http_url(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let lower = s.to_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        &s[s.len() - r.len()..]
    } else if let Some(r) = lower.strip_prefix("http://") {
        &s[s.len() - r.len()..]
    } else {
        return Err("Only http:// and https:// web URLs are allowed (unsupported scheme).".to_string());
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.chars().any(|c| c.is_whitespace()) {
        return Err("Only http:// and https:// web URLs are allowed (invalid url).".to_string());
    }
    Ok(s.to_string())
}

/// urllib.parse.quote_plus (UTF-8 percent-encoding, space -> '+').
fn quote_plus(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

/// urllib.parse.quote with the default safe='/'.
fn quote_path(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(*b as char)
            }
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

fn launch_detached(target: &str) -> Result<(), String> {
    let v = ps_file_try(LAUNCH_PS, &json!({"target": target}), 20.0)?;
    if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
        return Err(err.to_string());
    }
    Ok(())
}

fn open_action(args: &Value) -> Value {
    let target = first_truthy_str(args, &["target", "url", "query", "app"])
        .trim()
        .to_string();
    let mut kind = {
        let s = first_truthy_str(args, &["kind"]);
        if s.trim().is_empty() {
            "auto".to_string()
        } else {
            s.trim().to_lowercase()
        }
    };
    let mut site = {
        let s = first_truthy_str(args, &["site"]);
        if s.trim().is_empty() {
            "youtube".to_string()
        } else {
            s.trim().to_lowercase()
        }
    };
    if target.is_empty() {
        return json!({"error": "target is required (app name, song, URL, or search query)."});
    }
    if kind == "auto" {
        if resolve_app_launch(&target).is_some() {
            kind = "app".to_string();
        } else if target.starts_with("http://")
            || target.starts_with("https://")
            || (target.contains('.')
                && !target.contains("://")
                && !target.chars().any(|c| c.is_whitespace()))
        {
            kind = "url".to_string();
        } else {
            kind = "search".to_string();
            if args.get("site").is_none() {
                site = "google".to_string();
            }
        }
    }
    match kind.as_str() {
        "app" => match resolve_app_launch(&target) {
            None => {
                if is_blocked_app(&target) {
                    json!({"error": format!(
                        "App '{}' is not in the safe desktop app list. Available: {}.",
                        target, APP_CATALOG_IDS
                    )})
                } else {
                    json!({"error": format!(
                        "App '{}' was not found on this machine. Use act(action='apps') to list installed apps.",
                        target
                    )})
                }
            }
            Some((app_id, cmd)) => match launch_detached(&cmd) {
                Ok(()) => json!({"status": "opened", "kind": "app", "app": app_id, "target": cmd}),
                Err(e) => json!({"error": format!("Could not open {}: {}", app_id, e)}),
            },
        },
        "music" => {
            if site == "spotify" {
                let url = format!("https://open.spotify.com/search/{}", quote_path(&target));
                match launch_detached(&url) {
                    Ok(()) => json!({"status": "opened", "kind": "music", "site": site, "query": target, "url": url}),
                    Err(e) => json!({"error": format!("Could not open music player: {}", e)}),
                }
            } else {
                // YouTube InnerTube hit resolution is not ported: fall back to the results page.
                let url = format!(
                    "https://www.youtube.com/results?search_query={}",
                    quote_plus(&target)
                );
                match launch_detached(&url) {
                    Ok(()) => json!({"status": "search", "kind": "music", "site": site, "query": target, "url": url}),
                    Err(e) => json!({"error": format!("Could not open music player: {}", e)}),
                }
            }
        }
        "url" => match validate_http_url(&target) {
            Err(e) => json!({"error": e}),
            Ok(url) => match launch_detached(&url) {
                Ok(()) => json!({"status": "opened", "kind": "url", "url": url}),
                Err(e) => json!({"error": format!("Could not open browser: {}", e)}),
            },
        },
        "search" => {
            let template = match site.as_str() {
                "youtube" => "https://www.youtube.com/results?search_query={q}",
                "spotify" => "https://open.spotify.com/search/{q}",
                _ => "https://www.google.com/search?q={q}",
            };
            let url = template.replace("{q}", &quote_plus(&target));
            match launch_detached(&url) {
                Ok(()) => json!({"status": "opened", "kind": "search", "site": site, "url": url}),
                Err(e) => json!({"error": format!("Could not open browser: {}", e)}),
            }
        }
        _ => json!({"error": "kind must be auto, app, music, url, or search."}),
    }
}

// ---------------------------------------------------------------------------
// system (win_system.os_control)
// ---------------------------------------------------------------------------

const SYSTEM_OPS: &[&str] = &[
    "volume",
    "mute",
    "unmute",
    "toggle_mute",
    "brightness",
    "dark_mode",
    "dnd",
    "lock",
    "sleep",
    "kill",
    "copy",
    "clip_history",
    "battery",
    "reveal",
    "paste",
    "notify",
    "listen_audio",
    "network",
    "screenshot_save",
    "empty_trash",
    "transform_selection",
    "capture",
    "brief",
    "region_ocr",
];

const SYSTEM_OPS_SORTED: &str = "battery, brief, brightness, capture, clip_history, copy, dark_mode, dnd, empty_trash, kill, listen_audio, lock, mute, network, notify, paste, region_ocr, reveal, screenshot_save, sleep, toggle_mute, transform_selection, unmute, volume";

const PROTECTED_PROCESSES: &[&str] = &[
    "system",
    "idle",
    "registry",
    "smss",
    "csrss",
    "wininit",
    "services",
    "lsass",
    "lsaiso",
    "svchost",
    "winlogon",
    "dwm",
    "explorer",
    "fontdrvhost",
    "memory compression",
    "ntoskrnl",
    "audiodg",
    "sihost",
    "taskhostw",
    "ctfmon",
    "securityhealthservice",
    "msmpeng",
];

fn system_op_alias(raw: &str) -> Option<&'static str> {
    Some(match raw {
        "vol" | "sound" => "volume",
        "bright" => "brightness",
        "dark" => "dark_mode",
        "do_not_disturb" => "dnd",
        "silence" => "mute",
        "open_folder" | "show_in_explorer" => "reveal",
        "power" => "battery",
        "toast" => "notify",
        "system_audio" | "loopback" => "listen_audio",
        _ => return None,
    })
}

/// win_system._parse_bool_arg: "" / None -> toggle; on/off/toggle; anything else -> invalid.
fn parse_bool_arg(val: &str) -> &'static str {
    let s = val.trim().to_lowercase();
    if s.is_empty() || s == "none" {
        return "toggle";
    }
    match s.as_str() {
        "on" | "true" | "1" | "yes" | "dark" | "enable" | "enabled" => "on",
        "off" | "false" | "0" | "no" | "light" | "disable" | "disabled" => "off",
        "toggle" => "toggle",
        _ => "invalid",
    }
}

/// Python `_registry_toggle` desired value: `str(value or target or "toggle")`.
fn desired_bool_arg(value: &Value, target: &str) -> &'static str {
    let raw = if truthy(Some(value)) {
        py_or_empty(Some(value))
    } else if !target.is_empty() {
        target.to_string()
    } else {
        "toggle".to_string()
    };
    parse_bool_arg(&raw)
}

fn registry_toggle_result(op: &str, subkey: &str, names: &[&str], value: &Value, target: &str) -> Value {
    let want = desired_bool_arg(value, target);
    if want == "invalid" {
        return json!({"error": format!("{} failed: Value must be on, off, or toggle.", op)});
    }
    let payload = json!({"subkey": subkey, "names": names, "want": want, "active_is_zero": true});
    let v = ps_file(REGISTRY_TOGGLE_PS, &payload, 15.0);
    if v.get("ok") == Some(&json!(true)) {
        let next_on = truthy(v.get("next_on"));
        let mut out = json!({"status": "ok", "op": op});
        if op == "dark_mode" {
            out["dark_mode"] = json!(next_on);
        } else {
            out["dnd"] = json!(next_on);
        }
        return out;
    }
    let detail = if v.get("message").is_some() {
        py_or_empty(v.get("message"))
    } else {
        py_or_empty(v.get("error"))
    };
    json!({"error": format!("{} failed: {}", op, detail)})
}

fn valid_audio_app_name(app: &str) -> bool {
    !app.is_empty()
        && app
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
}

fn audio_result(op: &str, value: &Value, target: &str) -> Value {
    let mute_mode: i64 = match op {
        "mute" => 1,
        "unmute" => 0,
        "toggle_mute" => 2,
        _ => -1,
    };
    let mut pct: i64 = -1;
    if op == "volume" && !value.is_null() && !py_str(value).trim().is_empty() {
        match clamp_pct(value) {
            Some(p) => pct = p,
            None => return json!({"error": "volume requires a percentage 0-100."}),
        }
    }
    let app = target.trim().to_string();
    if !app.is_empty() && !valid_audio_app_name(&app) {
        return json!({"error": "Invalid app name for audio control."});
    }
    let payload = json!({"app": app, "pct": pct, "mute_mode": mute_mode});
    let v = ps_file(AUDIO_PS, &payload, 25.0);
    if v.get("out").is_none() {
        return json!({"error": format!("Audio control failed: {}", py_or_empty(v.get("error")))});
    }
    let out = py_or_empty(v.get("out"));
    let lines: Vec<&str> = out
        .split(|c| c == '\n' || c == '\r')
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    let last = match lines.last() {
        Some(l) => *l,
        None => return json!({"error": "Unexpected empty audio output."}),
    };
    let parts: Vec<&str> = last.split('|').collect();
    if !app.is_empty() {
        if parts.len() < 3 {
            return json!({"error": format!("Unexpected audio output: {}", out)});
        }
        let (matched, level) = match (parts[0].trim().parse::<i64>(), parts[1].trim().parse::<i64>()) {
            (Ok(m), Ok(l)) => (m, l),
            _ => return json!({"error": format!("Unexpected audio output: {}", out)}),
        };
        let muted = parts[2].trim() == "1";
        if matched == 0 {
            return json!({"error": format!("No active audio session matched '{}'.", app)});
        }
        return json!({
            "status": "ok",
            "op": op,
            "target": app,
            "sessions": matched,
            "volume": level,
            "muted": muted,
        });
    }
    if parts.len() < 2 {
        return json!({"error": format!("Unexpected audio output: {}", out)});
    }
    let level = match parts[0].trim().parse::<i64>() {
        Ok(l) => l,
        Err(_) => return json!({"error": format!("Unexpected audio output: {}", out)}),
    };
    json!({"status": "ok", "op": op, "volume": level, "muted": parts[1].trim() == "1"})
}

fn brightness_result(value: &Value) -> Value {
    let has_value = !value.is_null() && !py_str(value).trim().is_empty();
    if !has_value {
        let v = match ps_file_try(BRIGHTNESS_PS, &json!({"pct": -1}), 20.0) {
            Ok(v) => v,
            Err(e) => {
                return json!({"error": format!("Brightness read unavailable (external monitors may not support WMI): {}", e)})
            }
        };
        if v.get("brightness").is_none() {
            return json!({"error": format!(
                "Brightness read unavailable (external monitors may not support WMI): {}",
                py_or_empty(v.get("error"))
            )});
        }
        let b = v.get("brightness").and_then(|x| x.as_i64()).unwrap_or(0);
        return json!({"status": "ok", "op": "brightness", "brightness": b});
    }
    let pct = match clamp_pct(value) {
        Some(p) => p,
        None => return json!({"error": "brightness requires a percentage 0-100."}),
    };
    let v = match ps_file_try(BRIGHTNESS_PS, &json!({"pct": pct}), 20.0) {
        Ok(v) => v,
        Err(e) => {
            return json!({"error": format!("Brightness control unavailable (external monitors may not support DDC/WMI): {}", e)})
        }
    };
    if v.get("brightness").is_none() {
        return json!({"error": format!(
            "Brightness control unavailable (external monitors may not support DDC/WMI): {}",
            py_or_empty(v.get("error"))
        )});
    }
    json!({"status": "ok", "op": "brightness", "brightness": pct})
}

fn battery_result() -> Value {
    let v = ps_file(BATTERY_PS, &json!({}), 15.0);
    if v.get("pct").is_none() {
        return json!({"error": py_or_empty(v.get("error"))});
    }
    let ac = v.get("ac").and_then(|x| x.as_i64()).unwrap_or(0);
    let flag = v.get("flag").and_then(|x| x.as_i64()).unwrap_or(0);
    let pct_raw = v.get("pct").and_then(|x| x.as_i64()).unwrap_or(255);
    let percent = if pct_raw == 255 { Value::Null } else { json!(pct_raw) };
    json!({
        "status": "ok",
        "op": "battery",
        "percent": percent,
        "plugged_in": (ac & 0xFF) == 1,
        "charging": (flag & 0xFF & 8) != 0,
        "no_battery": (flag & 0xFF & 128) != 0,
    })
}

fn valid_process_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
}

fn kill_result(value: &Value, target: &str) -> Value {
    let raw_t = {
        let t = target.trim();
        if !t.is_empty() {
            t.to_string()
        } else {
            py_truthy_str(Some(value)).trim().to_string()
        }
    };
    if raw_t.is_empty() {
        return json!({"error": "kill requires target process name or PID."});
    }
    let stem = strip_exe(&raw_t);
    let my_pid = std::process::id().to_string();
    if PROTECTED_PROCESSES.contains(&stem.as_str()) || raw_t == my_pid {
        return json!({"error": format!("Refused: '{}' is a protected system or host process.", raw_t)});
    }
    if !valid_process_name(&raw_t) {
        return json!({"error": "Invalid process name or PID."});
    }
    let is_pid = raw_t.chars().all(|c| c.is_ascii_digit());
    let mut cmd = Command::new("taskkill");
    if is_pid {
        cmd.args(["/F", "/PID", &raw_t]);
    } else {
        let im = if raw_t.to_lowercase().ends_with(".exe") {
            raw_t.clone()
        } else {
            format!("{}.exe", raw_t)
        };
        cmd.args(["/F", "/IM", &im]);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    match cmd.output() {
        Err(e) => json!({"error": format!("taskkill failed: {}", e)}),
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if !o.status.success() {
                let detail = if !stderr.is_empty() {
                    stderr
                } else if !stdout.is_empty() {
                    stdout
                } else {
                    format!("taskkill failed ({})", o.status.code().unwrap_or(-1))
                };
                return json!({"error": detail});
            }
            let detail = if stdout.is_empty() {
                "terminated".to_string()
            } else {
                stdout
            };
            json!({"status": "ok", "op": "kill", "target": raw_t, "detail": detail})
        }
    }
}

fn expand_tilde(raw: &str) -> String {
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        if !home.is_empty() {
            return format!("{}{}", home, &raw[1..]);
        }
    }
    raw.to_string()
}

fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", rest));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    p.to_path_buf()
}

fn reveal_result(value: &Value, target: &str) -> Value {
    let raw_path = {
        let t = target.trim();
        if !t.is_empty() {
            t.to_string()
        } else {
            py_truthy_str(Some(value)).trim().to_string()
        }
    };
    if raw_path.is_empty() {
        return json!({"error": "reveal requires a file or folder path in target or value."});
    }
    let expanded = expand_tilde(&raw_path);
    let p = PathBuf::from(&expanded);
    if !p.exists() {
        return json!({"error": format!("Path not found: {}", expanded)});
    }
    let resolved = std::fs::canonicalize(&p)
        .map(|c| strip_verbatim(&c))
        .unwrap_or_else(|_| p.clone());
    let mut cmd = Command::new("explorer.exe");
    if p.is_file() {
        cmd.arg(format!("/select,{}", resolved.display()));
    } else {
        cmd.arg(resolved.display().to_string());
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match cmd.spawn() {
        Ok(_) => json!({"status": "ok", "op": "reveal", "path": resolved.display().to_string()}),
        Err(e) => json!({"error": format!("Could not open Explorer: {}", e)}),
    }
}

fn copy_result(value: &Value, target: &str) -> Value {
    let payload = if !value.is_null() {
        py_str(value)
    } else {
        target.to_string()
    };
    if payload.is_empty() {
        return json!({"error": "copy needs text in value or target."});
    }
    let v = ps_file(COPY_PS, &json!({"text": payload}), 15.0);
    let ok = truthy(v.get("ok"));
    if !ok {
        return json!({"error": "Could not set Windows clipboard."});
    }
    let saved = super::screen::record_clipboard_at(
        &super::screen::default_clip_history_path(),
        &payload,
    );
    json!({"status": "ok", "op": "copy", "chars": payload.chars().count(), "history_saved": saved})
}

fn paste_result(value: &Value, target: &str) -> Value {
    let payload = if !value.is_null() {
        py_str(value)
    } else {
        target.to_string()
    };
    if payload.is_empty() {
        return json!({"error": "paste needs text in value or target."});
    }
    if is_secret_clip(&payload) {
        return json!({"error": "Refused: paste text matched secret pattern."});
    }
    let typed = type_text(&payload);
    if typed.get("error").is_some() {
        return typed;
    }
    json!({
        "status": "ok",
        "op": "paste",
        "chars": payload.chars().count(),
        "clipboard_restored": truthy(typed.get("clipboard_restored")),
    })
}

fn clean_ctrl(s: &str) -> String {
    let mut out = String::new();
    let mut last_space = false;
    for c in s.chars() {
        if matches!(c, '\r' | '\n' | '\t' | '\0') {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(c);
            last_space = c == ' ';
        }
    }
    out.trim().to_string()
}

fn notify_result(value: &Value, target: &str) -> Value {
    let title_src = if target.trim().is_empty() {
        "HarkOS".to_string()
    } else {
        target.to_string()
    };
    let title = cap_chars(&clean_ctrl(&title_src), 80);
    let msg_src = if value.is_null() {
        String::new()
    } else {
        py_str(value)
    };
    let msg = cap_chars(&clean_ctrl(&msg_src), 240);
    if msg.is_empty() {
        return json!({"error": "notify requires message text in value."});
    }
    let v = ps_file(NOTIFY_PS, &json!({"title": title, "message": msg}), 15.0);
    if v.get("ok").is_none() {
        return json!({"error": format!("Could not show notification: {}", py_or_empty(v.get("error")))});
    }
    json!({"status": "ok", "op": "notify", "title": title, "message": msg})
}

fn lock_sleep_result(op: &str) -> Value {
    let v = ps_file(LOCK_SLEEP_PS, &json!({"op": op}), 15.0);
    if v.get("ok").is_none() {
        return json!({"error": format!("{} failed: {}", op, py_or_empty(v.get("error")))});
    }
    json!({"status": "ok", "op": op})
}

const EMPTY_TRASH_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkOSRecycle {
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
  public static extern int SHEmptyRecycleBinW(IntPtr hwnd, string root, uint flags);
  public static int Empty() { return SHEmptyRecycleBinW(IntPtr.Zero, null, 7u); }
}
"@
$rc = [HarkOSRecycle]::Empty()
@{ rc = [int]$rc } | ConvertTo-Json -Compress
"#;

fn parse_netsh_wlan(out: &str) -> (String, String) {
    let mut ssid = String::new();
    let mut signal = String::new();
    for line in out.lines() {
        let t = line.trim_start();
        for (key, slot) in [("SSID", &mut ssid), ("Signal", &mut signal)] {
            if slot.is_empty() && t.starts_with(key) {
                let rest = &t[key.len()..];
                let rest = rest.trim_start();
                if let Some(after) = rest.strip_prefix(':') {
                    *slot = after.trim().to_string();
                }
            }
        }
        if !ssid.is_empty() && !signal.is_empty() {
            break;
        }
    }
    (ssid, signal)
}

fn network_result() -> Value {
    let mut local_ip = String::new();
    let mut online = false;
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                local_ip = addr.ip().to_string();
                online = !local_ip.is_empty();
            }
        }
    }
    let mut ssid = String::new();
    let mut signal = String::new();
    let mut cmd = Command::new("netsh");
    cmd.args(["wlan", "show", "interfaces"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if let Ok(out) = cmd.output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let (s, g) = parse_netsh_wlan(&text);
            ssid = s;
            signal = g;
        }
    }
    json!({
        "status": "ok",
        "op": "network",
        "online": online,
        "local_ip": local_ip,
        "ssid": ssid,
        "signal": signal,
    })
}

fn empty_trash_result() -> Value {
    let v = ps_file(EMPTY_TRASH_PS, &json!({}), 20.0);
    let Some(rc) = v.get("rc").and_then(py_int) else {
        return json!({"error": format!("SHEmptyRecycleBinW failed ({})", py_or_empty(v.get("error")))});
    };
    if rc == 0 || rc == -2_147_418_113 || (rc as u32) == 0x8000_FFFF {
        return json!({"status": "ok", "op": "empty_trash", "already_empty": rc != 0});
    }
    json!({"error": format!("SHEmptyRecycleBinW failed ({rc})")})
}

fn captures_path() -> PathBuf {
    super::vision_grounding::user_root().join("captures.md")
}

fn passive_context() -> (String, String) {
    match active_window_value() {
        Ok(v) => (
            py_or_empty(v.get("process")),
            py_or_empty(v.get("title")),
        ),
        Err(_) => (String::new(), String::new()),
    }
}

/// `_quick_capture(note, capture_file=...)` with injectable path/context/time.
fn quick_capture_at(note: &str, path: &Path, ctx: (&str, &str), stamp: &str) -> Value {
    let clean = note.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() || clean.eq_ignore_ascii_case("list") {
        if !path.is_file() {
            return json!({
                "status": "ok",
                "op": "capture",
                "mode": "list",
                "count": 0,
                "items": [],
                "path": path.display().to_string(),
            });
        }
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let lines: Vec<String> = text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        let start = lines.len().saturating_sub(10);
        let recent: Vec<Value> = lines[start..].iter().cloned().map(Value::String).collect();
        let count = recent.len();
        return json!({
            "status": "ok",
            "op": "capture",
            "mode": "list",
            "count": count,
            "items": recent,
            "path": path.display().to_string(),
        });
    }
    if is_secret_clip(&clean) {
        return json!({
            "refused": true,
            "layer": "secrets",
            "reason": "Capture looks like a secret/credential; refused to save.",
        });
    }
    let proc_raw = ctx.0;
    let proc_name = proc_raw.strip_suffix(".exe").unwrap_or(proc_raw).trim();
    let title = cap_chars(ctx.1.trim(), 60);
    let tag = if !proc_name.is_empty() && !title.is_empty() {
        format!("{proc_name}: {title}")
    } else if !proc_name.is_empty() {
        proc_name.to_string()
    } else if !title.is_empty() {
        title
    } else {
        "desktop".to_string()
    };
    let entry = format!("- **{stamp}** [{tag}] {clean}\n");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut fh| fh.write_all(entry.as_bytes()));
    if let Err(e) = written {
        return json!({"error": format!("Could not save capture: {e}")});
    }
    json!({
        "status": "ok",
        "op": "capture",
        "path": path.display().to_string(),
        "saved": clean,
        "context": tag,
    })
}

fn brief_at(path: &Path) -> Value {
    let dl = super::screen::recent_downloads(3, "", &super::screen::home_dir().join("Downloads"));
    let caps = quick_capture_at("list", path, ("", ""), "");
    let (proc_name, title) = passive_context();
    let active_window = if cfg!(windows) {
        json!({"process": proc_name, "title": title})
    } else {
        json!({"process": "", "title": ""})
    };
    let battery = if cfg!(windows) { battery_result() } else { json!({}) };
    let recent_downloads = dl.get("files").cloned().unwrap_or_else(|| json!([]));
    let caps_items = caps
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let start = caps_items.len().saturating_sub(5);
    let recent_captures: Vec<Value> = caps_items[start..].to_vec();
    json!({
        "status": "ok",
        "op": "brief",
        "time": super::screen::local_stamp(true),
        "active_window": active_window,
        "battery": battery,
        "network": network_result(),
        "recent_downloads": recent_downloads,
        "recent_captures": recent_captures,
    })
}

fn transform_prompt(instruction: &str) -> String {
    match instruction.to_lowercase().as_str() {
        "translate_en" => "Translate the text to natural, clear English. Return ONLY the translated text.".to_string(),
        "translate_th" => "แปลข้อความนี้เป็นภาษาไทยที่เป็นธรรมชาติและสละสลวย ส่งกลับเฉพาะข้อความที่แปลแล้วเท่านั้น".to_string(),
        "fix_grammar" => "Fix grammar, spelling, and clarity while preserving the original language and tone. Return ONLY the corrected text.".to_string(),
        "summarize" => "Summarize concisely in 1-3 short bullet points in the same language. Return ONLY the summary.".to_string(),
        "shorter" => "Make this shorter and punchier while preserving the core meaning and language. Return ONLY the rewritten text.".to_string(),
        "formal" => "Rewrite in a polished professional tone in the same language. Return ONLY the rewritten text.".to_string(),
        _ => format!("{instruction}. Return ONLY the transformed text."),
    }
}

fn infer_app_tone(active_app: &str) -> &'static str {
    let low = active_app.trim().to_lowercase();
    if low.is_empty() {
        return "";
    }
    let chat = ["line", "discord", "slack", "telegram", "messenger", "whatsapp"];
    if chat.iter().any(|k| low.contains(k)) {
        return "casual, concise, natural chat tone";
    }
    let mail = ["outlook", "thunderbird", "gmail", "mail", "winword", "word", "google docs"];
    if mail.iter().any(|k| low.contains(k)) {
        return "polite, clear, professional tone";
    }
    let code = [
        "code",
        "cursor",
        "windowsterminal",
        "powershell",
        "cmd",
        "pycharm",
        "rider",
        "terminal",
    ];
    if code.iter().any(|k| low.contains(k)) {
        return "technical precision; preserve code identifiers, flags, and English technical terms verbatim";
    }
    ""
}

fn clipboard_set_raw(text: &str) -> Result<(), String> {
    let v = ps_file(COPY_PS, &json!({"text": text}), 15.0);
    if truthy(v.get("ok")) {
        Ok(())
    } else {
        Err("Could not open Windows clipboard.".to_string())
    }
}

/// `_transform_selection` with injectable clipboard, hotkey, typing and LLM so
/// tests never touch the real clipboard, keyboard or network.
fn transform_selection_core<R, W, H, T, L>(
    instruction: &str,
    active_app: Option<&str>,
    mut read_clip: R,
    mut write_clip: W,
    mut hotkey: H,
    mut send_type: T,
    mut llm: L,
) -> Value
where
    R: FnMut() -> Result<String, String>,
    W: FnMut(&str) -> Result<(), String>,
    H: FnMut(&str) -> Value,
    T: FnMut(&str) -> Value,
    L: FnMut(&str) -> Value,
{
    let orig_clip = read_clip().unwrap_or_default();
    let result = (|| -> Value {
        let hk = hotkey("ctrl+c");
        if hk.get("error").is_some() {
            return hk;
        }
        std::thread::sleep(Duration::from_millis(90));
        let selected = match read_clip() {
            Ok(s) => s.trim().to_string(),
            Err(e) => {
                return json!({"error": format!("Could not read selected text from clipboard: {e}")})
            }
        };
        if selected.is_empty() {
            return json!({"error": "No text selected (clipboard unchanged). Highlight text first."});
        }
        if is_secret_clip(&selected) {
            return json!({
                "refused": true,
                "layer": "secrets",
                "reason": "Selected text looks like a secret/credential; refused to send to LLM.",
            });
        }
        let norm_inst = {
            let t = instruction.trim();
            if t.is_empty() { "fix_grammar".to_string() } else { t.to_string() }
        };
        let mut prompt = transform_prompt(&norm_inst);
        let app_ctx = match active_app {
            Some(a) => a.to_string(),
            None => {
                let (p, t) = passive_context();
                format!("{p} {t}").trim().to_string()
            }
        };
        let tone = infer_app_tone(&app_ctx);
        let lower = norm_inst.to_lowercase();
        if !tone.is_empty() && (lower == "fix_grammar" || lower == "shorter") {
            prompt = format!("{prompt} Context tone: {tone}.");
        }
        let input_text: String = selected.chars().take(4000).collect();
        let out = llm(&format!("{prompt}\n\n---\n{input_text}"));
        let out_text = py_or_empty(out.get("text")).trim().to_string();
        if out.get("error").is_some() || out_text.is_empty() {
            let err_msg = if let Some(e) = out.get("error") {
                let s = py_or_empty(Some(e));
                if s.is_empty() { "Transform returned empty text.".to_string() } else { s }
            } else {
                "Transform failed.".to_string()
            };
            return json!({"error": err_msg});
        }
        let tp = send_type(&out_text);
        if tp.get("error").is_some() {
            return tp;
        }
        let mut res = json!({
            "status": "ok",
            "op": "transform_selection",
            "instruction": norm_inst,
            "input_chars": selected.chars().count(),
            "output_chars": out_text.chars().count(),
            "preview": cap_chars(&out_text, 120),
        });
        if !tone.is_empty() {
            res["tone"] = json!(tone);
        }
        res
    })();
    if !orig_clip.is_empty() {
        let _ = write_clip(&orig_clip);
    }
    result
}

fn transform_selection_result(instruction: &str) -> Value {
    transform_selection_core(
        instruction,
        None,
        super::screen::clipboard_read_raw,
        clipboard_set_raw,
        |keys| hotkey_send(keys),
        |text| type_text(text),
        |prompt| {
            super::vision_grounding::generate_multimodal(
                vec![json!({"text": prompt})],
                0.2,
                256,
                "",
                20,
            )
        },
    )
}

const REGION_JPEG_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkRegionDpi {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public static void Init() {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); } catch {}
    try { SetProcessDPIAware(); } catch {}
  }
}
"@
[HarkRegionDpi]::Init()
$left = [int]$cfg.left
$top = [int]$cfg.top
$w = [Math]::Max(1, [int]$cfg.right - $left)
$h = [Math]::Max(1, [int]$cfg.bottom - $top)
$maxW = [int]$cfg.max_width
$img = $null
$ms = $null
try {
  $img = [System.Drawing.Bitmap]::new($w, $h)
  $g = [System.Drawing.Graphics]::FromImage($img)
  try {
    $g.CopyFromScreen($left, $top, 0, 0, [System.Drawing.Size]::new($w, $h))
  } finally {
    $g.Dispose()
  }
  if ($maxW -gt 0 -and $w -gt $maxW) {
    $newW = $maxW
    $newH = [Math]::Max(1, [Math]::Floor($h * ($maxW / [double]$w)))
    $dst = [System.Drawing.Bitmap]::new($newW, $newH)
    $gd = [System.Drawing.Graphics]::FromImage($dst)
    try {
      $gd.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
      $gd.DrawImage($img, 0, 0, $newW, $newH)
    } finally {
      $gd.Dispose()
    }
    $img.Dispose()
    $img = $dst
    $w = $newW
    $h = $newH
  }
  $codec = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' } | Select-Object -First 1
  $ep = [System.Drawing.Imaging.EncoderParameters]::new(1)
  $ep.Param[0] = [System.Drawing.Imaging.EncoderParameter]::new([System.Drawing.Imaging.Encoder]::Quality, [long]85)
  $ms = [System.IO.MemoryStream]::new()
  $img.Save($ms, $codec, $ep)
  $b64 = [Convert]::ToBase64String($ms.ToArray())
  @{ ok = $true; width = $w; height = $h; b64 = $b64 } | ConvertTo-Json -Compress
} catch {
  @{ error = $_.Exception.Message } | ConvertTo-Json -Compress
} finally {
  if ($null -ne $ms) { $ms.Dispose() }
  if ($null -ne $img) { $img.Dispose() }
}
"#;

fn capture_region_jpeg(rect: &[i64; 4]) -> Result<Vec<u8>, String> {
    let v = ps_file(
        REGION_JPEG_PS,
        &json!({
            "left": rect[0],
            "top": rect[1],
            "right": rect[2],
            "bottom": rect[3],
            "max_width": 1600,
        }),
        25.0,
    );
    if !truthy(v.get("ok")) {
        let msg = py_or_empty(v.get("error"));
        return Err(if msg.is_empty() { "No screenshot backend available.".to_string() } else { msg });
    }
    let b64 = py_or_empty(v.get("b64"));
    if b64.is_empty() {
        return Err("Region capture returned no image bytes.".to_string());
    }
    crate::audio::bytes_from_base64(&b64).map_err(|e| e.to_string())
}

fn normalize_ocr_rect(rect: [i64; 4]) -> Result<[i64; 4], Value> {
    let left = rect[0].min(rect[2]);
    let right = rect[0].max(rect[2]);
    let top = rect[1].min(rect[3]);
    let bottom = rect[1].max(rect[3]);
    if (right - left) < 16 || (bottom - top) < 16 {
        return Err(json!({"error": "Selected region is too small (minimum 16x16 pixels)."}));
    }
    Ok([left.max(0), top.max(0), right, bottom])
}

fn region_ocr_core<C, L>(rect: [i64; 4], question: &str, mut capture: C, mut llm: L) -> Value
where
    C: FnMut([i64; 4]) -> Result<Vec<u8>, String>,
    L: FnMut(&str, &str) -> Value,
{
    let clamped = match normalize_ocr_rect(rect) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let raw = match capture(clamped) {
        Ok(b) => b,
        Err(e) => return json!({"error": format!("Region capture failed: {e}")}),
    };
    let b64 = crate::audio::base64_from_bytes(&raw);
    let prompt = if question.trim().is_empty() {
        "Extract all visible text from this screen region accurately, preserving layout. Return ONLY the extracted text.".to_string()
    } else {
        question.trim().to_string()
    };
    let out = llm(&b64, &prompt);
    if out.get("error").is_some() {
        let err = py_or_empty(out.get("error"));
        return json!({"error": if err.is_empty() { "Region OCR failed.".to_string() } else { err }});
    }
    let text = py_or_empty(out.get("text")).trim().to_string();
    json!({
        "status": "ok",
        "op": "region_ocr",
        "rect": clamped.to_vec(),
        "text": text,
        "bytes": raw.len(),
    })
}

fn region_ocr_result(rect: [i64; 4], question: &str) -> Value {
    region_ocr_core(
        rect,
        question,
        |rect| capture_region_jpeg(&rect),
        |b64, prompt| {
            super::vision_grounding::generate_multimodal(
                vec![
                    json!({"inlineData": {"mimeType": "image/jpeg", "data": b64}}),
                    json!({"text": prompt}),
                ],
                0.2,
                256,
                "",
                20,
            )
        },
    )
}

/// Parse `'x1,y1,x2,y2|optional question'` the way win_system.region_ocr does.
fn parse_ocr_spec(spec: &str) -> Result<([i64; 4], String), Value> {
    let (rect_part, q_part) = match spec.split_once('|') {
        Some((r, q)) => (r, q),
        None => (spec, ""),
    };
    let mut nums: Vec<i64> = Vec::new();
    for chunk in rect_part.split(',') {
        let t = chunk.trim();
        let digits = t.strip_prefix('-').unwrap_or(t);
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(n) = t.parse::<i64>() {
                nums.push(n);
            }
        }
    }
    if nums.len() != 4 {
        return Err(json!({"error": "region_ocr requires 'x1,y1,x2,y2' (optional '|question')."}));
    }
    Ok(([nums[0], nums[1], nums[2], nums[3]], q_part.trim().to_string()))
}

fn region_ocr_with_copy(rect: [i64; 4], question: &str) -> Value {
    let mut res = region_ocr_result(rect, question);
    if res.get("status").and_then(|v| v.as_str()) == Some("ok") {
        let text = py_or_empty(res.get("text"));
        if !text.is_empty() && !is_secret_clip(&text) {
            if clipboard_set_raw(&text).is_ok() {
                let _ = super::screen::record_clipboard_at(
                    &super::screen::default_clip_history_path(),
                    &text,
                );
                res["copied"] = json!(true);
            }
        }
    }
    res
}

fn clamp_duration(seconds: &Value) -> f64 {
    let val = match seconds {
        Value::Number(n) => n.as_f64().unwrap_or(8.0),
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(8.0),
        Value::Bool(b) => if *b { 1.0 } else { 0.0 },
        _ => 8.0,
    };
    let v = if val.is_nan() { 8.0 } else { val };
    v.clamp(1.0, 60.0)
}

fn capture_system_audio(seconds: &Value, target: &Path) -> Value {
    let dur = clamp_duration(seconds);
    if !cfg!(windows) {
        return json!({"error": "System audio loopback is only supported on Windows."});
    }
    for dev_name in ["virtual-audio-capturer", "Stereo Mix (Realtek(R) Audio)"] {
        let _ = std::fs::remove_file(target);
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-y",
            "-f",
            "dshow",
            "-i",
            &format!("audio={dev_name}"),
            "-t",
            &format!("{dur:.1}"),
            "-ar",
            "16000",
            "-ac",
            "1",
        ])
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => continue,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs_f64(dur + 10.0);
        let mut timed_out = false;
        let mut status_ok = false;
        loop {
            match child.try_wait() {
                Ok(Some(st)) => {
                    status_ok = st.success();
                    break;
                }
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        timed_out = true;
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
        if timed_out {
            continue;
        }
        let size = std::fs::metadata(target).map(|m| m.len()).unwrap_or(0);
        if status_ok && size > 100 {
            return json!({
                "status": "ok",
                "path": target.display().to_string(),
                "seconds": dur,
                "backend": format!("ffmpeg:{dev_name}"),
                "bytes": size,
            });
        }
    }
    json!({
        "error": "No Windows WASAPI loopback backend available.",
        "hint": "Install 'pip install sounddevice numpy' (WASAPI loopback) or enable Stereo Mix with ffmpeg.",
    })
}

fn summarize_system_audio(wav_path: &str, prompt: &str) -> Value {
    let p = Path::new(wav_path);
    if !p.is_file() {
        return json!({"error": format!("Audio file not found: {}", p.display())});
    }
    let bytes = match std::fs::read(p) {
        Ok(b) => b,
        Err(e) => return json!({"error": format!("Could not read audio file: {e}")}),
    };
    let audio_b64 = crate::audio::base64_from_bytes(&bytes);
    let instruction = if prompt.trim().is_empty() {
        "Listen to this computer audio clip and summarize what is being said concisely in Thai.".to_string()
    } else {
        prompt.trim().to_string()
    };
    let out = super::vision_grounding::generate_multimodal(
        vec![
            json!({"inlineData": {"mimeType": "audio/wav", "data": audio_b64}}),
            json!({"text": instruction}),
        ],
        0.2,
        512,
        "",
        25,
    );
    if let Some(e) = out.get("error") {
        return json!({"error": py_or_empty(Some(e))});
    }
    json!({
        "status": "ok",
        "model": py_or_empty(out.get("model")),
        "summary": py_or_empty(out.get("text")).trim().to_string(),
    })
}

fn listen_and_summarize_core<C, S>(seconds: &Value, prompt: &str, mut capture: C, mut summarize: S) -> Value
where
    C: FnMut(&Value) -> Value,
    S: FnMut(&str, &str) -> Value,
{
    let cap = capture(seconds);
    if cap.get("error").is_some() {
        return cap;
    }
    let wav_path = py_or_empty(cap.get("path"));
    let res = summarize(&wav_path, prompt);
    if res.get("error").is_some() {
        return res;
    }
    json!({
        "status": "ok",
        "op": "listen_audio",
        "seconds": cap.get("seconds").cloned().unwrap_or(Value::Null),
        "backend": py_or_empty(cap.get("backend")),
        "summary": py_or_empty(res.get("summary")),
        "model": py_or_empty(res.get("model")),
    })
}

fn listen_audio_result(seconds: &Value, prompt: &str) -> Value {
    let target = std::env::temp_dir().join(format!("hark_sys_audio_{}.wav", std::process::id()));
    let target_c = target.clone();
    let res = listen_and_summarize_core(
        seconds,
        prompt,
        |sec| capture_system_audio(sec, &target_c),
        |path, p| summarize_system_audio(path, p),
    );
    let _ = std::fs::remove_file(&target);
    res
}

const JPEG_FROM_PNG_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Drawing
try {
  $img = [System.Drawing.Image]::FromFile([string]$cfg.src)
  try {
    $codec = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' } | Select-Object -First 1
    $ep = [System.Drawing.Imaging.EncoderParameters]::new(1)
    $ep.Param[0] = [System.Drawing.Imaging.EncoderParameter]::new([System.Drawing.Imaging.Encoder]::Quality, [long]$cfg.quality)
    $img.Save([string]$cfg.out, $codec, $ep)
    @{ ok = $true } | ConvertTo-Json -Compress
  } finally {
    $img.Dispose()
  }
} catch {
  @{ error = $_.Exception.Message } | ConvertTo-Json -Compress
}
"#;

fn screenshot_mode(raw: &str) -> &'static str {
    match raw.trim().to_lowercase().as_str() {
        "window" => "window",
        "cursor" => "cursor",
        _ => "desktop",
    }
}

fn screenshot_save_result(mode: &str, out_dir: &Path) -> Value {
    let norm_mode = screenshot_mode(mode);
    let cap = super::look::screen_capture_result(norm_mode, 1280);
    if let Some(err) = cap.get("error") {
        let msg = err.as_str().map(|s| s.to_string()).unwrap_or_else(|| err.to_string());
        return json!({"error": msg});
    }
    let src = py_or_empty(cap.get("path"));
    if src.is_empty() || !Path::new(&src).is_file() {
        return json!({"error": "Screenshot capture failed."});
    }
    let stamp: String = super::screen::local_stamp(true)
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    let name = if stamp.len() >= 14 {
        format!("hark-{}-{}.jpg", &stamp[..8], &stamp[8..14])
    } else {
        format!("hark-{stamp}.jpg")
    };
    if let Err(e) = std::fs::create_dir_all(out_dir) {
        let _ = std::fs::remove_file(&src);
        return json!({"error": format!("Could not create screenshot folder: {e}")});
    }
    let dest = out_dir.join(name);
    let converted = ps_file(
        JPEG_FROM_PNG_PS,
        &json!({
            "src": src,
            "out": dest.to_string_lossy(),
            "quality": 75,
        }),
        20.0,
    );
    let _ = std::fs::remove_file(&src);
    if converted.get("ok").is_none() {
        let detail = if converted.get("error").is_some() {
            py_or_empty(converted.get("error"))
        } else {
            "no result from JPEG encoder".to_string()
        };
        return json!({"error": format!("Could not encode screenshot JPEG: {detail}")});
    }
    let bytes = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    json!({
        "status": "ok",
        "op": "screenshot_save",
        "path": dest.to_string_lossy(),
        "bytes": bytes,
        "mode": norm_mode,
    })
}

fn system_action(args: &Value) -> Result<Value, String> {
    let op_original = first_truthy_str(args, &["op", "kind", "media_action"]);
    let raw = op_original.trim().to_lowercase();
    if matches!(raw.as_str(), "volume_down" | "volume_up") && args.get("value").map(|v| v.is_null()).unwrap_or(true) {
        let mut m = json!({ "media_action": raw });
        if let Some(steps) = args.get("steps").or_else(|| args.get("amount")) {
            m["steps"] = steps.clone();
        }
        return Ok(media_action(&m));
    }
    let norm = system_op_alias(&raw).unwrap_or(raw.as_str()).to_string();
    if !SYSTEM_OPS.contains(&norm.as_str()) {
        return Ok(json!({"error": format!("Unknown system op '{}'. Use {}.", op_original, SYSTEM_OPS_SORTED)}));
    }
    let value = if let Some(v) = args.get("value") {
        v.clone()
    } else if let Some(v) = args.get("amount") {
        v.clone()
    } else {
        args.get("text").cloned().unwrap_or(Value::Null)
    };
    let target = first_truthy_str(args, &["target", "name"]);
    match norm.as_str() {
        "clip_history" => {
            let lim = match clamp_pct(&value) {
                Some(v) if v != 0 => v,
                _ => 10,
            };
            Ok(super::screen::get_clip_history_at(
                &super::screen::default_clip_history_path(),
                lim,
            ))
        }
        "network" => Ok(network_result()),
        "empty_trash" => Ok(empty_trash_result()),
        "capture" => {
            let note = if value.is_null() { target.clone() } else { py_str(&value) };
            let ctx = passive_context();
            Ok(quick_capture_at(
                &note,
                &captures_path(),
                (&ctx.0, &ctx.1),
                &super::screen::local_stamp(false),
            ))
        }
        "brief" => Ok(brief_at(&captures_path())),
        "screenshot_save" => {
            let raw = if truthy(Some(&value)) {
                py_str(&value)
            } else if !target.is_empty() {
                target.clone()
            } else {
                "desktop".to_string()
            };
            Ok(screenshot_save_result(
                &raw,
                &super::screen::home_dir().join("Pictures").join("HarkOS"),
            ))
        }
        "transform_selection" => {
            let raw = if !value.is_null() {
                py_str(&value)
            } else if !target.trim().is_empty() {
                target.clone()
            } else {
                "fix_grammar".to_string()
            };
            let inst = if raw.trim().is_empty() { "fix_grammar".to_string() } else { raw.trim().to_string() };
            Ok(transform_selection_result(&inst))
        }
        "region_ocr" => {
            let spec = if !value.is_null() { py_str(&value) } else { target.clone() };
            match parse_ocr_spec(spec.trim()) {
                Ok((rect, question)) => Ok(region_ocr_with_copy(rect, &question)),
                Err(e) => Ok(e),
            }
        }
        "listen_audio" => Ok(listen_audio_result(&value, &target)),
        "battery" => Ok(battery_result()),
        "reveal" => Ok(reveal_result(&value, &target)),
        "paste" => Ok(paste_result(&value, &target)),
        "notify" => Ok(notify_result(&value, &target)),
        "copy" => Ok(copy_result(&value, &target)),
        "kill" => Ok(kill_result(&value, &target)),
        "volume" | "mute" | "unmute" | "toggle_mute" => Ok(audio_result(&norm, &value, &target)),
        "brightness" => Ok(brightness_result(&value)),
        "dark_mode" => Ok(registry_toggle_result(
            "dark_mode",
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            &["AppsUseLightTheme", "SystemUsesLightTheme"],
            &value,
            &target,
        )),
        "dnd" => Ok(registry_toggle_result(
            "dnd",
            r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings",
            &["NOC_GLOBAL_SETTING_TOASTS_ENABLED"],
            &value,
            &target,
        )),
        "lock" => Ok(lock_sleep_result("lock")),
        "sleep" => Ok(lock_sleep_result("sleep")),
        _ => unreachable!("validated against SYSTEM_OPS"),
    }
}

// ---------------------------------------------------------------------------
// chain
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// visual grounding (hark.tools.visual_grounding)
// ---------------------------------------------------------------------------

fn visual_capture(what: &str, window: &str) -> Result<Value, String> {
    if !window.trim().is_empty() {
        let _ = focus_action(&json!({"target": window}));
    }
    let cap = super::look::screen_capture_result("window", 1280);
    let image = py_or_empty(cap.get("image"));
    let rect_ok = cap
        .get("rect")
        .and_then(|v| v.as_array())
        .map(|a| a.len() == 4)
        .unwrap_or(false);
    if image.is_empty() || !rect_ok {
        return Ok(json!({"error": format!("{what} could not capture the screen.")}));
    }
    Ok(cap)
}

fn bbox_i64s(located: &Value) -> Vec<i64> {
    located
        .get("box_2d")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(py_int).collect())
        .unwrap_or_default()
}

fn arrival_error(clean_target: &str, what: &str, located: &Value, window: &str) -> Option<Value> {
    if let Some(err) = located.get("error") {
        return Some(json!({"error": py_or_empty(Some(err)), "window": window}));
    }
    if !truthy(located.get("found")) {
        let reason = py_or_empty(located.get("reason"));
        let reason = if reason.is_empty() { "not visible".to_string() } else { reason };
        return Some(json!({
            "error": format!("Visual target '{clean_target}' was not found on screen ({reason})."),
            "window": window,
        }));
    }
    let _ = what;
    None
}

fn visual_click_action(args: &Value) -> Result<Value, String> {
    let clean_target = first_truthy_str(args, &["target", "name"]).trim().to_string();
    if clean_target.is_empty() {
        return Ok(json!({"error": "visual_click requires target (description of what to click on screen)."}));
    }
    let window = first_truthy_str(args, &["browser"]);
    let cap = visual_capture("visual_click", &window)?;
    let image = py_or_empty(cap.get("image"));
    let rect: Vec<i64> = cap
        .get("rect")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(py_int).collect())
        .unwrap_or_default();
    let mime_raw = py_or_empty(cap.get("mime"));
    let mime = if mime_raw.is_empty() { "image/jpeg".to_string() } else { mime_raw };
    let win_title = py_or_empty(cap.get("window"));
    let located = super::vision_grounding::locate_target_bbox(&image, &mime, &clean_target, 18);
    if let Some(err) = arrival_error(&clean_target, "visual_click", &located, &win_title) {
        return Ok(err);
    }
    let box_2d = bbox_i64s(&located);
    if box_2d.len() != 4 || rect.len() != 4 {
        return Ok(json!({"error": format!("Visual target '{clean_target}' was not found on screen (not visible)."), "window": win_title}));
    }
    let (abs_x, abs_y) = super::vision_grounding::bbox_to_screen_point(&box_2d, &rect);
    let px_rect = super::vision_grounding::bbox_to_screen_rect(&box_2d, &rect);
    let label = {
        let l = py_or_empty(located.get("label"));
        if l.is_empty() { clean_target.clone() } else { l }
    };
    let op = first_truthy_str(args, &["op"]).to_lowercase();
    let button = if op == "right" { "right" } else { "left" };
    let clicks: i64 = if op == "double" { 2 } else { 1 };
    let action_name = if button == "right" {
        "right_click"
    } else if clicks >= 2 {
        "double_click"
    } else {
        "click"
    };
    let click_res = click_action(action_name, &json!({"x": abs_x, "y": abs_y}));
    if click_res.get("error").is_some() {
        return Ok(click_res);
    }
    let mut result = json!({
        "status": "clicked",
        "target": clean_target,
        "label": label,
        "x": abs_x,
        "y": abs_y,
        "rect": px_rect,
        "bbox": box_2d,
        "window": win_title,
    });
    let type_text_arg = first_truthy_str(args, &["text"]);
    if !type_text_arg.is_empty() {
        let type_res = type_text(&type_text_arg);
        result["typed"] = json!(type_text_arg);
        if let Some(err) = type_res.get("error") {
            result["type_error"] = json!(py_or_empty(Some(err)));
        }
    }
    Ok(result)
}

fn visual_point_action(args: &Value) -> Result<Value, String> {
    let clean_target = first_truthy_str(args, &["target", "name"]).trim().to_string();
    if clean_target.is_empty() {
        return Ok(json!({"error": "visual_point requires target (description of what to highlight on screen)."}));
    }
    let window = first_truthy_str(args, &["browser"]);
    let cap = visual_capture("visual_point", &window)?;
    let image = py_or_empty(cap.get("image"));
    let rect: Vec<i64> = cap
        .get("rect")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(py_int).collect())
        .unwrap_or_default();
    let mime_raw = py_or_empty(cap.get("mime"));
    let mime = if mime_raw.is_empty() { "image/jpeg".to_string() } else { mime_raw };
    let win_title = py_or_empty(cap.get("window"));
    let located = super::vision_grounding::locate_target_bbox(&image, &mime, &clean_target, 18);
    if let Some(err) = arrival_error(&clean_target, "visual_point", &located, &win_title) {
        return Ok(err);
    }
    let box_2d = bbox_i64s(&located);
    if box_2d.len() != 4 || rect.len() != 4 {
        return Ok(json!({"error": format!("Visual target '{clean_target}' was not found on screen (not visible)."), "window": win_title}));
    }
    let px_rect = super::vision_grounding::bbox_to_screen_rect(&box_2d, &rect);
    let label = {
        let l = py_or_empty(located.get("label"));
        if l.is_empty() { clean_target.clone() } else { l }
    };
    let note_raw = first_truthy_str(args, &["text", "value"]);
    let note = if note_raw.trim().is_empty() {
        format!("Click {label}")
    } else {
        note_raw.trim().to_string()
    };
    Ok(json!({
        "status": "pointed",
        "target": clean_target,
        "label": label,
        "note": note,
        "rect": px_rect,
        "bbox": box_2d,
    }))
}

fn chain_action(args: &Value) -> Result<Value, String> {
    let raw_steps: &Vec<Value> = match args.get("actions") {
        Some(Value::Array(a)) => a,
        _ => match args.get("steps") {
            Some(Value::Array(a)) => a,
            _ => {
                return Ok(json!({"error": "chain requires a non-empty actions list of act step dicts."}))
            }
        },
    };
    if raw_steps.is_empty() {
        return Ok(json!({"error": "chain requires a non-empty actions list of act step dicts."}));
    }
    if raw_steps.len() > 10 {
        return Ok(json!({"error": format!("chain supports at most 10 steps (got {}).", raw_steps.len())}));
    }
    let continue_on_error = truthy(args.get("continue_on_error"));
    let mut results: Vec<Value> = Vec::new();
    let mut completed = 0usize;
    let mut saw_open = false;
    for (idx, step) in raw_steps.iter().enumerate() {
        if !step.is_object() {
            results.push(json!({"step": idx, "error": "each chain step must be a dict"}));
            if !continue_on_error {
                break;
            }
            continue;
        }
        let sub_action = py_or_empty(step.get("action")).trim().to_lowercase();
        if sub_action == "chain" {
            results.push(json!({"step": idx, "error": "nested chain is not allowed"}));
            if !continue_on_error {
                break;
            }
            continue;
        }
        if let Some(d) = step.get("delay_ms") {
            if is_number(Some(d)) || matches!(d, Value::Bool(_)) {
                if let Some(f) = py_float(d) {
                    if f > 0.0 {
                        std::thread::sleep(Duration::from_secs_f64(f.min(1500.0) / 1000.0));
                    }
                }
            }
        }
        let mut sub_res = run_step(&sub_action, step);
        // Auto-wait retry when a window/focus/tab step follows an open step.
        if saw_open
            && matches!(sub_action.as_str(), "focus" | "window" | "tab")
            && sub_res.get("error").is_some()
        {
            let wait_s = match step.get("retry_wait_s") {
                None => 0.25,
                Some(v) => py_float(v).unwrap_or(0.25),
            };
            for _ in 0..8 {
                if wait_s > 0.0 {
                    std::thread::sleep(Duration::from_secs_f64(wait_s.min(0.5)));
                }
                sub_res = run_step(&sub_action, step);
                if sub_res.get("error").is_none() {
                    break;
                }
            }
        }
        if sub_action == "open" {
            saw_open = true;
        }
        results.push(json!({"step": idx, "action": sub_action, "result": sub_res}));
        if sub_res.get("error").is_some() {
            if !continue_on_error {
                break;
            }
        } else {
            completed += 1;
        }
    }
    let status = if completed == raw_steps.len() {
        "ok"
    } else {
        "partial"
    };
    Ok(json!({"status": status, "completed": completed, "total": raw_steps.len(), "results": results}))
}

fn run_step(sub_action: &str, step: &Value) -> Value {
    match dispatch_action(sub_action, step) {
        Ok(v) => v,
        Err(e) => json!({"error": e}),
    }
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(tag: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("act-tests-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn validate_derives_action_from_op_and_aliases() {
        let tool = Act;
        // missing action and op -> the long "requires an action" message
        let missing = tool.call(&json!({})).expect("invalid returns a value");
        assert_eq!(missing["code"], "invalid_arg");
        assert_eq!(missing["tool"], "act");
        assert!(missing["error"].as_str().unwrap().starts_with("act requires an action"));

        let bad_op = tool.call(&json!({"op": "bogus"})).expect("invalid op");
        assert_eq!(
            bad_op["error"],
            "Unknown act op 'bogus'. Accepted actions: click, close, center, focus, map, maximize, minimize, open, snap_left, snap_right, tab, visual_click. To maximize a window use {'action': 'window', 'op': 'max', 'target': ...} or {'op': 'map', 'target': ...}."
        );

        // op-as-verb -> window with op kept
        let map = normalize_act_args(&json!({"op": "map", "target": "Brave"})).expect("map");
        assert_eq!(map["action"], "window");
        assert_eq!(map["op"], "map");

        // aliases
        assert_eq!(normalize_act_args(&json!({"action": "launch", "target": "x"})).unwrap()["action"], "open");
        assert_eq!(normalize_act_args(&json!({"action": "start"})).unwrap()["action"], "open");
        assert_eq!(normalize_act_args(&json!({"action": "snap", "op": "left"})).unwrap()["action"], "window");
        assert_eq!(normalize_act_args(&json!({"action": "point", "target": "x"})).unwrap()["action"], "visual_point");
        assert_eq!(normalize_act_args(&json!({"action": "visualclick"})).unwrap()["action"], "visual_click");

        // volume / brightness fold into system with the op preserved
        let vol = normalize_act_args(&json!({"action": "volume", "value": "40"})).unwrap();
        assert_eq!(vol["action"], "system");
        assert_eq!(vol["op"], "volume");
        let bright = normalize_act_args(&json!({"action": "brightness", "value": 70})).unwrap();
        assert_eq!(bright["action"], "system");
        assert_eq!(bright["op"], "brightness");

        // unknown action lists the sorted valid set
        let bogus = tool.call(&json!({"action": "bogus"})).expect("invalid action");
        assert_eq!(
            bogus["error"],
            format!("Unknown act action 'bogus'. Valid actions: {VALID_ACTIONS_SORTED}.")
        );
    }

    #[test]
    fn validate_click_hotkey_type_and_drag_shapes() {
        let tool = Act;
        let no_label = tool.call(&json!({"action": "click"})).expect("invalid");
        assert_eq!(
            no_label["error"],
            "Give the control's visible name or id, or x and y to click a point."
        );
        let bad_point = tool
            .call(&json!({"action": "click", "x": "left", "y": 10}))
            .expect("invalid");
        assert_eq!(
            bad_point["error"],
            "x and y must be numbers to click a point; or give the control's visible name or id."
        );
        let bool_point = tool
            .call(&json!({"action": "double_click", "x": true, "y": 10}))
            .expect("invalid");
        assert_eq!(bool_point["code"], "invalid_arg");
        // label or numeric point passes validation
        assert!(normalize_act_args(&json!({"action": "click", "x": 1, "y": 2})).is_ok());
        assert!(normalize_act_args(&json!({"action": "right_click", "name": "Save"})).is_ok());
        assert!(normalize_act_args(&json!({"action": "click", "target": "Save"})).is_ok());

        let empty_hotkey = tool.call(&json!({"action": "hotkey"})).expect("invalid");
        assert_eq!(empty_hotkey["error"], "Hotkey string is empty.");
        let empty_hotkey2 = tool.call(&json!({"action": "hotkey", "keys": "  "})).expect("invalid");
        assert_eq!(empty_hotkey2["error"], "Hotkey string is empty.");

        let empty_type = tool.call(&json!({"action": "type"})).expect("invalid");
        assert_eq!(empty_type["error"], "Text is required.");
        let empty_type2 = tool.call(&json!({"action": "type", "text": ""})).expect("invalid");
        assert_eq!(empty_type2["error"], "Text is required.");

        let drag_missing = tool.call(&json!({"action": "drag", "x1": 1, "y1": 2})).expect("invalid");
        assert_eq!(drag_missing["error"], "drag requires x1, y1, x2, y2 numbers.");
        let drag_same = tool
            .call(&json!({"action": "drag", "x1": 5, "y1": 5, "x2": 5, "y2": 5}))
            .expect("invalid");
        assert_eq!(drag_same["error"], "drag start and end point are the same.");
        assert!(normalize_act_args(&json!({"action": "drag", "x1": "1", "y1": 2, "x2": 3, "y2": 4})).is_ok());

        // a click validated by `target` still hits desktop_click's name-only lookup
        let quirk = click_action("click", &json!({"action": "click", "target": "Save"}));
        assert_eq!(
            quirk["error"],
            "Give the control's visible name or id, or x and y to click a point."
        );
    }

    #[test]
    fn parse_hotkey_maps_names_and_rejects_unknown() {
        assert_eq!(parse_hotkey("ctrl+shift+esc").unwrap(), vec![0x11, 0x10, 0x1B]);
        assert_eq!(parse_hotkey(" CTRL + v ").unwrap(), vec![0x11, 0x56]);
        assert_eq!(parse_hotkey("win+ctrl+left").unwrap(), vec![0x5B, 0x11, 0x25]);
        assert_eq!(parse_hotkey("alt+f4").unwrap(), vec![0x12, 0x73]);
        assert_eq!(parse_hotkey("ctrl+alt+delete").unwrap(), vec![0x11, 0x12, 0x2E]);
        assert_eq!(parse_hotkey("ctrl+7").unwrap(), vec![0x11, 0x37]);
        assert_eq!(parse_hotkey("ctrl+pgdn").unwrap(), vec![0x11, 0x22]);
        assert_eq!(parse_hotkey("ctrl+meta+space").unwrap(), vec![0x11, 0x5B, 0x20]);
        assert_eq!(parse_hotkey("").unwrap_err(), "Hotkey string is empty.");
        assert_eq!(parse_hotkey("+++").unwrap_err(), "Hotkey string is empty.");
        assert_eq!(parse_hotkey("ctrl+bogus").unwrap_err(), "Unknown key name: 'bogus'");
        assert_eq!(parse_hotkey("ctrl+ab").unwrap_err(), "Unknown key name: 'ab'");
        // the hotkey action reports parse errors as a dict, never sends keys
        let out = hotkey_action(&json!({"action": "hotkey", "keys": "ctrl+nope"}));
        assert_eq!(out["error"], "Unknown key name: 'nope'");
    }

    #[test]
    fn compute_window_rect_matches_python_layout() {
        let work = [0, 0, 1920, 1040];
        assert_eq!(compute_window_rect("snap_left", work), Some([0, 0, 960, 1040]));
        assert_eq!(compute_window_rect("snap_right", work), Some([960, 0, 960, 1040]));
        assert_eq!(compute_window_rect("snap_top", work), Some([0, 0, 1920, 520]));
        assert_eq!(compute_window_rect("snap_bottom", work), Some([0, 520, 1920, 520]));
        // center: cw = round(1920*0.75) = 1440, ch = round(1040*0.80) = 832
        assert_eq!(compute_window_rect("center", work), Some([240, 104, 1440, 832]));
        assert_eq!(compute_window_rect("bogus", work), None);
        // odd width keeps the right half one pixel wider, like Python's w - half
        assert_eq!(compute_window_rect("snap_right", [0, 0, 101, 100]), Some([50, 0, 51, 100]));
        // small work area floors at 200x150 and the offset floors toward -inf
        assert_eq!(compute_window_rect("center", [0, 0, 100, 100]), Some([-50, -25, 200, 150]));
        // secondary monitor with a negative origin
        assert_eq!(compute_window_rect("snap_left", [-1920, 0, 0, 1080]), Some([-1920, 0, 960, 1080]));
    }

    #[test]
    fn monitor_sorting_and_current_index_match_python() {
        let raw = json!([
            {"primary": false, "bounds": [1920, 0, 3840, 1080], "work": [1920, 0, 3840, 1040]},
            {"primary": true, "bounds": [0, 0, 1920, 1080], "work": [0, 0, 1920, 1040]}
        ]);
        let monitors = normalize_monitors(Some(&raw));
        assert_eq!(monitors.len(), 2);
        assert!(monitors[0].primary);
        assert_eq!(monitors[0].index, 1);
        assert_eq!(monitors[0].work, [0, 0, 1920, 1040]);
        assert_eq!(monitors[1].index, 2);
        assert_eq!(monitors[1].bounds, [1920, 0, 3840, 1080]);

        // center point inside monitor 2
        assert_eq!(current_monitor_index(Some([2000, 100, 3000, 800]), &monitors), 2);
        // center point inside monitor 1
        assert_eq!(current_monitor_index(Some([0, 0, 1000, 800]), &monitors), 1);
        // outside every monitor -> nearest by center distance
        assert_eq!(current_monitor_index(Some([5000, 0, 5200, 200]), &monitors), 2);
        // missing rect -> first monitor
        assert_eq!(current_monitor_index(None, &monitors), 1);
        assert_eq!(current_monitor_index(None, &[]), 1);

        // PS-shaped single object also normalizes
        let one = normalize_monitors(Some(&json!({"primary": true, "bounds": [0,0,1280,720], "work": [0,0,1280,680]})));
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].index, 1);
        assert!(normalize_monitors(Some(&Value::Null)).is_empty());
    }

    #[test]
    fn window_title_and_target_matching_follow_python_order() {
        let wins = vec![
            json!({"hwnd": 1, "title": "Profiles - Brave", "process": "brave.exe", "pid": 10, "rect": [0,0,10,10]}),
            json!({"hwnd": 2, "title": "File Explorer", "process": "explorer.exe", "pid": 11, "rect": [0,0,10,10]}),
            json!({"hwnd": 3, "title": "main.rs - Visual Studio Code", "process": "Code.exe", "pid": 12, "rect": [0,0,10,10]}),
        ];
        // exact title wins over a prefix match even when listed later
        let hit = find_window_by_title(&wins, "file explorer").expect("exact");
        assert_eq!(hit["hwnd"], 2);
        // prefix
        let hit = find_window_by_title(&wins, "main.rs").expect("prefix");
        assert_eq!(hit["hwnd"], 3);
        // substring
        let hit = find_window_by_title(&wins, "visual studio").expect("substring");
        assert_eq!(hit["hwnd"], 3);
        assert!(find_window_by_title(&wins, "notepad").is_none());
        assert!(find_window_by_title(&wins, "   ").is_none());

        // process stem matching + .exe-insensitive compare
        let hit = match_window_target("brave", &wins).expect("process");
        assert_eq!(hit["hwnd"], 1);
        let hit = match_window_target("Code.exe", &wins).expect("process with exe");
        assert_eq!(hit["hwnd"], 3);
        // Thai alias -> notepad family is not open, so no match
        assert!(match_window_target("โครม", &wins).is_none());
        let with_chrome = vec![json!({"hwnd": 9, "title": "New Tab", "process": "chrome.exe", "pid": 1, "rect": [0,0,1,1]})];
        assert_eq!(match_window_target("โครม", &with_chrome).unwrap()["hwnd"], 9);
        assert_eq!(match_window_target("chrome", &with_chrome).unwrap()["hwnd"], 9);
        assert_eq!(match_window_target("new tab", &with_chrome).unwrap()["hwnd"], 9);
        assert!(match_window_target("", &wins).is_none());
        assert_eq!(
            available_titles(&wins, 30),
            vec!["Profiles - Brave", "File Explorer", "main.rs - Visual Studio Code"]
        );
    }

    #[test]
    fn app_scan_skips_blocked_and_noise_shortcuts_and_searches() {
        let root = scratch_dir("apps");
        let sub = root.join("Vendor");
        std::fs::create_dir_all(&sub).expect("subdir");
        for name in [
            "Google Chrome.lnk",
            "Notepad.lnk",
            "Uninstall Helper.lnk",
            "PowerShell 7.lnk",
            "Update Manager.lnk",
            "Release Notes.lnk",
            "readme.lnk",
        ] {
            std::fs::write(root.join(name), b"stub").expect("write lnk");
        }
        std::fs::write(sub.join("Obsidian.lnk"), b"stub").expect("write nested lnk");
        std::fs::write(root.join("notes.txt"), b"ignored").expect("write txt");

        let entries = scan_start_menu(&[root.clone()]);
        let mut names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        names.sort();
        assert_eq!(names, vec!["Google Chrome", "Notepad", "Obsidian"]);
        let chrome = entries.iter().find(|e| e.name == "Google Chrome").unwrap();
        assert_eq!(chrome.id, "google_chrome");
        assert_eq!(chrome.source, "start_menu");
        assert_eq!(chrome.launch_kind, "lnk");
        assert!(chrome.aliases.contains(&"google chrome".to_string()));
        assert!(chrome.aliases.contains(&"chrome".to_string()));
        assert!(chrome.aliases.contains(&"googlechrome".to_string()));

        // search by substring and by alias, limit applied, shaped like the Python rows
        let rows = search_apps(&entries, "chrome", 40);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0], json!({"id": "google_chrome", "name": "Google Chrome", "source": "start_menu"}));
        assert_eq!(search_apps(&entries, "obsid", 40).len(), 1);
        assert_eq!(search_apps(&entries, "zzz-nothing", 40).len(), 0);
        assert_eq!(search_apps(&entries, "", 2).len(), 2);
        assert_eq!(search_apps(&entries, "", 500).len(), 3);
        assert_eq!(search_apps(&entries, "", 0).len(), 3);

        // blocked-app guard
        assert!(is_blocked_app("PowerShell"));
        assert!(is_blocked_app("cmd"));
        assert!(is_blocked_app("C:\\Windows\\System32\\powershell.exe"));
        assert!(is_blocked_app("run taskkill now"));
        assert!(!is_blocked_app("Google Chrome"));
        assert!(!is_blocked_app("Notepad"));
        assert!(!is_blocked_app("Visual Studio Code"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn kill_and_reveal_refuse_without_touching_processes() {
        let tool = Act;
        // protected names and invalid names are rejected before any taskkill spawn
        let prot = tool
            .call(&json!({"action": "system", "op": "kill", "target": "explorer"}))
            .expect("kill result");
        assert_eq!(prot["error"], "Refused: 'explorer' is a protected system or host process.");
        let prot2 = tool
            .call(&json!({"action": "system", "op": "kill", "target": "SVCHOST.EXE"}))
            .expect("kill result");
        assert_eq!(prot2["error"], "Refused: 'SVCHOST.EXE' is a protected system or host process.");
        let bad = tool
            .call(&json!({"action": "system", "op": "kill", "target": "bad;name"}))
            .expect("kill result");
        assert_eq!(bad["error"], "Invalid process name or PID.");
        let empty = tool
            .call(&json!({"action": "system", "op": "kill"}))
            .expect("kill result");
        assert_eq!(empty["error"], "kill requires target process name or PID.");

        // reveal: missing path and empty args return dict errors (no explorer spawn)
        let no_path = tool
            .call(&json!({"action": "system", "op": "reveal", "target": "C:\\definitely\\not\\here_12345"}))
            .expect("reveal result");
        assert_eq!(no_path["error"], "Path not found: C:\\definitely\\not\\here_12345");
        let none = tool.call(&json!({"action": "system", "op": "reveal"})).expect("reveal result");
        assert_eq!(none["error"], "reveal requires a file or folder path in target or value.");
    }

    #[test]
    fn system_ops_validate_and_report_unknown_and_unported() {
        let tool = Act;
        let unknown = tool
            .call(&json!({"action": "system", "op": "warp_drive"}))
            .expect("unknown op returns a value");
        assert_eq!(
            unknown["error"],
            format!("Unknown system op 'warp_drive'. Use {}.", SYSTEM_OPS_SORTED)
        );
        // aliases fold into canonical ops
        assert_eq!(system_op_alias("vol"), Some("volume"));
        assert_eq!(system_op_alias("dark"), Some("dark_mode"));
        assert_eq!(system_op_alias("open_folder"), Some("reveal"));
        assert_eq!(system_op_alias("loopback"), Some("listen_audio"));
        assert_eq!(system_op_alias("nope"), None);

        assert_eq!(listen_and_summarize_core(
            &json!(5),
            "",
            |_| json!({"status": "ok", "path": "x.wav", "seconds": 5.0, "backend": "ffmpeg:test"}),
            |path, prompt| {
                assert_eq!(path, "x.wav");
                assert_eq!(prompt, "");
                json!({"status": "ok", "model": "fake-model", "summary": "spoken words"})
            }
        )["summary"], "spoken words");
        // capture runs fully local; test the injectable helper instead of user storage
        let dir = scratch_dir("capture");
        let path = dir.join("captures.md");
        let saved = quick_capture_at("  remember   the milk ", &path, ("Code.exe", " main script "), "2026-12-18 09:30");
        assert_eq!(saved["status"], "ok");
        assert_eq!(saved["saved"], "remember the milk");
        assert_eq!(saved["context"], "Code: main script");
        let listed = quick_capture_at("list", &path, ("", ""), "");
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["items"][0], "- **2026-12-18 09:30** [Code: main script] remember the milk");
        let _ = std::fs::remove_dir_all(&dir);
        let brief = tool
            .call(&json!({"action": "system", "op": "brief"}))
            .expect("brief result");
        assert_eq!(brief["status"], "ok");
        assert_eq!(brief["op"], "brief");
        assert!(brief["network"]["status"] == "ok" || brief["network"].get("error").is_some());
        assert_eq!(screenshot_mode("WINDOW"), "window");
        assert_eq!(screenshot_mode(" cursor "), "cursor");
        assert_eq!(screenshot_mode("desktop"), "desktop");
        assert_eq!(screenshot_mode("bogus"), "desktop");

        // clip_history and network are local now (no live network or desktop needed)
        let clip = tool
            .call(&json!({"action": "system", "op": "clip_history", "value": 3}))
            .expect("clip_history result");
        assert_eq!(clip["status"], "ok");
        assert!(clip["items"].is_array());
        let net = tool
            .call(&json!({"action": "system", "op": "network"}))
            .expect("network result");
        assert_eq!(net["status"], "ok");
        assert_eq!(net["op"], "network");
        assert!(net["online"].is_boolean());
        assert!(net["local_ip"].is_string());
        assert!(net["ssid"].is_string());
        assert!(net["signal"].is_string());
        let sample = "    Name                   : Wi-Fi\r\n    SSID                   : HomeNet\r\n    BSSID                  : aa:bb\r\n    Signal                 : 87% \r\n";
        let (ssid, signal) = parse_netsh_wlan(sample);
        assert_eq!(ssid, "HomeNet");
        assert_eq!(signal, "87%");
        assert_eq!(parse_netsh_wlan("    BSSID : aa\r\n    SSID : \r\n"), (String::new(), String::new()));
        // bad audio value and bad app name fail before any PowerShell call
        let bad_vol = tool
            .call(&json!({"action": "system", "op": "volume", "value": "loud"}))
            .expect("volume result");
        assert_eq!(bad_vol["error"], "volume requires a percentage 0-100.");
        let bad_app = tool
            .call(&json!({"action": "system", "op": "mute", "target": "bad;app"}))
            .expect("mute result");
        assert_eq!(bad_app["error"], "Invalid app name for audio control.");
        let bad_bright = tool
            .call(&json!({"action": "brightness", "value": "dim"}))
            .expect("brightness result");
        assert_eq!(bad_bright["error"], "brightness requires a percentage 0-100.");
        let bad_notify = tool
            .call(&json!({"action": "system", "op": "notify", "value": "   "}))
            .expect("notify result");
        assert_eq!(bad_notify["error"], "notify requires message text in value.");
        let bad_opacity = window_action(&json!({"action": "window", "op": "opacity", "target": "no-such-window-xyz"})).unwrap();
        // target resolution fails first; opacity validation is covered below via helper
        assert!(bad_opacity.get("error").is_some());
    }

    #[test]
    fn paste_refuses_secret_text_and_copy_requires_payload() {
        let tool = Act;
        let secret = tool
            .call(&json!({"action": "system", "op": "paste", "value": "api_key = abc123"}))
            .expect("paste result");
        assert_eq!(secret["error"], "Refused: paste text matched secret pattern.");
        let empty_paste = tool
            .call(&json!({"action": "system", "op": "paste"}))
            .expect("paste result");
        assert_eq!(empty_paste["error"], "paste needs text in value or target.");
        let empty_copy = tool
            .call(&json!({"action": "system", "op": "copy"}))
            .expect("copy result");
        assert_eq!(empty_copy["error"], "copy needs text in value or target.");
    }

    #[test]
    fn parse_bool_arg_and_media_helpers_match_python() {
        assert_eq!(parse_bool_arg(""), "toggle");
        assert_eq!(parse_bool_arg("  "), "toggle");
        assert_eq!(parse_bool_arg("on"), "on");
        assert_eq!(parse_bool_arg("DARK"), "on");
        assert_eq!(parse_bool_arg("enabled"), "on");
        assert_eq!(parse_bool_arg("off"), "off");
        assert_eq!(parse_bool_arg("light"), "off");
        assert_eq!(parse_bool_arg("disabled"), "off");
        assert_eq!(parse_bool_arg("toggle"), "toggle");
        assert_eq!(parse_bool_arg("maybe"), "invalid");

        // `str(value or target or "toggle")` then parse
        assert_eq!(desired_bool_arg(&Value::Null, ""), "toggle");
        assert_eq!(desired_bool_arg(&Value::Null, "off"), "off");
        assert_eq!(desired_bool_arg(&json!("on"), "off"), "on");
        assert_eq!(desired_bool_arg(&json!(0), "dark"), "on");
        assert_eq!(desired_bool_arg(&json!("maybe"), ""), "invalid");

        assert_eq!(media_alias("play"), Some("play_pause"));
        assert_eq!(media_alias("prev"), Some("previous"));
        assert_eq!(media_alias("vol_up"), Some("volume_up"));
        assert_eq!(media_alias("mute"), None);
        let unknown = media_action(&json!({"action": "media", "media_action": "rewind"}));
        assert_eq!(
            unknown["error"],
            "Unknown action. Choose one of: mute, next, play_pause, previous, stop, volume_down, volume_up."
        );
        assert_eq!(unknown["code"], "invalid_arg");
        let bad_steps = media_action(&json!({"action": "media", "media_action": "volume_up", "steps": "two"}));
        assert_eq!(bad_steps["error"], "steps must be a whole number of key presses, for example 3.");
        let bad_steps2 = media_action(&json!({"action": "media", "media_action": "volume_up", "steps": "2.5"}));
        assert_eq!(bad_steps2["error"], "steps must be a whole number of key presses, for example 3.");
    }

    #[test]
    fn scroll_and_scroll_amount_validation_happen_before_any_input() {
        let tool = Act;
        let bad_amount = tool
            .call(&json!({"action": "scroll", "amount": "lots"}))
            .expect("scroll result");
        assert_eq!(
            bad_amount["error"],
            "scroll amount must be a number of wheel steps, for example 3."
        );
        let bad_dir = tool
            .call(&json!({"action": "scroll", "direction": "sideways"}))
            .expect("scroll result");
        assert_eq!(bad_dir["error"], "Invalid direction 'sideways'.");
        // amount parsing precedes direction checking, like v3_act
        let both = tool
            .call(&json!({"action": "scroll", "direction": "sideways", "amount": "lots"}))
            .expect("scroll result");
        assert_eq!(
            both["error"],
            "scroll amount must be a number of wheel steps, for example 3."
        );
    }

    #[test]
    fn visual_actions_validate_target_and_workspaces_are_ported() {
        let tool = Act;
        let no_click = tool
            .call(&json!({"action": "visual_click"}))
            .expect("visual_click error value");
        assert_eq!(
            no_click["error"],
            "visual_click requires target (description of what to click on screen)."
        );
        let no_point = tool
            .call(&json!({"action": "visual_point"}))
            .expect("visual_point error value");
        assert_eq!(
            no_point["error"],
            "visual_point requires target (description of what to highlight on screen)."
        );
        let listed = tool
            .call(&json!({"action": "window", "op": "workspaces"}))
            .expect("list_workspaces returns a value");
        assert_eq!(listed["status"], "ok");
        assert_eq!(listed["op"], "list_workspaces");
        // unknown window op is an invalid_arg value listing the sorted valid ops
        let bad = tool
            .call(&json!({"action": "window", "op": "explode"}))
            .expect("invalid window op");
        assert_eq!(bad["code"], "invalid_arg");
        let msg = bad["error"].as_str().unwrap();
        assert!(msg.starts_with("Unknown window op 'explode'. Valid ops: "), "{msg}");
        assert!(msg.ends_with("To maximize a window use op='max' (or 'map')."), "{msg}");
        let ops: Vec<&str> = bad["valid_ops"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert!(ops.contains(&"snap_left"));
        assert!(ops.contains(&"tile_pair"));
        assert!(ops.len() <= 40);
    }

    #[test]
    fn workspace_store_saves_lists_and_restores_without_live_desktop() {
        let dir = scratch_dir("workspaces");
        let path = dir.join("workspaces.json");
        let wins = vec![
            json!({"hwnd": 11, "title": "Code - main", "process": "Code.exe", "rect": [10, 20, 810, 620]}),
            json!({"hwnd": 22, "title": "Tiny", "process": "x.exe", "rect": [0, 0, 10, 10]}),
        ];
        let saved = save_workspace_at(&path, "  coding   mode ", &wins);
        assert_eq!(saved["status"], "ok");
        assert_eq!(saved["op"], "save_workspace");
        assert_eq!(saved["name"], "coding mode");
        assert_eq!(saved["count"], 1, "tiny windows are filtered out");
        assert!(path.is_file());

        let listed = list_workspaces_at(&path);
        assert_eq!(listed["status"], "ok");
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["workspaces"]["coding mode"], 1);

        let mut moved: Vec<(i64, i64, i64, i64, i64)> = Vec::new();
        let current = vec![json!({"hwnd": 77, "title": "Code - main", "process": "code.exe", "rect": [0, 0, 100, 100]})];
        let loaded = load_workspace_at(&path, "CODING MODE", &current, |hwnd, x, y, w, h| {
            moved.push((hwnd, x, y, w, h));
            Ok(())
        });
        assert_eq!(loaded["status"], "ok");
        assert_eq!(loaded["op"], "load_workspace");
        assert_eq!(loaded["name"], "coding mode");
        assert_eq!(loaded["restored"], 1);
        assert_eq!(moved, vec![(77, 10, 20, 800, 600)]);

        let missing = load_workspace_at(&path, "gaming", &current, |_, _, _, _, _| Ok(()));
        assert_eq!(missing["error"], "Workspace 'gaming' not found.");
        assert_eq!(missing["available"], json!(["coding mode"]));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_store_tolerates_corrupt_json_and_rejects_empty_names() {
        let dir = scratch_dir("workspaces-corrupt");
        let path = dir.join("workspaces.json");
        std::fs::write(&path, "{not json").unwrap();
        let listed = list_workspaces_at(&path);
        assert_eq!(listed["count"], 0);
        assert_eq!(listed["workspaces"], json!({}));

        let empty_save = save_workspace_at(&path, "   ", &[]);
        assert_eq!(empty_save["error"], "save_workspace requires a profile name, e.g. 'coding'.");
        let empty_load = load_workspace_at(&path, "", &[], |_, _, _, _, _| Ok(()));
        assert_eq!(empty_load["error"], "load_workspace requires a profile name.");

        // a corrupt store is overwritten cleanly by the next save
        let saved = save_workspace_at(&path, "work", &[]);
        assert_eq!(saved["count"], 0);
        assert_eq!(list_workspaces_at(&path)["count"], 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn screenshot_save_live_writes_a_real_jpeg_to_a_scratch_dir() {
        let dir = scratch_dir("screenshot-live");
        let res = screenshot_save_result("desktop", &dir);
        assert_eq!(res["status"], "ok", "{res}");
        assert_eq!(res["op"], "screenshot_save");
        let path = PathBuf::from(res["path"].as_str().unwrap());
        let bytes = std::fs::read(&path).expect("jpeg written");
        assert!(bytes.len() > 1000, "{}", bytes.len());
        assert_eq!(&bytes[..2], &[0xFF, 0xD8], "JPEG magic");
        assert_eq!(bytes.len() as u64, res["bytes"].as_u64().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn region_capture_live_returns_jpeg_bytes() {
        let bytes = capture_region_jpeg(&[10, 10, 310, 210]).expect("region jpeg");
        assert!(bytes.len() > 1000, "{}", bytes.len());
        assert_eq!(&bytes[..2], &[0xFF, 0xD8], "JPEG magic");
    }

    #[test]
    fn listen_audio_clamps_duration_and_reports_backend_errors() {
        assert_eq!(clamp_duration(&json!(0)), 1.0);
        assert_eq!(clamp_duration(&json!(-5)), 1.0);
        assert_eq!(clamp_duration(&json!(12.5)), 12.5);
        assert_eq!(clamp_duration(&json!("30")), 30.0);
        assert_eq!(clamp_duration(&json!("bad")), 8.0);
        assert_eq!(clamp_duration(&json!(null)), 8.0);
        assert_eq!(clamp_duration(&json!(100)), 60.0);

        let ok = listen_and_summarize_core(
            &json!(5),
            "translate to English",
            |_| json!({"status": "ok", "path": "clip.wav", "seconds": 5.0, "backend": "ffmpeg:Stereo Mix"}),
            |path, prompt| {
                assert_eq!(path, "clip.wav");
                assert_eq!(prompt, "translate to English");
                json!({"status": "ok", "model": "fake-model", "summary": "  hello  "})
            },
        );
        assert_eq!(ok["status"], "ok");
        assert_eq!(ok["op"], "listen_audio");
        assert_eq!(ok["seconds"], 5.0);
        assert_eq!(ok["backend"], "ffmpeg:Stereo Mix");
        assert_eq!(ok["model"], "fake-model");

        let capture_err = listen_and_summarize_core(
            &json!(5),
            "",
            |_| json!({"error": "No Windows WASAPI loopback backend available."}),
            |_, _| json!({"status": "ok", "summary": "never"}),
        );
        assert_eq!(capture_err["error"], "No Windows WASAPI loopback backend available.");

        let summary_err = listen_and_summarize_core(
            &json!(5),
            "",
            |_| json!({"status": "ok", "path": "clip.wav", "seconds": 5.0, "backend": "ffmpeg:x"}),
            |_, _| json!({"error": "Audio file not found: clip.wav"}),
        );
        assert_eq!(summary_err["error"], "Audio file not found: clip.wav");
    }

    #[test]
    fn region_ocr_spec_rect_validation_and_core_flow() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let (rect, q) = parse_ocr_spec("10, 20, 300, 400|what does this say?").expect("spec");
        assert_eq!(rect, [10, 20, 300, 400]);
        assert_eq!(q, "what does this say?");
        let (rect2, q2) = parse_ocr_spec("-5,10,200,100").expect("no question");
        assert_eq!(rect2, [-5, 10, 200, 100]);
        assert_eq!(q2, "");
        assert_eq!(
            parse_ocr_spec("1,2,3").expect_err("too few")["error"],
            "region_ocr requires 'x1,y1,x2,y2' (optional '|question')."
        );
        assert_eq!(
            parse_ocr_spec("a,b,c,d").expect_err("garbage")["error"],
            "region_ocr requires 'x1,y1,x2,y2' (optional '|question')."
        );

        let tiny = region_ocr_core(
            [10, 10, 25, 200],
            "",
            |_| Ok(vec![]),
            |_, _| json!({"text": "unused"}),
        );
        assert_eq!(tiny["error"], "Selected region is too small (minimum 16x16 pixels).");

        let seen_rect = Rc::new(RefCell::new([0i64; 4]));
        let seen_q = Rc::new(RefCell::new(String::new()));
        let seen_rect_c = seen_rect.clone();
        let seen_q_c = seen_q.clone();
        let res = region_ocr_core(
            [300, 400, 100, 200],
            "extract text",
            move |r| {
                *seen_rect_c.borrow_mut() = r;
                Ok(vec![1u8, 2, 3, 4])
            },
            move |b64: &str, prompt: &str| {
                assert!(!b64.is_empty());
                *seen_q_c.borrow_mut() = prompt.to_string();
                json!({"text": " hello "})
            },
        );
        assert_eq!(res["status"], "ok");
        assert_eq!(res["op"], "region_ocr");
        assert_eq!(res["rect"], json!([100, 200, 300, 400]), "reversed coords normalize");
        assert_eq!(res["text"], "hello");
        assert_eq!(res["bytes"], 4);
        assert_eq!(*seen_rect.borrow(), [100, 200, 300, 400]);
        assert_eq!(seen_q.borrow().as_str(), "extract text");

        // negative top/left clamp to 0; default prompt and empty error fallback
        let seen_rect2 = Rc::new(RefCell::new([0i64; 4]));
        let seen_rect2_c = seen_rect2.clone();
        let q2 = Rc::new(RefCell::new(String::new()));
        let q2_c = q2.clone();
        let res2 = region_ocr_core(
            [-10, -20, 100, 100],
            "   ",
            move |r| {
                *seen_rect2_c.borrow_mut() = r;
                Ok(vec![0u8; 2])
            },
            move |_, prompt: &str| {
                *q2_c.borrow_mut() = prompt.to_string();
                json!({"text": ""})
            },
        );
        assert_eq!(res2["rect"], json!([0, 0, 100, 100]));
        assert!(q2.borrow().starts_with("Extract all visible text"));

        let fail = region_ocr_core(
            [0, 0, 100, 100],
            "",
            |_| Err("boom".to_string()),
            |_, _| json!({"text": "never"}),
        );
        assert_eq!(fail["error"], "Region capture failed: boom");
        let api_err = region_ocr_core(
            [0, 0, 100, 100],
            "",
            |_| Ok(vec![1]),
            |_, _| json!({"error": ""}),
        );
        assert_eq!(api_err["error"], "Region OCR failed.");
    }

    #[test]
    fn transform_selection_helpers_mirror_presets_tones_and_core_flow() {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        assert!(transform_prompt("FIX_GRAMMAR").starts_with("Fix grammar, spelling"));
        assert_eq!(
            transform_prompt("shorter"),
            "Make this shorter and punchier while preserving the core meaning and language. Return ONLY the rewritten text."
        );
        assert_eq!(
            transform_prompt("be polite"),
            "be polite. Return ONLY the transformed text."
        );
        assert_eq!(infer_app_tone(""), "");
        assert_eq!(infer_app_tone("LINE"), "casual, concise, natural chat tone");
        assert_eq!(infer_app_tone("Outlook mail"), "polite, clear, professional tone");
        assert!(infer_app_tone("Code.exe - main.rs").starts_with("technical precision"));
        assert_eq!(infer_app_tone("notepad"), "");

        let clip = Rc::new(RefCell::new("old clipboard".to_string()));
        let restored = Rc::new(RefCell::new(String::new()));
        let typed = Rc::new(RefCell::new(String::new()));
        let prompt_seen = Rc::new(RefCell::new(String::new()));
        let clip_r = clip.clone();
        let clip_h = clip.clone();
        let restored_w = restored.clone();
        let typed_c = typed.clone();
        let prompt_c = prompt_seen.clone();
        let res = transform_selection_core(
            "fix_grammar",
            Some("Code.exe - main.rs"),
            move || Ok(clip_r.borrow().clone()),
            move |text: &str| {
                *restored_w.borrow_mut() = text.to_string();
                Ok(())
            },
            move |keys: &str| {
                assert_eq!(keys, "ctrl+c");
                *clip_h.borrow_mut() = "Helo wrld ".to_string();
                json!({"status": "sent", "keys": keys})
            },
            move |text: &str| {
                *typed_c.borrow_mut() = text.to_string();
                json!({"status": "typed"})
            },
            move |prompt: &str| {
                *prompt_c.borrow_mut() = prompt.to_string();
                json!({"model": "fake", "text": "Hello world"})
            },
        );
        assert_eq!(res["status"], "ok", "{res}");
        assert_eq!(res["op"], "transform_selection");
        assert_eq!(res["instruction"], "fix_grammar");
        assert_eq!(res["input_chars"], 9);
        assert_eq!(res["output_chars"], 11);
        assert_eq!(res["preview"], "Hello world");
        assert!(res["tone"].as_str().unwrap().starts_with("technical precision"));
        assert_eq!(typed.borrow().as_str(), "Hello world");
        assert_eq!(restored.borrow().as_str(), "old clipboard");
        let prompt = prompt_seen.borrow().clone();
        assert!(prompt.contains("Context tone: technical precision"), "{prompt}");
        assert!(prompt.ends_with("---\nHelo wrld"), "{prompt}");

        // secret selection is refused before any LLM call, and the clipboard is restored
        let restored2 = Rc::new(RefCell::new(String::new()));
        let called = Rc::new(Cell::new(false));
        let reads = Rc::new(Cell::new(0));
        let reads_c = reads.clone();
        let restored_w2 = restored2.clone();
        let called_c = called.clone();
        let refused = transform_selection_core(
            "fix_grammar",
            Some("notepad"),
            move || {
                let n = reads_c.get();
                reads_c.set(n + 1);
                Ok(if n == 0 { "orig".to_string() } else { "api_key = abc123".to_string() })
            },
            move |text: &str| {
                *restored_w2.borrow_mut() = text.to_string();
                Ok(())
            },
            |_| json!({"status": "sent"}),
            |_| json!({"status": "typed"}),
            move |_| {
                called_c.set(true);
                json!({"text": "nope"})
            },
        );
        assert_eq!(refused["refused"], true);
        assert!(!called.get(), "secret text must never reach the LLM");
        assert_eq!(restored2.borrow().as_str(), "orig");

        // empty selection, LLM error and hotkey error paths
        let empty = transform_selection_core(
            "shorter",
            Some("notepad"),
            || Ok("   ".to_string()),
            |_| Ok(()),
            |_| json!({"status": "sent"}),
            |_| json!({"status": "typed"}),
            |_| json!({"text": "unused"}),
        );
        assert_eq!(empty["error"], "No text selected (clipboard unchanged). Highlight text first.");

        let reads = Rc::new(Cell::new(0));
        let reads_c = reads.clone();
        let llm_err = transform_selection_core(
            "shorter",
            Some("notepad"),
            move || {
                let n = reads_c.get();
                reads_c.set(n + 1);
                Ok(if n == 0 { "orig".to_string() } else { "some selection".to_string() })
            },
            |_| Ok(()),
            |_| json!({"status": "sent"}),
            |_| json!({"status": "typed"}),
            |_| json!({"error": "rate limited"}),
        );
        assert_eq!(llm_err["error"], "rate limited");

        let restored3 = Rc::new(RefCell::new(String::new()));
        let reads = Rc::new(Cell::new(0));
        let reads_c = reads.clone();
        let restored_w3 = restored3.clone();
        let hk_err = transform_selection_core(
            "shorter",
            Some("notepad"),
            move || {
                let n = reads_c.get();
                reads_c.set(n + 1);
                Ok(if n == 0 { "orig".to_string() } else { "sel".to_string() })
            },
            move |text: &str| {
                *restored_w3.borrow_mut() = text.to_string();
                Ok(())
            },
            |_| json!({"error": "hotkey blocked"}),
            |_| json!({"status": "typed"}),
            |_| json!({"text": "unused"}),
        );
        assert_eq!(hk_err["error"], "hotkey blocked");
        assert_eq!(restored3.borrow().as_str(), "orig");
    }

    #[test]
    fn chain_validates_shape_and_reports_partial_without_side_effects() {
        let tool = Act;
        let empty = tool.call(&json!({"action": "chain"})).expect("chain result");
        assert_eq!(empty["error"], "chain requires a non-empty actions list of act step dicts.");
        let empty2 = tool.call(&json!({"action": "chain", "actions": []})).expect("chain result");
        assert_eq!(empty2["error"], "chain requires a non-empty actions list of act step dicts.");
        let steps: Vec<Value> = (0..11).map(|i| json!({"action": "scroll", "amount": i})).collect();
        let too_many = tool
            .call(&json!({"action": "chain", "actions": steps}))
            .expect("chain result");
        assert_eq!(too_many["error"], "chain supports at most 10 steps (got 11).");

        // non-dict step -> partial result, no dispatch
        let partial = tool
            .call(&json!({"action": "chain", "actions": ["nope"]}))
            .expect("chain result");
        assert_eq!(partial["status"], "partial");
        assert_eq!(partial["completed"], 0);
        assert_eq!(partial["total"], 1);
        assert_eq!(partial["results"][0], json!({"step": 0, "error": "each chain step must be a dict"}));

        // nested chain is refused inside a chain
        let nested = tool
            .call(&json!({"action": "chain", "actions": [{"action": "chain", "actions": []}], "continue_on_error": true}))
            .expect("chain result");
        assert_eq!(nested["status"], "partial");
        assert_eq!(nested["results"][0], json!({"step": 0, "error": "nested chain is not allowed"}));

        // a step that only fails validation is reported inside the chain, not as Err
        let step_err = tool
            .call(&json!({"action": "chain", "actions": [{"action": "hotkey"}]}))
            .expect("chain result");
        assert_eq!(step_err["status"], "partial");
        assert_eq!(step_err["results"][0]["action"], "hotkey");
        assert_eq!(step_err["results"][0]["result"]["error"], "Hotkey string is empty.");
    }

    #[test]
    fn quotes_and_open_kind_helpers_match_python() {
        assert_eq!(quote_plus("hello world & more"), "hello+world+%26+more");
        assert_eq!(quote_plus("ทดสอบ"), "%E0%B8%97%E0%B8%94%E0%B8%AA%E0%B8%AD%E0%B8%9A");
        assert_eq!(quote_path("a b/c"), "a%20b/c");
        assert_eq!(quote_path("lofi hip hop"), "lofi%20hip%20hop");

        assert_eq!(validate_http_url("https://example.com/x").unwrap(), "https://example.com/x");
        assert!(validate_http_url("ftp://example.com").is_err());
        assert!(validate_http_url("https:///nohost").is_err());
        assert!(validate_http_url("http://exa mple.com").is_err());

        // app allowlist + aliases resolve without touching the filesystem
        assert_eq!(
            resolve_app_launch("chrome").map(|(id, _)| id),
            Some("chrome".to_string())
        );
        assert_eq!(
            resolve_app_launch("Google Chrome").map(|(id, _)| id),
            Some("chrome".to_string())
        );
        assert_eq!(
            resolve_app_launch("โครม").map(|(id, _)| id),
            Some("chrome".to_string())
        );
        assert_eq!(
            resolve_app_launch("spotify").map(|(_, cmd)| cmd),
            Some("spotify:".to_string())
        );
        assert!(resolve_app_launch("powershell").is_none());

        // open: missing target and bad kind are dict errors, no launcher spawn
        let tool = Act;
        let missing = tool.call(&json!({"action": "open"})).expect("open result");
        assert_eq!(missing["error"], "target is required (app name, song, URL, or search query).");
        let bad_kind = tool
            .call(&json!({"action": "open", "kind": "teleport", "target": "x"}))
            .expect("open result");
        assert_eq!(bad_kind["error"], "kind must be auto, app, music, url, or search.");
        let blocked = tool
            .call(&json!({"action": "open", "kind": "app", "target": "powershell"}))
            .expect("open result");
        assert!(blocked["error"].as_str().unwrap().contains("not in the safe desktop app list"));
    }

    #[test]
    fn helper_coercions_mirror_python() {
        assert_eq!(py_int(&json!(5)), Some(5));
        assert_eq!(py_int(&json!(5.9)), Some(5));
        assert_eq!(py_int(&json!(-2.7)), Some(-2));
        assert_eq!(py_int(&json!(true)), Some(1));
        assert_eq!(py_int(&json!(" 7 ")), Some(7));
        assert_eq!(py_int(&json!("7.5")), None);
        assert_eq!(py_int(&json!(null)), None);
        assert_eq!(py_float(&json!("2.5")), Some(2.5));
        assert_eq!(py_float(&json!(true)), Some(1.0));
        assert_eq!(py_float(&json!("abc")), None);
        assert_eq!(py_round(7.5), 8);
        assert_eq!(py_round(4.5), 4); // ties to even
        assert_eq!(py_round(2.5), 2);
        assert_eq!(py_round(2.4), 2);
        assert_eq!(floor_div(-199, 2), -100);
        assert_eq!(clamp_pct(&json!(55)), Some(55));
        assert_eq!(clamp_pct(&json!("55.5")), Some(56));
        assert_eq!(clamp_pct(&json!(150)), Some(100));
        assert_eq!(clamp_pct(&json!(-3)), Some(0));
        assert_eq!(clamp_pct(&json!("")), None);
        assert_eq!(clamp_pct(&json!(null)), None);
        assert_eq!(clamp_pct(&json!("loud")), None);
        assert_eq!(first_truthy_str(&json!({"target": "", "name": "Save"}), &["target", "name"]), "Save");
        assert_eq!(first_truthy_str(&json!({"target": 0, "name": "Save"}), &["target", "name"]), "Save");
        assert_eq!(first_truthy_str(&json!({}), &["target", "name"]), "");
        assert_eq!(clean_ctrl("  a\r\n\tb  "), "a b");
        assert_eq!(py_str(&json!(null)), "None");
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(12)), "12");
        assert_eq!(slug("Google Chrome!"), "google_chrome");
        assert_eq!(slug("???"), "app");
        assert_eq!(norm_text("  Foo   BAR "), "foo bar");
    }

    #[test]
    fn scripts_keep_param_first_and_utf8_preamble() {
        for script in [
            POINT_CLICK_PS,
            CLICK_PS,
            SCROLL_PS,
            DRAG_PS,
            TYPE_PS,
            COPY_PS,
            KEY_PS,
            LIST_WINDOWS_PS,
            ACTIVE_WINDOW_PS,
            FOCUS_PS,
            WINOP_PS,
            MONITORS_PS,
            AUDIO_PS,
            BRIGHTNESS_PS,
            REGISTRY_TOGGLE_PS,
            LOCK_SLEEP_PS,
            NOTIFY_PS,
            BATTERY_PS,
            LAUNCH_PS,
        ] {
            let prepped = ps_bridge::with_utf8_preamble(script);
            let first = prepped.trim_start().lines().next().unwrap_or("");
            assert!(first.starts_with("param("), "{first}");
            let second = prepped.trim_start().lines().nth(1).unwrap_or("");
            assert!(second.starts_with("[Console]::OutputEncoding"), "{second}");
        }
    }

    #[test]
    fn parse_last_json_line_uses_the_final_line_and_caps_errors() {
        let v = ps_bridge::parse_last_json_line("noise\r\n{\"a\":1}\r\n").expect("json");
        assert_eq!(v["a"], 1);
        let err = ps_bridge::parse_last_json_line(&"x".repeat(900)).expect_err("not json");
        assert_eq!(err.chars().count(), 400);
    }

    #[cfg(windows)]
    #[test]
    fn ps_file_bridge_round_trips_utf8_payload() {
        const ECHO_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
@{ text = [string]$cfg.text; n = [int]$cfg.n } | ConvertTo-Json -Compress
"#;
        let out = ps_file(ECHO_PS, &json!({"text": "ทดสอบ", "n": 4}), 15.0);
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["text"], "ทดสอบ");
        assert_eq!(out["n"], 4);
    }

    #[cfg(windows)]
    #[test]
    fn ps_file_bridge_reports_script_failure_as_error() {
        const BOOM_PS: &str = "param([string]$ArgFile)\nthrow 'boom'\n";
        let out = ps_file(BOOM_PS, &json!({}), 15.0);
        let err = out.get("error").and_then(|v| v.as_str()).unwrap_or("");
        assert!(!err.is_empty(), "{out}");
    }

    #[test]
    #[ignore = "needs a live desktop session"]
    fn windows_live_lists_visible_windows_with_process() {
        let out = Act.call(&json!({"action": "windows"})).expect("windows");
        assert_eq!(out["status"], "ok");
        let wins = out["windows"].as_array().expect("windows");
        assert_eq!(out["count"].as_u64().unwrap() as usize, wins.len());
        for w in wins {
            assert!(w["hwnd"].is_i64(), "{w}");
            assert!(w["title"].is_string(), "{w}");
            assert!(w["process"].is_string(), "{w}");
            assert_eq!(w["rect"].as_array().expect("rect").len(), 4, "{w}");
        }
    }

    #[test]
    #[ignore = "needs a live desktop session"]
    fn window_list_live_returns_status_ok() {
        let out = Act
            .call(&json!({"action": "window", "op": "list"}))
            .expect("window list");
        assert_eq!(out["status"], "ok");
        assert!(out["windows"].is_array(), "{out}");
    }

    #[test]
    #[ignore = "needs a live desktop session"]
    fn monitors_battery_and_audio_read_live() {
        let monitors = list_monitors();
        assert!(!monitors.is_empty(), "no monitors reported");
        assert_eq!(monitors[0].index, 1);
        assert!(monitors[0].bounds[2] > monitors[0].bounds[0]);

        let battery = battery_result();
        assert_eq!(battery["status"], "ok", "{battery}");
        assert_eq!(battery["op"], "battery");

        // pct = -1, mute_mode = -1 only reads the master volume (no change)
        let audio = ps_file(AUDIO_PS, &json!({"app": "", "pct": -1, "mute_mode": -1}), 30.0);
        let out = py_or_empty(audio.get("out"));
        assert!(out.contains('|'), "audio out: {out} / {audio}");
    }

    #[test]
    #[ignore = "needs a live desktop session"]
    fn winop_script_compiles_without_touching_a_window() {
        let v = ps_file(
            WINOP_PS,
            &json!({"op": "noop", "hwnd": 0, "x": 0, "y": 0, "w": 0, "h": 0, "alpha": 0}),
            20.0,
        );
        assert!(v.get("ok").is_some(), "{v}");
    }

    #[test]
    #[ignore = "needs PowerShell (parser-only, no side effects)"]
    fn every_shipped_script_parses_without_errors() {
        const PARSE_CHECK_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$errs = @()
foreach ($f in @($cfg.files)) {
  $tokens = $null
  $parseErrors = $null
  [System.Management.Automation.Language.Parser]::ParseFile([string]$f, [ref]$tokens, [ref]$parseErrors) | Out-Null
  if ($parseErrors -and $parseErrors.Count -gt 0) { $errs += ([string]$f + ": " + [string]$parseErrors[0].Message) }
}
@{ count = @($cfg.files).Count; errors = @($errs) } | ConvertTo-Json -Compress
"#;
        let dir = scratch_dir("parse");
        let mut files: Vec<String> = Vec::new();
        for (name, script) in [
            ("point_click", POINT_CLICK_PS),
            ("click", CLICK_PS),
            ("scroll", SCROLL_PS),
            ("drag", DRAG_PS),
            ("type", TYPE_PS),
            ("copy", COPY_PS),
            ("key", KEY_PS),
            ("list_windows", LIST_WINDOWS_PS),
            ("active_window", ACTIVE_WINDOW_PS),
            ("focus", FOCUS_PS),
            ("winop", WINOP_PS),
            ("monitors", MONITORS_PS),
            ("audio", AUDIO_PS),
            ("brightness", BRIGHTNESS_PS),
            ("registry_toggle", REGISTRY_TOGGLE_PS),
            ("lock_sleep", LOCK_SLEEP_PS),
            ("notify", NOTIFY_PS),
            ("battery", BATTERY_PS),
            ("launch", LAUNCH_PS),
            ("empty_trash", EMPTY_TRASH_PS),
            ("jpeg_from_png", JPEG_FROM_PNG_PS),
            ("region_jpeg", REGION_JPEG_PS),
        ] {
            let p = dir.join(format!("{name}.ps1"));
            let text = ps_bridge::with_utf8_preamble(script);
            let mut bytes = Vec::with_capacity(text.len() + 3);
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            bytes.extend_from_slice(text.as_bytes());
            std::fs::write(&p, bytes).expect("write script");
            files.push(p.to_string_lossy().to_string());
        }
        let out = ps_file(PARSE_CHECK_PS, &json!({"files": files}), 30.0);
        let errors = out.get("errors").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        assert!(errors.is_empty(), "parse errors: {errors:?} / {out}");
        assert_eq!(out["count"], 22);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
