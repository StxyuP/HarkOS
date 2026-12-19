//! `dictate` — Search dictate history; dictionary_add teaches a term (kind=term, replaces the spoken form
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! Handler notes (ported from `hark_tools.py::v3_dictate` + `hark/agent/dictate.py`
//! `DictateDictionary` / `DictateEngine.search_history`):
//! - `dictionary.json` in `$HARK_HOME` (else `<temp>/hark`): `{"terms": [], "phonetic_map": {}, "aliases": {}}`.
//! - `dictate_history.jsonl` in the same dir is read only.
//! - Every storage helper takes the file path, so tests never touch the process env.
//! - The Python candidate-count file (`dictate_candidates.json`) and ledger
//!   (`dictate_ledger.jsonl`) are not written here; the dictionary itself is the
//!   source of truth for this surface.

use super::Tool;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Dictate;

/// Directory holding hark's state: `$HARK_HOME`, else `<temp>/hark`.
fn base_dir() -> PathBuf {
    std::env::var("HARK_HOME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("hark"))
}

fn dictionary_path() -> PathBuf {
    base_dir().join("dictionary.json")
}

fn history_path() -> PathBuf {
    base_dir().join("dictate_history.jsonl")
}

/// Returns all `(spoken, canonical)` pairs from `dictionary.json` (`phonetic_map` + `aliases`),
/// sorted longest-spoken-key first.
pub fn load_dictionary_pairs() -> Vec<(String, String)> {
    let doc = load_dictionary(&dictionary_path());
    let mut pairs: Vec<(String, String)> = Vec::new();
    for bucket in ["phonetic_map", "aliases"] {
        if let Some(obj) = doc.get(bucket).and_then(|v| v.as_object()) {
            for (k, v) in obj {
                let spoken = k.trim();
                let canon = v.as_str().unwrap_or("").trim();
                if !spoken.is_empty() && !canon.is_empty() {
                    pairs.push((spoken.to_string(), canon.to_string()));
                }
            }
        }
    }
    pairs.sort_by(|a, b| b.0.chars().count().cmp(&a.0.chars().count()));
    pairs
}

/// Applies `dictionary.json` (`phonetic_map` + `aliases`) replacements longest-key-first.
pub fn apply_dictionary_replacements(text: &str) -> String {
    let pairs = load_dictionary_pairs();
    let mut out = text.to_string();
    for (spoken, canon) in pairs {
        if out.contains(&spoken) {
            out = out.replace(&spoken, &canon);
        }
    }
    out
}

/// Saves a learned `(spoken -> canonical)` pair into `dictionary.json` (best-effort).
pub fn learn_dictionary_pair(spoken: &str, canonical: &str) -> bool {
    let s = spoken.trim();
    let c = canonical.trim();
    if s.is_empty() || c.is_empty() || s.eq_ignore_ascii_case(c) {
        return false;
    }
    add_term(&dictionary_path(), s, c, "term").is_ok()
}

/// Appends one completed Live Dictate entry to `dictate_history.jsonl`.
pub fn append_history_entry_with_mode(
    raw_text: &str,
    final_text: &str,
    model: &str,
    mode: &str,
    target_lang: &str,
) {
    let path = history_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut entry = json!({
        "ts": ts,
        "mode": mode,
        "raw_text": raw_text,
        "final_text": final_text,
        "model": model,
    });
    if mode == "translate" && !target_lang.trim().is_empty() {
        entry["target_language"] = json!(target_lang.trim());
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let _ = writeln!(f, "{entry}");
    }
}

/// Backwards-compatible wrapper for appending a smart-mode dictate history entry.
#[allow(dead_code)]
pub fn append_history_entry(raw_text: &str, final_text: &str, model: &str) {
    append_history_entry_with_mode(raw_text, final_text, model, "smart", "");
}

// -- storage -----------------------------------------------------------------

/// Mirror of `DictateDictionary.load`: defaults merged with the file, with the
/// three buckets coerced to their expected types.
fn load_dictionary(path: &Path) -> Value {
    let mut doc = Map::new();
    doc.insert("terms".to_string(), json!([]));
    doc.insert("phonetic_map".to_string(), json!({}));
    doc.insert("aliases".to_string(), json!({}));
    if let Ok(raw) = fs::read_to_string(path) {
        if let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&raw) {
            for (k, v) in data {
                doc.insert(k, v);
            }
        }
    }
    if !doc.get("terms").map(|v| v.is_array()).unwrap_or(false) {
        doc.insert("terms".to_string(), json!([]));
    }
    if !doc.get("phonetic_map").map(|v| v.is_object()).unwrap_or(false) {
        doc.insert("phonetic_map".to_string(), json!({}));
    }
    if !doc.get("aliases").map(|v| v.is_object()).unwrap_or(false) {
        doc.insert("aliases".to_string(), json!({}));
    }
    Value::Object(doc)
}

/// Atomic write: pretty JSON + trailing newline, written to a sibling temp file
/// and renamed over the target (same shape as `_dictate_atomic_write_json`).
fn save_dictionary(path: &Path, doc: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("dictate: cannot create {}: {e}", parent.display()))?;
    }
    let body = format!(
        "{}\n",
        serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?
    );
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "dictionary.json".to_string());
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&tmp, body).map_err(|e| format!("dictate: cannot write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("dictate: cannot replace {}: {e}", path.display())
    })
}

// -- dictionary helpers ------------------------------------------------------

/// `_dictate_norm_key`: collapse whitespace and case-fold for the junk gate.
fn norm_key(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word.to_lowercase());
    }
    out
}

fn list_terms(path: &Path) -> Result<Value, String> {
    let data = load_dictionary(path);
    // `{"status": "ok", **data}` — keep the file's key order after `status`.
    let mut out = Map::new();
    out.insert("status".to_string(), json!("ok"));
    if let Some(obj) = data.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    Ok(Value::Object(out))
}

/// Teach one mapping. `kind = "alias"` goes to `aliases` (and errors when the
/// pair is junk); anything else is a term: `phonetic_map[spoken] = canonical`
/// plus `canonical` in `terms`.
fn add_term(path: &Path, spoken: &str, canonical: &str, kind: &str) -> Result<Value, String> {
    let sp = spoken.trim();
    let tg = canonical.trim();
    let is_alias = kind.trim().to_lowercase() == "alias";
    // Anti-junk gate from `_learn_mapping`: spoken shorter than 2 chars, empty
    // target, or target equal to spoken after normalization.
    let junk = sp.chars().count() < 2 || tg.is_empty() || norm_key(sp) == norm_key(tg);
    if junk {
        if is_alias {
            return Err(format!(
                "Could not teach alias '{sp}': invalid_or_junk"
            ));
        }
        // Python's add_term ignores the failed promotion and v3_dictate still
        // reports the term as added; mirror that (nothing is written).
        return Ok(json!({
            "status": "added",
            "kind": "term",
            "spoken": sp,
            "canonical": tg,
        }));
    }

    let mut doc = load_dictionary(path);
    {
        let obj = doc.as_object_mut().expect("dictionary document is an object");
        if is_alias {
            if let Some(aliases) = obj.get_mut("aliases").and_then(|v| v.as_object_mut()) {
                aliases.insert(sp.to_string(), json!(tg));
            }
        } else {
            if let Some(terms) = obj.get_mut("terms").and_then(|v| v.as_array_mut()) {
                if !terms.iter().any(|t| t.as_str() == Some(tg)) {
                    terms.push(json!(tg));
                }
            }
            if let Some(pmap) = obj.get_mut("phonetic_map").and_then(|v| v.as_object_mut()) {
                pmap.insert(sp.to_string(), json!(tg));
            }
        }
    }
    save_dictionary(path, &doc)?;

    if is_alias {
        Ok(json!({
            "status": "added",
            "kind": "alias",
            "spoken": sp,
            "target": tg,
        }))
    } else {
        Ok(json!({
            "status": "added",
            "kind": "term",
            "spoken": sp,
            "canonical": tg,
        }))
    }
}

/// Mirror of `DictateDictionary.remove_term`: drop the exact spoken key from
/// `phonetic_map` and `aliases`; the `terms` list is left alone, as in Python.
fn remove_term(path: &Path, spoken: &str) -> Result<Value, String> {
    let key = spoken.trim();
    let mut doc = load_dictionary(path);
    let mut removed = false;
    {
        let obj = doc.as_object_mut().expect("dictionary document is an object");
        if let Some(pmap) = obj.get_mut("phonetic_map").and_then(|v| v.as_object_mut()) {
            removed |= pmap.remove(key).is_some();
        }
        if let Some(aliases) = obj.get_mut("aliases").and_then(|v| v.as_object_mut()) {
            removed |= aliases.remove(key).is_some();
        }
    }
    if !removed {
        return Err(format!("No dictionary entry for '{key}'"));
    }
    save_dictionary(path, &doc)?;
    Ok(json!({ "status": "removed", "spoken": key }))
}

// -- history search ----------------------------------------------------------

/// Approximates `normalize_unicode` (Python NFC + casefold + strip). Rust std
/// has no NFC normalizer; lowercasing + trimming covers Thai and English input.
fn normalize_unicode(text: &str) -> String {
    text.to_lowercase().trim().to_string()
}

/// Same punctuation set as `continuity._SPLIT_RE` (whitespace is handled by the
/// split predicate too).
const SPLIT_CHARS: &str = ",.;:!?()[]{}'\"/\\|<>+=*&^%$#@~`-";

fn tokenize_unicode(text: &str) -> Vec<String> {
    let norm = normalize_unicode(text);
    if norm.is_empty() {
        return Vec::new();
    }
    let mut tokens: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for part in norm.split(|c: char| c.is_whitespace() || SPLIT_CHARS.contains(c)) {
        let part = part.trim();
        if part.chars().count() >= 2 && seen.insert(part.to_string()) {
            tokens.push(part.to_string());
        }
    }
    if tokens.is_empty() {
        tokens.push(norm);
    }
    tokens
}

/// Mirror of `continuity.score_unicode_match`: 0 = no match, else 3 for a full
/// substring hit plus 1 per matched query token.
fn score_unicode_match(haystack: &str, query: &str) -> i64 {
    let q_norm = normalize_unicode(query);
    if q_norm.is_empty() {
        return 0;
    }
    let h_norm = normalize_unicode(haystack);
    if h_norm.is_empty() {
        return 0;
    }
    let mut score: i64 = 0;
    if h_norm.contains(&q_norm) {
        score += 3;
    }
    let matched = tokenize_unicode(&q_norm)
        .iter()
        .filter(|tok| h_norm.contains(tok.as_str()))
        .count() as i64;
    score += matched;
    score
}

/// Python f-string rendering of a row field: missing/null -> "", string as-is,
/// anything else via its JSON text.
fn field_text(row: &Value, key: &str) -> String {
    match row.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Mirror of `DictateEngine.search_history`: newest `limit` rows when the query
/// is empty, otherwise rows scored by Unicode match, highest score first (ties
/// go to the newer row).
fn search_history(path: &Path, query: &str, mode: Option<&str>, limit: usize) -> Result<Value, String> {
    let limit = limit.max(1);
    let mut rows: Vec<Value> = Vec::new();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                if !v.is_object() {
                    continue;
                }
                if let Some(m) = mode {
                    if v.get("mode").and_then(|x| x.as_str()) != Some(m) {
                        continue;
                    }
                }
                rows.push(v);
            }
        }
    }

    let q = query.trim();
    let items: Vec<Value> = if q.is_empty() {
        let start = rows.len().saturating_sub(limit);
        rows[start..].iter().rev().cloned().collect()
    } else {
        let mut scored: Vec<(i64, usize, Value)> = Vec::new();
        for (idx, row) in rows.iter().enumerate() {
            let hay = format!(
                "{} {} {}",
                field_text(row, "final_text"),
                field_text(row, "raw_text"),
                field_text(row, "active_window")
            );
            let pts = score_unicode_match(&hay, q);
            if pts > 0 {
                scored.push((pts, idx, row.clone()));
            }
        }
        scored.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
        scored.into_iter().take(limit).map(|(_, _, v)| v).collect()
    };

    Ok(json!({
        "status": "ok",
        "items": items,
        "count": items.len(),
    }))
}

// -- argument helpers --------------------------------------------------------

/// `str(args.get(key) or "")` for the scalar types the schema allows.
fn str_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => (if *b { "True" } else { "False" }).to_string(),
        _ => String::new(),
    }
}

/// `int(args.get("limit") or default)` with Python's fallback on bad input.
fn limit_arg(args: &Value, default: i64) -> i64 {
    let parsed = match args.get("limit") {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(default),
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                default
            }
        }
        _ => default,
    };
    if parsed == 0 {
        default
    } else {
        parsed
    }
}

impl Tool for Dictate {
    fn name(&self) -> &'static str {
        "dictate"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "dictate", "description": "Search dictate history; dictionary_add teaches a term (kind=term, replaces the spoken form in transcripts) or an alias (kind=alias, for path/app lookup); dictionary_list shows terms, dictionary_remove deletes one.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["history", "dictionary_add", "dictionary_list", "dictionary_remove"]}, "query": {"type": "STRING"}, "mode": {"type": "STRING", "enum": ["rewrite", "smart", "translate_en", "verbatim"]}, "spoken": {"type": "STRING"}, "canonical": {"type": "STRING"}, "kind": {"type": "STRING", "enum": ["term", "alias"]}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Search past dictations, or teach/show/remove dictionary terms by voice."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let action = str_arg(args, "action").trim().to_lowercase();
        match action.as_str() {
            "history" => {
                let query = str_arg(args, "query");
                let mode_raw = str_arg(args, "mode").trim().to_string();
                let mode = if mode_raw.is_empty() {
                    None
                } else {
                    Some(mode_raw)
                };
                let limit = limit_arg(args, 10).clamp(1, 50) as usize;
                search_history(&history_path(), &query, mode.as_deref(), limit)
            }
            "dictionary_list" => list_terms(&dictionary_path()),
            "dictionary_add" => {
                let spoken = str_arg(args, "spoken").trim().to_string();
                let canonical = str_arg(args, "canonical").trim().to_string();
                if spoken.is_empty() {
                    return Ok(json!({
                        "error": "dictionary_add requires spoken term.",
                        "code": "invalid_arg", "tool": "dictate"
                    }));
                }
                if canonical.is_empty() {
                    return Ok(json!({
                        "error": "dictionary_add requires canonical term.",
                        "code": "invalid_arg", "tool": "dictate"
                    }));
                }
                let kind_raw = str_arg(args, "kind");
                let kind = if kind_raw.trim().is_empty() {
                    "term".to_string()
                } else {
                    kind_raw.trim().to_lowercase()
                };
                add_term(&dictionary_path(), &spoken, &canonical, &kind)
            }
            "dictionary_remove" => {
                let spoken = str_arg(args, "spoken").trim().to_string();
                if spoken.is_empty() {
                    return Ok(json!({
                        "error": "dictionary_remove requires spoken term.",
                        "code": "invalid_arg", "tool": "dictate"
                    }));
                }
                remove_term(&dictionary_path(), &spoken)
            }
            _ => Ok(json!({
                "error": "dictate action must be one of: dictionary_add, dictionary_list, dictionary_remove, history.",
                "code": "invalid_arg", "tool": "dictate"
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unique per-test temp dir; the dictionary helpers take the file path, so
    /// no global env var is involved. Lives under `target/` because this shell
    /// exports TMP=/tmp, which native binaries resolve to a drive-root `\tmp`
    /// that does not exist (the same reason the older tool tests fail here).
    fn tmp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("dictate-test-tmp")
            .join(format!("{tag}-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tmp dir");
        dir
    }

    #[test]
    fn add_a_term_then_list_it() {
        let dir = tmp_dir("add");
        let path = dir.join("dictionary.json");

        let added = add_term(&path, "คูเบอเนติส", "Kubernetes", "term").unwrap();
        assert_eq!(added["status"], "added");
        assert_eq!(added["kind"], "term");
        assert_eq!(added["spoken"], "คูเบอเนติส");
        assert_eq!(added["canonical"], "Kubernetes");

        // Adding the same term again must not duplicate it in `terms`.
        add_term(&path, "คูเบอเนติส", "Kubernetes", "term").unwrap();

        let listed = list_terms(&path).unwrap();
        assert_eq!(listed["status"], "ok");
        assert_eq!(listed["terms"], json!(["Kubernetes"]));
        assert_eq!(listed["phonetic_map"]["คูเบอเนติส"], "Kubernetes");
        assert!(listed["aliases"].as_object().unwrap().is_empty());

        // File on disk is pretty JSON with the same content.
        let on_disk: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(on_disk["phonetic_map"]["คูเบอเนติส"], "Kubernetes");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_a_term_and_report_missing_entries() {
        let dir = tmp_dir("remove");
        let path = dir.join("dictionary.json");

        add_term(&path, "ชาด้า", "ชา da", "term").unwrap();
        let removed = remove_term(&path, "ชาด้า").unwrap();
        assert_eq!(removed["status"], "removed");
        assert_eq!(removed["spoken"], "ชาด้า");

        let listed = list_terms(&path).unwrap();
        assert!(listed["phonetic_map"].as_object().unwrap().is_empty());
        assert_eq!(listed["terms"], json!(["ชา da"]), "terms list is left alone");

        let err = remove_term(&path, "ชาด้า").unwrap_err();
        assert!(err.contains("No dictionary entry for 'ชาด้า'"), "{err}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn alias_add_goes_to_aliases_and_rejects_junk() {
        let dir = tmp_dir("alias");
        let path = dir.join("dictionary.json");

        let added = add_term(&path, "โปรเจกต์หลัก", "C:/work/main", "alias").unwrap();
        assert_eq!(added["status"], "added");
        assert_eq!(added["kind"], "alias");
        assert_eq!(added["spoken"], "โปรเจกต์หลัก");
        assert_eq!(added["target"], "C:/work/main");

        let listed = list_terms(&path).unwrap();
        assert_eq!(listed["aliases"]["โปรเจกต์หลัก"], "C:/work/main");
        assert!(listed["phonetic_map"].as_object().unwrap().is_empty());
        assert_eq!(listed["terms"], json!([]));

        // Too-short spoken form is junk for an alias -> error, nothing written.
        let err = add_term(&path, "a", "C:/work/main", "alias").unwrap_err();
        assert!(err.contains("Could not teach alias 'a': invalid_or_junk"), "{err}");

        // A term with the same spoken and canonical form is junk: no write, but
        // the Python handler still reports "added".
        let same = add_term(&path, "Hark", "hark", "term").unwrap();
        assert_eq!(same["status"], "added");
        let listed = list_terms(&path).unwrap();
        assert!(listed["phonetic_map"].as_object().unwrap().is_empty());

        // remove drops aliases too.
        let removed = remove_term(&path, "โปรเจกต์หลัก").unwrap();
        assert_eq!(removed["status"], "removed");
        let listed = list_terms(&path).unwrap();
        assert!(listed["aliases"].as_object().unwrap().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn call_validates_arguments_before_touching_storage() {
        let tool = Dictate;
        let out = tool
            .call(&json!({"action": "dictionary_add", "spoken": "  "}))
            .expect("validation payload");
        assert_eq!(out["error"], "dictionary_add requires spoken term.");

        let out = tool
            .call(&json!({"action": "dictionary_remove"}))
            .expect("validation payload");
        assert_eq!(out["error"], "dictionary_remove requires spoken term.");

        let out = tool.call(&json!({"action": "nope"})).expect("validation payload");
        assert_eq!(out["code"], "invalid_arg");
        assert!(out["error"].as_str().unwrap().contains("dictate action must be one of"));
    }

    #[test]
    fn history_search_matches_scores_and_filters_by_mode() {
        let dir = tmp_dir("history");
        let path = dir.join("dictate_history.jsonl");
        let lines = [
            json!({"id": "dic-1", "ts": "2026-01-01T00:00:00", "mode": "smart", "raw_text": "สวัสดีครับ", "final_text": "สวัสดีครับ", "active_window": "Notepad"}),
            json!({"id": "dic-2", "ts": "2026-01-01T00:01:00", "mode": "verbatim", "raw_text": "hello kubernetes", "final_text": "hello Kubernetes", "active_window": "Code.exe"}),
            json!({"id": "dic-3", "ts": "2026-01-01T00:02:00", "mode": "smart", "raw_text": "Deploy Kubernetes now", "final_text": "Deploy Kubernetes now", "active_window": "Windows Terminal"}),
        ];
        let body = lines
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n")
            + "\nnot json at all\n";
        fs::write(&path, body).unwrap();

        // Empty query: newest first, limited.
        let latest = search_history(&path, "", None, 2).unwrap();
        assert_eq!(latest["status"], "ok");
        assert_eq!(latest["count"], 2);
        let ids: Vec<&str> = latest["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["dic-3", "dic-2"]);

        // Query hit: substring + token scoring.
        let hits = search_history(&path, "kubernetes", None, 10).unwrap();
        assert_eq!(hits["count"], 2);
        let ids: Vec<&str> = hits["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["dic-3", "dic-2"]);

        // Thai query with no mode filter.
        let thai = search_history(&path, "สวัสดี", None, 10).unwrap();
        assert_eq!(thai["count"], 1);
        assert_eq!(thai["items"][0]["id"], "dic-1");

        // Mode filter narrows the rows before scoring.
        let verbatim = search_history(&path, "kubernetes", Some("verbatim"), 10).unwrap();
        assert_eq!(verbatim["count"], 1);
        assert_eq!(verbatim["items"][0]["id"], "dic-2");

        // No match, and a missing history file, both yield an empty ok result.
        let none = search_history(&path, "ไม่มีอยู่จริง", None, 10).unwrap();
        assert_eq!(none["count"], 0);
        assert_eq!(none["items"], json!([]));
        let missing = search_history(&dir.join("absent.jsonl"), "", None, 10).unwrap();
        assert_eq!(missing["status"], "ok");
        assert_eq!(missing["count"], 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn limit_arg_mirrors_python_int_or_default() {
        assert_eq!(limit_arg(&json!({}), 10), 10);
        assert_eq!(limit_arg(&json!({"limit": 5}), 10), 5);
        assert_eq!(limit_arg(&json!({"limit": 0}), 10), 10);
        assert_eq!(limit_arg(&json!({"limit": "7"}), 10), 7);
        assert_eq!(limit_arg(&json!({"limit": "abc"}), 10), 10);
        assert_eq!(limit_arg(&json!({"limit": null}), 10), 10);
    }
}
