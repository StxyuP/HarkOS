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
use fancy_regex::Regex;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct Screen;

impl Tool for Screen {
    fn name(&self) -> &'static str {
        "screen"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "screen", "description": "Screen/OS facts: window (active), list_windows, ui (elements), clipboard, clip_history, downloads, system, time. Screenshots are look.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["window", "list_windows", "ui", "clipboard", "clip_history", "downloads", "system", "time"]}, "mode": {"type": "STRING", "enum": ["window", "cursor", "desktop", "clipboard"]}, "query": {"type": "STRING"}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Screen and OS facts: window (active), list_windows, ui (element tree), clipboard, clip_history, downloads, system doctor, time (current clock/date — always call it, you have no clock). Screenshots are look."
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

fn home_dir() -> PathBuf {
    for key in ["USERPROFILE", "HOME"] {
        if let Ok(v) = std::env::var(key) {
            if !v.trim().is_empty() {
                return PathBuf::from(v);
            }
        }
    }
    std::env::temp_dir()
}

// ---------------------------------------------------------------------------
// time — pure Rust, mirroring datetime.now().astimezone().strftime("%A %d %B %Y, %H:%M:%S %Z")
// ---------------------------------------------------------------------------

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `%A %d %B %Y, %H:%M:%S %Z` with the English (C-locale) names Python's strftime emits.
fn format_time(
    year: i32,
    month: u32,
    day: u32,
    weekday: usize,
    hour: u32,
    minute: u32,
    second: u32,
    tz: &str,
) -> String {
    let wd = WEEKDAYS.get(weekday % 7).copied().unwrap_or("");
    let mon = MONTHS
        .get(month.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("");
    format!(
        "{wd} {day:02} {mon} {year:04}, {hour:02}:{minute:02}:{second:02} {tz}"
    )
}

fn current_time_string() -> String {
    #[cfg(windows)]
    {
        if let Some(s) = win_time::local_time_string() {
            return s;
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, mo, d, wd, h, mi, s) = civil_from_unix(secs);
    format_time(y, mo, d, wd, h, mi, s, "UTC")
}

/// Unix seconds (UTC) -> (year, month 1..12, day, weekday 0=Sunday, hour, minute, second).
fn civil_from_unix(secs: i64) -> (i32, u32, u32, usize, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    // 1970-01-01 was a Thursday (index 4 with Sunday = 0).
    let weekday = (days + 4).rem_euclid(7) as usize;
    (
        y,
        m,
        d,
        weekday,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 -> (year, month, day).
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

#[cfg(windows)]
mod win_time {
    use super::format_time;

    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    impl SystemTime {
        const fn zero() -> Self {
            Self {
                year: 0,
                month: 0,
                day_of_week: 0,
                day: 0,
                hour: 0,
                minute: 0,
                second: 0,
                milliseconds: 0,
            }
        }
    }

    /// Win32 `TIME_ZONE_INFORMATION` (kernel32) — same layout as the C struct.
    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: SystemTime,
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: SystemTime,
        daylight_bias: i32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(lp_system_time: *mut SystemTime);
        fn GetTimeZoneInformation(lp_time_zone_information: *mut TimeZoneInformation) -> u32;
    }

    /// Local clock plus the Windows-localized zone name: Python's `%Z` on Windows comes
    /// from GetTimeZoneInformation's StandardName/DaylightName (e.g. Thai on a Thai UI).
    pub fn local_time_string() -> Option<String> {
        let mut st = SystemTime::zero();
        let mut tz = TimeZoneInformation {
            bias: 0,
            standard_name: [0; 32],
            standard_date: SystemTime::zero(),
            standard_bias: 0,
            daylight_name: [0; 32],
            daylight_date: SystemTime::zero(),
            daylight_bias: 0,
        };
        // SAFETY: both pointers are valid, aligned, uniquely borrowed stack structs
        // whose layout matches the Win32 definitions above.
        let zone_id = unsafe {
            GetLocalTime(&mut st);
            GetTimeZoneInformation(&mut tz)
        };
        if st.year == 0 || !(1..=12).contains(&st.month) || st.day == 0 {
            return None;
        }
        // TIME_ZONE_ID_DAYLIGHT == 2; everything else reports the standard name.
        let raw_name = if zone_id == 2 {
            &tz.daylight_name
        } else {
            &tz.standard_name
        };
        let name = wide_to_string(raw_name);
        Some(format_time(
            st.year as i32,
            st.month as u32,
            st.day as u32,
            st.day_of_week as usize % 7,
            st.hour as u32,
            st.minute as u32,
            st.second as u32,
            &name,
        ))
    }

    fn wide_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }
}

// ---------------------------------------------------------------------------
// PowerShell bridge (port of hark/tools/desktop_input.py `_ps_file`)
// ---------------------------------------------------------------------------

/// Windows PowerShell 5.1 writes stdout in the console code page (CP874 here), which
/// turns Thai UI labels into replacement characters, so the child is told to emit UTF-8.
const PS_UTF8_PREAMBLE: &str = "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n";

/// `param()` must stay the script's first statement, so the encoding lines go right
/// after it (or at the top when the script has no param block).
fn with_utf8_preamble(script_body: &str) -> String {
    let stripped = script_body.trim_start();
    if stripped.starts_with("param") {
        let lead_len = script_body.len() - stripped.len();
        let lead = &script_body[..lead_len];
        match stripped.find('\n') {
            Some(i) => format!(
                "{}{}\n{}{}",
                lead,
                &stripped[..i],
                PS_UTF8_PREAMBLE,
                &stripped[i + 1..]
            ),
            None => format!("{}{}\n{}", lead, stripped, PS_UTF8_PREAMBLE),
        }
    } else {
        format!("{}{}", PS_UTF8_PREAMBLE, script_body)
    }
}

/// Parse the last stdout line as JSON (PowerShell emits one JSON line after any noise).
fn parse_last_json_line(raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    let last = raw.lines().last().unwrap_or("").trim();
    match serde_json::from_str::<Value>(last) {
        Ok(v) => Ok(v),
        Err(_) => Err(cap_chars(raw, 400)),
    }
}

fn unique_scratch_name() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("hark-ps-{}-{}-{}", std::process::id(), n, nanos)
}

/// Bases tried in order: `HARK_PS_TMP`, the OS temp dir, then the crate's `target/tmp`
/// (this host's system temp dir refuses directory creation from the cargo test binary).
fn scratch_candidates() -> Vec<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("HARK_PS_TMP") {
        if !v.is_empty() {
            bases.push(PathBuf::from(v));
        }
    }
    bases.push(std::env::temp_dir());
    bases.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp"),
    );
    bases
}

fn make_scratch_dir() -> Result<PathBuf, String> {
    let name = unique_scratch_name();
    let mut last_err = String::new();
    for base in scratch_candidates() {
        let dir = base.join(&name);
        match std::fs::create_dir_all(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!(
        "PowerShell launch failed: could not create scratch dir: {last_err}"
    ))
}

struct PsRun {
    stdout: String,
    stderr: String,
}

/// Spawn the process hidden, read both pipes on threads so a grandchild holding a pipe
/// cannot block the caller past the deadline, and kill it on timeout.
fn run_ps_process(argv: &[String], timeout_s: f64, temp_dir: Option<&Path>) -> Result<PsRun, String> {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = temp_dir {
        // Add-Type compiles its C# helper through %TEMP%; point the child at our own
        // writable scratch dir because this host's system temp dir can refuse writes.
        cmd.env("TEMP", dir).env("TMP", dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + Duration::from_secs_f64(timeout_s.max(0.0));
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("PowerShell timed out after {:.0}s", timeout_s));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("PowerShell launch failed: {e}")),
        }
    }
    let out = out_handle.join().unwrap_or_default();
    let err = err_handle.join().unwrap_or_default();
    Ok(PsRun {
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    })
}

fn ps_file(script_body: &str, payload: &Value, timeout: f64) -> Value {
    match ps_file_try(script_body, payload, timeout) {
        Ok(v) => v,
        Err(e) => json!({"error": e}),
    }
}

fn ps_file_try(script_body: &str, payload: &Value, timeout: f64) -> Result<Value, String> {
    let dir = make_scratch_dir()?;
    let res = ps_file_in(&dir, script_body, payload, timeout);
    let _ = std::fs::remove_dir_all(&dir);
    res
}

fn ps_file_in(dir: &Path, script_body: &str, payload: &Value, timeout: f64) -> Result<Value, String> {
    let ps1 = dir.join("run.ps1");
    let argf = dir.join("args.json");
    let text = with_utf8_preamble(script_body);
    let mut bytes = Vec::with_capacity(text.len() + 3);
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]); // utf-8-sig, as Python writes it
    bytes.extend_from_slice(text.as_bytes());
    std::fs::write(&ps1, bytes).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let args_json =
        serde_json::to_string(payload).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    std::fs::write(&argf, args_json.as_bytes())
        .map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let argv = vec![
        "powershell".to_string(),
        "-NoProfile".to_string(),
        "-NonInteractive".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-File".to_string(),
        ps1.to_string_lossy().to_string(),
        argf.to_string_lossy().to_string(),
    ];
    let run = run_ps_process(&argv, timeout, Some(dir))?;
    let raw = run.stdout.trim();
    if raw.is_empty() {
        let err = run.stderr.trim();
        return Err(if err.is_empty() {
            "PowerShell returned nothing".to_string()
        } else {
            cap_chars(err, 400)
        });
    }
    parse_last_json_line(raw)
}

// ---------------------------------------------------------------------------
// PowerShell scripts
// ---------------------------------------------------------------------------

/// Active foreground window `{hwnd, title, rect}` (vision.get_active_window_info).
const WINDOW_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class HarkWinInfo {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextLengthW(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int n);
  public static string[] Active() {
    IntPtr hwnd = GetForegroundWindow();
    if (hwnd == IntPtr.Zero) {
      int sw = GetSystemMetrics(0); if (sw <= 0) sw = 1920;
      int sh = GetSystemMetrics(1); if (sh <= 0) sh = 1080;
      return new string[] { "0", "", "0", "0", sw.ToString(), sh.ToString() };
    }
    int n = GetWindowTextLengthW(hwnd);
    var sb = new StringBuilder(n + 1);
    if (n > 0) GetWindowTextW(hwnd, sb, n + 1);
    RECT r;
    GetWindowRect(hwnd, out r);
    return new string[] { hwnd.ToInt64().ToString(), sb.ToString().Trim(), r.Left.ToString(), r.Top.ToString(), r.Right.ToString(), r.Bottom.ToString() };
  }
}
"@
$r = [HarkWinInfo]::Active()
@{ hwnd = [long]$r[0]; title = $r[1]; rect = @([int]$r[2], [int]$r[3], [int]$r[4], [int]$r[5]) } | ConvertTo-Json -Compress
"#;

/// Visible top-level windows (desktop.list_windows), fields `hwnd,title,pid,rect`.
const LIST_WINDOWS_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$includeEmpty = [bool]$cfg.include_empty
Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class HarkWinList {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextLengthW(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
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
      rows.Add(hWnd.ToInt64().ToString() + "\t" + pid.ToString() + "\t" + r.Left.ToString() + "\t" + r.Top.ToString() + "\t" + r.Right.ToString() + "\t" + r.Bottom.ToString() + "\t" + title);
      return true;
    }, IntPtr.Zero);
    return rows;
  }
}
"@
$rows = [HarkWinList]::List($includeEmpty)
$out = New-Object System.Collections.Generic.List[object]
foreach ($line in $rows) {
  $parts = $line -split "`t", 7
  $out.Add([pscustomobject]@{ hwnd = [long]$parts[0]; title = $parts[6]; pid = [int]$parts[1]; rect = @([int]$parts[2], [int]$parts[3], [int]$parts[4], [int]$parts[5]) })
}
@{ windows = @($out.ToArray()); count = $out.Count } | ConvertTo-Json -Compress -Depth 4
"#;

/// Clipboard plain text via System.Windows.Forms (Windows PowerShell 5.1 is STA);
/// retries a busy clipboard four times with 20 ms gaps, like desktop_local._get_clipboard_text.
const CLIPBOARD_PS: &str = r#"
param([string]$ArgFile)
Add-Type -AssemblyName System.Windows.Forms
$ok = $false
$text = ""
for ($i = 0; $i -lt 4; $i++) {
  try {
    $text = [System.Windows.Forms.Clipboard]::GetText()
    if ($null -eq $text) { $text = "" }
    $ok = $true
    break
  } catch {
    if ($i -lt 3) { Start-Sleep -Milliseconds 20 }
  }
}
if (-not $ok) { @{ error = 'Clipboard is busy.' } | ConvertTo-Json -Compress; exit 0 }
@{ text = $text } | ConvertTo-Json -Compress
"#;

/// Verbatim copy of hark/tools/desktop_input.py `_UI_TREE_PS`: visible, non-password
/// elements of the focused window via Windows UI Automation.
const UI_TREE_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$limit = [int]$cfg.limit
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkWin32 {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
}
"@
$hwnd = [HarkWin32]::GetForegroundWindow()
if ($hwnd -eq [IntPtr]::Zero) { '[]'; exit 0 }
$root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
if ($null -eq $root) { '[]'; exit 0 }
$all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
$wanted = @('Button','Text','Edit','TabItem','MenuItem','Hyperlink','ListItem','Document')
$out = New-Object System.Collections.Generic.List[object]
foreach ($el in $all) {
    if ($out.Count -ge $limit) { break }
    try {
        $cur = $el.Current
        if ($cur.IsOffscreen -or $cur.IsPassword) { continue }
        $role = $cur.ControlType.ProgrammaticName -replace '^ControlType\.',''
        if ($wanted -notcontains $role) { continue }
        $name = [string]$cur.Name
        if ([string]::IsNullOrWhiteSpace($name)) { continue }
        $name = ($name -replace '\s+',' ').Trim()
        if ($name.Length -gt 120) { $name = $name.Substring(0, 120) }
        $out.Add([pscustomobject]@{ role = $role; name = $name })
    } catch {}
}
ConvertTo-Json -Compress -InputObject @($out | ForEach-Object { $_ }) -Depth 3
"#;

// ---------------------------------------------------------------------------
// secret clipboard guard (win_system._SECRET_CLIP_RE)
// ---------------------------------------------------------------------------

const SECRET_CLIP_PATTERN: &str = r"(?i)(?:sk-[A-Za-z0-9]{16,}|AIza[0-9A-Za-z\-_]{25,}|gh[pousr]_[A-Za-z0-9]{20,}|-----BEGIN [A-Z ]*PRIVATE KEY-----|xox[baprs]-[A-Za-z0-9\-]{12,}|\b(?:api_key|password|secret_key)\s*[=:]\s*\S+)";

fn secret_clip_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(SECRET_CLIP_PATTERN).expect("secret clipboard pattern compiles"))
}

fn is_secret_text(text: &str) -> bool {
    secret_clip_re().is_match(text).unwrap_or(false)
}

// ---------------------------------------------------------------------------
// window / list_windows / ui / clipboard handlers
// ---------------------------------------------------------------------------

fn normalize_rect(val: Option<&Value>) -> Vec<i64> {
    let mut rect: Vec<i64> = Vec::with_capacity(4);
    if let Some(Value::Array(items)) = val {
        for item in items.iter().take(4) {
            rect.push(match item {
                Value::Number(n) => n
                    .as_i64()
                    .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
                    .unwrap_or(0),
                _ => 0,
            });
        }
    }
    while rect.len() < 4 {
        rect.push(0);
    }
    rect
}

fn normalize_window(row: &Value) -> Value {
    let hwnd = row.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let title = row
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let pid = row.get("pid").and_then(|v| v.as_i64()).unwrap_or(0);
    let rect = normalize_rect(row.get("rect"));
    json!({"hwnd": hwnd, "title": title, "pid": pid, "rect": rect})
}

/// Accept the array PowerShell emits, a lone object (single-element unwrap), or nothing.
fn normalize_windows(val: Option<&Value>) -> Vec<Value> {
    match val {
        Some(Value::Array(items)) => items.iter().map(normalize_window).collect(),
        Some(Value::Object(_)) => vec![normalize_window(val.expect("object"))],
        _ => Vec::new(),
    }
}

fn active_window_info() -> Value {
    ps_file(WINDOW_PS, &json!({}), 15.0)
}

fn active_window_title() -> String {
    let info = active_window_info();
    if info.get("error").is_some() {
        return String::new();
    }
    info.get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn window_result() -> Value {
    let info = active_window_info();
    if let Some(err) = info.get("error") {
        let msg = err.as_str().map(|s| s.to_string()).unwrap_or_else(|| err.to_string());
        return json!({"error": format!("Could not read active window: {msg}")});
    }
    let hwnd = info.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let title = info
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let rect = normalize_rect(info.get("rect"));
    let window = if title.is_empty() {
        "(none)".to_string()
    } else {
        title.clone()
    };
    json!({"status": "ok", "window": window, "hwnd": hwnd, "title": title, "rect": rect})
}

fn list_windows_result(include_empty: bool) -> Value {
    let raw = ps_file(LIST_WINDOWS_PS, &json!({"include_empty": include_empty}), 15.0);
    if let Some(err) = raw.get("error") {
        return json!({"error": err});
    }
    let windows = normalize_windows(raw.get("windows"));
    let count = windows.len();
    json!({"status": "ok", "windows": windows, "count": count})
}

/// Python `_clean_tree`: visible, non-secret elements, one per role+name.
fn clean_tree(rows: &Value, limit: usize) -> Vec<Value> {
    let mut clean: Vec<Value> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let Some(items) = rows.as_array() else {
        return clean;
    };
    for row in items {
        let Some(obj) = row.as_object() else {
            continue;
        };
        let role = cap_chars(&py_str_or_empty(obj.get("role")), 30);
        let name = cap_chars(&py_str_or_empty(obj.get("name")).trim().to_string(), 120);
        if name.is_empty() || is_secret_text(&name) {
            continue;
        }
        let key = (role.clone(), name.clone());
        if seen.insert(key) {
            let mut item = json!({"role": role, "name": name});
            let ident = cap_chars(&py_str_or_empty(obj.get("id")).trim().to_string(), 80);
            if !ident.is_empty() {
                item["id"] = json!(ident);
            }
            clean.push(item);
        }
    }
    clean.truncate(limit);
    clean
}

/// `ui`: active window title + the UI Automation tree of the focused window.
fn ui_result(limit: Option<i64>) -> Value {
    let limit = limit.unwrap_or(40).clamp(5, 80) as usize;
    let title = active_window_title();
    let window = if title.is_empty() {
        "(none)".to_string()
    } else {
        title
    };
    let raw = ps_file(UI_TREE_PS, &json!({"limit": limit}), 15.0);
    if let Some(err) = raw.get("error") {
        return json!({"status": "ok", "window": window, "elements": [], "error": err});
    }
    let clean = clean_tree(&raw, limit);
    let count = clean.len();
    json!({"status": "ok", "window": window, "elements": clean, "count": count})
}

/// `clipboard`: read plain text, refuse secrets, cap at 4000 chars (desktop_local.read_clipboard).
fn clipboard_result() -> Value {
    let raw = ps_file(CLIPBOARD_PS, &json!({}), 10.0);
    if let Some(err) = raw.get("error") {
        let msg = err.as_str().map(|s| s.to_string()).unwrap_or_else(|| err.to_string());
        return json!({"error": format!("Could not read clipboard: {msg}")});
    }
    let text = raw
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return json!({"status": "empty", "text": ""});
    }
    if is_secret_text(&text) {
        return json!({"refused": true, "layer": "secrets", "reason": "clipboard looks like a key or secret"});
    }
    let limit = 4000usize;
    let chars = text.chars().count();
    let truncated = chars > limit;
    let preview: String = text.chars().take(limit).collect();
    // The Python build feeds clip_history from its passive clipboard watcher; with no
    // watcher thread here, a successful read is what records into the persisted ring.
    let _ = record_clipboard_at(&default_clip_history_path(), &text);
    json!({"status": "ok", "chars": chars, "truncated": truncated, "text": preview})
}

// ---------------------------------------------------------------------------
// downloads — pure std::fs port of win_system.recent_downloads
// ---------------------------------------------------------------------------

const PARTIAL_SUFFIXES: [&str; 3] = [".crdownload", ".part", ".tmp"];

fn recent_downloads(limit: i64, query: &str, root: &Path) -> Value {
    if !root.is_dir() {
        return json!({"error": format!("Downloads folder not found: {}", root.display())});
    }
    let lim = if limit == 0 { 10 } else { limit.clamp(1, 30) } as usize;
    let q = query.trim().to_lowercase();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let entries = match std::fs::read_dir(root) {
        Ok(it) => it,
        Err(exc) => return json!({"error": format!("Could not list Downloads: {exc}")}),
    };
    let mut rows: Vec<(f64, Value)> = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() || name.starts_with('.') || name.to_lowercase() == "desktop.ini" {
            continue;
        }
        let lower = name.to_lowercase();
        if !q.is_empty() && !lower.contains(&q) {
            continue;
        }
        // follow_symlinks=False: a symlink is not a file here.
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let suffix = Path::new(&name)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        let ago = (now - mtime).max(0.0).round() as i64;
        rows.push((
            mtime,
            json!({
                "name": name,
                "path": entry.path().to_string_lossy().to_string(),
                "size_bytes": meta.len(),
                "modified_ago_sec": ago,
                "in_progress": PARTIAL_SUFFIXES.contains(&suffix.as_str()),
            }),
        ));
    }
    rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let files: Vec<Value> = rows.into_iter().take(lim).map(|r| r.1).collect();
    let count = files.len();
    json!({
        "status": "ok",
        "dir": root.to_string_lossy().to_string(),
        "count": count,
        "files": files,
    })
}

// ---------------------------------------------------------------------------
// clip_history — ring buffer persisted to screen_clip_history.json
// (win_system.record_clipboard / get_clip_history)
// ---------------------------------------------------------------------------

const CLIP_HISTORY_MAX: usize = 20;
const CLIP_TEXT_MAX_CHARS: usize = 1500;

/// `$HARK_HOME/screen_clip_history.json` when HARK_HOME is set, else
/// `<temp>/hark/screen_clip_history.json`. Resolved only in `call()`; every helper
/// takes the path so tests point at a scratch directory.
fn default_clip_history_path() -> PathBuf {
    match std::env::var_os("HARK_HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join("screen_clip_history.json"),
        _ => std::env::temp_dir()
            .join("hark")
            .join("screen_clip_history.json"),
    }
}

fn unix_now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Python `round(x, digits)` (ties to even) for the rounded float fields.
fn round_to(x: f64, digits: i32) -> f64 {
    let p = 10f64.powi(digits);
    (x * p).round_ties_even() / p
}

/// Newest-first rows from the JSON file; missing or corrupt files read as empty.
fn load_clip_history(path: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(items)) => items
            .into_iter()
            .filter(|v| v.is_object())
            .take(CLIP_HISTORY_MAX)
            .collect(),
        _ => Vec::new(),
    }
}

fn save_clip_history(path: &Path, items: &[Value]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(items) {
        let _ = std::fs::write(path, text);
    }
}

/// Python `record_clipboard`: skip blank/secret text, drop a repeat of the newest
/// entry, clip the stored text at 1500 chars (`chars` keeps the full length), keep
/// the newest 20, newest first, and persist.
fn record_clipboard_at(path: &Path, text: &str) -> bool {
    if text.trim().is_empty() || is_secret_text(text) {
        return false;
    }
    let clip = cap_chars(text, CLIP_TEXT_MAX_CHARS);
    let mut items = load_clip_history(path);
    if items
        .first()
        .and_then(|v| v.get("text"))
        .and_then(|v| v.as_str())
        == Some(clip.as_str())
    {
        return false;
    }
    let row = json!({
        "text": clip,
        "chars": text.chars().count(),
        "at": round_to(unix_now_secs(), 2),
    });
    items.insert(0, row);
    items.truncate(CLIP_HISTORY_MAX);
    save_clip_history(path, &items);
    true
}

/// Python `get_clip_history(limit)`: `limit or 10`, clamped to 1..=20.
fn get_clip_history_at(path: &Path, limit: i64) -> Value {
    let lim = if limit == 0 { 10 } else { limit.clamp(1, 20) } as usize;
    let items: Vec<Value> = load_clip_history(path).into_iter().take(lim).collect();
    let count = items.len();
    json!({"status": "ok", "count": count, "items": items})
}

// ---------------------------------------------------------------------------
// system — win_system.system_doctor: RAM/disk/uptime, monitors, top RAM processes
// ---------------------------------------------------------------------------

/// Python `system_doctor(limit)`: `limit or 8` clamped to 1..=20.
fn system_result(limit: i64) -> Value {
    let lim = if limit == 0 { 8 } else { limit.clamp(1, 20) } as usize;
    let monitors = monitors_json();
    #[cfg(not(windows))]
    {
        let _ = lim;
        json!({
            "status": "ok",
            "monitors": monitors,
            "note": "Windows metrics unavailable on this OS.",
        })
    }
    #[cfg(windows)]
    {
        let mut data = serde_json::Map::new();
        data.insert("status".to_string(), json!("ok"));
        data.insert("monitors".to_string(), json!(monitors));
        for (key, value) in memory_and_disk() {
            data.insert(key.to_string(), json!(value));
        }
        match top_ram_processes(lim) {
            Ok(rows) => {
                data.insert("top_ram".to_string(), json!(rows));
            }
            Err(err) => {
                data.insert("top_ram".to_string(), json!([]));
                data.insert("top_ram_error".to_string(), json!(err));
            }
        }
        Value::Object(data)
    }
}

#[cfg(windows)]
fn memory_and_disk() -> Vec<(&'static str, f64)> {
    let mut out: Vec<(&'static str, f64)> = Vec::new();
    let gb = 1024.0f64 * 1024.0 * 1024.0 * 1024.0;
    if let Some(ms) = win_sys::memory_status() {
        let total = round_to(ms.total_phys as f64 / gb, 2);
        let free = round_to(ms.avail_phys as f64 / gb, 2);
        out.push(("ram_total_gb", total));
        out.push(("ram_free_gb", free));
        out.push(("ram_used_gb", round_to(total - free, 2)));
        out.push(("ram_pct", ms.memory_load as f64));
    }
    let drive = std::env::var("SystemDrive")
        .ok()
        .map(|s| s.trim().trim_end_matches('\\').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "C:".to_string());
    if let Some((total, free)) = win_sys::disk_usage(&format!("{drive}\\")) {
        out.push(("disk_total_gb", round_to(total as f64 / gb, 1)));
        out.push(("disk_free_gb", round_to(free as f64 / gb, 1)));
    }
    out.push((
        "uptime_hours",
        round_to(win_sys::tick_count_ms() as f64 / 3_600_000.0, 1),
    ));
    out
}

/// Parse `tasklist /FO CSV /NH` rows into `{name, pid, ram_mb}`, biggest RAM first
/// (Python `_fast_top_ram_processes`). Pure so tests can feed sample output.
fn parse_tasklist_csv(stdout: &str, limit: usize) -> Vec<Value> {
    let mut rows: Vec<(f64, Value)> = Vec::new();
    for line in stdout.lines() {
        let cols: Vec<&str> = line
            .split("\",\"")
            .map(|c| c.trim_matches('"'))
            .collect();
        if cols.len() < 5 {
            continue;
        }
        let first = cols[0];
        let name = first.strip_suffix(".exe").unwrap_or(first);
        let name = name.strip_suffix(".EXE").unwrap_or(name);
        let pid: i64 = cols[1].trim().parse().unwrap_or(0);
        let digits: String = cols[4].chars().filter(|c| c.is_ascii_digit()).collect();
        let ram_mb = match digits.parse::<f64>() {
            Ok(kb) => round_to(kb / 1024.0, 1),
            Err(_) => 0.0,
        };
        rows.push((ram_mb, json!({"name": name, "pid": pid, "ram_mb": ram_mb})));
    }
    rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    rows.into_iter().take(limit).map(|r| r.1).collect()
}

/// Run a console program hidden, capture stdout as UTF-8 (lossy), kill past `timeout`.
/// Returns `Ok("")` for a non-zero exit, like the Python `returncode != 0: return []`.
#[cfg(windows)]
fn run_capture(argv: &[&str], timeout: Duration) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut pipe = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().unwrap_or_default();
                if !status.success() {
                    return Ok(String::new());
                }
                return Ok(String::from_utf8_lossy(&out).into_owned());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err(format!("{} timed out", argv[0]));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(windows)]
fn top_ram_processes(limit: usize) -> Result<Vec<Value>, String> {
    let stdout = run_capture(&["tasklist", "/FO", "CSV", "/NH"], Duration::from_secs(4))?;
    Ok(parse_tasklist_csv(&stdout, limit))
}

/// win_windows.list_monitors rows with their 1-based `index`.
fn monitors_json() -> Vec<Value> {
    #[cfg(windows)]
    {
        win_sys::list_monitors()
            .into_iter()
            .enumerate()
            .map(|(i, m)| {
                json!({
                    "primary": m.primary,
                    "bounds": m.bounds,
                    "work": m.work,
                    "width": m.width,
                    "height": m.height,
                    "index": i + 1,
                })
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
mod win_sys {
    use std::ffi::c_void;

    #[repr(C)]
    #[allow(dead_code)]
    pub struct MemoryStatusEx {
        pub length: u32,
        pub memory_load: u32,
        pub total_phys: u64,
        pub avail_phys: u64,
        pub total_page_file: u64,
        pub avail_page_file: u64,
        pub total_virtual: u64,
        pub avail_virtual: u64,
        pub avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct MonitorInfo {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
    }

    pub struct MonitorRow {
        pub primary: bool,
        pub bounds: [i32; 4],
        pub work: [i32; 4],
        pub width: i32,
        pub height: i32,
    }

    type MonitorEnumProc =
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Rect, isize) -> i32;

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
        fn GetTickCount64() -> u64;
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumDisplayMonitors(
            hdc: *mut c_void,
            lprc_clip: *mut Rect,
            lpfn_enum: MonitorEnumProc,
            dw_data: isize,
        ) -> i32;
        fn GetMonitorInfoW(hmonitor: *mut c_void, lpmi: *mut MonitorInfo) -> i32;
    }

    pub fn memory_status() -> Option<MemoryStatusEx> {
        let mut ms = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        // SAFETY: `ms` is a valid, aligned, uniquely borrowed MEMORYSTATUSEX with
        // dwLength set to its own size.
        let ok = unsafe { GlobalMemoryStatusEx(&mut ms) };
        if ok != 0 {
            Some(ms)
        } else {
            None
        }
    }

    pub fn tick_count_ms() -> u64 {
        // SAFETY: no arguments, no pointers.
        unsafe { GetTickCount64() }
    }

    /// Total bytes and free bytes on the volume rooted at `root` (e.g. `C:\`).
    pub fn disk_usage(root: &str) -> Option<(u64, u64)> {
        let mut wide: Vec<u16> = root.encode_utf16().collect();
        wide.push(0);
        let (mut free_to_caller, mut total, mut free_total) = (0u64, 0u64, 0u64);
        // SAFETY: the path is NUL-terminated and all out-pointers are valid, aligned
        // stack u64s.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_to_caller,
                &mut total,
                &mut free_total,
            )
        };
        if ok != 0 {
            Some((total, free_total))
        } else {
            None
        }
    }

    unsafe extern "system" fn monitor_cb(
        hmon: *mut c_void,
        _hdc: *mut c_void,
        _lprect: *mut Rect,
        lparam: isize,
    ) -> i32 {
        // SAFETY: lparam is the &mut Vec<MonitorRow> passed by list_monitors, which
        // stays alive for the whole synchronous EnumDisplayMonitors call.
        let rows = &mut *(lparam as *mut Vec<MonitorRow>);
        let mut mi = MonitorInfo {
            cb_size: std::mem::size_of::<MonitorInfo>() as u32,
            rc_monitor: Rect::default(),
            rc_work: Rect::default(),
            dw_flags: 0,
        };
        if GetMonitorInfoW(hmon, &mut mi) != 0 {
            let b = mi.rc_monitor;
            let w = mi.rc_work;
            rows.push(MonitorRow {
                primary: (mi.dw_flags & 1) != 0,
                bounds: [b.left, b.top, b.right, b.bottom],
                work: [w.left, w.top, w.right, w.bottom],
                width: b.right - b.left,
                height: b.bottom - b.top,
            });
        }
        1
    }

    /// win_windows.list_monitors: active monitors, primary first, then left-to-right.
    pub fn list_monitors() -> Vec<MonitorRow> {
        let mut rows: Vec<MonitorRow> = Vec::new();
        // SAFETY: EnumDisplayMonitors is synchronous and only writes through the
        // callback's lparam, which points at `rows` for the duration of the call.
        unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                monitor_cb,
                &mut rows as *mut Vec<MonitorRow> as isize,
            );
        }
        rows.sort_by_key(|m| (if m.primary { 0 } else { 1 }, m.bounds[0], m.bounds[1]));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scratch dir under the crate's target dir: this host's system temp dir refuses
    /// directory creation from the cargo test binary.
    fn scratch_dir(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("screen-tests-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn time_returns_python_shaped_clock_string() {
        let tool = Screen;
        let out = tool.call(&json!({"action": "time"})).expect("time");
        assert_eq!(out["status"], "ok");
        let t = out["time"].as_str().expect("time string");
        let re = Regex::new(
            r"^(Sunday|Monday|Tuesday|Wednesday|Thursday|Friday|Saturday) \d{2} (January|February|March|April|May|June|July|August|September|October|November|December) \d{4}, \d{2}:\d{2}:\d{2}",
        )
        .expect("time regex");
        assert!(re.is_match(t).unwrap_or(false), "{t}");
        let (date, clock) = t.split_once(", ").expect("comma between date and clock");
        let year: i32 = date.rsplit(' ').next().unwrap().parse().expect("year");
        assert!(year >= 2024, "year {year}");
        let hms: Vec<&str> = clock.split(':').collect();
        assert_eq!(hms.len(), 3, "{clock}");
        assert!(hms[0].parse::<u32>().unwrap() < 24);
        assert!(hms[1].parse::<u32>().unwrap() < 60);
        assert!(hms[2].split(' ').next().unwrap().parse::<u32>().unwrap() < 60);
    }

    #[test]
    fn format_time_matches_python_strftime_layout() {
        assert_eq!(
            format_time(2026, 12, 17, 4, 23, 29, 41, "SE Asia Standard Time"),
            "Thursday 17 December 2026, 23:29:41 SE Asia Standard Time"
        );
        // zero-padded day / clock, single-digit month
        assert_eq!(
            format_time(2026, 1, 5, 1, 9, 3, 7, "UTC"),
            "Monday 05 January 2026, 09:03:07 UTC"
        );
    }

    #[test]
    fn civil_from_unix_matches_known_dates() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 4, 0, 0, 0));
        assert_eq!(civil_from_unix(1_000_000_000), (2001, 9, 9, 0, 1, 46, 40));
        assert_eq!(civil_from_unix(1_797_524_981), (2026, 12, 17, 4, 16, 29, 41));
        // negative seconds (pre-epoch) stay well-formed
        let (y, m, d, _, _, _, _) = civil_from_unix(-86_400);
        assert_eq!((y, m, d), (1969, 12, 31));
    }

    #[test]
    fn utf8_preamble_lands_right_after_param() {
        let body = "\nparam([string]$ArgFile)\n$cfg = 1\n";
        let out = with_utf8_preamble(body);
        assert!(
            out.starts_with("\nparam([string]$ArgFile)\n[Console]::OutputEncoding"),
            "{out}"
        );
        assert!(
            out.contains("$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n$cfg = 1\n"),
            "{out}"
        );
        let plain = with_utf8_preamble("Get-Date\n");
        assert!(plain.starts_with("[Console]::OutputEncoding"), "{plain}");
        assert!(plain.ends_with("Get-Date\n"), "{plain}");
        // every shipped script keeps param() as the first statement
        for script in [WINDOW_PS, LIST_WINDOWS_PS, CLIPBOARD_PS, UI_TREE_PS] {
            let prepped = with_utf8_preamble(script);
            let first = prepped.trim_start().lines().next().unwrap_or("");
            assert!(first.starts_with("param("), "{first}");
            let second = prepped.trim_start().lines().nth(1).unwrap_or("");
            assert!(second.starts_with("[Console]::OutputEncoding"), "{second}");
        }
    }

    #[test]
    fn parse_last_json_line_uses_the_final_line_and_caps_errors() {
        let v = parse_last_json_line("noise\r\n{\"a\":1}\r\n").expect("json");
        assert_eq!(v["a"], 1);
        let err = parse_last_json_line(&"x".repeat(900)).expect_err("not json");
        assert_eq!(err.chars().count(), 400);
    }

    #[test]
    fn clean_tree_dedupes_drops_secrets_and_caps_fields() {
        let long_name = format!("{}tail", "n".repeat(130));
        let rows = json!([
            {"role": "Button", "name": "  Save  "},
            {"role": "Button", "name": "Save"},
            {"role": "Button", "name": "password=hunter2"},
            {"role": "Button", "name": "   "},
            {"role": "Edit", "name": long_name, "id": "  el-1  "},
            {"role": 7, "name": "Numeric role"},
            {"role": 0, "name": "Zero role"},
            "not an object",
            {"role": "Button", "name": "Third"},
            {"role": "Button", "name": "Fourth"}
        ]);
        let clean = clean_tree(&rows, 4);
        assert_eq!(clean.len(), 4);
        assert_eq!(clean[0], json!({"role": "Button", "name": "Save"}));
        assert_eq!(clean[1]["role"], "Edit");
        assert_eq!(clean[1]["name"].as_str().unwrap().chars().count(), 120);
        assert_eq!(clean[1]["id"], "el-1");
        assert_eq!(clean[2], json!({"role": "7", "name": "Numeric role"}));
        // Python `str(0 or "")` is empty, so the zero role is ""
        assert_eq!(clean[3], json!({"role": "", "name": "Zero role"}));
        // non-list input yields nothing, like Python's isinstance(rows, list) guard
        assert!(clean_tree(&json!({"role": "Button", "name": "Solo"}), 10).is_empty());
        assert!(clean_tree(&Value::Null, 10).is_empty());
    }

    #[test]
    fn secret_clip_re_matches_keys_and_ignores_plain_text() {
        for s in [
            "sk-abcdefghijklmnop1234",
            "AIzaSyA1234567890abcdefghijklmnopq",
            "ghp_abcdefghijklmnopqrstuvwxyz0123",
            "-----BEGIN RSA PRIVATE KEY-----",
            "xoxb-1234567890-abcdef",
            "api_key = abc123",
            "PASSWORD: hunter2",
        ] {
            assert!(is_secret_text(s), "{s}");
        }
        for s in [
            "hello world",
            "the password field is empty",
            "sk-short",
            "task-123",
        ] {
            assert!(!is_secret_text(s), "{s}");
        }
    }

    #[test]
    fn normalize_windows_accepts_array_single_object_and_garbage() {
        let one = json!({"hwnd": 10, "title": "A", "pid": 2, "rect": [1, 2, 3, 4]});
        assert_eq!(
            normalize_windows(Some(&json!([one.clone()]))),
            vec![one.clone()]
        );
        assert_eq!(normalize_windows(Some(&one)), vec![one]);
        assert!(normalize_windows(Some(&Value::Null)).is_empty());
        assert!(normalize_windows(None).is_empty());
        let missing = normalize_windows(Some(&json!([{"title": "Only"}])));
        assert_eq!(
            missing,
            vec![json!({"hwnd": 0, "title": "Only", "pid": 0, "rect": [0, 0, 0, 0]})]
        );
        assert_eq!(normalize_rect(Some(&json!([1, 2]))), vec![1, 2, 0, 0]);
        assert_eq!(normalize_rect(Some(&json!([1, 2, 3, 4, 5]))), vec![1, 2, 3, 4]);
        assert_eq!(normalize_rect(None), vec![0, 0, 0, 0]);
    }

    #[test]
    fn action_alias_and_invalid_args_match_python() {
        assert_eq!(normalize_action(" windows "), "list_windows");
        assert_eq!(normalize_action("WINDOW"), "window");
        assert_eq!(normalize_action("time"), "time");

        let tool = Screen;
        let bad = tool.call(&json!({"action": "bogus"})).expect("invalid returns a value");
        assert_eq!(
            bad["error"],
            "screen action must be one of: clip_history, clipboard, downloads, list_windows, system, time, ui, window."
        );
        assert_eq!(bad["code"], "invalid_arg");
        assert_eq!(bad["tool"], "screen");
        let missing = tool.call(&json!({})).expect("missing action returns a value");
        assert_eq!(missing["code"], "invalid_arg");

        let bad_limit = tool.call(&json!({"action": "ui", "limit": "big"})).expect("invalid limit");
        assert_eq!(
            bad_limit["error"],
            "limit must be a number of elements, for example 40."
        );
        let bool_limit = tool.call(&json!({"action": "ui", "limit": true})).expect("bool limit");
        assert_eq!(
            bool_limit["error"],
            "limit must be a number of elements, for example 40."
        );
    }

    #[test]
    fn clip_history_ring_buffer_records_dedupes_caps_and_persists() {
        let dir = scratch_dir("clip-history");
        let path = dir.join("screen_clip_history.json");

        // Missing file reads as an empty history.
        let empty = get_clip_history_at(&path, 10);
        assert_eq!(empty["status"], "ok");
        assert_eq!(empty["count"], 0);
        assert_eq!(empty["items"], json!([]));

        // Blank and secret text are never recorded.
        assert!(!record_clipboard_at(&path, "   \n\t "));
        assert!(!record_clipboard_at(&path, "sk-abcdefghijklmnopqrstuvwx"));
        assert!(!record_clipboard_at(&path, "password=hunter2"));
        assert_eq!(get_clip_history_at(&path, 10)["count"], 0);

        // Newest first, repeats of the newest entry dropped.
        assert!(record_clipboard_at(&path, "hello hark"));
        assert!(!record_clipboard_at(&path, "hello hark"));
        assert!(record_clipboard_at(&path, "second item"));
        let hist = get_clip_history_at(&path, 5);
        assert_eq!(hist["count"], 2);
        assert_eq!(hist["items"][0]["text"], "second item");
        assert_eq!(hist["items"][1]["text"], "hello hark");
        assert_eq!(hist["items"][1]["chars"], 10);
        let at = hist["items"][0]["at"].as_f64().expect("at");
        assert!(at > 1_700_000_000.0, "at {at}");
        assert_eq!(at, (at * 100.0).round() / 100.0);

        // The JSON file itself is a newest-first array of objects.
        let on_disk: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("file")).expect("array");
        assert_eq!(on_disk.len(), 2);
        assert_eq!(on_disk[0]["text"], "second item");

        // Long text is clipped to 1500 chars but `chars` keeps the full length.
        let long = "ก".repeat(1600);
        assert!(record_clipboard_at(&path, &long));
        let newest = get_clip_history_at(&path, 1);
        let top = &newest["items"][0];
        assert_eq!(top["text"].as_str().unwrap().chars().count(), 1500);
        assert_eq!(top["chars"], 1600);

        // Ring holds at most 20 rows, newest first.
        for i in 0..25 {
            assert!(record_clipboard_at(&path, &format!("item {i}")));
        }
        let capped = get_clip_history_at(&path, 100);
        assert_eq!(capped["count"], 20);
        assert_eq!(capped["items"][0]["text"], "item 24");
        assert_eq!(capped["items"][19]["text"], "item 5");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_clip_history_limit_defaults_clamps_and_tolerates_corrupt_files() {
        let dir = scratch_dir("clip-limit");
        let path = dir.join("screen_clip_history.json");
        for i in 0..25 {
            assert!(record_clipboard_at(&path, &format!("row {i}")));
        }
        // limit 0 falls back to the default 10, like Python `limit or 10`.
        assert_eq!(get_clip_history_at(&path, 0)["count"], 10);
        assert_eq!(get_clip_history_at(&path, 10)["count"], 10);
        assert_eq!(get_clip_history_at(&path, 3)["count"], 3);
        assert_eq!(get_clip_history_at(&path, 3)["items"][0]["text"], "row 24");
        // Clamped to 1..=20.
        assert_eq!(get_clip_history_at(&path, 99)["count"], 20);
        assert_eq!(get_clip_history_at(&path, -5)["count"], 1);

        // A corrupt or non-array file reads as empty instead of erroring.
        std::fs::write(&path, "{not json").expect("corrupt");
        let broken = get_clip_history_at(&path, 10);
        assert_eq!(broken["status"], "ok");
        assert_eq!(broken["count"], 0);
        std::fs::write(&path, r#"{"text":"not an array"}"#).expect("object");
        assert_eq!(get_clip_history_at(&path, 10)["count"], 0);

        // Non-object rows inside an array are skipped.
        std::fs::write(&path, r#"[{"text":"ok","chars":2,"at":1.5},7,"junk"]"#).expect("mixed");
        let mixed = get_clip_history_at(&path, 10);
        assert_eq!(mixed["count"], 1);
        assert_eq!(mixed["items"][0]["text"], "ok");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_tasklist_csv_matches_python_row_shape() {
        let sample = "\"chrome.exe\",\"1234\",\"Console\",\"1\",\"204,800 K\"\r\n\
                      \"NOTEPAD.EXE\",\"55\",\"Console\",\"1\",\"1,024 K\"\r\n\
                      \"zero.exe\",\"7\",\"Services\",\"0\",\"0 K\"\r\n\
                      garbage line\r\n\
                      \"pidless.exe\",\"nope\",\"Console\",\"1\",\"512 K\"\r\n";
        let rows = parse_tasklist_csv(sample, 10);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], json!({"name": "chrome", "pid": 1234, "ram_mb": 200.0}));
        assert_eq!(rows[1], json!({"name": "NOTEPAD", "pid": 55, "ram_mb": 1.0}));
        assert_eq!(rows[2], json!({"name": "pidless", "pid": 0, "ram_mb": 0.5}));
        assert_eq!(rows[3], json!({"name": "zero", "pid": 7, "ram_mb": 0.0}));
        // limit truncates after the RAM sort
        let two = parse_tasklist_csv(sample, 2);
        assert_eq!(two.len(), 2);
        assert_eq!(two[0]["name"], "chrome");
        assert!(parse_tasklist_csv("", 8).is_empty());
    }

    #[test]
    fn round_to_matches_python_rounding() {
        assert_eq!(round_to(204_800.0 / 1024.0, 1), 200.0);
        assert_eq!(round_to(12_345.0 / 1024.0, 1), 12.1);
        assert_eq!(round_to(15.999, 2), 16.0);
        assert_eq!(round_to(1.005, 2), 1.0);
        assert_eq!(round_to(1_797_524_981.23456, 2), 1_797_524_981.23);
    }

    #[cfg(windows)]
    #[test]
    fn system_reports_memory_disk_uptime_monitors_and_top_ram() {
        let out = Screen
            .call(&json!({"action": "system", "limit": 3}))
            .expect("system");
        assert_eq!(out["status"], "ok", "{out}");
        assert!(out.get("note").is_none(), "{out}");

        let total = out["ram_total_gb"].as_f64().expect("ram_total_gb");
        let free = out["ram_free_gb"].as_f64().expect("ram_free_gb");
        let used = out["ram_used_gb"].as_f64().expect("ram_used_gb");
        let pct = out["ram_pct"].as_f64().expect("ram_pct");
        assert!(total > 0.0, "{out}");
        assert!(free >= 0.0 && free <= total, "{out}");
        assert_eq!(used, round_to(total - free, 2), "{out}");
        assert!((0.0..=100.0).contains(&pct), "{out}");

        let disk_total = out["disk_total_gb"].as_f64().expect("disk_total_gb");
        let disk_free = out["disk_free_gb"].as_f64().expect("disk_free_gb");
        assert!(disk_total > 0.0, "{out}");
        assert!(disk_free >= 0.0 && disk_free <= disk_total, "{out}");
        assert!(out["uptime_hours"].as_f64().expect("uptime_hours") > 0.0, "{out}");

        // Monitors: empty or well-formed rows with sequential 1-based indexes.
        let monitors = out["monitors"].as_array().expect("monitors");
        for (i, m) in monitors.iter().enumerate() {
            assert_eq!(m["index"], i as i64 + 1, "{m}");
            assert!(m["primary"].is_boolean(), "{m}");
            assert_eq!(m["bounds"].as_array().expect("bounds").len(), 4, "{m}");
            assert_eq!(m["work"].as_array().expect("work").len(), 4, "{m}");
            let w = m["width"].as_i64().expect("width");
            let h = m["height"].as_i64().expect("height");
            assert!(w > 0 && h > 0, "{m}");
        }

        // Top RAM: `tasklist` either produced rows (capped at limit) or reported why not.
        let top = out["top_ram"].as_array().expect("top_ram");
        assert!(top.len() <= 3, "{out}");
        if out.get("top_ram_error").is_none() {
            assert!(!top.is_empty(), "{out}");
            for row in top {
                assert!(row["name"].is_string(), "{row}");
                assert!(row["pid"].is_i64(), "{row}");
                assert!(row["ram_mb"].as_f64().unwrap() >= 0.0, "{row}");
            }
            // Sorted biggest first.
            let sizes: Vec<f64> = top.iter().map(|r| r["ram_mb"].as_f64().unwrap()).collect();
            let mut sorted = sizes.clone();
            sorted.sort_by(|a, b| b.partial_cmp(a).unwrap());
            assert_eq!(sizes, sorted, "{out}");
        }

        // limit 0 falls back to the default 8 and clamps at 20.
        let defaulted = system_result(0);
        assert!(defaulted["top_ram"].as_array().unwrap().len() <= 8);
        assert!(system_result(99)["top_ram"].as_array().unwrap().len() <= 20);
    }

    #[test]
    fn safe_int_and_truthy_mirror_python() {
        assert_eq!(safe_int(None, 10), 10);
        assert_eq!(safe_int(Some(&json!(null)), 10), 10);
        assert_eq!(safe_int(Some(&json!(true)), 10), 10);
        assert_eq!(safe_int(Some(&json!("")), 10), 10);
        assert_eq!(safe_int(Some(&json!(" 5 ")), 10), 5);
        assert_eq!(safe_int(Some(&json!("12.5")), 10), 10);
        assert_eq!(safe_int(Some(&json!(7)), 10), 7);
        assert_eq!(safe_int(Some(&json!(7.9)), 10), 7);
        assert_eq!(safe_int(Some(&json!(-3.2)), 10), -3);
        assert_eq!(safe_int(Some(&json!([])), 10), 10);

        assert!(!truthy(None));
        assert!(!truthy(Some(&json!(null))));
        assert!(!truthy(Some(&json!(false))));
        assert!(!truthy(Some(&json!(0))));
        assert!(!truthy(Some(&json!(""))));
        assert!(truthy(Some(&json!(true))));
        assert!(truthy(Some(&json!(1))));
        assert!(truthy(Some(&json!("false")))); // Python bool("false") is True
    }

    #[test]
    fn recent_downloads_lists_newest_first_and_skips_partial_hidden_and_dirs() {
        let dir = scratch_dir("downloads");
        let write = |name: &str, bytes: usize| -> PathBuf {
            let p = dir.join(name);
            std::fs::write(&p, vec![b'x'; bytes]).expect("write");
            p
        };
        let old = write("old.pdf", 10);
        let new = write("new.pdf", 20);
        let partial = write("big.zip.crdownload", 30);
        let _ = write(".hidden", 5);
        let _ = write("desktop.ini", 5);
        let notes = write("notes.txt", 6);
        std::fs::create_dir(dir.join("folder")).expect("dir");
        let now = SystemTime::now();
        let set = |p: &Path, secs_ago: u64| {
            let f = std::fs::OpenOptions::new()
                .write(true)
                .open(p)
                .expect("open");
            f.set_modified(now - Duration::from_secs(secs_ago))
                .expect("set mtime");
        };
        set(&old, 300);
        set(&new, 30);
        set(&partial, 10);
        set(&notes, 100);

        let all = recent_downloads(10, "", &dir);
        assert_eq!(all["status"], "ok");
        assert_eq!(all["dir"], dir.to_string_lossy().as_ref());
        assert_eq!(all["count"], 4);
        let files = all["files"].as_array().expect("files");
        let names: Vec<&str> = files.iter().map(|f| f["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec!["big.zip.crdownload", "new.pdf", "notes.txt", "old.pdf"]
        );
        assert_eq!(files[0]["in_progress"], true);
        assert_eq!(files[1]["in_progress"], false);
        assert_eq!(files[1]["size_bytes"], 20);
        assert_eq!(files[1]["path"], new.to_string_lossy().as_ref());
        let ago = files[0]["modified_ago_sec"].as_i64().expect("ago");
        assert!((5..=60).contains(&ago), "ago {ago}");

        // limit + query filter (query is case-insensitive)
        let limited = recent_downloads(2, "", &dir);
        assert_eq!(limited["count"], 2);
        assert_eq!(limited["files"][0]["name"], "big.zip.crdownload");
        assert_eq!(limited["files"][1]["name"], "new.pdf");
        let filtered = recent_downloads(10, "PDF", &dir);
        let fnames: Vec<&str> = filtered["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(fnames, vec!["new.pdf", "old.pdf"]);
        // limit 0 falls back to the default 10
        assert_eq!(recent_downloads(0, "", &dir)["count"], 4);

        let missing = recent_downloads(10, "", &dir.join("nope"));
        assert!(missing["error"]
            .as_str()
            .unwrap()
            .starts_with("Downloads folder not found: "));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn ps_file_bridge_round_trips_utf8_payload() {
        const ECHO_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
@{ limit = [int]$cfg.limit; query = [string]$cfg.query } | ConvertTo-Json -Compress
"#;
        let out = ps_file(ECHO_PS, &json!({"limit": 7, "query": "ทดสอบ"}), 15.0);
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["limit"], 7);
        assert_eq!(out["query"], "ทดสอบ");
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
    fn window_live_returns_active_window_shape() {
        let out = Screen.call(&json!({"action": "window"})).expect("window");
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["status"], "ok");
        assert!(out["hwnd"].is_i64(), "{out}");
        assert!(out["title"].is_string(), "{out}");
        assert!(out["window"].is_string(), "{out}");
        assert_eq!(out["rect"].as_array().expect("rect").len(), 4);
    }

    #[test]
    #[ignore = "needs a live desktop session"]
    fn list_windows_live_returns_visible_windows() {
        let out = Screen
            .call(&json!({"action": "list_windows"}))
            .expect("list_windows");
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["status"], "ok");
        let wins = out["windows"].as_array().expect("windows");
        assert_eq!(out["count"].as_u64().unwrap() as usize, wins.len());
        for w in wins {
            assert!(w["hwnd"].is_i64(), "{w}");
            assert!(w["title"].is_string(), "{w}");
            assert!(w["pid"].is_i64(), "{w}");
            assert_eq!(w["rect"].as_array().expect("rect").len(), 4, "{w}");
        }
    }

    #[test]
    #[ignore = "needs a live desktop session"]
    fn ui_live_returns_element_tree() {
        let out = Screen
            .call(&json!({"action": "ui", "limit": 5}))
            .expect("ui");
        assert_eq!(out["status"], "ok");
        assert!(out["window"].is_string(), "{out}");
        let els = out["elements"].as_array().expect("elements");
        assert!(els.len() <= 5, "{out}");
        assert_eq!(out["count"].as_u64().unwrap() as usize, els.len());
    }

    #[test]
    #[ignore = "needs a live clipboard"]
    fn clipboard_live_returns_text_empty_or_refused() {
        let out = Screen
            .call(&json!({"action": "clipboard"}))
            .expect("clipboard");
        assert!(out.get("error").is_none(), "{out}");
        let status = out["status"].as_str().unwrap_or("");
        assert!(
            status == "ok" || status == "empty" || out["refused"] == true,
            "{out}"
        );
    }
}
