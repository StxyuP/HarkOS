//! `recall_memory` — Search long-term memory (memcore or local) for user preferences, decisions, or context
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! Handler notes (ported from `hark_tools.py` `recall_memory` ToolSpec +
//! `hark_memory.py::recall_memory` / `builtin_memory`):
//! - The query is trimmed and capped at 500 characters; empty -> `{"error": "query is required"}`.
//! - Reads the append-only `memories.jsonl` in `$HARK_HOME` (else `<temp>/hark`),
//!   one record per line `{"id", "text", "type", "ts"}`; malformed lines are skipped.
//! - Scoring is token overlap over `text`, case-insensitive: the text and query
//!   are split on whitespace/punctuation, an exact token hit scores 2 and a
//!   substring hit scores 1 (Thai has no word spaces, so its query words only
//!   match inside the longer text run). Records with score 0 are dropped.
//! - Results sort by score descending, then newest-first (ISO `ts`, then later
//!   line wins for identical stamps). `limit` defaults to 5 and is clamped 1..20.
//! - Returns `{"status": "ok", "memories": [{"id", "text", "type", "ts", "score"}], "count": n}`.
//! - Every helper takes the storage path, so tests never touch the process env.

use super::Tool;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub struct RecallMemory;

const DEFAULT_LIMIT: i64 = 5;
const MAX_LIMIT: i64 = 20;
const MAX_QUERY_CHARS: usize = 500;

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

/// `limit` argument: default when missing/unusable, else clamped to 1..=20.
fn limit_arg(args: &Value) -> i64 {
    let parsed = match args.get("limit") {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
    .unwrap_or(DEFAULT_LIMIT);
    parsed.clamp(1, MAX_LIMIT)
}

/// One line of the memory store.
#[derive(Debug, Clone)]
struct Record {
    id: String,
    text: String,
    kind: String,
    ts: String,
    /// Position in the file; later lines are newer (tiebreak for equal `ts`).
    order: usize,
}

fn string_field(obj: &Map<String, Value>, key: &str) -> String {
    match obj.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Read `memories.jsonl`, skipping blank lines, bad JSON, and lines without text.
/// Unless `include_superseded` is true, records superseded by a newer `"supersedes"` entry are filtered out.
fn read_records(path: &Path, include_superseded: bool) -> Vec<Record> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    let mut superseded_ids = std::collections::HashSet::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(sup) = obj
            .get("supersedes")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            superseded_ids.insert(sup.to_string());
        }
        let Some(Value::String(text)) = obj.get("text") else {
            continue;
        };
        let order = records.len();
        records.push(Record {
            id: string_field(&obj, "id"),
            text: text.clone(),
            kind: string_field(&obj, "type"),
            ts: string_field(&obj, "ts"),
            order,
        });
    }
    if include_superseded || superseded_ids.is_empty() {
        records
    } else {
        records
            .into_iter()
            .filter(|r| r.id.is_empty() || !superseded_ids.contains(&r.id))
            .collect()
    }
}

/// Bidirectionally expands Thai/English phonetic aliases (`spoken <-> canonical`) before search.
pub fn expand_phonetic_query(query: &str, pairs: &[(String, String)]) -> String {
    let base = query.trim();
    if base.is_empty() || pairs.is_empty() {
        return base.to_string();
    }
    let low = base.to_lowercase();
    let mut extras: Vec<String> = Vec::new();
    for (spoken, canonical) in pairs {
        let s = spoken.trim();
        let c = canonical.trim();
        if s.is_empty() || c.is_empty() {
            continue;
        }
        let s_low = s.to_lowercase();
        let c_low = c.to_lowercase();
        if low.contains(&s_low) && !low.contains(&c_low) && !extras.iter().any(|e| e.eq_ignore_ascii_case(c)) {
            extras.push(c.to_string());
        } else if low.contains(&c_low) && !low.contains(&s_low) && !extras.iter().any(|e| e.eq_ignore_ascii_case(s)) {
            extras.push(s.to_string());
        }
    }
    if extras.is_empty() {
        base.to_string()
    } else {
        format!("{base} {}", extras.join(" "))
    }
}

/// Characters that separate tokens: whitespace, ASCII punctuation, and common
/// Unicode punctuation. Everything else (letters, digits, and Thai combining
/// marks, which are not alphanumeric) stays inside a token so Thai words survive.
fn is_separator(c: char) -> bool {
    c.is_whitespace()
        || c.is_ascii_punctuation()
        || matches!(
            c,
            '“' | '”' | '‘' | '’' | '—' | '–' | '…' | '·' | '•' | '。' | '、' | '，' | '．'
                | '！' | '？' | '：' | '；' | '（' | '）' | '「' | '」' | '『' | '』'
        )
}

/// Lowercase and split on separators.
fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(is_separator)
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

/// Overlap score: exact token hit = 2, substring hit = 1, per unique query token.
fn score(text_lower: &str, text_tokens: &[String], query_tokens: &[String]) -> usize {
    let mut total = 0;
    for q in query_tokens {
        if text_tokens.iter().any(|t| t == q) {
            total += 2;
        } else if text_lower.contains(q.as_str()) {
            total += 1;
        }
    }
    total
}

/// Search the JSONL store at `path` for one `recall_memory` call with optional phonetic alias pairs.
fn recall_at_with_aliases(
    path: &Path,
    args: &Value,
    aliases: &[(String, String)],
) -> Result<Value, String> {
    let raw_query: String = text_arg(args, "query")
        .trim()
        .chars()
        .take(MAX_QUERY_CHARS)
        .collect();
    if raw_query.is_empty() {
        return Ok(json!({"error": "query is required"}));
    }
    let query = expand_phonetic_query(&raw_query, aliases);
    let limit = limit_arg(args) as usize;
    let include_superseded = args
        .get("include_superseded")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    // Unique query tokens, first occurrence order.
    let mut query_tokens: Vec<String> = Vec::new();
    for token in tokenize(&query) {
        if !query_tokens.contains(&token) {
            query_tokens.push(token);
        }
    }

    let mut hits: Vec<(usize, Record)> = Vec::new();
    for record in read_records(path, include_superseded) {
        let lower = record.text.to_lowercase();
        let tokens = tokenize(&record.text);
        let points = score(&lower, &tokens, &query_tokens);
        if points > 0 {
            hits.push((points, record));
        }
    }
    // Best score first; ties newest-first (ISO ts, then later line).
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.ts.cmp(&a.1.ts))
            .then_with(|| b.1.order.cmp(&a.1.order))
    });

    let memories: Vec<Value> = hits
        .into_iter()
        .take(limit)
        .map(|(points, r)| {
            json!({
                "id": r.id,
                "text": r.text,
                "type": r.kind,
                "ts": r.ts,
                "score": points,
            })
        })
        .collect();
    let count = memories.len();
    Ok(json!({
        "status": "ok",
        "memories": memories,
        "count": count,
    }))
}

/// Search the JSONL store at `path` for one `recall_memory` call.
#[allow(dead_code)]
fn recall_at(path: &Path, args: &Value) -> Result<Value, String> {
    recall_at_with_aliases(path, args, &[])
}

impl Tool for RecallMemory {
    fn name(&self) -> &'static str {
        "recall_memory"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "recall_memory", "description": "Search long-term memory (memcore or local) for user preferences, decisions, or context.", "parameters": {"type": "OBJECT", "properties": {"query": {"type": "STRING", "description": "Search keywords."}}, "required": ["query"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Search long-term memory for preferences, decisions, or past facts."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let aliases = super::dictate::load_dictionary_pairs();
        recall_at_with_aliases(&memories_path(), args, &aliases)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Unique scratch dir per test so parallel tests never share memories.jsonl.
    /// Lives under the crate's target dir because this host's system temp dir
    /// refuses directory creation from the test binary.
    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("recall-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir.join("memories.jsonl")
    }

    fn write_store(path: &Path, lines: &[&str]) {
        fs::write(path, lines.join("\n") + "\n").expect("write store");
    }

    fn ids(out: &Value) -> Vec<String> {
        out["memories"]
            .as_array()
            .expect("memories array")
            .iter()
            .map(|m| m["id"].as_str().expect("id").to_string())
            .collect()
    }

    #[test]
    fn scores_by_token_overlap_and_orders_best_first() {
        let path = scratch("score");
        write_store(
            &path,
            &[
                r#"{"id":"mem-1","text":"I prefer oat milk in my coffee","type":"preference","ts":"2026-01-01T00:00:00Z"}"#,
                r#"{"id":"mem-2","text":"Coffee is brewed every morning","type":"fact","ts":"2026-01-02T00:00:00Z"}"#,
                r#"{"id":"mem-3","text":"The cat sleeps on the desk","type":"note","ts":"2026-01-03T00:00:00Z"}"#,
            ],
        );

        // Two exact token hits beat one; the unrelated note is dropped.
        let out = recall_at(&path, &json!({"query": "oat coffee"})).expect("recall");
        assert_eq!(out["status"], "ok");
        assert_eq!(out["count"], 2);
        assert_eq!(ids(&out), vec!["mem-1", "mem-2"]);
        assert_eq!(out["memories"][0]["score"], 4);
        assert_eq!(out["memories"][1]["score"], 2);
        assert_eq!(out["memories"][0]["text"], "I prefer oat milk in my coffee");
        assert_eq!(out["memories"][0]["type"], "preference");
        assert_eq!(out["memories"][0]["ts"], "2026-01-01T00:00:00Z");

        // Same score -> newest-first tiebreak.
        let tied = recall_at(&path, &json!({"query": "coffee"})).expect("tied");
        assert_eq!(tied["count"], 2);
        assert_eq!(ids(&tied), vec!["mem-2", "mem-1"]);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn empty_query_errors_and_missing_store_is_empty_ok() {
        let path = scratch("empty");

        let err = recall_at(&path, &json!({"query": "   "})).expect("empty query");
        assert_eq!(err["error"], "query is required");
        let missing = recall_at(&path, &json!({})).expect("missing query");
        assert_eq!(missing["error"], "query is required");

        let out = recall_at(&path, &json!({"query": "coffee"})).expect("missing store");
        assert_eq!(out["status"], "ok");
        assert_eq!(out["count"], 0);
        assert!(out["memories"].as_array().expect("memories").is_empty());

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn limit_defaults_to_five_and_clamps_to_one_through_twenty() {
        let path = scratch("limit");
        let lines: Vec<String> = (0..25)
            .map(|i| {
                format!(
                    r#"{{"id":"mem-{i:02}","text":"Rust memory note number {i}","type":"note","ts":"2026-01-01T00:00:{i:02}Z"}}"#
                )
            })
            .collect();
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        write_store(&path, &refs);

        let default = recall_at(&path, &json!({"query": "rust"})).expect("default");
        assert_eq!(default["count"], 5);
        assert_eq!(default["memories"].as_array().expect("memories").len(), 5);
        // Newest first among equal scores.
        assert_eq!(default["memories"][0]["id"], "mem-24");

        let one = recall_at(&path, &json!({"query": "rust", "limit": 1})).expect("one");
        assert_eq!(one["count"], 1);
        let zero = recall_at(&path, &json!({"query": "rust", "limit": 0})).expect("zero clamps up");
        assert_eq!(zero["count"], 1);
        let capped = recall_at(&path, &json!({"query": "rust", "limit": 99})).expect("capped");
        assert_eq!(capped["count"], 20);
        let as_string = recall_at(&path, &json!({"query": "rust", "limit": "3"})).expect("string limit");
        assert_eq!(as_string["count"], 3);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn thai_substring_hits_and_case_insensitive_tokens() {
        let path = scratch("thai");
        write_store(
            &path,
            &[
                r#"{"id":"mem-th","text":"ผู้ใช้ชอบดื่มกาแฟทุกเช้า","type":"preference","ts":"2026-01-01T00:00:00Z"}"#,
                r#"{"id":"mem-en","text":"The user prefers COFFEE, not tea.","type":"preference","ts":"2026-01-02T00:00:00Z"}"#,
            ],
        );

        // Thai has no spaces: the query word is a substring of the whole text run.
        let thai = recall_at(&path, &json!({"query": "กาแฟ"})).expect("thai");
        assert_eq!(thai["count"], 1);
        assert_eq!(thai["memories"][0]["id"], "mem-th");
        assert_eq!(thai["memories"][0]["score"], 1);

        // Case-insensitive exact token hit scores 2, punctuation is a separator.
        let english = recall_at(&path, &json!({"query": "coffee"})).expect("english");
        assert_eq!(english["count"], 1);
        assert_eq!(english["memories"][0]["id"], "mem-en");
        assert_eq!(english["memories"][0]["score"], 2);

        let both = recall_at(&path, &json!({"query": "กาแฟ, COFFEE"})).expect("both");
        assert_eq!(both["count"], 2);
        assert_eq!(ids(&both), vec!["mem-en", "mem-th"]);
        assert_eq!(both["memories"][0]["score"], 2);
        assert_eq!(both["memories"][1]["score"], 1);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn malformed_lines_are_skipped_and_later_lines_win_ts_ties() {
        let path = scratch("malformed");
        write_store(
            &path,
            &[
                "not json at all",
                "",
                r#"{"id":"mem-no-text","type":"fact"}"#,
                r#"{"id":"mem-old","text":"Deploy uses cargo on Fridays","type":"fact","ts":"2026-02-01T00:00:00Z"}"#,
                r#"{"id":"mem-new","text":"Deploy uses cargo on weekdays","type":"fact","ts":"2026-02-01T00:00:00Z"}"#,
            ],
        );

        let out = recall_at(&path, &json!({"query": "deploy cargo"})).expect("recall");
        assert_eq!(out["count"], 2);
        // Identical ts -> the later line in the file is treated as newer.
        assert_eq!(ids(&out), vec!["mem-new", "mem-old"]);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn punctuation_only_query_matches_nothing_without_erroring() {
        let path = scratch("punct");
        write_store(
            &path,
            &[r#"{"id":"mem-1","text":"Rust memory store","type":"fact","ts":"2026-01-01T00:00:00Z"}"#],
        );

        let out = recall_at(&path, &json!({"query": "!!!"})).expect("punct");
        assert_eq!(out["status"], "ok");
        assert_eq!(out["count"], 0);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn superseded_memories_are_hidden_by_default_and_shown_when_requested() {
        let path = scratch("supersede");
        write_store(
            &path,
            &[
                r#"{"id":"mem-old","text":"Favorite theme is light mode","type":"preference","ts":"2026-01-01T00:00:00Z"}"#,
                r#"{"id":"mem-new","text":"Favorite theme is obsidian dark mode","type":"preference","ts":"2026-02-01T00:00:00Z","supersedes":"mem-old"}"#,
            ],
        );

        let active = recall_at(&path, &json!({"query": "favorite theme"})).expect("active");
        assert_eq!(ids(&active), vec!["mem-new"]);

        let all = recall_at(&path, &json!({"query": "favorite theme", "include_superseded": true}))
            .expect("all");
        assert_eq!(ids(&all), vec!["mem-new", "mem-old"]);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn phonetic_query_expansion_matches_both_thai_and_english_directions() {
        let path = scratch("phonetic");
        write_store(
            &path,
            &[
                r#"{"id":"mem-en","text":"HarkOS is written in Rust and Tauri","type":"fact","ts":"2026-02-01T00:00:00Z"}"#,
                r#"{"id":"mem-th","text":"พี่โชคชอบใช้พายธอนทำสคริปต์ไวๆ","type":"preference","ts":"2026-02-02T00:00:00Z"}"#,
            ],
        );
        let aliases = vec![
            ("ฮาร์กโอเอส".to_string(), "HarkOS".to_string()),
            ("พายธอน".to_string(), "Python".to_string()),
        ];

        let th_to_en = recall_at_with_aliases(&path, &json!({"query": "ฮาร์กโอเอส"}), &aliases)
            .expect("th_to_en");
        assert_eq!(ids(&th_to_en), vec!["mem-en"]);

        let en_to_th = recall_at_with_aliases(&path, &json!({"query": "Python"}), &aliases)
            .expect("en_to_th");
        assert_eq!(ids(&en_to_th), vec!["mem-th"]);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }
}
