//! `set_timer` — Timer or watch(process/download)
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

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
        return Ok(json!({"status": "ok", "timers": rows}));
    }

    if action == "cancel" {
        let tid = text_arg(args, "timer_id").trim().to_string();
        if tid.starts_with("w-") {
            // Watchers are not ported; no watcher exists to cancel.
            return Ok(json!({"error": "No matching watcher to cancel."}));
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
            return Ok(json!({"error": "No matching timer to cancel."}));
        };
        table.save(path);
        return Ok(json!({"status": "cancelled", "id": target.id, "label": target.label}));
    }

    if action == "watch" {
        return Err("set_timer watch: handler not ported yet".to_string());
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
    fn watch_is_left_unported() {
        let path = scratch("watch");
        let mut table = Table::default();
        let err = handle(&json!({"action": "watch", "watch": "process", "target": "x"}), &path, &mut table)
            .expect_err("watch should error");
        assert_eq!(err, "set_timer watch: handler not ported yet");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }
}
