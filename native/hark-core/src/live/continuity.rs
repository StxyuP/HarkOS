//! Native Rust Call Continuity Engine (upgraded port of `hark/agent/continuity.py`).
//!
//! Persists atomic, bounded JSONL Call Digests with full Unicode Thai + English
//! search, zero expiration window, automatic live-session transcript/tool/file/window
//! collection, and TPM-budgeted prompt injection on the next Gemini Live call.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_MAX_DIGESTS: usize = 200;
pub const MAX_CONTEXT_CHARS: usize = 900;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallDigest {
    pub id: String,
    pub started_at: String,
    pub ended_at: String,
    pub summary: String,
    #[serde(default)]
    pub open_tasks: Vec<String>,
    #[serde(default)]
    pub files_touched: Vec<String>,
    #[serde(default)]
    pub tools_used: Vec<String>,
    #[serde(default)]
    pub windows_seen: Vec<String>,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_mode() -> String {
    "native-live".to_string()
}

pub fn now_iso_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    iso_from_unix(secs)
}

fn iso_from_unix(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn new_call_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    format!("call-{:08x}{:04x}", (nanos as u64) & 0xffff_ffff, pid & 0xffff)
}

pub fn default_store_path() -> PathBuf {
    if let Ok(custom) = std::env::var("HARK_CONTINUITY_PATH") {
        let t = custom.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let t = local.trim();
        if !t.is_empty() {
            return PathBuf::from(t).join("Hark").join("call_digests.jsonl");
        }
    }
    std::env::temp_dir().join("Hark").join("call_digests.jsonl")
}

fn is_token_sep(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            ',' | '.' | ';' | ':' | '!' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\''
                | '/' | '\\' | '|' | '<' | '>' | '+' | '=' | '*' | '&' | '^' | '%' | '$' | '#'
                | '@' | '~' | '`' | '-'
        )
}

pub fn tokenize_unicode(text: &str) -> Vec<String> {
    let norm = text.trim().to_lowercase();
    if norm.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for part in norm.split(is_token_sep) {
        let p = part.trim();
        if p.chars().count() >= 2 && seen.insert(p.to_string()) {
            out.push(p.to_string());
        }
    }
    if out.is_empty() {
        out.push(norm);
    }
    out
}

/// Scores Unicode Thai + English substring & token matches (`0` = no match).
pub fn score_unicode_match(haystack: &str, query: &str) -> usize {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return 0;
    }
    let h = haystack.trim().to_lowercase();
    if h.is_empty() {
        return 0;
    }
    let mut score = 0usize;
    if h.contains(&q) {
        score += 3;
    }
    for tok in tokenize_unicode(&q) {
        if h.contains(&tok) {
            score += 1;
        }
    }
    score
}

pub struct CallContinuityStore {
    path: PathBuf,
    max_digests: usize,
}

impl CallContinuityStore {
    pub fn new(path: PathBuf, max_digests: usize) -> Self {
        Self {
            path,
            max_digests: max_digests.max(1),
        }
    }

    pub fn default_store() -> Self {
        Self::new(default_store_path(), DEFAULT_MAX_DIGESTS)
    }

    fn read_all(&self) -> Vec<CallDigest> {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        raw.lines()
            .filter_map(|line| {
                let t = line.trim();
                if t.is_empty() {
                    None
                } else {
                    serde_json::from_str::<CallDigest>(t).ok()
                }
            })
            .collect()
    }

    fn write_atomic(&self, rows: &[CallDigest]) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create continuity dir: {e}"))?;
        }
        let mut payload = String::new();
        for row in rows {
            let line = serde_json::to_string(row).map_err(|e| format!("serialize digest: {e}"))?;
            payload.push_str(&line);
            payload.push('\n');
        }
        let tmp = self.path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&tmp, payload.as_bytes()).map_err(|e| format!("write continuity tmp: {e}"))?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            // Windows rename can fail if destination exists; fall back to copy + remove.
            std::fs::copy(&tmp, &self.path).map_err(|e| format!("replace continuity file: {e}"))?;
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(())
    }

    pub fn record(&self, mut digest: CallDigest) -> Result<CallDigest, String> {
        if digest.id.trim().is_empty() {
            digest.id = new_call_id();
        }
        let now = now_iso_utc();
        if digest.started_at.trim().is_empty() {
            digest.started_at = now.clone();
        }
        if digest.ended_at.trim().is_empty() {
            digest.ended_at = now;
        }
        digest.summary = digest.summary.trim().to_string();
        let mut rows = self.read_all();
        rows.push(digest.clone());
        if rows.len() > self.max_digests {
            let drop_n = rows.len() - self.max_digests;
            rows.drain(0..drop_n);
        }
        self.write_atomic(&rows)?;
        Ok(digest)
    }

    pub fn recent(&self, limit: usize) -> Vec<CallDigest> {
        if limit == 0 {
            return Vec::new();
        }
        let rows = self.read_all();
        rows.into_iter().rev().take(limit).collect()
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<CallDigest> {
        let q = query.trim();
        if q.is_empty() {
            return self.recent(limit);
        }
        let rows = self.read_all();
        let mut scored: Vec<(usize, usize, CallDigest)> = rows
            .into_iter()
            .enumerate()
            .filter_map(|(idx, row)| {
                let blob = format!(
                    "{} {} {} {} {} {}",
                    row.summary,
                    row.open_tasks.join(" "),
                    row.files_touched.join(" "),
                    row.tools_used.join(" "),
                    row.windows_seen.join(" "),
                    row.tags.join(" ")
                );
                let pts = score_unicode_match(&blob, q);
                if pts > 0 {
                    Some((pts, idx, row))
                } else {
                    None
                }
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        scored.into_iter().take(limit.max(1)).map(|x| x.2).collect()
    }

    /// Renders the latest `limit` Call Digests into a compact, TPM-budgeted prompt block.
    pub fn build_call_context(&self, limit: usize, mode: &str) -> String {
        let digests = self.recent(limit);
        if digests.is_empty() {
            return String::new();
        }
        let mut lines = vec![format!(
            "[Recent Call Continuity ({mode}, latest {})]",
            digests.len()
        )];
        let mut total_chars = lines[0].chars().count();
        for d in digests {
            let stamp = if !d.ended_at.is_empty() {
                d.ended_at.as_str()
            } else {
                d.started_at.as_str()
            };
            let mut line = format!("- ({stamp}) {}", d.summary.trim());
            if !d.open_tasks.is_empty() {
                line.push_str(&format!(
                    " | open_tasks: {}",
                    d.open_tasks.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
                ));
            }
            if !d.files_touched.is_empty() {
                line.push_str(&format!(
                    " | files: {}",
                    d.files_touched.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
                ));
            }
            if !d.tools_used.is_empty() {
                line.push_str(&format!(
                    " | tools: {}",
                    d.tools_used.iter().take(4).cloned().collect::<Vec<_>>().join(", ")
                ));
            }
            let len = line.chars().count();
            if total_chars + len + 1 > MAX_CONTEXT_CHARS {
                let remaining = MAX_CONTEXT_CHARS.saturating_sub(total_chars + 4);
                if remaining >= 24 {
                    let truncated: String = line.chars().take(remaining).collect();
                    lines.push(format!("{truncated}..."));
                }
                break;
            }
            total_chars += len + 1;
            lines.push(line);
        }
        lines.join("\n")
    }
}

pub fn build_default_call_context(limit: usize, mode: &str) -> String {
    CallContinuityStore::default_store().build_call_context(limit, mode)
}

/// Thread-safe in-flight collector that turns a live session's transcripts, tools, files,
/// and active windows into an atomic `CallDigest` on session exit (zero extra LLM cost).
pub struct CallTranscriptCollector {
    started_at: String,
    mode: String,
    inner: Mutex<CollectorState>,
}

#[derive(Default)]
struct CollectorState {
    user_buf: String,
    model_buf: String,
    turns: Vec<(String, String)>,
    tools_used: Vec<String>,
    files_touched: Vec<String>,
    windows_seen: Vec<String>,
    recorded: bool,
}

fn push_unique_capped(list: &mut Vec<String>, item: &str, cap: usize) {
    let trimmed = item.trim();
    if trimmed.is_empty() || list.len() >= cap {
        return;
    }
    if !list.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
        list.push(trimmed.to_string());
    }
}

fn cap_chars(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push_str("...");
    }
    out
}

impl CallTranscriptCollector {
    pub fn new(mode: &str) -> Self {
        Self {
            started_at: now_iso_utc(),
            mode: mode.to_string(),
            inner: Mutex::new(CollectorState::default()),
        }
    }

    pub fn push_user_text(&self, chunk: &str) {
        let t = chunk.trim();
        if t.is_empty() {
            return;
        }
        if let Ok(mut st) = self.inner.lock() {
            if !st.user_buf.is_empty() {
                st.user_buf.push(' ');
            }
            st.user_buf.push_str(t);
        }
    }

    pub fn push_model_text(&self, chunk: &str) {
        let t = chunk.trim();
        if t.is_empty() {
            return;
        }
        if let Ok(mut st) = self.inner.lock() {
            if !st.model_buf.is_empty() {
                st.model_buf.push(' ');
            }
            st.model_buf.push_str(t);
        }
    }

    pub fn complete_turn(&self) {
        if let Ok(mut st) = self.inner.lock() {
            let u = std::mem::take(&mut st.user_buf).trim().to_string();
            let m = std::mem::take(&mut st.model_buf).trim().to_string();
            if !u.is_empty() || !m.is_empty() {
                if st.turns.len() < 24 {
                    st.turns.push((cap_chars(&u, 120), cap_chars(&m, 140)));
                }
            }
        }
    }

    pub fn note_tool(&self, name: &str, args: &serde_json::Value) {
        if let Ok(mut st) = self.inner.lock() {
            push_unique_capped(&mut st.tools_used, name, 12);
            for key in ["path", "source", "file", "target_path"] {
                if let Some(p) = args.get(key).and_then(|v| v.as_str()) {
                    let pt = p.trim();
                    if !pt.is_empty() && (pt.contains('\\') || pt.contains('/') || pt.contains('.')) {
                        push_unique_capped(&mut st.files_touched, pt, 10);
                    }
                }
            }
        }
    }

    pub fn note_window(&self, title: &str) {
        let t = title.trim();
        if t.is_empty() || t.to_lowercase().contains("harkos") {
            return;
        }
        if let Ok(mut st) = self.inner.lock() {
            push_unique_capped(&mut st.windows_seen, &cap_chars(t, 60), 8);
        }
    }

    pub fn build_digest(&self) -> Option<CallDigest> {
        self.complete_turn();
        let Ok(st) = self.inner.lock() else {
            return None;
        };
        if st.turns.is_empty() && st.tools_used.is_empty() {
            return None;
        }
        let mut parts: Vec<String> = Vec::new();
        for (u, m) in st.turns.iter().rev().take(2).rev() {
            if !u.is_empty() && !m.is_empty() {
                parts.push(format!("U: {u} -> A: {m}"));
            } else if !u.is_empty() {
                parts.push(format!("U: {u}"));
            } else if !m.is_empty() {
                parts.push(format!("A: {m}"));
            }
        }
        let summary = if !parts.is_empty() {
            cap_chars(&parts.join(" | "), 280)
        } else {
            format!("Used tools: {}", st.tools_used.join(", "))
        };
        Some(CallDigest {
            id: new_call_id(),
            started_at: self.started_at.clone(),
            ended_at: now_iso_utc(),
            summary,
            open_tasks: Vec::new(),
            files_touched: st.files_touched.clone(),
            tools_used: st.tools_used.clone(),
            windows_seen: st.windows_seen.clone(),
            mode: self.mode.clone(),
            tags: Vec::new(),
        })
    }

    pub fn finish_and_record_to(&self, store: &CallContinuityStore) -> Option<CallDigest> {
        {
            let Ok(mut st) = self.inner.lock() else {
                return None;
            };
            if st.recorded {
                return None;
            }
            st.recorded = true;
        }
        let digest = self.build_digest()?;
        store.record(digest).ok()
    }

    pub fn finish_and_record(&self) -> Option<CallDigest> {
        self.finish_and_record_to(&CallContinuityStore::default_store())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp_store(tag: &str, max_digests: usize) -> (PathBuf, CallContinuityStore) {
        let dir = std::env::temp_dir().join(format!(
            "hark-continuity-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("call_digests.jsonl");
        (dir, CallContinuityStore::new(path, max_digests))
    }

    #[test]
    fn record_recent_and_bounded_cap() {
        let (dir, store) = tmp_store("cap", 3);
        for i in 1..=5 {
            store
                .record(CallDigest {
                    id: format!("call-{i}"),
                    started_at: "2026-12-19T00:00:00Z".into(),
                    ended_at: format!("2026-12-19T00:0{i}:00Z"),
                    summary: format!("session {i}"),
                    open_tasks: vec![],
                    files_touched: vec![],
                    tools_used: vec!["look".into()],
                    windows_seen: vec![],
                    mode: "native-live".into(),
                    tags: vec![],
                })
                .expect("record");
        }
        let recent = store.recent(10);
        assert_eq!(recent.len(), 3);
        assert_eq!(recent[0].id, "call-5");
        assert_eq!(recent[2].id, "call-3");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unicode_thai_and_english_search_ranks_best_match() {
        let (dir, store) = tmp_store("thai", 10);
        store
            .record(CallDigest {
                id: "c1".into(),
                started_at: "".into(),
                ended_at: "".into(),
                summary: "แก้ระบบ Dictate พิมพ์สดภาษาไทยบน HarkOS".into(),
                open_tasks: vec!["เทสต์ปุ่มลัด".into()],
                files_touched: vec!["dictate.rs".into()],
                tools_used: vec!["dictate".into()],
                windows_seen: vec!["VS Code".into()],
                mode: "native-live".into(),
                tags: vec![],
            })
            .expect("c1");
        store
            .record(CallDigest {
                id: "c2".into(),
                started_at: "".into(),
                ended_at: "".into(),
                summary: "Checked weather in Bangkok".into(),
                open_tasks: vec![],
                files_touched: vec![],
                tools_used: vec!["ask_web".into()],
                windows_seen: vec![],
                mode: "native-live".into(),
                tags: vec![],
            })
            .expect("c2");
        let hits = store.search("พิมพ์สด Dictate", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "c1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_call_context_respects_tpm_char_budget() {
        let (dir, store) = tmp_store("budget", 10);
        for i in 0..5 {
            store
                .record(CallDigest {
                    id: format!("b{i}"),
                    started_at: "".into(),
                    ended_at: "2026-12-19T05:00:00Z".into(),
                    summary: "x".repeat(400),
                    open_tasks: vec!["task".into()],
                    files_touched: vec!["main.rs".into()],
                    tools_used: vec!["act".into()],
                    windows_seen: vec![],
                    mode: "native-live".into(),
                    tags: vec![],
                })
                .expect("rec");
        }
        let ctx = store.build_call_context(5, "native-live");
        assert!(ctx.contains("[Recent Call Continuity"));
        assert!(ctx.chars().count() <= MAX_CONTEXT_CHARS + 16);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transcript_collector_builds_and_records_once() {
        let (dir, store) = tmp_store("collector", 10);
        let col = CallTranscriptCollector::new("native-live");
        col.note_window("HarkOS Orb"); // must be ignored
        col.note_window("Visual Studio Code - hark");
        col.push_user_text("ช่วยเช็กไฟล์ Cargo.toml ให้หน่อย");
        col.note_tool("files", &json!({"action": "read", "path": "native/hark-core/Cargo.toml"}));
        col.push_model_text("เช็กให้แล้วครับ ไม่มี crate เกิน");
        col.complete_turn();

        let saved = col.finish_and_record_to(&store).expect("saved digest");
        assert!(saved.summary.contains("Cargo.toml"));
        assert_eq!(saved.tools_used, vec!["files"]);
        assert_eq!(saved.files_touched, vec!["native/hark-core/Cargo.toml"]);
        assert_eq!(saved.windows_seen, vec!["Visual Studio Code - hark"]);
        // Second call is idempotent (no duplicate record).
        assert!(col.finish_and_record_to(&store).is_none());
        assert_eq!(store.recent(5).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
