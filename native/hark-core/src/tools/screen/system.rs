use super::*;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------------------
// downloads — pure std::fs port of win_system.recent_downloads
// ---------------------------------------------------------------------------

const PARTIAL_SUFFIXES: [&str; 3] = [".crdownload", ".part", ".tmp"];

pub(crate) fn recent_downloads(limit: i64, query: &str, root: &Path) -> Value {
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
pub(crate) fn default_clip_history_path() -> PathBuf {
    match std::env::var_os("HARK_HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join("screen_clip_history.json"),
        _ => std::env::temp_dir()
            .join("hark")
            .join("screen_clip_history.json"),
    }
}

pub(super) fn unix_now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Python `round(x, digits)` (ties to even) for the rounded float fields.
pub(super) fn round_to(x: f64, digits: i32) -> f64 {
    let p = 10f64.powi(digits);
    (x * p).round_ties_even() / p
}

/// Newest-first rows from the JSON file; missing or corrupt files read as empty.
pub(super) fn load_clip_history(path: &Path) -> Vec<Value> {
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

pub(super) fn save_clip_history(path: &Path, items: &[Value]) {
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
pub(crate) fn record_clipboard_at(path: &Path, text: &str) -> bool {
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
pub(crate) fn get_clip_history_at(path: &Path, limit: i64) -> Value {
    let lim = if limit == 0 { 10 } else { limit.clamp(1, 20) } as usize;
    let items: Vec<Value> = load_clip_history(path).into_iter().take(lim).collect();
    let count = items.len();
    json!({"status": "ok", "count": count, "items": items})
}

// ---------------------------------------------------------------------------
// system — win_system.system_doctor: RAM/disk/uptime, monitors, top RAM processes
// ---------------------------------------------------------------------------

/// Python `system_doctor(limit)`: `limit or 8` clamped to 1..=20.
pub(super) fn system_result(limit: i64) -> Value {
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
pub(super) fn memory_and_disk() -> Vec<(&'static str, f64)> {
    let mut out: Vec<(&'static str, f64)> = Vec::new();
    let gb = 1024.0f64 * 1024.0 * 1024.0;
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
pub(super) fn parse_tasklist_csv(stdout: &str, limit: usize) -> Vec<Value> {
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
pub(super) fn run_capture(argv: &[&str], timeout: Duration) -> Result<String, String> {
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
                    return Err(format!(
                        "{} exited with {}",
                        argv[0],
                        status.code().unwrap_or(-1)
                    ));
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
pub(super) fn top_ram_processes(limit: usize) -> Result<Vec<Value>, String> {
    let stdout = run_capture(&["tasklist", "/FO", "CSV", "/NH"], Duration::from_secs(4))?;
    Ok(parse_tasklist_csv(&stdout, limit))
}

/// win_windows.list_monitors rows with their 1-based `index`.
pub(super) fn monitors_json() -> Vec<Value> {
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

