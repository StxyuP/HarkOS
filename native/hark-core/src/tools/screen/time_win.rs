use super::*;
use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
pub(super) fn format_time(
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

pub(super) fn current_time_string() -> String {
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

/// Local stamp `YYYY-MM-DD HH:MM` (or with `:SS`) — `time.strftime` for capture/brief.
pub(crate) fn local_stamp(with_seconds: bool) -> String {
    #[cfg(windows)]
    {
        if let Some((y, mo, d, h, mi, s)) = win_time::local_clock() {
            return if with_seconds {
                format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
            } else {
                format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
            };
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, mo, d, _, h, mi, s) = civil_from_unix(secs);
    if with_seconds {
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
    } else {
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
    }
}

/// Unix seconds (UTC) -> (year, month 1..12, day, weekday 0=Sunday, hour, minute, second).
pub(super) fn civil_from_unix(secs: i64) -> (i32, u32, u32, usize, u32, u32, u32) {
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
pub(super) fn civil_from_days(z: i64) -> (i32, u32, u32) {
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

    /// Local Win32 clock fields (year, month, day, hour, minute, second).
    pub fn local_clock() -> Option<(u16, u16, u16, u16, u16, u16)> {
        let mut st = SystemTime::zero();
        // SAFETY: `st` is a valid, aligned stack struct matching the Win32 SYSTEMTIME.
        unsafe {
            GetLocalTime(&mut st);
        }
        if st.year == 0 || !(1..=12).contains(&st.month) || st.day == 0 {
            return None;
        }
        Some((st.year, st.month, st.day, st.hour, st.minute, st.second))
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

pub(super) fn ps_file(script_body: &str, payload: &Value, timeout: f64) -> Value {
    ps_bridge::run_ps(script_body, payload, Duration::from_secs_f64(timeout))
        .unwrap_or_else(|e| json!({"error": e}))
}

// ---------------------------------------------------------------------------
// PowerShell scripts (UI Automation only; window/list_windows/clipboard use win32_native)
// ---------------------------------------------------------------------------

/// Verbatim copy of hark/tools/desktop_input.py `_UI_TREE_PS`: visible, non-password
/// elements of the focused window via Windows UI Automation.
pub(super) const UI_TREE_PS: &str = r#"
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
// secret clipboard guard (delegated to policy.rs)
// ---------------------------------------------------------------------------

pub(super) fn is_secret_text(text: &str) -> bool {
    crate::policy::contains_secret_value(text)
}

// ---------------------------------------------------------------------------
// window / list_windows / ui / clipboard handlers
// ---------------------------------------------------------------------------

pub(super) fn normalize_rect(val: Option<&Value>) -> Vec<i64> {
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

#[cfg(test)]
pub(super) fn normalize_window(row: &Value) -> Value {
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
#[cfg(test)]
pub(super) fn normalize_windows(val: Option<&Value>) -> Vec<Value> {
    match val {
        Some(Value::Array(items)) => items.iter().map(normalize_window).collect(),
        Some(Value::Object(_)) => vec![normalize_window(val.expect("object"))],
        _ => Vec::new(),
    }
}

pub(super) fn active_window_info() -> Value {
    match crate::win32_native::active_window() {
        Ok(info) => json!({
            "hwnd": info.hwnd,
            "title": info.title,
            "rect": info.rect,
        }),
        Err(err) => json!({"error": err}),
    }
}

pub(super) fn active_window_title() -> String {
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

pub(super) fn window_result() -> Value {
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

pub(super) fn list_windows_result(include_empty: bool) -> Value {
    match crate::win32_native::list_windows(include_empty) {
        Ok(rows) => {
            let windows: Vec<Value> = rows
                .into_iter()
                .map(|w| json!({"hwnd": w.hwnd, "title": w.title, "pid": w.pid, "rect": w.rect}))
                .collect();
            let count = windows.len();
            json!({"status": "ok", "windows": windows, "count": count})
        }
        Err(err) => json!({"error": err}),
    }
}

/// Python `_clean_tree`: visible, non-secret elements, one per role+name.
pub(super) fn clean_tree(rows: &Value, limit: usize) -> Vec<Value> {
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
pub(super) fn ui_result(limit: Option<i64>) -> Value {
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

/// Raw clipboard text via in-process Win32 FFI. `Err` carries the failure
/// message without the `Could not read clipboard:` prefix.
pub(crate) fn clipboard_read_raw() -> Result<String, String> {
    crate::win32_native::clipboard_read_text()
}

/// `clipboard`: read plain text, refuse secrets, cap at 4000 chars (desktop_local.read_clipboard).
pub(super) fn clipboard_result() -> Value {
    let text = match clipboard_read_raw() {
        Ok(t) => t.trim().to_string(),
        Err(msg) => return json!({"error": format!("Could not read clipboard: {msg}")}),
    };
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

