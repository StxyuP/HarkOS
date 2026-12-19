use super::*;

// ---------------------------------------------------------------------------
// watchers — port of win_system.watch_target / list_watchers / cancel_watcher
// ---------------------------------------------------------------------------

const PARTIAL_SUFFIXES: [&str; 3] = [".crdownload", ".part", ".tmp"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WatchKind {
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
pub(super) struct DownloadScan {
    pub(super) partials: Vec<String>,
    pub(super) files: BTreeMap<String, i64>,
}

/// One probe result. `Process(running)` = `_process_running`; `Download(scan)` =
/// `_scan_download_state`.
#[derive(Debug, Clone)]
pub(super) enum Observation {
    Process(bool),
    Download(DownloadScan),
}

/// Polling state machine for one watcher, mirroring the body of Python
/// `watch_target._run`. Pure: the caller supplies the probe closure, so tests drive
/// it tick by tick without spawning a thread or touching the real system.
#[derive(Debug, Clone)]
pub(super) struct WatchState {
    kind: WatchKind,
    initial_files: BTreeMap<String, i64>,
    pub(super) had_partial: bool,
    prev_new: BTreeMap<String, i64>,
}

impl WatchState {
    pub(super) fn new(kind: WatchKind, initial: &DownloadScan) -> Self {
        Self {
            kind,
            initial_files: initial.files.clone(),
            had_partial: kind == WatchKind::Download && !initial.partials.is_empty(),
            prev_new: BTreeMap::new(),
        }
    }

    /// One poll tick. Returns true when the watched process exited / download
    /// finished. A `None` observation is the Python `except Exception: pass` case.
    pub(super) fn step<P: FnMut() -> Option<Observation>>(&mut self, mut probe: P) -> bool {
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
pub(super) struct Watcher {
    pub(super) id: String,
    pub(super) kind: String,
    pub(super) target: String,
    pub(super) label: String,
    pub(super) started_at: f64,
    pub(super) timeout_sec: f64,
    pub(super) fired: bool,
}

/// Watcher state file next to the timer file: `<dir>/watchers.json`.
pub(super) fn watchers_file(timer_path: &Path) -> PathBuf {
    timer_path.with_file_name("watchers.json")
}

pub(super) fn watch_file_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub(super) fn watch_stops() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    static STOPS: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    STOPS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn load_watchers(path: &Path) -> Vec<Watcher> {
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

pub(super) fn save_watchers(path: &Path, rows: &[Watcher]) {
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

pub(super) fn append_watcher(path: &Path, rec: &Watcher) {
    let _guard = watch_file_lock();
    let mut rows = load_watchers(path);
    rows.push(rec.clone());
    save_watchers(path, &rows);
}

/// Mark one watcher fired in the state file (the Rust stand-in for Python's
/// `on_done` desktop notification: the host reads `fired` via `list`).
pub(super) fn mark_watcher_fired(path: &Path, id: &str) {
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
pub(super) fn list_watchers_at(path: &Path) -> Vec<Value> {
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
pub(super) fn cancel_watcher_at(path: &Path, id: &str) -> Option<Value> {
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
pub(super) fn new_watch_id() -> String {
    let t = new_id(); // "t-abcdef"
    format!("w-{}", t.get(2..).unwrap_or("000000"))
}

pub(super) fn home_dir() -> PathBuf {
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
pub(super) fn scan_download_state(target: &str, root: &Path) -> DownloadScan {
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
pub(super) fn process_running_in(stdout: &str, raw: &str) -> bool {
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
pub(super) fn run_hidden_capture(argv: &[&str], timeout: Duration) -> Option<String> {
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
pub(super) fn run_hidden_capture(_argv: &[&str], _timeout: Duration) -> Option<String> {
    None
}

/// Python `_process_running(target)` via `tasklist /FO CSV /NH`.
pub(super) fn process_running(target: &str) -> bool {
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
pub(super) fn sleep_interruptible(total: Duration, stop: &AtomicBool) -> bool {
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
pub(super) fn spawn_watcher_thread<P>(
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
                let title = load_watchers(&watch_path)
                    .into_iter()
                    .find(|w| w.id == thread_id)
                    .map(|w| w.label)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Watcher {thread_id} finished"));
                crate::events::publish_event(
                    "watcher_fired",
                    "watcher",
                    &title,
                    kind.as_str(),
                    "toast_now",
                );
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
pub(super) fn watch_target_at<P>(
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
