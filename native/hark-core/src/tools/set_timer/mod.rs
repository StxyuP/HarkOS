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


mod watch;
#[cfg(test)]
mod tests;

use watch::*;

pub struct SetTimer;

/// One countdown reminder, mirroring the Python dict
/// `{"label": .., "ends_at": .., "fired": ..}` keyed by `t-xxxxxx`.
#[derive(Debug, Clone)]
pub(super) struct Timer {
    id: String,
    label: String,
    ends_at: f64,
    fired: bool,
}

/// In-memory timer table plus the one-shot "seeded from disk" flag.
#[derive(Debug, Default)]
pub(super) struct Table {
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

pub(super) fn timers() -> &'static Mutex<Table> {
    TIMERS.get_or_init(|| Mutex::new(Table::default()))
}

/// `HARK_HOME/timers.json` when HARK_HOME is set, else `<temp>/hark/timers.json`.
pub(super) fn default_timer_path() -> PathBuf {
    crate::state_dir().join("timers.json")
}

pub(super) fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub(super) use crate::cap_chars as truncate_chars;

/// Short random-ish id, same shape as Python's `t-{os.urandom(3).hex()}`.
pub(super) fn new_id() -> String {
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
pub(super) fn text_arg(args: &Value, key: &str) -> String {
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
pub(super) fn number_arg(args: &Value, key: &str) -> Result<f64, ()> {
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
pub(super) fn round_int(x: f64) -> i64 {
    x.round_ties_even() as i64
}


pub(super) fn handle(args: &Value, path: &Path, table: &mut Table) -> Result<Value, String> {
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
        let tid = {
            let primary = text_arg(args, "timer_id").trim().to_string();
            if primary.is_empty() {
                text_arg(args, "id").trim().to_string()
            } else {
                primary
            }
        };
        let label_q = {
            let l = text_arg(args, "label").trim().to_lowercase();
            if l.is_empty() {
                text_arg(args, "target").trim().to_lowercase()
            } else {
                l
            }
        };
        let watch_path = watchers_file(path);
        if tid.starts_with("w-") {
            return Ok(cancel_watcher_at(&watch_path, &tid)
                .unwrap_or_else(|| json!({"error": "No matching watcher to cancel."})));
        }
        let removed = if !tid.is_empty() {
            table
                .timers
                .iter()
                .position(|t| t.id == tid)
                .map(|idx| table.timers.remove(idx))
        } else if !label_q.is_empty() {
            table
                .timers
                .iter()
                .position(|t| t.label.to_lowercase().contains(&label_q) || label_q.contains(&t.label.to_lowercase()))
                .map(|idx| table.timers.remove(idx))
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
        if let Ok(mut stops) = timer_stops().lock() {
            if let Some(stop) = stops.remove(&target.id) {
                stop.store(true, Ordering::Relaxed);
            }
        }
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
        let out = {
            let mut table = timers()
                .lock()
                .map_err(|_| "set_timer: timer table lock poisoned".to_string())?;
            handle(args, &path, &mut table)?
        };
        if out.get("status").and_then(|v| v.as_str()) == Some("set") {
            let tid = out.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let label = out
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("Reminder")
                .to_string();
            let secs = out.get("seconds").and_then(|v| v.as_u64()).unwrap_or(0);
            if !tid.is_empty() && secs > 0 {
                let stop = Arc::new(AtomicBool::new(false));
                if let Ok(mut stops) = timer_stops().lock() {
                    stops.insert(tid.clone(), Arc::clone(&stop));
                }
                let path_c = path.clone();
                let _ = std::thread::Builder::new()
                    .name(format!("hark-timer-{tid}"))
                    .spawn(move || {
                        let cancelled = sleep_interruptible(Duration::from_secs(secs), &stop);
                        if let Ok(mut stops) = timer_stops().lock() {
                            stops.remove(&tid);
                        }
                        if cancelled {
                            return;
                        }
                        let still_pending = if let Ok(mut table) = timers().lock() {
                            if let Some(t) = table.timers.iter_mut().find(|t| t.id == tid && !t.fired) {
                                t.fired = true;
                                table.save(&path_c);
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if still_pending {
                            crate::events::publish_event(
                                "timer_fired",
                                "set_timer",
                                &label,
                                &format!("{secs}s"),
                                "toast_now",
                            );
                        }
                    });
            }
        }
        Ok(out)
    }
}

/// Stop flags for live countdown timer threads so `cancel` wakes them immediately.
fn timer_stops() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    static STOPS: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    STOPS.get_or_init(|| Mutex::new(HashMap::new()))
}

