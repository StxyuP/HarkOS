//! `remember` — Save one durable fact, preference, decision, or rule to long-term memory
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! Handler notes (ported from `hark_tools.py::_remember_validate` + the `remember`
//! ToolSpec handler and `hark_memory.py::remember`):
//! - Validation matches `_remember_validate`: `type` must be one of the five
//!   memory kinds (or empty), and `text` is capped at 8000 characters. A failed
//!   validation returns `{"error", "code": "invalid_arg", "tool": "remember"}`.
//! - `remember()` normalizes whitespace to single spaces, strips, and truncates
//!   to 2000 characters; an empty result is `{"error": "text is required"}`.
//! - Storage is `memories.jsonl` in `$HARK_HOME` (else `<temp>/hark`): one JSON
//!   object per line, `{"id", "text", "type", "ts"}` with `ts` as ISO-8601 UTC.
//!   This replaces the Python SQLite/MEMORY.md backends with a single append-only
//!   file; the success shape follows the native store (`status: "ok"` + `id`).
//! - Every helper takes the storage path, so tests never touch the process env.

use super::Tool;
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::fs::OpenOptions;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Remember;

/// The memory kinds the declaration accepts, sorted like Python's `_MEMORY_TYPES`.
const MEMORY_TYPES: [&str; 5] = ["decision", "fact", "lesson", "note", "preference"];

/// `_remember_validate` rejects anything longer than this (before normalization).
const MAX_INPUT_CHARS: usize = 8000;

/// `remember()` stores at most this many characters.
const MAX_STORED_CHARS: usize = 2000;

/// `$HARK_HOME/memories.jsonl`, else `<temp>/hark/memories.jsonl`.
fn memories_path() -> PathBuf {
    let base = std::env::var("HARK_HOME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("hark"));
    base.join("memories.jsonl")
}

/// Python's `str(args.get(key) or "")` for the scalar types the schema allows.
fn text_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".to_string()
            } else {
                String::new()
            }
        }
        _ => String::new(),
    }
}

/// Python's `re.sub(r"\s+", " ", text).strip()`.
fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `mem-` + 10 random-ish hex characters, same shape as the native store's
/// `mem-{uuid4().hex[:10]}`.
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
    format!("mem-{:010x}", h.finish() & 0x00ff_ffff_ffff)
}

/// Current UTC time as `YYYY-MM-DDTHH:MM:SSZ` (Python's `now_iso()` shape,
/// second precision; the store only needs a lexicographically sortable stamp).
fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    iso_from_unix(secs)
}

/// Unix seconds -> `YYYY-MM-DDTHH:MM:SSZ`.
fn iso_from_unix(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        mo,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 -> (year, month, day). Howard Hinnant's `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

/// Extracts lowercase word tokens for English/spaced text or char 3-grams for Thai/spaceless text.
fn similarity_features(text: &str) -> (Vec<String>, bool) {
    let has_thai = text.chars().any(|c| ('\u{0E00}'..='\u{0E7F}').contains(&c));
    if !has_thai {
        let words: Vec<String> = text
            .to_lowercase()
            .split(|c: char| c.is_whitespace() || c.is_ascii_punctuation())
            .filter(|t| !t.is_empty())
            .map(String::from)
            .collect();
        if words.len() >= 3 {
            return (words, false);
        }
    }
    let chars: Vec<char> = text.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if chars.len() < 3 {
        return (vec![chars.into_iter().collect()], true);
    }
    let grams = chars.windows(3).map(|w| w.iter().collect::<String>()).collect();
    (grams, true)
}

/// Returns true when two same-type memories share enough subject structure to auto-supersede.
fn is_high_confidence_update(old_text: &str, new_text: &str) -> bool {
    let (a, a_gram) = similarity_features(old_text);
    let (b, b_gram) = similarity_features(new_text);
    if a.is_empty() || b.is_empty() || a_gram != b_gram {
        return false;
    }
    let set_a: std::collections::HashSet<&str> = a.iter().map(String::as_str).collect();
    let set_b: std::collections::HashSet<&str> = b.iter().map(String::as_str).collect();
    let inter = set_a.intersection(&set_b).count();
    let union = set_a.union(&set_b).count();
    if union == 0 {
        return false;
    }
    let jaccard = (inter as f64) / (union as f64);
    if a_gram {
        inter >= 6 && jaccard >= 0.45
    } else {
        let shared_prefix = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
        (inter >= 3 && jaccard >= 0.55) || (shared_prefix >= 3 && jaccard >= 0.45)
    }
}

enum ActiveMatch {
    Duplicate(String, String, String, String),
    AutoSupersede(String),
}

/// Scans active (non-superseded) records for an exact duplicate or a same-type update target.
fn find_active_match(path: &Path, text: &str, kind: &str) -> Option<ActiveMatch> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut records: Vec<(String, String, String, String)> = Vec::new();
    let mut superseded: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(sup) = obj.get("supersedes").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
            superseded.insert(sup.trim().to_string());
        }
        let id = obj.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let rec_text = obj.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let rec_kind = obj.get("type").and_then(|v| v.as_str()).unwrap_or("fact").to_string();
        let ts = obj.get("ts").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !id.is_empty() && !rec_text.is_empty() {
            records.push((id, rec_text, rec_kind, ts));
        }
    }
    let target = text.to_lowercase();
    let mut auto_candidate: Option<String> = None;
    for (id, rec_text, rec_kind, ts) in records.into_iter().rev() {
        if superseded.contains(&id) {
            continue;
        }
        if rec_text.to_lowercase() == target {
            return Some(ActiveMatch::Duplicate(id, rec_text, rec_kind, ts));
        }
        if auto_candidate.is_none() && rec_kind == kind && is_high_confidence_update(&rec_text, text) {
            auto_candidate = Some(id);
        }
    }
    auto_candidate.map(ActiveMatch::AutoSupersede)
}

/// Append one memory to the JSONL store at `path` and return the success shape.
fn append(path: &Path, text: &str, kind: &str, supersede_id: Option<&str>) -> Result<Value, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("remember: cannot create {}: {e}", parent.display()))?;
    }
    let explicit_sup = supersede_id.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let mut auto_superseded = false;
    let sup = if explicit_sup.is_some() {
        explicit_sup
    } else {
        match find_active_match(path, text, kind) {
            Some(ActiveMatch::Duplicate(dup_id, dup_text, dup_kind, dup_ts)) => {
                return Ok(json!({
                    "status": "ok",
                    "duplicate": true,
                    "id": dup_id,
                    "type": dup_kind,
                    "text": dup_text,
                    "ts": dup_ts,
                }));
            }
            Some(ActiveMatch::AutoSupersede(old_id)) => {
                auto_superseded = true;
                Some(old_id)
            }
            None => None,
        }
    };
    let id = new_id();
    let ts = now_iso();
    let mut record = json!({
        "id": id,
        "text": text,
        "type": kind,
        "ts": ts,
    });
    if let Some(ref old_id) = sup {
        if let Some(obj) = record.as_object_mut() {
            obj.insert("supersedes".to_string(), json!(old_id));
        }
    }
    let line = serde_json::to_string(&record).map_err(|e| format!("remember: {e}"))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("remember: cannot open {}: {e}", path.display()))?;
    file.write_all(format!("{line}\n").as_bytes())
        .map_err(|e| format!("remember: cannot write {}: {e}", path.display()))?;
    let mut out = json!({
        "status": "ok",
        "id": id,
        "type": kind,
        "text": text,
        "ts": ts,
    });
    if let Some(old_id) = sup {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("superseded_id".to_string(), json!(old_id));
            if auto_superseded {
                obj.insert("auto_superseded".to_string(), json!(true));
            }
        }
    }
    Ok(out)
}

/// Validate + normalize one `remember` call, then append it to `path`.
fn remember_at(args: &Value, path: &Path) -> Result<Value, String> {
    // `_remember_validate`: unknown non-empty type is rejected before anything else.
    let kind = text_arg(args, "type").trim().to_lowercase();
    if !kind.is_empty() && !MEMORY_TYPES.contains(&kind.as_str()) {
        return Ok(json!({
            "error": format!("type must be one of: {}.", MEMORY_TYPES.join(", ")),
            "code": "invalid_arg",
            "tool": "remember",
        }));
    }
    // `_remember_validate`: length check on the raw text, before collapsing.
    let raw_text = text_arg(args, "text");
    if raw_text.chars().count() > MAX_INPUT_CHARS {
        return Ok(json!({
            "error": "text is too long (max 8000 characters).",
            "code": "invalid_arg",
            "tool": "remember",
        }));
    }
    // `remember()`: collapse whitespace, strip, truncate to 2000 characters.
    let text: String = collapse_whitespace(&raw_text)
        .chars()
        .take(MAX_STORED_CHARS)
        .collect();
    if text.is_empty() {
        return Ok(json!({"error": "text is required"}));
    }
    // Secret guard: refuse storing credentials/API keys/tokens into long-term memory.
    if crate::policy::redact_secrets(&text) != text {
        return Ok(json!({
            "refused": true,
            "layer": "secrets",
            "error": "Memory looks like a secret/credential; refused to save.",
        }));
    }
    let kind = if kind.is_empty() {
        "fact".to_string()
    } else {
        kind
    };
    let sup = text_arg(args, "supersede_id");
    let sup_opt = if sup.trim().is_empty() { None } else { Some(sup.as_str()) };
    append(path, &text, &kind, sup_opt)
}

impl Tool for Remember {
    fn name(&self) -> &'static str {
        "remember"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "remember", "description": "Save one durable fact, preference, decision, or rule to long-term memory.", "parameters": {"type": "OBJECT", "properties": {"text": {"type": "STRING", "description": "Self-contained fact."}, "type": {"type": "STRING", "enum": ["fact", "decision", "preference", "note", "lesson"]}}, "required": ["text"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Save one durable preference, decision, rule, or standing fact."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        remember_at(args, &memories_path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Unique scratch dir per test so parallel tests never share memories.jsonl.
    /// Lives under the crate's target dir because this host's system temp dir
    /// refuses directory creation from the test binary.
    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("remember-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("memories.jsonl")
    }

    fn read_lines(path: &Path) -> Vec<Value> {
        fs::read_to_string(path)
            .expect("memories.jsonl")
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).expect("json line"))
            .collect()
    }

    #[test]
    fn append_writes_one_jsonl_line_and_returns_status_ok() {
        let path = scratch("append");

        let out = remember_at(&json!({"text": "User prefers dark roast coffee", "type": "preference"}), &path)
            .expect("remember");
        assert_eq!(out["status"], "ok");
        assert_eq!(out["type"], "preference");
        assert_eq!(out["text"], "User prefers dark roast coffee");
        let id = out["id"].as_str().expect("id");
        assert!(id.starts_with("mem-"), "{id}");
        assert_eq!(id.len(), 14, "{id}");
        let ts = out["ts"].as_str().expect("ts");
        assert_eq!(ts.len(), 20, "{ts}");
        assert!(ts.ends_with('Z') && ts.as_bytes()[10] == b'T', "{ts}");

        let lines = read_lines(&path);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["id"], id);
        assert_eq!(lines[0]["text"], "User prefers dark roast coffee");
        assert_eq!(lines[0]["type"], "preference");
        assert_eq!(lines[0]["ts"], ts);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn appends_accumulate_with_unique_ids_and_default_fact_type() {
        let path = scratch("accumulate");

        let first = remember_at(&json!({"text": "First fact"}), &path).expect("first");
        let second = remember_at(&json!({"text": "Second fact", "type": " LESSON "}), &path).expect("second");
        assert_eq!(first["type"], "fact", "missing type defaults to fact");
        assert_eq!(second["type"], "lesson", "type is trimmed and lowercased");
        assert_ne!(first["id"], second["id"]);

        let lines = read_lines(&path);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["id"], first["id"]);
        assert_eq!(lines[1]["id"], second["id"]);
        assert_eq!(lines[1]["text"], "Second fact");

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn whitespace_is_collapsed_and_text_truncated_to_2000_chars() {
        let path = scratch("normalize");

        let messy = remember_at(&json!({"text": "  User   likes\n\tgreen tea  "}), &path).expect("messy");
        assert_eq!(messy["text"], "User likes green tea");

        let long = "x".repeat(3000);
        let out = remember_at(&json!({"text": long}), &path).expect("long");
        assert_eq!(out["text"].as_str().expect("text").chars().count(), 2000);

        let lines = read_lines(&path);
        assert_eq!(lines[1]["text"].as_str().expect("stored").chars().count(), 2000);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn unknown_type_returns_the_python_validation_error_and_writes_nothing() {
        let path = scratch("bad-type");

        let out = remember_at(&json!({"text": "Something durable", "type": "bogus"}), &path).expect("call");
        assert_eq!(
            out["error"],
            "type must be one of: decision, fact, lesson, note, preference."
        );
        assert_eq!(out["code"], "invalid_arg");
        assert_eq!(out["tool"], "remember");
        assert!(!path.exists(), "validation failure must not create the store");

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn text_over_8000_chars_is_rejected_but_8000_is_accepted() {
        let path = scratch("too-long");

        let over = remember_at(&json!({"text": "a".repeat(8001), "type": "fact"}), &path).expect("over");
        assert_eq!(over["error"], "text is too long (max 8000 characters).");
        assert_eq!(over["code"], "invalid_arg");
        assert_eq!(over["tool"], "remember");
        assert!(!path.exists());

        let at_limit = remember_at(&json!({"text": "a".repeat(8000), "type": "fact"}), &path).expect("limit");
        assert_eq!(at_limit["status"], "ok");
        assert_eq!(at_limit["text"].as_str().expect("text").chars().count(), 2000);
        assert_eq!(read_lines(&path).len(), 1);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn empty_or_whitespace_text_is_required() {
        let path = scratch("empty");

        let empty = remember_at(&json!({"text": ""}), &path).expect("empty");
        assert_eq!(empty["error"], "text is required");
        let blank = remember_at(&json!({"text": " \n\t "}), &path).expect("blank");
        assert_eq!(blank["error"], "text is required");
        let missing = remember_at(&json!({}), &path).expect("missing");
        assert_eq!(missing["error"], "text is required");
        assert!(!path.exists());

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn iso_timestamp_format_is_utc_and_sortable() {
        assert_eq!(iso_from_unix(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_from_unix(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(iso_from_unix(1_767_225_600), "2026-01-01T00:00:00Z");
    }

    #[test]
    fn secret_guard_refuses_api_keys_and_writes_nothing() {
        let path = scratch("secret-guard");
        let out = remember_at(
            &json!({"text": "My Gemini key is AIzaSyAbcdefghijklmno123456789012345"}),
            &path,
        )
        .expect("secret");
        assert_eq!(out["refused"], true);
        assert_eq!(out["layer"], "secrets");
        assert!(!path.exists());
    }

    #[test]
    fn deduplicates_active_fact_and_supports_supersede_id() {
        let path = scratch("dedup-supersede");
        let first = remember_at(&json!({"text": "User prefers dark mode", "type": "preference"}), &path)
            .expect("first");
        let first_id = first["id"].as_str().unwrap().to_string();

        let dup = remember_at(&json!({"text": "user prefers dark mode", "type": "preference"}), &path)
            .expect("dup");
        assert_eq!(dup["duplicate"], true);
        assert_eq!(dup["id"], first_id);
        assert_eq!(read_lines(&path).len(), 1);

        let updated = remember_at(
            &json!({
                "text": "User prefers obsidian solar eclipse mode",
                "type": "preference",
                "supersede_id": first_id
            }),
            &path,
        )
        .expect("updated");
        assert_eq!(updated["superseded_id"], first_id);
        let lines = read_lines(&path);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["supersedes"], first_id);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn auto_supersedes_same_type_updates_in_english_and_thai_without_touching_unrelated_facts() {
        let path = scratch("auto-supersede");
        let m1 = remember_at(
            &json!({"text": "User primary live model is gemini-2.5-flash", "type": "preference"}),
            &path,
        )
        .expect("m1");
        let m1_id = m1["id"].as_str().unwrap().to_string();

        let m2 = remember_at(
            &json!({"text": "User primary live model is gemini-4-live", "type": "preference"}),
            &path,
        )
        .expect("m2");
        assert_eq!(m2["superseded_id"], m1_id);
        assert_eq!(m2["auto_superseded"], true);

        let th1 = remember_at(
            &json!({"text": "ใช้โมเดลหลักคือ gemini-2.5-flash", "type": "decision"}),
            &path,
        )
        .expect("th1");
        let th1_id = th1["id"].as_str().unwrap().to_string();
        let th2 = remember_at(
            &json!({"text": "ใช้โมเดลหลักคือ gemini-4-live", "type": "decision"}),
            &path,
        )
        .expect("th2");
        assert_eq!(th2["superseded_id"], th1_id);
        assert_eq!(th2["auto_superseded"], true);

        let unrelated = remember_at(
            &json!({"text": "Favorite coffee is iced americano", "type": "preference"}),
            &path,
        )
        .expect("unrelated");
        assert!(unrelated.get("superseded_id").is_none());

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }
}
