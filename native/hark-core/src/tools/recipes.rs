//! Local learned action-recipe cache (`recipes.jsonl`) for deterministic zero-LLM replay.

use crate::policy::redact_secrets;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_RECIPES: usize = 200;
const MIN_INTENT_CHARS: usize = 4;
const MAX_INTENT_CHARS: usize = 120;
const MAX_RECIPE_AGE_SECS: u64 = 30 * 86_400;

/// One verified `(app, intent) -> (tool, args)` replay recipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    pub app: String,
    pub intent: String,
    pub tool: String,
    pub args: Value,
    pub hits: u32,
    pub fails: u32,
    pub updated_at: u64,
}

/// Returns the default `recipes.jsonl` path under the resolved HarkOS state directory.
pub fn default_path() -> PathBuf {
    crate::state_dir().join("recipes.jsonl")
}

/// Extracts a stable app-family key from a window title (`youtube`, `spotify`, or trailing segment).
pub fn normalize_app_key(window_title: &str) -> String {
    let lo = window_title.trim().to_ascii_lowercase();
    if lo.is_empty() {
        return "global".to_string();
    }
    if lo.contains("youtube") {
        return "youtube".to_string();
    }
    if lo.contains("spotify") {
        return "spotify".to_string();
    }
    let seg = lo
        .rsplit(" - ")
        .next()
        .unwrap_or(lo.as_str())
        .trim();
    if seg.is_empty() {
        "global".to_string()
    } else {
        crate::cap_chars(seg, 48)
    }
}

/// Normalizes a spoken/typed command intent by loop-stripping stacked trailing particles.
pub fn normalize_intent(raw: &str) -> String {
    let mut s = raw
        .trim()
        .to_lowercase()
        .trim_end_matches(|c: char| matches!(c, '!' | '?' | '.' | '。' | '…' | ',' | ';' | ':' | 'ๆ' | 'ฯ'))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    const SUFFIXES: &[&str] = &[
        "ให้หน่อยครับ", "ให้หน่อยค่ะ", "ให้หน่อย", "หน่อยครับ", "หน่อยค่ะ", "หน่อยดิ", "หน่อย",
        "ทีครับ", "ทีค่ะ", "ทีดิ", "ทีนะ", "นะครับ", "นะค่ะ", "นะคะ", "นะพี่", "ครับ", "ค่ะ",
        "น้า", "จ้ะ", "ป่ะ", "ดิ", "please",
    ];
    loop {
        let mut changed = false;
        for suffix in SUFFIXES {
            if let Some(stripped) = s.strip_suffix(suffix) {
                let trimmed = stripped.trim();
                if !trimmed.is_empty() {
                    s = trimmed.to_string();
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }
    s
}

/// Returns true only for safe, deterministic calls that can be replayed without fresh snapshots.
pub fn is_cacheable_call(tool: &str, args: &Value) -> bool {
    let Some(obj) = args.as_object() else {
        return false;
    };
    let serialized = args.to_string();
    if redact_secrets(&serialized) != serialized {
        return false;
    }
    match tool {
        "act" => is_cacheable_act(obj),
        "browser" => {
            let action = obj.get("action").and_then(Value::as_str).unwrap_or("");
            matches!(action, "open" | "media_tab")
                && !obj.contains_key("ref")
                && !obj.contains_key("target_ref")
        }
        _ => false,
    }
}

fn is_cacheable_act(obj: &serde_json::Map<String, Value>) -> bool {
    let action = obj.get("action").and_then(Value::as_str).unwrap_or("");
    if matches!(action, "click" | "double_click" | "right_click" | "drag" | "visual_point") {
        return false;
    }
    if obj.contains_key("x") || obj.contains_key("y") || obj.contains_key("x1") || obj.contains_key("y1") {
        return false;
    }
    match action {
        "open" | "focus" | "window" | "media" | "hotkey" | "scroll" => true,
        "system" => {
            let op = obj.get("op").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            !matches!(
                op.as_str(),
                "kill" | "empty_trash" | "lock" | "sleep" | "capture" | "notify" | "handoff_pause" | "handoff_clear" | ""
            )
        }
        "chain" => obj
            .get("actions")
            .and_then(Value::as_array)
            .map(|steps| !steps.is_empty() && steps.iter().all(|s| is_cacheable_call("act", s)))
            .unwrap_or(false),
        _ => false,
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load_all(path: &Path) -> Vec<Recipe> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|line| serde_json::from_str::<Recipe>(line).ok())
        .collect()
}

/// Returns true when a recipe has zero recorded failures and was refreshed within the 30-day TTL.
fn is_fresh_recipe(r: &Recipe, now_secs: u64) -> bool {
    r.fails == 0 && now_secs.saturating_sub(r.updated_at) <= MAX_RECIPE_AGE_SECS
}

fn save_all(path: &Path, mut recipes: Vec<Recipe>) {
    let now = now_epoch_secs();
    recipes.retain(|r| is_fresh_recipe(r, now));
    if recipes.len() > MAX_RECIPES {
        recipes.sort_by_key(|r| (r.hits, r.updated_at));
        let drop_n = recipes.len() - MAX_RECIPES;
        recipes.drain(0..drop_n);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut out = String::new();
    for r in &recipes {
        if let Ok(line) = serde_json::to_string(r) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    let tmp = path.with_extension(format!("jsonl.tmp.{}", std::process::id()));
    if std::fs::write(&tmp, &out).is_ok() {
        if std::fs::rename(&tmp, path).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&tmp);
    }
    let _ = std::fs::write(path, out);
}

/// Saves or updates a verified recipe in `path`. Ignores short, long, or unsafe calls.
pub fn record_verified_at(path: &Path, window_title: &str, raw_intent: &str, tool: &str, args: &Value) -> bool {
    let intent = normalize_intent(raw_intent);
    let len = intent.chars().count();
    if !(MIN_INTENT_CHARS..=MAX_INTENT_CHARS).contains(&len) || !is_cacheable_call(tool, args) {
        return false;
    }
    let app = normalize_app_key(window_title);
    let mut recipes = load_all(path);
    let now = now_epoch_secs();
    if let Some(existing) = recipes.iter_mut().find(|r| r.app == app && r.intent == intent) {
        existing.tool = tool.to_string();
        existing.args = args.clone();
        existing.hits = existing.hits.saturating_add(1);
        existing.fails = 0;
        existing.updated_at = now;
    } else {
        recipes.push(Recipe {
            app,
            intent,
            tool: tool.to_string(),
            args: args.clone(),
            hits: 1,
            fails: 0,
            updated_at: now,
        });
    }
    save_all(path, recipes);
    true
}

/// Looks up a fresh, healthy (`fails == 0`, within 30-day TTL) recipe matching `(app, intent)` or `global`.
pub fn lookup_at(path: &Path, window_title: &str, raw_intent: &str) -> Option<Recipe> {
    let intent = normalize_intent(raw_intent);
    if intent.chars().count() < MIN_INTENT_CHARS {
        return None;
    }
    let app = normalize_app_key(window_title);
    let now = now_epoch_secs();
    let recipes = load_all(path);
    recipes
        .iter()
        .find(|r| is_fresh_recipe(r, now) && r.app == app && r.intent == intent)
        .or_else(|| recipes.iter().find(|r| is_fresh_recipe(r, now) && r.app == "global" && r.intent == intent))
        .cloned()
}

/// Updates hit count on replay success, or evicts the recipe immediately on failure.
pub fn record_outcome_at(path: &Path, app: &str, intent: &str, ok: bool) {
    let mut recipes = load_all(path);
    if ok {
        if let Some(r) = recipes.iter_mut().find(|r| r.app == app && r.intent == intent) {
            r.hits = r.hits.saturating_add(1);
            r.updated_at = now_epoch_secs();
            save_all(path, recipes);
        }
    } else {
        let before = recipes.len();
        recipes.retain(|r| !(r.app == app && r.intent == intent));
        if recipes.len() != before {
            save_all(path, recipes);
        }
    }
}

/// Convenience wrapper writing to the default `recipes.jsonl`.
pub fn record_verified(window_title: &str, raw_intent: &str, tool: &str, args: &Value) -> bool {
    record_verified_at(&default_path(), window_title, raw_intent, tool, args)
}

/// Convenience wrapper reading from the default `recipes.jsonl`.
pub fn lookup(window_title: &str, raw_intent: &str) -> Option<Recipe> {
    lookup_at(&default_path(), window_title, raw_intent)
}

/// Convenience wrapper updating replay outcome in the default `recipes.jsonl`.
pub fn record_outcome(app: &str, intent: &str, ok: bool) {
    record_outcome_at(&default_path(), app, intent, ok);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_app_keys_and_thai_english_intents() {
        assert_eq!(normalize_app_key("Lo-fi Beats - YouTube - Brave"), "youtube");
        assert_eq!(normalize_app_key("Focus Mix - Spotify"), "spotify");
        assert_eq!(normalize_app_key("notes.txt - Notepad"), "notepad");
        assert_eq!(normalize_app_key(""), "global");
        assert_eq!(normalize_intent("  จัดจอซ้าย ให้หน่อยครับ! "), "จัดจอซ้าย");
        assert_eq!(normalize_intent("Open YouTube please."), "open youtube");
    }

    #[test]
    fn cacheability_guard_blocks_unsafe_raw_xy_refs_and_secrets() {
        assert!(is_cacheable_call("act", &json!({"action": "hotkey", "keys": "m"})));
        assert!(is_cacheable_call("act", &json!({"action": "window", "op": "snap_left", "target": "Brave"})));
        assert!(is_cacheable_call("act", &json!({"action": "system", "op": "mute"})));
        assert!(is_cacheable_call("browser", &json!({"action": "open", "url": "https://youtube.com"})));
        assert!(!is_cacheable_call("act", &json!({"action": "system", "op": "kill", "target": "notepad"})));
        assert!(!is_cacheable_call("act", &json!({"action": "click", "x": 100, "y": 200})));
        assert!(!is_cacheable_call("browser", &json!({"action": "click", "ref": "s00000001:3"})));
        assert!(!is_cacheable_call("files", &json!({"action": "write", "path": "a.txt", "content": "hi"})));
        assert!(!is_cacheable_call("shell", &json!({"command": "echo hi"})));
        assert!(!is_cacheable_call("act", &json!({"action": "open", "target": "AIzaSyAbcdefghijklmno12345"})));
    }

    #[test]
    fn record_lookup_and_auto_evict_on_failure_roundtrip() {
        let dir = crate::tools::make_scratch_dir("hark-recipes-test").expect("scratch");
        let path = dir.join("recipes.jsonl");
        let saved = record_verified_at(
            &path,
            "My Video - YouTube - Brave",
            "ปิดคลิปหน่อยครับ",
            "act",
            &json!({"action": "hotkey", "keys": "m"}),
        );
        assert!(saved);
        let hit = lookup_at(&path, "Another Video - YouTube - Brave", "ปิดคลิป!").expect("hit");
        assert_eq!(hit.app, "youtube");
        assert_eq!(hit.args, json!({"action": "hotkey", "keys": "m"}));
        assert!(lookup_at(&path, "Notepad", "ปิดคลิป").is_none());

        record_outcome_at(&path, &hit.app, &hit.intent, true);
        assert_eq!(lookup_at(&path, "YouTube - Brave", "ปิดคลิป").unwrap().hits, 2);

        record_outcome_at(&path, &hit.app, &hit.intent, false);
        assert!(lookup_at(&path, "YouTube - Brave", "ปิดคลิป").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strips_stacked_thai_particles_and_expires_stale_recipes_past_ttl() {
        assert_eq!(normalize_intent("เปิดยูทูบให้หน่อยน้า"), "เปิดยูทูบ");
        assert_eq!(normalize_intent("จัดจอซ้ายหน่อยนะพี่!"), "จัดจอซ้าย");
        assert_eq!(normalize_intent("ตั้งเวลา 5 นาที"), "ตั้งเวลา 5 นาที");

        let dir = crate::tools::make_scratch_dir("hark-recipes-ttl").expect("scratch");
        let path = dir.join("recipes.jsonl");
        let stale = Recipe {
            app: "youtube".to_string(),
            intent: "เปิดเพลง".to_string(),
            tool: "act".to_string(),
            args: json!({"action": "hotkey", "keys": "k"}),
            hits: 3,
            fails: 0,
            updated_at: now_epoch_secs().saturating_sub(MAX_RECIPE_AGE_SECS + 3600),
        };
        std::fs::write(&path, format!("{}\n", serde_json::to_string(&stale).unwrap())).unwrap();
        assert!(lookup_at(&path, "YouTube - Brave", "เปิดเพลง").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
