//! `recall_memory` — Search long-term memory (`memories.jsonl`) for user preferences, decisions, or context.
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
use std::path::Path;

pub struct RecallMemory;

const DEFAULT_LIMIT: i64 = 5;
const MAX_LIMIT: i64 = 20;
const MAX_QUERY_CHARS: usize = 500;

use super::remember::{memories_path, text_arg};

/// `limit` argument: default when missing/unusable, else clamped to 1..=20.
fn limit_arg(args: &Value) -> i64 {
    let parsed = match args.get("limit") {
        Some(Value::Bool(_)) | None => None,
        Some(v) => crate::tools::args::py_int(v),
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
    superseded: bool,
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
            superseded: false,
            order,
        });
    }
    if !superseded_ids.is_empty() {
        for r in &mut records {
            if !r.id.is_empty() && superseded_ids.contains(&r.id) {
                r.superseded = true;
            }
        }
    }
    if include_superseded {
        records
    } else {
        records.into_iter().filter(|r| !r.superseded).collect()
    }
}

/// Builds a compact, secret-filtered User Profile block from active durable memories
/// (`rule` > `preference` > `decision` > `lesson`, newest-first inside each tier).
pub fn build_profile_context_at(path: &Path, max_chars: usize) -> String {
    if max_chars < 48 {
        return String::new();
    }
    let mut records = read_records(path, false);
    if records.is_empty() {
        return String::new();
    }
    let tier = |kind: &str| -> Option<u8> {
        match kind.trim().to_ascii_lowercase().as_str() {
            "rule" => Some(0),
            "preference" => Some(1),
            "decision" => Some(2),
            "lesson" => Some(3),
            _ => None,
        }
    };
    records.retain(|r| tier(&r.kind).is_some() && !crate::policy::contains_secret_value(&r.text));
    if records.is_empty() {
        return String::new();
    }
    records.sort_by(|a, b| {
        tier(&a.kind)
            .cmp(&tier(&b.kind))
            .then_with(|| b.ts.cmp(&a.ts))
            .then_with(|| b.order.cmp(&a.order))
    });
    let header = "[User Profile — durable preferences & rules]";
    let mut lines = vec![header.to_string()];
    let mut used = header.chars().count();
    for r in records {
        let text = r.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            continue;
        }
        let clipped = crate::cap_chars(&text, 140);
        let line = format!("- [{}] {}", r.kind.trim().to_ascii_lowercase(), clipped);
        let len = line.chars().count();
        if used + len + 1 > max_chars {
            break;
        }
        used += len + 1;
        lines.push(line);
    }
    if lines.len() <= 1 {
        String::new()
    } else {
        lines.join("\n")
    }
}

/// Builds the default `[User Profile]` context block from `<data_dir>/memories.jsonl`.
pub fn build_default_profile_context(max_chars: usize) -> String {
    build_profile_context_at(&memories_path(), max_chars)
}

#[cfg(test)]
mod profile_context_tests {
    use super::*;

    #[test]
    fn profile_context_prioritizes_rules_skips_superseded_and_secrets_and_caps_budget() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("hark-profile-ctx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memories.jsonl");
        let lines = [
            json!({"id": "m1", "type": "preference", "text": "Old browser pref", "ts": "2026-12-01T00:00:00Z"}),
            json!({"id": "m2", "type": "preference", "text": "Prefers Brave browser", "ts": "2026-12-10T00:00:00Z", "supersedes": "m1"}),
            json!({"id": "m3", "type": "note", "text": "Random ephemeral note", "ts": "2026-12-12T00:00:00Z"}),
            json!({"id": "m4", "type": "rule", "text": "Always speak concise Thai", "ts": "2026-12-05T00:00:00Z"}),
            json!({"id": "m5", "type": "rule", "text": "api_key=sk-shouldneverappear1234567890", "ts": "2026-12-20T00:00:00Z"}),
        ];
        let body: String = lines.iter().map(|v| format!("{v}\n")).collect();
        fs::write(&path, body).unwrap();

        let ctx = build_profile_context_at(&path, 600);
        assert!(ctx.contains("Always speak concise Thai"), "{ctx}");
        assert!(ctx.contains("Prefers Brave browser"), "{ctx}");
        assert!(!ctx.contains("Old browser pref"), "superseded skipped: {ctx}");
        assert!(!ctx.contains("Random ephemeral note"), "note skipped: {ctx}");
        assert!(!ctx.contains("shouldneverappear"), "secret skipped: {ctx}");
        assert!(
            ctx.find("Always speak concise Thai").unwrap() < ctx.find("Prefers Brave browser").unwrap(),
            "rules rank ahead of preferences: {ctx}"
        );
        assert!(build_profile_context_at(&path, 20).is_empty());
        let _ = fs::remove_dir_all(&dir);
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

/// Returns true when `s` contains at least one Thai script character.
fn has_thai(s: &str) -> bool {
    s.chars().any(|c| ('\u{0E00}'..='\u{0E7F}').contains(&c))
}

/// Computes calibrated char 3-gram coverage in `[0.25, 1.0]` for spaceless Thai query tokens.
fn thai_trigram_coverage(text_lower: &str, query_token: &str) -> f64 {
    if !has_thai(query_token) {
        return 0.0;
    }
    let chars: Vec<char> = query_token.chars().collect();
    if chars.len() < 4 {
        return 0.0;
    }
    let mut unique: Vec<String> = Vec::with_capacity(chars.len() - 2);
    for w in chars.windows(3) {
        let g: String = w.iter().collect();
        if !unique.contains(&g) {
            unique.push(g);
        }
    }
    if unique.is_empty() {
        return 0.0;
    }
    let shared = unique.iter().filter(|g| text_lower.contains(g.as_str())).count();
    let coverage = (shared as f64) / (unique.len() as f64);
    if shared >= 2 && coverage >= 0.25 {
        coverage
    } else {
        0.0
    }
}

/// Overlap score: exact token hit = 2, substring or Thai 3-gram hit = 1, per unique query token.
fn overlap_score(text_lower: &str, text_tokens: &[String], query_tokens: &[String]) -> usize {
    let mut total = 0;
    for q in query_tokens {
        if text_tokens.iter().any(|t| t == q) {
            total += 2;
        } else if text_lower.contains(q.as_str()) || thai_trigram_coverage(text_lower, q) > 0.0 {
            total += 1;
        }
    }
    total
}

/// Parses `YYYY-MM-DDTHH:MM:SSZ` into Unix seconds (returns `None` on malformed timestamps).
fn parse_iso_utc_secs(ts: &str) -> Option<i64> {
    let b = ts.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') {
        return None;
    }
    let y: i64 = ts.get(0..4)?.parse().ok()?;
    let m: i64 = ts.get(5..7)?.parse().ok()?;
    let d: i64 = ts.get(8..10)?.parse().ok()?;
    let hh: i64 = ts.get(11..13)?.parse().ok()?;
    let mm: i64 = ts.get(14..16)?.parse().ok()?;
    let ss: i64 = ts.get(17..19)?.parse().ok()?;
    // Howard Hinnant's `days_from_civil`.
    let y_adj = y - if m <= 2 { 1 } else { 0 };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// Smooth 90-day half-life recency multiplier in `[0.55, 1.00]`.
fn recency_weight(ts: &str, ref_now_secs: i64) -> f64 {
    let Some(rec_secs) = parse_iso_utc_secs(ts) else {
        return 0.75;
    };
    let age_days = ((ref_now_secs - rec_secs).max(0) as f64) / 86_400.0;
    0.55 + 0.45 * 0.5_f64.powf(age_days / 90.0)
}

/// Mild priority boost for standing preferences/decisions over transient notes.
fn type_weight(kind: &str) -> f64 {
    match kind {
        "preference" => 1.04,
        "decision" => 1.03,
        "lesson" => 1.02,
        "note" => 0.96,
        _ => 1.0,
    }
}

/// Effective word length that prevents spaceless Thai/CJK strings from looking like 1-word docs.
fn effective_doc_len(text: &str, tokens: &[String]) -> f64 {
    let by_tokens = tokens.len().max(1) as f64;
    let by_chars = (text.chars().count() as f64) / 6.0;
    by_tokens.max(by_chars).max(1.0)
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

    let records = read_records(path, include_superseded);
    let prepared: Vec<(Record, String, Vec<String>)> = records
        .into_iter()
        .map(|r| {
            let lower = r.text.to_lowercase();
            let tokens = tokenize(&r.text);
            (r, lower, tokens)
        })
        .collect();

    let n_docs = prepared.len() as f64;
    let avgdl = if prepared.is_empty() {
        1.0
    } else {
        prepared
            .iter()
            .map(|(r, _, t)| effective_doc_len(&r.text, t))
            .sum::<f64>()
            / n_docs
    };
    let df: Vec<f64> = query_tokens
        .iter()
        .map(|q| {
            prepared
                .iter()
                .filter(|(_, lower, tokens)| {
                    tokens.iter().any(|t| t == q)
                        || lower.contains(q.as_str())
                        || thai_trigram_coverage(lower, q) > 0.0
                })
                .count() as f64
        })
        .collect();

    let now_utc = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let ref_now_secs = prepared
        .iter()
        .filter_map(|(r, _, _)| parse_iso_utc_secs(&r.ts))
        .max()
        .map(|latest| latest.max(now_utc))
        .unwrap_or(now_utc);

    const K1: f64 = 1.2;
    const B: f64 = 0.45;
    let mut hits: Vec<(f64, usize, Record)> = Vec::new();
    for (record, lower, tokens) in prepared {
        let points = overlap_score(&lower, &tokens, &query_tokens);
        if points == 0 {
            continue;
        }
        let dl = effective_doc_len(&record.text, &tokens);
        let mut bm25 = 0.0;
        for (idx, q) in query_tokens.iter().enumerate() {
            let exact_tf = tokens.iter().filter(|t| *t == q).count() as f64;
            let tf = if exact_tf > 0.0 {
                exact_tf
            } else if lower.contains(q.as_str()) {
                0.5
            } else {
                let cov = thai_trigram_coverage(&lower, q);
                if cov > 0.0 { 0.35 * cov } else { 0.0 }
            };
            if tf > 0.0 {
                let idf = (((n_docs - df[idx] + 0.5) / (df[idx] + 0.5)) + 1.0).ln();
                let norm = tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * (dl / avgdl)));
                bm25 += idf * norm;
            }
        }
        let active_mult = if record.superseded { 0.75 } else { 1.0 };
        let rank = bm25 * recency_weight(&record.ts, ref_now_secs) * type_weight(&record.kind) * active_mult;
        hits.push((rank, points, record));
    }
    hits.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.2.ts.cmp(&a.2.ts))
            .then_with(|| b.2.order.cmp(&a.2.order))
    });

    let memories: Vec<Value> = hits
        .into_iter()
        .take(limit)
        .map(|(rank, points, r)| {
            json!({
                "id": r.id,
                "text": r.text,
                "type": r.kind,
                "ts": r.ts,
                "score": points,
                "rank": (rank * 10_000.0).round() / 10_000.0,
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
#[cfg(test)]
fn recall_at(path: &Path, args: &Value) -> Result<Value, String> {
    recall_at_with_aliases(path, args, &[])
}

impl Tool for RecallMemory {
    fn name(&self) -> &'static str {
        "recall_memory"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name":"recall_memory","description":"Search long-term memory.","parameters":{"type":"OBJECT","properties":{"query":{"type":"STRING"}},"required":["query"]}}"#).expect("static declaration")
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
    use std::path::PathBuf;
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

    #[test]
    fn bm25_idf_ranks_rare_specific_term_above_common_filler_words() {
        let path = scratch("bm25-idf");
        write_store(
            &path,
            &[
                r#"{"id":"mem-common-1","text":"user project setup notes for weekly check","type":"note","ts":"2026-12-01T00:00:00Z"}"#,
                r#"{"id":"mem-common-2","text":"user project setup checklist for daily review","type":"note","ts":"2026-12-01T00:00:00Z"}"#,
                r#"{"id":"mem-common-3","text":"user project setup guide for team onboarding","type":"note","ts":"2026-12-01T00:00:00Z"}"#,
                r#"{"id":"mem-common-4","text":"user project setup summary for archive","type":"note","ts":"2026-12-01T00:00:00Z"}"#,
                r#"{"id":"mem-rare","text":"HarkOS audio uses WASAPI","type":"fact","ts":"2026-12-01T00:00:00Z"}"#,
            ],
        );
        // "user project" appears in 4/5 docs (low IDF); "WASAPI" appears in 1/5 (high IDF).
        let out = recall_at(&path, &json!({"query": "user project WASAPI"})).expect("bm25");
        assert_eq!(out["memories"][0]["id"], "mem-rare");
        assert!(out["memories"][0]["rank"].as_f64().unwrap() > out["memories"][1]["rank"].as_f64().unwrap());
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn recency_decay_and_type_weight_prioritize_fresh_preferences() {
        let path = scratch("recency");
        write_store(
            &path,
            &[
                r#"{"id":"mem-old","text":"Default theme is light blue","type":"note","ts":"2024-01-01T00:00:00Z"}"#,
                r#"{"id":"mem-fresh","text":"Default theme is obsidian dark","type":"preference","ts":"2026-12-18T00:00:00Z"}"#,
            ],
        );
        let out = recall_at(&path, &json!({"query": "default theme"})).expect("recency");
        assert_eq!(ids(&out), vec!["mem-fresh", "mem-old"]);
        assert!(out["memories"][0]["rank"].as_f64().unwrap() > out["memories"][1]["rank"].as_f64().unwrap());
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn thai_spaceless_voice_query_recalls_via_trigram_fallback_without_false_positives() {
        let path = scratch("thai-trigram");
        write_store(
            &path,
            &[
                r#"{"id":"mem-coffee","text":"พี่โชคชอบดื่มกาแฟคั่วเข้มตอนเช้า","type":"preference","ts":"2026-12-20T00:00:00Z"}"#,
                r#"{"id":"mem-weather","text":"วันนี้อากาศร้อนมากที่กรุงเทพ","type":"note","ts":"2026-12-21T00:00:00Z"}"#,
            ],
        );
        let out = recall_at(&path, &json!({"query": "พี่โชคชอบกาแฟอะไร"})).expect("thai recall");
        assert_eq!(ids(&out), vec!["mem-coffee"]);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }
}
