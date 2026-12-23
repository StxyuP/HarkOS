//! Lightweight runtime tool-call telemetry (`tool_metrics.jsonl`).
//!
//! Records only tool name, action, source, elapsed milliseconds, success flag,
//! redacted error tag, and output char count — never user text, file bodies, or secrets.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const METRICS_ENV: &str = "HARK_METRICS_PATH";
const MAX_LINES_SOFT: usize = 2000;
static APPEND_LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    static THREAD_METRICS: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static CURRENT_CLOCKS: RefCell<Option<SixClocks>> = const { RefCell::new(None) };
}

/// 6-Clock per-stage latency breakdown (Freefall-style JSONL telemetry).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SixClocks {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_capture_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_uia_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_vlm_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_input_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_verify_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_total_ms: Option<u64>,
}

impl SixClocks {
    fn has_stage(&self) -> bool {
        self.t_capture_ms.is_some()
            || self.t_uia_ms.is_some()
            || self.t_vlm_ms.is_some()
            || self.t_input_ms.is_some()
            || self.t_verify_ms.is_some()
    }
}

/// Starts a fresh 6-clock telemetry scope on the current thread before dispatching a tool.
pub fn begin_clock_scope() {
    CURRENT_CLOCKS.with(|slot| *slot.borrow_mut() = Some(SixClocks::default()));
}

fn add_opt(slot: &mut Option<u64>, ms: u64) {
    *slot = Some(slot.unwrap_or(0).saturating_add(ms));
}

pub fn note_capture_ms(ms: u64) {
    CURRENT_CLOCKS.with(|c| if let Some(ref mut s) = *c.borrow_mut() { add_opt(&mut s.t_capture_ms, ms); });
}

pub fn note_uia_ms(ms: u64) {
    CURRENT_CLOCKS.with(|c| if let Some(ref mut s) = *c.borrow_mut() { add_opt(&mut s.t_uia_ms, ms); });
}

pub fn note_vlm_ms(ms: u64) {
    CURRENT_CLOCKS.with(|c| if let Some(ref mut s) = *c.borrow_mut() { add_opt(&mut s.t_vlm_ms, ms); });
}

pub fn note_input_ms(ms: u64) {
    CURRENT_CLOCKS.with(|c| if let Some(ref mut s) = *c.borrow_mut() { add_opt(&mut s.t_input_ms, ms); });
}

pub fn note_verify_ms(ms: u64) {
    CURRENT_CLOCKS.with(|c| if let Some(ref mut s) = *c.borrow_mut() { add_opt(&mut s.t_verify_ms, ms); });
}

pub fn take_clocks(total_ms: u64) -> Option<SixClocks> {
    CURRENT_CLOCKS.with(|slot| {
        let mut c = slot.borrow_mut().take()?;
        if !c.has_stage() {
            return None;
        }
        c.t_total_ms = Some(total_ms);
        Some(c)
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolMetric {
    pub ts: String,
    pub tool: String,
    pub action: String,
    pub source: String,
    pub duration_ms: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    pub output_chars: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clocks: Option<SixClocks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// Argument key names only (never values) recorded on failures to diagnose schema drift.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_keys: Option<Vec<String>>,
}

/// Run `f` with this thread's metrics file pinned to `path` (restored on exit).
#[cfg(test)]
pub fn with_metrics_path<R>(path: PathBuf, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) {
            THREAD_METRICS.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let prev = THREAD_METRICS.with(|slot| slot.borrow_mut().replace(path));
    let _guard = Restore(prev);
    f()
}

pub fn metrics_path() -> PathBuf {
    if let Some(p) = THREAD_METRICS.with(|slot| slot.borrow().clone()) {
        return p;
    }
    if let Ok(v) = std::env::var(METRICS_ENV) {
        let t = v.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    crate::data_dir().join("tool_metrics.jsonl")
}

/// Extracts a short, redacted error label from a tool result or dispatch error.
pub fn extract_error_kind(output: &Value) -> Option<String> {
    let raw = output
        .get("error")
        .and_then(|v| v.as_str())
        .or_else(|| {
            if output.get("refused").and_then(|v| v.as_bool()) == Some(true) {
                Some("refused")
            } else if output.get("ok").and_then(|v| v.as_bool()) == Some(false) {
                Some("ok_false")
            } else {
                None
            }
        })?;
    let redacted = crate::policy::redact_secrets(raw);
    let compact: String = redacted
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Some(crate::cap_chars(&compact, 80))
}

/// Extracts sorted, clipped argument key names (never values) for failure diagnostics.
pub fn extract_args_keys(args: &Value) -> Option<Vec<String>> {
    let obj = args.as_object()?;
    if obj.is_empty() {
        return None;
    }
    let mut keys: Vec<String> = obj
        .keys()
        .map(|k| crate::cap_chars(k, 32))
        .collect();
    keys.sort();
    keys.truncate(12);
    Some(keys)
}

/// Appends one metric entry; fails silently so telemetry never disrupts tool execution.
pub fn record(
    tool: &str,
    args: &Value,
    source: &str,
    duration_ms: u64,
    ok: bool,
    output: &Value,
) {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let output_chars = serde_json::to_string(output).map(|s| s.chars().count()).unwrap_or(0);
    let error_kind = if ok { None } else { extract_error_kind(output) };
    let args_keys = if ok { None } else { extract_args_keys(args) };
    let verified = output.get("verified").and_then(|v| v.as_bool());
    let via = output
        .get("via")
        .and_then(|v| v.as_str())
        .map(|s| crate::cap_chars(s, 40));
    let entry = ToolMetric {
        ts: crate::now_iso_utc(),
        tool: tool.to_string(),
        action,
        source: source.to_string(),
        duration_ms,
        ok,
        error_kind,
        output_chars,
        clocks: take_clocks(duration_ms),
        verified,
        via,
        args_keys,
    };
    let path = metrics_path();
    let _ = append_at(&path, &entry);
}

fn append_at(path: &Path, entry: &ToolMetric) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut buf = serde_json::to_string(entry).map_err(std::io::Error::other)?;
    buf.push('\n');
    let _guard = APPEND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(buf.as_bytes())?;
    Ok(())
}

pub fn recent(limit: usize) -> Vec<ToolMetric> {
    read_at(&metrics_path(), limit)
}

fn read_at(path: &Path, limit: usize) -> Vec<ToolMetric> {
    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let mut rows: Vec<ToolMetric> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<ToolMetric>(l).ok())
        .collect();
    let cap = limit.clamp(1, MAX_LINES_SOFT);
    if rows.len() > cap {
        rows = rows.split_off(rows.len() - cap);
    }
    rows
}

fn percentile(sorted: &[u64], pct: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = (((sorted.len() - 1) as f64) * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

/// Computes overall and per-tool latency (p50/p95/max) and error rates over the last `limit` calls.
pub fn summarize(limit: usize) -> Value {
    summarize_rows(&recent(limit))
}

pub fn summarize_rows(rows: &[ToolMetric]) -> Value {
    let total = rows.len();
    let ok_calls = rows.iter().filter(|r| r.ok).count();
    let error_calls = total - ok_calls;
    let error_rate_pct = if total == 0 {
        0.0
    } else {
        ((error_calls as f64) * 1000.0 / (total as f64)).round() / 10.0
    };

    let mut all_ms: Vec<u64> = rows.iter().map(|r| r.duration_ms).collect();
    all_ms.sort_unstable();

    let mut groups: BTreeMap<String, Vec<&ToolMetric>> = BTreeMap::new();
    for r in rows {
        let key = if r.action.is_empty() {
            r.tool.clone()
        } else {
            format!("{}.{}", r.tool, r.action)
        };
        groups.entry(key).or_default().push(r);
    }

    let mut by_tool: Vec<Value> = groups
        .into_iter()
        .map(|(name, items)| {
            let mut ms: Vec<u64> = items.iter().map(|i| i.duration_ms).collect();
            ms.sort_unstable();
            let count = items.len();
            let errs = items.iter().filter(|i| !i.ok).count();
            let verified_checks = items.iter().filter(|i| i.verified.is_some()).count();
            let verified_true = items.iter().filter(|i| i.verified == Some(true)).count();
            let avg_ms = ms.iter().sum::<u64>() / (count as u64).max(1);
            let avg_chars = items.iter().map(|i| i.output_chars).sum::<usize>() / count.max(1);
            let mut row = json!({
                "tool": name,
                "calls": count,
                "errors": errs,
                "p50_ms": percentile(&ms, 0.50),
                "p95_ms": percentile(&ms, 0.95),
                "avg_ms": avg_ms,
                "avg_output_chars": avg_chars,
            });
            if verified_checks > 0 {
                if let Some(obj) = row.as_object_mut() {
                    obj.insert("verified_checks".to_string(), json!(verified_checks));
                    obj.insert("verified_true".to_string(), json!(verified_true));
                }
            }
            row
        })
        .collect();
    by_tool.sort_by(|a, b| {
        b.get("p95_ms")
            .and_then(|v| v.as_u64())
            .cmp(&a.get("p95_ms").and_then(|v| v.as_u64()))
    });

    let verified_checks = rows.iter().filter(|r| r.verified.is_some()).count();
    let verified_true = rows.iter().filter(|r| r.verified == Some(true)).count();
    let verified_rate_pct = if verified_checks == 0 {
        None
    } else {
        Some(((verified_true as f64) * 1000.0 / (verified_checks as f64)).round() / 10.0)
    };
    let mut summary = json!({
        "path": metrics_path().display().to_string(),
        "total_calls": total,
        "ok_calls": ok_calls,
        "error_calls": error_calls,
        "error_rate_pct": error_rate_pct,
        "p50_ms": percentile(&all_ms, 0.50),
        "p95_ms": percentile(&all_ms, 0.95),
        "max_ms": all_ms.last().copied().unwrap_or(0),
        "by_tool": by_tool,
    });
    if let Some(rate) = verified_rate_pct {
        if let Some(obj) = summary.as_object_mut() {
            obj.insert("verified_checks".to_string(), json!(verified_checks));
            obj.insert("verified_true".to_string(), json!(verified_true));
            obj.insert("verified_rate_pct".to_string(), json!(rate));
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scratch_path(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let id = N.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("hark-metrics-{tag}-{}-{id}.jsonl", std::process::id()))
    }

    #[test]
    fn record_and_summarize_computes_percentiles_and_error_rate() {
        let path = scratch_path("summary");
        let _ = fs::remove_file(&path);
        with_metrics_path(path.clone(), || {
            record("screen", &json!({"action": "time"}), "live", 5, true, &json!({"time": "17:00"}));
            record("screen", &json!({"action": "time"}), "live", 15, true, &json!({"time": "17:01"}));
            record("act", &json!({"action": "click"}), "live", 120, false, &json!({"error": "target not found"}));
            record("act", &json!({"action": "click"}), "live", 40, true, &json!({"status": "clicked", "verified": false, "via": "send_input"}));
            record("act", &json!({"action": "click"}), "live", 25, true, &json!({"status": "clicked", "verified": true, "via": "uia_invoke"}));

            let s = summarize(50);
            assert_eq!(s["total_calls"], 5);
            assert_eq!(s["ok_calls"], 4);
            assert_eq!(s["error_calls"], 1);
            assert_eq!(s["error_rate_pct"], 20.0);
            assert_eq!(s["verified_checks"], 2);
            assert_eq!(s["verified_true"], 1);
            assert_eq!(s["verified_rate_pct"], 50.0);
            assert_eq!(s["max_ms"], 120);
            let tools = s["by_tool"].as_array().expect("by_tool array");
            assert_eq!(tools[0]["tool"], "act.click");
            assert_eq!(tools[0]["errors"], 1);
            assert_eq!(tools[0]["verified_checks"], 2);
            assert_eq!(tools[0]["verified_true"], 1);
            assert_eq!(tools[1]["tool"], "screen.time");
        });
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn error_kind_redacts_secrets() {
        let out = json!({"error": "auth failed for AIzaSyDummySecretKey12345678901234567"});
        let kind = extract_error_kind(&out).expect("error kind");
        assert!(!kind.contains("AIzaSyDummySecretKey"), "must redact key: {kind}");
    }

    #[test]
    fn failed_record_persists_args_keys_without_values() {
        let path = scratch_path("args_keys");
        let _ = fs::remove_file(&path);
        with_metrics_path(path.clone(), || {
            record(
                "act",
                &json!({"action": "type", "content": "super-secret-text-value"}),
                "live",
                3,
                false,
                &json!({"error": "Text is required."}),
            );
            record(
                "act",
                &json!({"action": "type", "text": "ok-value"}),
                "live",
                5,
                true,
                &json!({"status": "typed"}),
            );
            let raw = fs::read_to_string(&path).expect("read metrics");
            assert!(!raw.contains("super-secret-text-value"), "must never persist arg values");
            let rows = read_at(&path, 10);
            assert_eq!(rows.len(), 2);
            assert_eq!(
                rows[0].args_keys.as_deref(),
                Some(&["action".to_string(), "content".to_string()][..])
            );
            assert!(rows[1].args_keys.is_none());
        });
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn concurrent_appends_never_corrupt_jsonl_lines() {
        let path = scratch_path("concurrent");
        let _ = fs::remove_file(&path);
        let mut handles = Vec::new();
        for t in 0..8 {
            let p = path.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..20 {
                    let entry = ToolMetric {
                        ts: crate::now_iso_utc(),
                        tool: format!("tool_{t}"),
                        action: format!("act_{i}"),
                        source: "rpc".to_string(),
                        duration_ms: i as u64,
                        ok: true,
                        error_kind: None,
                        output_chars: 42,
                        clocks: None,
                        verified: Some(true),
                        via: Some("uia_invoke".to_string()),
                        args_keys: None,
                    };
                    append_at(&p, &entry).expect("append ok");
                }
            }));
        }
        for h in handles {
            h.join().expect("thread ok");
        }
        let raw = fs::read_to_string(&path).expect("read metrics");
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 160, "expected 160 intact JSONL lines");
        for (idx, line) in lines.iter().enumerate() {
            serde_json::from_str::<ToolMetric>(line)
                .unwrap_or_else(|e| panic!("corrupt JSONL line {idx}: {e} :: {line}"));
        }
        let _ = fs::remove_file(&path);
    }
}
