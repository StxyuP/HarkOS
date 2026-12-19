//! Durable proactive event inbox (`events.jsonl`) and in-process pub/sub bus.
//!
//! Ensures background timers, download/process watchers, and async completions never
//! vanish silently: every fired event is persisted to `events.jsonl` and broadcast to
//! live subscribers (e.g. Tauri Orb HUD and active Gemini Live sessions).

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
        json!({
            "kind": "proactive_event",
            "event_id": self.id,
            "event_kind": self.kind,
            "source": self.source,
            "step": self.title,
            "detail": if self.detail.is_empty() { self.title.clone() } else { format!("{} · {}", self.title, self.detail) },
            "delivery_policy": self.delivery_policy,
            "status": "done",
            "tone": if self.kind == "timer_fired" { "amber" } else { "cyan" },
            "created_at": self.created_at,
            "acked": self.acked,
        })
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn new_event_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut h = RandomState::new().build_hasher();
    h.write_u64(now_secs());
    h.write_u64(n);
    format!("ev-{:08x}", h.finish() & 0xffff_ffff)
}

/// Resolves the default `events.jsonl` path (`$HARK_HOME/events.jsonl` or fallback).
pub fn inbox_path() -> PathBuf {
    if let Ok(home) = std::env::var("HARK_HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("events.jsonl");
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let trimmed = local.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("Hark").join("events.jsonl");
        }
    }
    std::env::temp_dir().join("hark").join("events.jsonl")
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

fn broadcast(ev: &EventRecord) {
    if let Ok(mut list) = subscribers().lock() {
        list.retain(|tx| tx.send(ev.clone()).is_ok());
    }
}

/// Appends one event to `path` and broadcasts it to all live subscribers.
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
        broadcast(&rec);
    }
    rec
}

/// Publishes one durable proactive event to the default `events.jsonl` inbox and broadcasts it.
pub fn publish_event(
    kind: &str,
    source: &str,
    title: &str,
    detail: &str,
    delivery_policy: &str,
) -> EventRecord {
    publish_event_at(&inbox_path(), kind, source, title, detail, delivery_policy, true)
}

/// Reads recent events from `path` (newest first), optionally filtering to unacked only.
pub fn recent_events_at(path: &Path, limit: usize, unread_only: bool) -> Vec<EventRecord> {
    let Ok(_g) = file_lock().lock() else {
        return Vec::new();
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut rows: Vec<EventRecord> = raw
        .lines()
        .filter_map(|line| serde_json::from_str::<EventRecord>(line.trim()).ok())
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

/// Marks one event (`id`) or all events (`id == None`) as acknowledged in `path`.
pub fn ack_event_at(path: &Path, id: Option<&str>) -> usize {
    let Ok(_g) = file_lock().lock() else {
        return 0;
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return 0;
    };
    let mut rows: Vec<EventRecord> = raw
        .lines()
        .filter_map(|line| serde_json::from_str::<EventRecord>(line.trim()).ok())
        .collect();
    let mut updated = 0usize;
    for row in &mut rows {
        let matches = match id {
            Some(target) => !target.is_empty() && row.id == target,
            None => true,
        };
        if matches && !row.acked {
            row.acked = true;
            updated += 1;
        }
    }
    if updated > 0 {
        let mut out = String::new();
        for row in &rows {
            if let Ok(line) = serde_json::to_string(row) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        let _ = fs::write(path, out);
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
        let dir = std::env::temp_dir().join(format!(
            "hark_events_test_{name}_{}",
            std::process::id()
        ));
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
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, e2.id);
        assert_eq!(all[1].id, e1.id);

        assert_eq!(ack_event_at(&path, Some(&e1.id)), 1);
        let unread = recent_events_at(&path, 10, true);
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].id, e2.id);

        assert_eq!(ack_event_at(&path, None), 1);
        assert!(recent_events_at(&path, 10, true).is_empty());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn subscriber_receives_non_silent_events_and_skips_silent_log() {
        let path = temp_inbox("pubsub");
        let rx = subscribe();

        let _silent = publish_event_at(&path, "debug", "test", "Quiet", "", "silent_log", true);
        let loud = publish_event_at(&path, "timer_fired", "set_timer", "Stand up", "5m", "toast_now", true);

        let got = rx.recv_timeout(std::time::Duration::from_millis(200)).expect("should receive toast_now event");
        assert_eq!(got.id, loud.id);
        assert_eq!(got.to_orb_json()["kind"], "proactive_event");

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
