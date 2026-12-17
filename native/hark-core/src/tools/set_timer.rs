//! `set_timer` — Timer or watch(process/download)
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! `set` / `list` / `cancel` mirror hark/tools/desktop_local.py; `watch` mirrors
//! win_system.watch_target: the polling loop is the pure `WatchState::step` (driven
//! by a check closure in tests), the real `call` spawns a std::thread that polls
//! `tasklist` / ~/Downloads and flips the watcher's `fired` flag in `watchers.json`
//! (the persisted watcher state file next to `timers.json`).

use super::Tool;
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct SetTimer;

/// One countdown reminder, mirroring the Python dict
/// `{"label": .., "ends_at": .., "fired": ..}` keyed by `t-xxxxxx`.
#[derive(Debug, Clone)]
struct Timer {
    id: String,
    label: String,
    ends_at: f64,
    fired: bool,
}

/// In-memory timer table plus the one-shot "seeded from disk" flag.
#[derive(Debug, Default)]
struct Table {
    loaded: bool,
    timers: Vec<Timer>,
}

impl Table {
    /// Seed from the persisted rows the first time this table is used, so a
    /// pending timer survives a restart. Rows already past due are marked
    /// fired (Python's `_restore_timers` marks them missed).
    fn ensure_loaded(&mut self, path: &Path) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(&text) else {
            return;
        };
        let now = now_secs();
        for row in rows {
            let Some(id) = row.get("id").and_then(|v| v.as_str()) else { continue };
            let Some(ends_at) = row.get("ends_at").and_then(|v| v.as_f64()) else { continue };
            let label = match row.get("label") {
                Some(Value::String(s)) => truncate_chars(s.trim(), 120),
                Some(Value::Null) | None => String::new(),
                Some(other) => truncate_chars(other.to_string().trim(), 120),
            };
            if id.is_empty() || self.timers.iter().any(|t| t.id == id) {
                continue;
            }
            self.timers.push(Timer {
                id: id.to_string(),
                label,
                ends_at,
                fired: ends_at - now < 1.0,
            });
        }
    }

    /// Persist pending timers as `[{"id", "label", "ends_at"}]` (Python's
    /// `_save_timers_locked`); write failures are ignored, as in Python.
    fn save(&self, path: &Path) {
        let rows: Vec<Value> = self
            .timers
            .iter()
            .filter(|t| !t.fired)
            .map(|t| json!({"id": t.id, "label": t.label, "ends_at": t.ends_at}))
            .collect();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string(&rows) {
            let _ = std::fs::write(path, text);
        }
    }
}

static TIMERS: OnceLock<Mutex<Table>> = OnceLock::new();

fn timers() -> &'static Mutex<Table> {
    TIMERS.get_or_init(|| Mutex::new(Table::default()))
}

/// `HARK_HOME/timers.json` when HARK_HOME is set, else `<temp>/hark/timers.json`.
fn default_timer_path() -> PathBuf {
    match std::env::var_os("HARK_HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join("timers.json"),
        _ => std::env::temp_dir().join("hark").join("timers.json"),
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Short random-ish id, same shape as Python's `t-{os.urandom(3).hex()}`.
fn new_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let probe = 0u8;
    let addr = &probe as *const u8 as usize as u64;
    let mut h = RandomState::new().build_hasher();
    h.write_u64(nanos);
    h.write_u64(count);
    h.write_u64(addr);
    format!("t-{:06x}", h.finish() & 0x00ff_ffff)
}

/// Python's `str(args.get(key) or "")`: missing, null, empty or false are "".
fn text_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".to_string()
            } else {
                String::new()
            }
        }
        Some(Value::Number(n)) => n.to_string(),
        Some(other) => other.to_string(),
    }
}

/// Python's `float(args.get(key) or 0)`: numeric strings parse, junk errors.
fn number_arg(args: &Value, key: &str) -> Result<f64, ()> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(0.0),
        Some(Value::Number(n)) => n.as_f64().ok_or(()),
        Some(Value::Bool(b)) => Ok(if *b { 1.0 } else { 0.0 }),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(0.0)
            } else {
                t.parse::<f64>().map_err(|_| ())
            }
        }
        _ => Err(()),
    }
}

/// Python's `round(x)` for a float: nearest integer, ties to even.
fn round_int(x: f64) -> i64 {
    x.round_ties_even() as i64
}

// ---------------------------------------------------------------------------
// watchers — port of win_system.watch_target / list_watchers / cancel_watcher
// ---------------------------------------------------------------------------

const PARTIAL_SUFFIXES: [&str; 3] = [".crdownload", ".part", ".tmp"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WatchKind {
    Process,
    Download,
}

impl WatchKind {
    fn as_str(self) -> &'static str {
        match self {
            WatchKind::Process => "process",
            WatchKind::Download => "download",
        }
    }
}

/// What `_scan_download_state` reports for ~/Downloads: in-flight partial files and
/// the sizes of everything else that matches the target query.
#[derive(Debug, Clone, Default, PartialEq)]
struct DownloadScan {
    partials: Vec<String>,
    files: BTreeMap<String, i64>,
}

/// One probe result. `Process(running)` = `_process_running`; `Download(scan)` =
/// `_scan_download_state`.
#[derive(Debug, Clone)]
enum Observation {
    Process(bool),
    Download(DownloadScan),
}

/// Polling state machine for one watcher, mirroring the body of Python
/// `watch_target._run`. Pure: the caller supplies the probe closure, so tests drive
/// it tick by tick without spawning a thread or touching the real system.
#[derive(Debug, Clone)]
struct WatchState {
    kind: WatchKind,
    initial_files: BTreeMap<String, i64>,
    had_partial: bool,
    prev_new: BTreeMap<String, i64>,
}

impl WatchState {
    fn new(kind: WatchKind, initial: &DownloadScan) -> Self {
        Self {
            kind,
            initial_files: initial.files.clone(),
            had_partial: kind == WatchKind::Download && !initial.partials.is_empty(),
            prev_new: BTreeMap::new(),
        }
    }

    /// One poll tick. Returns true when the watched process exited / download
    /// finished. A `None` observation is the Python `except Exception: pass` case.
    fn step<P: FnMut() -> Option<Observation>>(&mut self, mut probe: P) -> bool {
        let Some(obs) = probe() else {
            return false;
        };
        match (self.kind, obs) {
            (WatchKind::Process, Observation::Process(running)) => !running,
            (WatchKind::Download, Observation::Download(scan)) => {
                if !scan.partials.is_empty() {
                    self.had_partial = true;
                } else if self.had_partial {
                    return true;
                }
                let new_names: BTreeMap<String, i64> = scan
                    .files
                    .iter()
                    .filter(|(k, _)| !self.initial_files.contains_key(k.as_str()))
                    .map(|(k, v)| (k.clone(), *v))
                    .collect();
                let stable = new_names
                    .iter()
                    .any(|(k, v)| *v > 0 && self.prev_new.get(k) == Some(v));
                self.prev_new = new_names;
                stable
            }
            _ => false,
        }
    }
}

/// One watcher row as persisted in `watchers.json` (Python `_WATCHERS` record
/// without the in-memory stop event).
#[derive(Debug, Clone)]
struct Watcher {
    id: String,
    kind: String,
    target: String,
    label: String,
    started_at: f64,
    timeout_sec: f64,
    fired: bool,
}

/// Watcher state file next to the timer file: `<dir>/watchers.json`.
fn watchers_file(timer_path: &Path) -> PathBuf {
    timer_path.with_file_name("watchers.json")
}

fn watch_file_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn watch_stops() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    static STOPS: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    STOPS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_watchers(path: &Path) -> Vec<Watcher> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows {
        let Some(id) = row.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        out.push(Watcher {
            id: id.to_string(),
            kind: row.get("kind").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            target: row
                .get("target")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            label: row
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            started_at: row.get("started_at").and_then(|v| v.as_f64()).unwrap_or(0.0),
            timeout_sec: row
                .get("timeout_sec")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0),
            fired: row.get("fired").and_then(|v| v.as_bool()).unwrap_or(false),
        });
    }
    out
}

fn save_watchers(path: &Path, rows: &[Watcher]) {
    let items: Vec<Value> = rows
        .iter()
        .map(|w| {
            json!({
                "id": w.id,
                "kind": w.kind,
                "target": w.target,
                "label": w.label,
                "started_at": w.started_at,
                "timeout_sec": w.timeout_sec,
                "fired": w.fired,
            })
        })
        .collect();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&items) {
        let _ = std::fs::write(path, text);
    }
}

fn append_watcher(path: &Path, rec: &Watcher) {
    let _guard = watch_file_lock();
    let mut rows = load_watchers(path);
    rows.push(rec.clone());
    save_watchers(path, &rows);
}

/// Mark one watcher fired in the state file (the Rust stand-in for Python's
/// `on_done` desktop notification: the host reads `fired` via `list`).
fn mark_watcher_fired(path: &Path, id: &str) {
    let _guard = watch_file_lock();
    let mut rows = load_watchers(path);
    let mut changed = false;
    for row in rows.iter_mut() {
        if row.id == id && !row.fired {
            row.fired = true;
            changed = true;
        }
    }
    if changed {
        save_watchers(path, &rows);
    }
}

/// Python `list_watchers`: drop fired watchers older than 5 minutes, then report
/// `{id, kind, target, label, fired, elapsed_sec}` rows.
fn list_watchers_at(path: &Path) -> Vec<Value> {
    let now = now_secs();
    let _guard = watch_file_lock();
    let rows = load_watchers(path);
    let total = rows.len();
    let kept: Vec<Watcher> = rows
        .into_iter()
        .filter(|w| !(w.fired && now - w.started_at > 300.0))
        .collect();
    if kept.len() != total {
        save_watchers(path, &kept);
    }
    kept.iter()
        .map(|w| {
            json!({
                "id": w.id,
                "kind": w.kind,
                "target": w.target,
                "label": w.label,
                "fired": w.fired,
                "elapsed_sec": round_int(now - w.started_at).max(0),
            })
        })
        .collect()
}

/// Python `cancel_watcher`: drop the row, stop its thread, report what was cancelled.
fn cancel_watcher_at(path: &Path, id: &str) -> Option<Value> {
    let target = id.trim();
    if target.is_empty() {
        return None;
    }
    let removed = {
        let _guard = watch_file_lock();
        let mut rows = load_watchers(path);
        match rows.iter().position(|w| w.id == target) {
            Some(idx) => {
                let row = rows.remove(idx);
                save_watchers(path, &rows);
                Some(row)
            }
            None => None,
        }
    };
    let row = removed?;
    if let Ok(mut stops) = watch_stops().lock() {
        if let Some(flag) = stops.remove(&row.id) {
            flag.store(true, Ordering::SeqCst);
        }
    }
    Some(json!({"status": "cancelled", "id": row.id, "label": row.label}))
}

/// `w-xxxxxx`, same shape as Python `f"w-{uuid.uuid4().hex[:6]}"`.
fn new_watch_id() -> String {
    let t = new_id(); // "t-abcdef"
    format!("w-{}", t.get(2..).unwrap_or("000000"))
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

/// Python `_scan_download_state(target, downloads_dir)`.
fn scan_download_state(target: &str, root: &Path) -> DownloadScan {
    let q = target.trim().to_lowercase();
    let mut partials: Vec<String> = Vec::new();
    let mut files: BTreeMap<String, i64> = BTreeMap::new();
    if !root.is_dir() {
        return DownloadScan { partials, files };
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return DownloadScan { partials, files };
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() || name.starts_with('.') || name.to_lowercase() == "desktop.ini" {
            continue;
        }
        if !q.is_empty() && !name.to_lowercase().contains(&q) {
            continue;
        }
        // follow_symlinks=False: a symlink is not a file here.
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let suffix = Path::new(&name)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        if PARTIAL_SUFFIXES.contains(&suffix.as_str()) {
            partials.push(name);
        } else {
            files.insert(name, meta.len() as i64);
        }
    }
    partials.sort();
    DownloadScan { partials, files }
}

/// Python `_process_running` line match: name (with or without `.exe`) is a
/// case-insensitive substring of the image name, or the target is the PID.
fn process_running_in(stdout: &str, raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    let is_pid = raw.chars().all(|c| c.is_ascii_digit());
    let lowered = raw.to_lowercase();
    let needle = lowered.strip_suffix(".exe").unwrap_or(&lowered).to_string();
    for line in stdout.lines() {
        let cols: Vec<&str> = line
            .split("\",\"")
            .map(|c| c.trim_matches('"'))
            .collect();
        if cols.len() < 2 {
            continue;
        }
        let pname = cols[0].to_lowercase();
        let pname = pname.strip_suffix(".exe").unwrap_or(&pname).to_string();
        let pid = cols[1].trim();
        if (is_pid && pid == raw) || (!is_pid && pname.contains(&needle)) {
            return true;
        }
    }
    false
}

/// Run a console program hidden with a timeout; `None` on spawn failure, non-zero
/// exit or timeout (Python `_process_running` treats all of those as "not running").
#[cfg(windows)]
fn run_hidden_capture(argv: &[&str], timeout: Duration) -> Option<String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().ok()?;
    let mut pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().unwrap_or_default();
                if !status.success() {
                    return None;
                }
                return Some(String::from_utf8_lossy(&out).into_owned());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(not(windows))]
fn run_hidden_capture(_argv: &[&str], _timeout: Duration) -> Option<String> {
    None
}

/// Python `_process_running(target)` via `tasklist /FO CSV /NH`.
fn process_running(target: &str) -> bool {
    let raw = target.trim();
    if raw.is_empty() {
        return false;
    }
    let Some(stdout) = run_hidden_capture(&["tasklist", "/FO", "CSV", "/NH"], Duration::from_secs(5))
    else {
        return false;
    };
    process_running_in(&stdout, raw)
}

/// Sleep up to `total`, waking early (returning true) when `stop` is set.
fn sleep_interruptible(total: Duration, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + total;
    loop {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(50)));
    }
}

/// Spawn the background poller: sleeps `poll` between ticks, drives `WatchState`,
/// and marks the watcher fired in `watch_path` when the condition holds.
fn spawn_watcher_thread<P>(
    id: String,
    kind: WatchKind,
    watch_path: PathBuf,
    initial: DownloadScan,
    poll: f64,
    timeout: f64,
    mut probe: P,
) where
    P: FnMut() -> Option<Observation> + Send + 'static,
{
    let stop = Arc::new(AtomicBool::new(false));
    if let Ok(mut stops) = watch_stops().lock() {
        stops.insert(id.clone(), Arc::clone(&stop));
    }
    let thread_id = id.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("hark-watch-{id}"))
        .spawn(move || {
            let mut state = WatchState::new(kind, &initial);
            let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
            let step = Duration::from_secs_f64(poll.max(0.0));
            let mut fired = false;
            while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
                if sleep_interruptible(step, &stop) {
                    break;
                }
                if state.step(&mut probe) {
                    fired = true;
                    break;
                }
            }
            if fired {
                mark_watcher_fired(&watch_path, &thread_id);
            }
            // The watcher is over; forget its stop flag so cancel cannot leak one.
            if let Ok(mut stops) = watch_stops().lock() {
                stops.remove(&thread_id);
            }
        });
    if spawned.is_err() {
        // Could not start a thread: forget the stop flag so cancel stays consistent.
        if let Ok(mut stops) = watch_stops().lock() {
            stops.remove(&id);
        }
    }
}

/// Python `watch_target(kind, target, label=, timeout_sec=, poll_sec=, on_done=)`.
/// `spawn=false` registers the watcher without starting a thread (tests drive
/// `WatchState::step` themselves).
#[allow(clippy::too_many_arguments)]
fn watch_target_at<P>(
    kind_raw: &str,
    target_raw: &str,
    label_raw: &str,
    timeout_sec: f64,
    poll_sec: f64,
    watch_path: &Path,
    mut probe: P,
    spawn: bool,
) -> Value
where
    P: FnMut() -> Option<Observation> + Send + 'static,
{
    let kind_norm = kind_raw.trim().to_lowercase();
    let kind = match kind_norm.as_str() {
        "process" => WatchKind::Process,
        "download" => WatchKind::Download,
        _ => return json!({"error": "watch kind must be 'process' or 'download'."}),
    };
    let targ = target_raw.trim().to_string();
    if kind == WatchKind::Process && targ.is_empty() {
        return json!({"error": "Watching a process requires target=<process name or PID>."});
    }

    let poll = {
        let raw = if poll_sec == 0.0 { 3.0 } else { poll_sec };
        raw.max(0.02)
    };
    let timeout = {
        let raw = if timeout_sec == 0.0 { 3600.0 } else { timeout_sec };
        raw.clamp(1.0, 86400.0)
    };
    let wid = new_watch_id();
    let default_label = match kind {
        WatchKind::Process => format!("Process {targ} finished"),
        WatchKind::Download if targ.is_empty() => "Download finished".to_string(),
        WatchKind::Download => format!("Download finished: {targ}"),
    };
    let lbl = {
        let trimmed = label_raw.trim();
        let raw = if trimmed.is_empty() {
            default_label
        } else {
            trimmed.to_string()
        };
        truncate_chars(raw.trim(), 120)
    };

    let initial = if kind == WatchKind::Process {
        match probe() {
            Some(Observation::Process(true)) => DownloadScan::default(),
            _ => {
                return json!({
                    "status": "not_running",
                    "kind": "process",
                    "target": targ,
                    "note": format!("Process '{targ}' is not currently running."),
                });
            }
        }
    } else {
        match probe() {
            Some(Observation::Download(scan)) => scan,
            _ => DownloadScan::default(),
        }
    };

    let rec = Watcher {
        id: wid.clone(),
        kind: kind.as_str().to_string(),
        target: targ.clone(),
        label: lbl.clone(),
        started_at: now_secs(),
        timeout_sec: timeout,
        fired: false,
    };
    append_watcher(watch_path, &rec);
    if spawn {
        spawn_watcher_thread(wid.clone(), kind, watch_path.to_path_buf(), initial, poll, timeout, probe);
    }
    json!({
        "status": "watching",
        "id": wid,
        "kind": kind.as_str(),
        "target": targ,
        "label": lbl,
    })
}

/// Run one `set_timer` action against `table`, persisting to `path`.
/// Storage is a parameter so tests never touch the process-global table or
/// the real HARK_HOME.
fn handle(args: &Value, path: &Path, table: &mut Table) -> Result<Value, String> {
    let raw_action = text_arg(args, "action");
    let action = raw_action.trim().to_lowercase();
    let action = if action.is_empty() { "set" } else { action.as_str() };
    table.ensure_loaded(path);

    if action == "list" {
        let now = now_secs();
        table.timers.retain(|t| !(t.fired && now - t.ends_at > 300.0));
        let rows: Vec<Value> = table
            .timers
            .iter()
            .map(|t| {
                json!({
                    "id": t.id,
                    "label": t.label,
                    "fired": t.fired,
                    "seconds_left": round_int(t.ends_at - now).max(0),
                })
            })
            .collect();
        let watchers = list_watchers_at(&watchers_file(path));
        return Ok(json!({"status": "ok", "timers": rows, "watchers": watchers}));
    }

    if action == "cancel" {
        let tid = text_arg(args, "timer_id").trim().to_string();
        let watch_path = watchers_file(path);
        if tid.starts_with("w-") {
            return Ok(cancel_watcher_at(&watch_path, &tid)
                .unwrap_or_else(|| json!({"error": "No matching watcher to cancel."})));
        }
        let removed = if !tid.is_empty() {
            match table.timers.iter().position(|t| t.id == tid) {
                Some(idx) => Some(table.timers.remove(idx)),
                None => None,
            }
        } else if table.timers.len() == 1 {
            table.timers.pop()
        } else {
            None
        };
        let Some(target) = removed else {
            let cancelled = if tid.is_empty() {
                None
            } else {
                cancel_watcher_at(&watch_path, &tid)
            };
            return Ok(cancelled.unwrap_or_else(|| json!({"error": "No matching timer to cancel."})));
        };
        table.save(path);
        return Ok(json!({"status": "cancelled", "id": target.id, "label": target.label}));
    }

    if action == "watch" {
        // desktop_local.set_timer watch branch -> win_system.watch_target.
        let watch_kind = {
            let w = text_arg(args, "watch");
            if w.is_empty() {
                let k = text_arg(args, "kind");
                if k.is_empty() { "process".to_string() } else { k }
            } else {
                w
            }
        };
        let target_name = text_arg(args, "target").trim().to_string();
        let raw_secs = match (number_arg(args, "seconds"), number_arg(args, "minutes")) {
            (Ok(secs), Ok(mins)) => secs + mins * 60.0,
            _ => 0.0,
        };
        let timeout_sec = if raw_secs >= 1.0 { raw_secs } else { 3600.0 };
        let label = truncate_chars(text_arg(args, "label").trim(), 120);
        let watch_path = watchers_file(path);
        if watch_kind.trim().to_lowercase() == "process" {
            let probe_target = target_name.clone();
            return Ok(watch_target_at(
                &watch_kind,
                &target_name,
                &label,
                timeout_sec,
                3.0,
                &watch_path,
                move || Some(Observation::Process(process_running(&probe_target))),
                true,
            ));
        }
        let downloads = home_dir().join("Downloads");
        let probe_target = target_name.clone();
        return Ok(watch_target_at(
            &watch_kind,
            &target_name,
            &label,
            timeout_sec,
            3.0,
            &watch_path,
            move || {
                Some(Observation::Download(scan_download_state(
                    &probe_target,
                    &downloads,
                )))
            },
            true,
        ));
    }

    // action == "set" (any unknown action falls through to set, like Python)
    let (Ok(seconds), Ok(minutes)) = (number_arg(args, "seconds"), number_arg(args, "minutes")) else {
        return Ok(json!({"error": "Provide seconds or minutes as a number."}));
    };
    let secs = seconds + minutes * 60.0;
    if !(1.0..=86400.0).contains(&secs) {
        return Ok(json!({"error": "Timer must be between 1 second and 24 hours."}));
    }
    let label = {
        let raw = text_arg(args, "label");
        let trimmed = truncate_chars(raw.trim(), 120);
        if trimmed.is_empty() { "Reminder".to_string() } else { trimmed }
    };
    let mut tid = new_id();
    for _ in 0..8 {
        if !table.timers.iter().any(|t| t.id == tid) {
            break;
        }
        tid = new_id();
    }
    let ends_at = now_secs() + secs;
    table.timers.push(Timer {
        id: tid.clone(),
        label: label.clone(),
        ends_at,
        fired: false,
    });
    table.save(path);
    Ok(json!({
        "status": "set",
        "id": tid,
        "label": label,
        "seconds": round_int(secs),
    }))
}

impl Tool for SetTimer {
    fn name(&self) -> &'static str {
        "set_timer"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "set_timer", "description": "Timer or watch(process/download).", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["set", "list", "cancel", "watch"]}, "watch": {"type": "STRING", "enum": ["process", "download"]}, "target": {"type": "STRING"}, "minutes": {"type": "INTEGER"}, "seconds": {"type": "INTEGER"}, "label": {"type": "STRING"}, "timer_id": {"type": "STRING"}}}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Timers: set (minutes/seconds), list, cancel (ยกเลิก/ยกเลิกการเตือน removes a timer — not list), watch a process or download."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let path = default_timer_path();
        let mut table = timers()
            .lock()
            .map_err(|_| "set_timer: timer table lock poisoned".to_string())?;
        handle(args, &path, &mut table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unique scratch dir per test so parallel tests never share timers.json.
    /// Lives under the crate's target dir because this host's system temp dir
    /// refuses directory creation.
    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("set-timer-tests")
            .join(format!("{}-{}-{}", tag, std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("timers.json")
    }

    #[test]
    fn set_list_cancel_roundtrip() {
        let path = scratch("roundtrip");
        let mut table = Table::default();

        let set = handle(&json!({"minutes": 2, "label": "Tea"}), &path, &mut table).expect("set");
        assert_eq!(set["status"], "set");
        assert_eq!(set["label"], "Tea");
        assert_eq!(set["seconds"], 120);
        let id = set["id"].as_str().expect("id").to_string();
        assert!(id.starts_with("t-"), "{id}");
        assert_eq!(id.len(), 8, "{id}");

        // Pending timer persisted to disk.
        let rows: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("timers.json")).expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], id.as_str());
        assert_eq!(rows[0]["label"], "Tea");

        let listed = handle(&json!({"action": "list"}), &path, &mut table).expect("list");
        assert_eq!(listed["status"], "ok");
        let timers = listed["timers"].as_array().expect("timers array");
        assert_eq!(timers.len(), 1);
        assert_eq!(timers[0]["id"], id.as_str());
        assert_eq!(timers[0]["label"], "Tea");
        assert_eq!(timers[0]["fired"], false);
        let left = timers[0]["seconds_left"].as_i64().expect("seconds_left");
        assert!((119..=120).contains(&left), "seconds_left {left}");

        // A fresh table seeds itself from disk and sees the same pending timer.
        let mut reloaded = Table::default();
        let listed2 = handle(&json!({"action": "list"}), &path, &mut reloaded).expect("list reloaded");
        let rows2 = listed2["timers"].as_array().expect("timers array");
        assert_eq!(rows2.len(), 1);
        assert_eq!(rows2[0]["id"], id.as_str());
        assert_eq!(rows2[0]["fired"], false);

        let cancelled =
            handle(&json!({"action": "cancel", "timer_id": id}), &path, &mut table).expect("cancel");
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["id"], id.as_str());
        assert_eq!(cancelled["label"], "Tea");

        let after = handle(&json!({"action": "list"}), &path, &mut table).expect("list after");
        assert!(after["timers"].as_array().expect("timers array").is_empty());
        let saved: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("timers.json")).expect("rows");
        assert!(saved.is_empty());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn default_action_is_set_and_seconds_alone_works() {
        let path = scratch("default-action");
        let mut table = Table::default();
        let out = handle(&json!({"seconds": 30}), &path, &mut table).expect("set");
        assert_eq!(out["status"], "set");
        assert_eq!(out["seconds"], 30);
        assert_eq!(out["label"], "Reminder");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn cancel_with_empty_id_removes_the_only_timer() {
        let path = scratch("cancel-empty");
        let mut table = Table::default();
        let out = handle(&json!({"minutes": 1, "label": "Only"}), &path, &mut table).expect("set");
        let id = out["id"].as_str().expect("id").to_string();

        let cancelled = handle(&json!({"action": "cancel"}), &path, &mut table).expect("cancel");
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["id"], id.as_str());
        assert_eq!(cancelled["label"], "Only");
        assert!(table.timers.is_empty());

        // Nothing left to cancel.
        let again = handle(&json!({"action": "cancel"}), &path, &mut table).expect("cancel again");
        assert_eq!(again["error"], "No matching timer to cancel.");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn cancel_with_empty_id_needs_exactly_one_timer() {
        let path = scratch("cancel-ambiguous");
        let mut table = Table::default();
        handle(&json!({"minutes": 1, "label": "A"}), &path, &mut table).expect("set a");
        handle(&json!({"minutes": 2, "label": "B"}), &path, &mut table).expect("set b");
        let out = handle(&json!({"action": "cancel", "timer_id": ""}), &path, &mut table).expect("cancel");
        assert_eq!(out["error"], "No matching timer to cancel.");
        assert_eq!(table.timers.len(), 2);

        let unknown =
            handle(&json!({"action": "cancel", "timer_id": "t-zzzzzz"}), &path, &mut table).expect("cancel unknown");
        assert_eq!(unknown["error"], "No matching timer to cancel.");
        assert_eq!(table.timers.len(), 2);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn set_validates_seconds_and_minutes() {
        let path = scratch("validation");
        let mut table = Table::default();
        let too_short = handle(&json!({"seconds": 0}), &path, &mut table).expect("short");
        assert_eq!(too_short["error"], "Timer must be between 1 second and 24 hours.");
        let too_long = handle(&json!({"minutes": 1441}), &path, &mut table).expect("long");
        assert_eq!(too_long["error"], "Timer must be between 1 second and 24 hours.");
        let junk = handle(&json!({"seconds": "soon"}), &path, &mut table).expect("junk");
        assert_eq!(junk["error"], "Provide seconds or minutes as a number.");
        assert!(table.timers.is_empty());
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn list_drops_fired_timers_older_than_five_minutes() {
        let path = scratch("prune");
        let mut table = Table::default();
        let now = now_secs();
        table.timers.push(Timer { id: "t-old".into(), label: "Old".into(), ends_at: now - 301.0, fired: true });
        table.timers.push(Timer { id: "t-recent".into(), label: "Recent".into(), ends_at: now - 60.0, fired: true });
        table.timers.push(Timer { id: "t-live".into(), label: "Live".into(), ends_at: now + 45.0, fired: false });
        table.loaded = true;

        let listed = handle(&json!({"action": "list"}), &path, &mut table).expect("list");
        let timers = listed["timers"].as_array().expect("timers array");
        let ids: Vec<&str> = timers.iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["t-recent", "t-live"]);
        assert_eq!(timers[0]["seconds_left"], 0);
        assert_eq!(timers[1]["seconds_left"], 45);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn watch_validates_kind_and_process_target() {
        let path = scratch("watch-validate");
        let watch_path = watchers_file(&path);
        let mut table = Table::default();

        let bad_kind = handle(
            &json!({"action": "watch", "watch": "bogus", "target": "x"}),
            &path,
            &mut table,
        )
        .expect("bad kind");
        assert_eq!(bad_kind["error"], "watch kind must be 'process' or 'download'.");

        let no_target = handle(
            &json!({"action": "watch", "watch": "process"}),
            &path,
            &mut table,
        )
        .expect("missing target");
        assert_eq!(
            no_target["error"],
            "Watching a process requires target=<process name or PID>."
        );

        // Default kind is process when neither `watch` nor `kind` is given.
        let defaulted =
            handle(&json!({"action": "watch", "target": "  "}), &path, &mut table).expect("default");
        assert_eq!(
            defaulted["error"],
            "Watching a process requires target=<process name or PID>."
        );

        // `kind` is accepted as an alias for `watch` (desktop_local reads both).
        let alias = handle(
            &json!({"action": "watch", "kind": "nope", "target": "x"}),
            &path,
            &mut table,
        )
        .expect("kind alias");
        assert_eq!(alias["error"], "watch kind must be 'process' or 'download'.");

        // Nothing was registered, so no watcher state file was written.
        assert!(!watch_path.exists(), "{}", watch_path.display());

        // Cancelling an unknown watcher id reports the Python error.
        let missing =
            handle(&json!({"action": "cancel", "timer_id": "w-abc123"}), &path, &mut table)
                .expect("cancel");
        assert_eq!(missing["error"], "No matching watcher to cancel.");

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn watch_process_not_running_returns_not_running_without_registering() {
        let path = scratch("watch-not-running");
        let watch_path = watchers_file(&path);
        let mut table = Table::default();

        // Injected probe: the process is already gone at registration time.
        let out = watch_target_at(
            "process",
            "fake.exe",
            "",
            3600.0,
            3.0,
            &watch_path,
            || Some(Observation::Process(false)),
            false,
        );
        assert_eq!(out["status"], "not_running");
        assert_eq!(out["kind"], "process");
        assert_eq!(out["target"], "fake.exe");
        assert_eq!(out["note"], "Process 'fake.exe' is not currently running.");
        assert!(!watch_path.exists());

        // Real `handle` path: the live `tasklist` probe does not know this name.
        let real = handle(
            &json!({"action": "watch", "watch": "process", "target": "hark-no-such-process-xyz"}),
            &path,
            &mut table,
        )
        .expect("real watch");
        assert_eq!(real["status"], "not_running", "{real}");
        assert_eq!(
            real["note"],
            "Process 'hark-no-such-process-xyz' is not currently running."
        );
        assert!(!watch_path.exists());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn watch_process_registers_watcher_and_step_fires_when_it_exits() {
        let path = scratch("watch-process");
        let watch_path = watchers_file(&path);

        // Registration probe says "running"; spawn=false so no thread starts.
        let out = watch_target_at(
            "process",
            "ffmpeg.exe",
            "ffmpeg done",
            3600.0,
            3.0,
            &watch_path,
            || Some(Observation::Process(true)),
            false,
        );
        assert_eq!(out["status"], "watching");
        let id = out["id"].as_str().expect("id").to_string();
        assert!(id.starts_with("w-"), "{id}");
        assert_eq!(id.len(), 8, "{id}");
        assert_eq!(out["kind"], "process");
        assert_eq!(out["target"], "ffmpeg.exe");
        assert_eq!(out["label"], "ffmpeg done");

        // The watcher record is in the state file, not yet fired.
        let rows = load_watchers(&watch_path);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].kind, "process");
        assert_eq!(rows[0].label, "ffmpeg done");
        assert!(!rows[0].fired);
        assert_eq!(rows[0].timeout_sec, 3600.0);

        // Drive the pure polling state machine: running, running, probe failure, exited.
        let checks = vec![
            Some(Observation::Process(true)),
            Some(Observation::Process(true)),
            None,
            Some(Observation::Process(false)),
        ];
        let mut checks = checks.into_iter();
        let mut probe = move || checks.next().flatten();
        let mut state = WatchState::new(WatchKind::Process, &DownloadScan::default());
        assert!(!state.step(&mut probe));
        assert!(!state.step(&mut probe));
        assert!(!state.step(&mut probe));
        assert!(state.step(&mut probe));

        // Firing flips the persisted record; `list` reports it as fired.
        mark_watcher_fired(&watch_path, &id);
        let listed = list_watchers_at(&watch_path);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], id.as_str());
        assert_eq!(listed[0]["fired"], true);
        assert_eq!(listed[0]["kind"], "process");
        assert_eq!(listed[0]["target"], "ffmpeg.exe");
        assert_eq!(listed[0]["label"], "ffmpeg done");
        assert!(listed[0]["elapsed_sec"].as_i64().unwrap() >= 0);

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn watch_download_step_fires_when_partial_disappears() {
        let initial = DownloadScan {
            partials: vec!["installer.exe.crdownload".into()],
            files: BTreeMap::new(),
        };
        let mut state = WatchState::new(WatchKind::Download, &initial);
        assert!(state.had_partial);

        // Still downloading: partial present, nothing fires.
        assert!(!state.step(|| {
            Some(Observation::Download(DownloadScan {
                partials: vec!["installer.exe.crdownload".into()],
                files: BTreeMap::new(),
            }))
        }));
        // Partial gone -> download finished.
        assert!(state.step(|| Some(Observation::Download(DownloadScan::default()))));

        // A watcher that never saw a partial does not fire on an empty scan...
        let mut quiet = WatchState::new(WatchKind::Download, &DownloadScan::default());
        assert!(!quiet.step(|| Some(Observation::Download(DownloadScan::default()))));
        // ...but a partial appearing later arms it, and its disappearance fires it.
        assert!(!quiet.step(|| {
            Some(Observation::Download(DownloadScan {
                partials: vec!["big.zip.part".into()],
                files: BTreeMap::new(),
            }))
        }));
        assert!(quiet.had_partial);
        assert!(quiet.step(|| Some(Observation::Download(DownloadScan::default()))));

        // Probe failures never fire.
        let mut failing = WatchState::new(WatchKind::Download, &initial);
        assert!(!failing.step(|| None));
    }

    #[test]
    fn watch_download_step_fires_when_new_file_size_stabilizes() {
        let initial = DownloadScan {
            partials: Vec::new(),
            files: BTreeMap::from([("old.pdf".to_string(), 100)]),
        };
        let scan = |name: &str, size: i64| DownloadScan {
            partials: Vec::new(),
            files: BTreeMap::from([
                ("old.pdf".to_string(), 100),
                (name.to_string(), size),
            ]),
        };

        let mut state = WatchState::new(WatchKind::Download, &initial);
        // First sighting of the new file: no previous size to compare with.
        let first = scan("report.pdf", 500);
        assert!(!state.step(|| Some(Observation::Download(first.clone()))));
        // Same size again -> stable -> fired.
        assert!(state.step(|| Some(Observation::Download(first.clone()))));

        // A zero-byte new file never counts as finished.
        let mut zero = WatchState::new(WatchKind::Download, &initial);
        let empty = scan("empty.pdf", 0);
        assert!(!zero.step(|| Some(Observation::Download(empty.clone()))));
        assert!(!zero.step(|| Some(Observation::Download(empty.clone()))));

        // A file that is still growing does not fire until its size repeats.
        let mut growing = WatchState::new(WatchKind::Download, &initial);
        assert!(!growing.step(|| Some(Observation::Download(scan("big.zip", 100)))));
        assert!(!growing.step(|| Some(Observation::Download(scan("big.zip", 200)))));
        assert!(growing.step(|| Some(Observation::Download(scan("big.zip", 200)))));
    }

    #[test]
    fn watch_labels_default_and_truncate_like_python() {
        let path = scratch("watch-labels");
        let watch_path = watchers_file(&path);
        let no_files = || Some(Observation::Download(DownloadScan::default()));

        let proc_default = watch_target_at(
            "PROCESS",
            " ffmpeg.exe ",
            "",
            3600.0,
            3.0,
            &watch_path,
            || Some(Observation::Process(true)),
            false,
        );
        assert_eq!(proc_default["kind"], "process");
        assert_eq!(proc_default["target"], "ffmpeg.exe");
        assert_eq!(proc_default["label"], "Process ffmpeg.exe finished");

        let dl_default = watch_target_at(
            "download",
            "report.pdf",
            "",
            3600.0,
            3.0,
            &watch_path,
            no_files,
            false,
        );
        assert_eq!(dl_default["label"], "Download finished: report.pdf");

        let dl_any = watch_target_at("download", "", "", 3600.0, 3.0, &watch_path, no_files, false);
        assert_eq!(dl_any["label"], "Download finished");

        let long_label = "L".repeat(200);
        let custom = watch_target_at(
            "download",
            "x",
            &long_label,
            3600.0,
            3.0,
            &watch_path,
            no_files,
            false,
        );
        assert_eq!(custom["label"].as_str().unwrap().chars().count(), 120);

        // timeout clamps to 1..=86400, poll to >= 0.02 like watch_target.
        let _ = watch_target_at("download", "y", "tiny", 0.5, 3.0, &watch_path, no_files, false);
        let _ = watch_target_at("download", "z", "huge", 999_999.0, 3.0, &watch_path, no_files, false);
        let rows = load_watchers(&watch_path);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[4].timeout_sec, 1.0);
        assert_eq!(rows[5].timeout_sec, 86400.0);

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn list_and_cancel_watchers_from_state_file() {
        let path = scratch("watch-list-cancel");
        let watch_path = watchers_file(&path);
        let mut table = Table::default();
        let now = now_secs();

        append_watcher(
            &watch_path,
            &Watcher {
                id: "w-oldfired".into(),
                kind: "process".into(),
                target: "a.exe".into(),
                label: "Old fired".into(),
                started_at: now - 400.0,
                timeout_sec: 3600.0,
                fired: true,
            },
        );
        append_watcher(
            &watch_path,
            &Watcher {
                id: "w-recentfired".into(),
                kind: "download".into(),
                target: "x".into(),
                label: "Recent fired".into(),
                started_at: now - 60.0,
                timeout_sec: 3600.0,
                fired: true,
            },
        );
        append_watcher(
            &watch_path,
            &Watcher {
                id: "w-live".into(),
                kind: "process".into(),
                target: "b.exe".into(),
                label: "Live".into(),
                started_at: now - 10.0,
                timeout_sec: 3600.0,
                fired: false,
            },
        );

        // `list` reports watchers alongside timers and prunes the long-fired one.
        let listed = handle(&json!({"action": "list"}), &path, &mut table).expect("list");
        assert_eq!(listed["status"], "ok");
        assert_eq!(listed["timers"], json!([]));
        let watchers = listed["watchers"].as_array().expect("watchers");
        let ids: Vec<&str> = watchers.iter().map(|w| w["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["w-recentfired", "w-live"]);
        assert_eq!(watchers[0]["fired"], true);
        assert_eq!(watchers[1]["fired"], false);
        let elapsed = watchers[1]["elapsed_sec"].as_i64().expect("elapsed");
        assert!((9..=12).contains(&elapsed), "elapsed {elapsed}");
        assert_eq!(load_watchers(&watch_path).len(), 2);

        // cancel by w- id removes the row and reports the Python shape.
        let cancelled =
            handle(&json!({"action": "cancel", "timer_id": "w-live"}), &path, &mut table)
                .expect("cancel");
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["id"], "w-live");
        assert_eq!(cancelled["label"], "Live");
        assert_eq!(load_watchers(&watch_path).len(), 1);

        let again = handle(&json!({"action": "cancel", "timer_id": "w-live"}), &path, &mut table)
            .expect("cancel again");
        assert_eq!(again["error"], "No matching watcher to cancel.");

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn process_running_in_matches_name_substring_or_pid() {
        let sample = "\"chrome.exe\",\"1234\",\"Console\",\"1\",\"204,800 K\"\r\n\
                      \"notepad.exe\",\"55\",\"Console\",\"1\",\"10,000 K\"\r\n\
                      \"System\",\"4\",\"Services\",\"0\",\"144 K\"\r\n";
        assert!(process_running_in(sample, "chrome"));
        assert!(process_running_in(sample, "CHROME.EXE"));
        assert!(process_running_in(sample, "notep"));
        assert!(process_running_in(sample, "1234"));
        assert!(process_running_in(sample, "4"));
        assert!(!process_running_in(sample, "9999"));
        assert!(!process_running_in(sample, "firefox"));
        assert!(!process_running_in(sample, ""));
        assert!(!process_running_in("", "chrome"));
    }

    #[test]
    fn scan_download_state_lists_partials_and_matching_files() {
        let path = scratch("watch-scan");
        let dir = path.parent().expect("parent").to_path_buf();
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("big.zip.crdownload"), vec![b'x'; 10]).expect("partial");
        std::fs::write(dir.join("report.pdf"), vec![b'y'; 20]).expect("report");
        std::fs::write(dir.join("other.txt"), vec![b'z'; 5]).expect("other");
        std::fs::write(dir.join(".hidden.part"), vec![b'h'; 1]).expect("hidden");
        std::fs::write(dir.join("desktop.ini"), vec![b'd'; 1]).expect("ini");
        std::fs::create_dir(dir.join("folder.part")).expect("folder");

        let all = scan_download_state("", &dir);
        assert_eq!(all.partials, vec!["big.zip.crdownload".to_string()]);
        assert_eq!(all.files.len(), 2);
        assert_eq!(all.files.get("report.pdf"), Some(&20));
        assert_eq!(all.files.get("other.txt"), Some(&5));

        let filtered = scan_download_state("REPORT", &dir);
        assert!(filtered.partials.is_empty());
        assert_eq!(filtered.files.len(), 1);
        assert_eq!(filtered.files.get("report.pdf"), Some(&20));

        let missing = scan_download_state("", &dir.join("nope"));
        assert_eq!(missing, DownloadScan::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawned_watcher_thread_marks_the_state_file_fired() {
        let path = scratch("watch-thread");
        let watch_path = watchers_file(&path);

        // Registration probe sees it running; the thread's next tick sees it gone.
        let calls = Arc::new(AtomicU64::new(0));
        let probe_calls = Arc::clone(&calls);
        let out = watch_target_at(
            "process",
            "short.exe",
            "short done",
            30.0,
            0.02,
            &watch_path,
            move || {
                let n = probe_calls.fetch_add(1, Ordering::SeqCst);
                Some(Observation::Process(n == 0))
            },
            true,
        );
        assert_eq!(out["status"], "watching", "{out}");
        let id = out["id"].as_str().expect("id").to_string();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut fired = false;
        while Instant::now() < deadline {
            if let Some(row) = load_watchers(&watch_path).into_iter().find(|w| w.id == id) {
                if row.fired {
                    fired = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(fired, "watcher {id} never fired");
        assert!(calls.load(Ordering::SeqCst) >= 2);

        // The fired watcher is listed and can still be cancelled away.
        let listed = list_watchers_at(&watch_path);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["fired"], true);
        let cancelled = cancel_watcher_at(&watch_path, &id).expect("cancel");
        assert_eq!(cancelled["status"], "cancelled");
        assert!(load_watchers(&watch_path).is_empty());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn cancel_watcher_signals_the_stop_flag() {
        let path = scratch("watch-stop");
        let watch_path = watchers_file(&path);
        let out = watch_target_at(
            "process",
            "long.exe",
            "",
            30.0,
            0.05,
            &watch_path,
            || Some(Observation::Process(true)),
            true,
        );
        assert_eq!(out["status"], "watching", "{out}");
        let id = out["id"].as_str().expect("id").to_string();
        assert!(watch_stops()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&id));

        let cancelled = cancel_watcher_at(&watch_path, &id).expect("cancel");
        assert_eq!(cancelled["id"], id.as_str());
        assert!(!watch_stops()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&id));
        assert!(load_watchers(&watch_path).is_empty());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }
}
