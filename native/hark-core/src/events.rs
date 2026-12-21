//! Durable proactive event inbox (`events.jsonl`) and in-process pub/sub bus.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_RETAINED_EVENTS: usize = 200;

/// One durable proactive event persisted in `events.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventRecord {
    pub id: String,
    pub kind: String,
    pub source: String,
    pub title: String,
    pub detail: String,
    pub delivery_policy: String,
    pub created_at: u64,
    pub acked: bool,
}

impl EventRecord {
    /// Formats this event for the Orb Commander HUD (`hark:core-event`).
    pub fn to_orb_json(&self) -> Value {
        let detail = if self.detail.is_empty() {
            self.title.clone()
        } else {
            format!("{} · {}", self.title, self.detail)
        };
        json!({
            "kind": "proactive_event",
            "event_id": self.id,
            "event_kind": self.kind,
            "source": self.source,
            "step": self.title,
            "detail": detail,
            "delivery_policy": self.delivery_policy,
            "status": "done",
            "tone": if self.kind == "timer_fired" { "amber" } else { "cyan" },
            "created_at": self.created_at,
            "acked": self.acked,
        })
    }
}

/// Resolves the default `events.jsonl` path inside `crate::data_dir()`.
pub fn inbox_path() -> PathBuf {
    crate::data_dir().join("events.jsonl")
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn new_event_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let mut h = RandomState::new().build_hasher();
    h.write_u64(now_secs());
    h.write_u64(SEQ.fetch_add(1, Ordering::Relaxed));
    format!("ev-{:08x}", h.finish() & 0xffff_ffff)
}

fn file_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn subscribers() -> &'static Mutex<Vec<mpsc::Sender<EventRecord>>> {
    static SUBS: OnceLock<Mutex<Vec<mpsc::Sender<EventRecord>>>> = OnceLock::new();
    SUBS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Registers a live in-process subscriber for newly published proactive events.
pub fn subscribe() -> mpsc::Receiver<EventRecord> {
    let (tx, rx) = mpsc::channel();
    if let Ok(mut list) = subscribers().lock() {
        list.push(tx);
    }
    rx
}

/// Appends one event to `path` and broadcasts it to live subscribers unless `silent_log`.
pub fn publish_event_at(
    path: &Path,
    kind: &str,
    source: &str,
    title: &str,
    detail: &str,
    delivery_policy: &str,
    emit_live: bool,
) -> EventRecord {
    let policy = match delivery_policy.trim() {
        "silent_log" | "digest" | "toast_now" | "prep_then_brief" => delivery_policy.trim(),
        _ => "toast_now",
    };
    let rec = EventRecord {
        id: new_event_id(),
        kind: kind.trim().to_string(),
        source: source.trim().to_string(),
        title: title.trim().to_string(),
        detail: detail.trim().to_string(),
        delivery_policy: policy.to_string(),
        created_at: now_secs(),
        acked: false,
    };
    if let Ok(_g) = file_lock().lock() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(line) = serde_json::to_string(&rec) {
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(f, "{line}");
            }
        }
    }
    if emit_live && policy != "silent_log" {
        if let Ok(mut list) = subscribers().lock() {
            list.retain(|tx| tx.send(rec.clone()).is_ok());
        }
    }
    rec
}

/// Publishes one durable proactive event to the default `events.jsonl` inbox.
pub fn publish_event(kind: &str, source: &str, title: &str, detail: &str, policy: &str) -> EventRecord {
    publish_event_at(&inbox_path(), kind, source, title, detail, policy, true)
}

fn read_all(path: &Path) -> Vec<EventRecord> {
    fs::read_to_string(path)
        .map(|raw| raw.lines().filter_map(|l| serde_json::from_str(l.trim()).ok()).collect())
        .unwrap_or_default()
}

/// Reads recent events from `path` (newest first), optionally filtering to unacked only.
pub fn recent_events_at(path: &Path, limit: usize, unread_only: bool) -> Vec<EventRecord> {
    let Ok(_g) = file_lock().lock() else { return Vec::new() };
    let mut rows: Vec<EventRecord> = read_all(path)
        .into_iter()
        .filter(|ev| !unread_only || !ev.acked)
        .collect();
    rows.reverse();
    if limit > 0 && rows.len() > limit {
        rows.truncate(limit);
    }
    rows
}

/// Reads recent events from the default `events.jsonl` inbox.
pub fn recent_events(limit: usize, unread_only: bool) -> Vec<EventRecord> {
    recent_events_at(&inbox_path(), limit, unread_only)
}

/// Marks one event (`id`) or all events (`None`) as acknowledged atomically in `path`.
pub fn ack_event_at(path: &Path, id: Option<&str>) -> usize {
    let Ok(_g) = file_lock().lock() else { return 0 };
    let mut rows = read_all(path);
    let mut updated = 0usize;
    for row in &mut rows {
        let matched = id.map(|t| !t.is_empty() && row.id == t).unwrap_or(true);
        if matched && !row.acked {
            row.acked = true;
            updated += 1;
        }
    }
    if updated > 0 {
        // Bound inbox file size on rewrite so long-running installs never grow unbounded.
        if rows.len() > MAX_RETAINED_EVENTS {
            rows.drain(..rows.len() - MAX_RETAINED_EVENTS);
        }
        let body: String = rows
            .iter()
            .filter_map(|r| serde_json::to_string(r).ok())
            .map(|l| format!("{l}\n"))
            .collect();
        let tmp = path.with_extension("jsonl.tmp");
        if fs::write(&tmp, &body).is_ok() {
            if fs::rename(&tmp, path).is_err() {
                let _ = fs::remove_file(&tmp);
                let _ = fs::write(path, &body);
            }
        } else {
            let _ = fs::write(path, &body);
        }
    }
    updated
}

/// Marks one event (or all when `None`) as acknowledged in the default inbox.
pub fn ack_event(id: Option<&str>) -> usize {
    ack_event_at(&inbox_path(), id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_inbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hark_events_test_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("events.jsonl")
    }

    #[test]
    fn publish_recent_and_ack_roundtrip() {
        let path = temp_inbox("roundtrip");
        let e1 = publish_event_at(&path, "timer_fired", "set_timer", "Tea ready", "3m", "toast_now", false);
        let e2 = publish_event_at(&path, "watcher_fired", "watcher", "Build done", "cargo.exe", "digest", false);
        let all = recent_events_at(&path, 10, false);
        assert_eq!((all.len(), all[0].id.as_str(), all[1].id.as_str()), (2, e2.id.as_str(), e1.id.as_str()));
        assert_eq!(ack_event_at(&path, Some(&e1.id)), 1);
        assert_eq!(recent_events_at(&path, 10, true).len(), 1);
        assert_eq!(ack_event_at(&path, None), 1);
        assert!(recent_events_at(&path, 10, true).is_empty());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn subscriber_receives_non_silent_events_and_skips_silent_log() {
        let path = temp_inbox("pubsub");
        let rx = subscribe();
        let _ = publish_event_at(&path, "debug", "test", "Quiet", "", "silent_log", true);
        let loud = publish_event_at(&path, "timer_fired", "set_timer", "Stand up", "5m", "toast_now", true);
        let got = rx.recv_timeout(std::time::Duration::from_millis(200)).expect("toast_now event");
        assert_eq!(got.id, loud.id);
        assert_eq!(got.to_orb_json()["kind"], "proactive_event");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
