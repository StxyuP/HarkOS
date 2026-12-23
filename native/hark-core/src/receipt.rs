//! Action receipts — append-only journal of state-changing tool calls.
//!
//! No modal and no approval queue: after a mutating call succeeds we record
//! *what* changed, *where*, and *how to reverse it*. One JSON object per line,
//! so a crash mid-write can never corrupt earlier entries.
//!
//! Content rules: never store typed text, file bodies, or filled field values.
//! Only paths, action names, digests, backup names, sizes, and a redacted shell
//! command. The journal is a receipt, not a keylogger.

use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Explicit journal override (tests and sandboxes).
pub const JOURNAL_ENV: &str = "HARK_RECEIPT_JOURNAL";
/// How many entries `receipt.recent` returns when no limit is given.
pub const RECENT_DEFAULT: usize = 20;

static APPEND_LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    /// Per-thread journal override, so tests never touch the real user journal.
    static THREAD_JOURNAL: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Run `f` with this thread's journal pinned to `path` (restored on exit).
pub fn with_journal<R>(path: PathBuf, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) {
            THREAD_JOURNAL.with(|c| *c.borrow_mut() = self.0.take());
        }
    }
    let prev = THREAD_JOURNAL.with(|c| c.replace(Some(path)));
    let _guard = Restore(prev);
    f()
}

/// Resolves the action receipt journal path honoring `HARK_RECEIPT_JOURNAL` and `HARK_HOME` before `LOCALAPPDATA`.
pub fn journal_path() -> PathBuf {
    if let Some(p) = THREAD_JOURNAL.with(|c| c.borrow().clone()) {
        return p;
    }
    if let Ok(v) = std::env::var(JOURNAL_ENV) {
        if !v.trim().is_empty() {
            return PathBuf::from(v.trim());
        }
    }
    if let Ok(v) = std::env::var("HARK_HOME") {
        if !v.trim().is_empty() {
            return PathBuf::from(v.trim()).join("actions.jsonl");
        }
    }
    if let Ok(v) = std::env::var("LOCALAPPDATA") {
        if !v.trim().is_empty() {
            return PathBuf::from(v).join("HarkOS").join("actions.jsonl");
        }
    }
    std::env::temp_dir().join("HarkOS").join("actions.jsonl")
}

/// UTC timestamp, `2026-12-18T09:41:07Z`.
pub fn iso_utc_now() -> String {
    crate::now_iso_utc()
}

/// Mask credential-looking substrings before a string reaches the journal.
pub fn redact(text: &str) -> String {
    crate::policy::redact_secrets(text)
}

fn obj() -> Map<String, Value> {
    Map::new()
}

fn push_str(map: &mut Map<String, Value>, key: &str, value: &Value) {
    if let Some(s) = value.as_str() {
        if !s.is_empty() {
            map.insert(key.to_string(), json!(s));
        }
    }
}

fn has_error(result: &Value) -> bool {
    match result.get("error") {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        _ => true,
    }
}

fn arg_str<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn files_entry(args: &Value, result: &Value) -> Option<Value> {
    let raw_action = arg_str(args, "action").trim().to_lowercase();
    let action = if raw_action.is_empty() {
        "list".to_string()
    } else if raw_action == "edit" {
        "write".to_string()
    } else {
        raw_action
    };
    if !matches!(action.as_str(), "write" | "undo" | "mkdir" | "move") {
        return None;
    }
    let status = result.get("status").and_then(|v| v.as_str())?;
    let mut m = obj();
    match action.as_str() {
        "write" => {
            let target = result
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| arg_str(args, "path"));
            if target.is_empty() {
                return None;
            }
            m.insert("action".into(), json!("write"));
            m.insert("target".into(), json!(target));
            m.insert("status".into(), json!(status));
            if let Some(mode) = result.get("mode").and_then(|v| v.as_str()) {
                m.insert("mode".into(), json!(mode));
            }
            if let Some(backup) = result.get("backup").and_then(|v| v.as_str()) {
                m.insert("backup".into(), json!(backup));
            }
            if let Some(digest) = result.get("digest").and_then(|v| v.as_str()) {
                m.insert("digest".into(), json!(digest));
            }
            if let Some(diff) = result.get("diff").and_then(|v| v.as_str()) {
                m.insert("diff_chars".into(), json!(diff.chars().count()));
            }
            m.insert("undo".into(), json!(format!("files undo path={target}")));
        }
        "undo" => {
            let target = result
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| arg_str(args, "path"));
            m.insert("action".into(), json!("undo"));
            m.insert("target".into(), json!(target));
            m.insert("status".into(), json!(status));
            push_str(&mut m, "restored_from", result.get("from").unwrap_or(&Value::Null));
        }
        "mkdir" => {
            let target = result
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| arg_str(args, "path"));
            m.insert("action".into(), json!("mkdir"));
            m.insert("target".into(), json!(target));
            m.insert("status".into(), json!(status));
            if status == "created" {
                m.insert("undo".into(), json!(format!("files undo path={target}")));
            }
        }
        "move" => {
            let src = result
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| arg_str(args, "path"));
            let dst = result
                .get("dst")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| arg_str(args, "dst"));
            m.insert("action".into(), json!("move"));
            m.insert("target".into(), json!(dst));
            m.insert("from".into(), json!(src));
            m.insert("status".into(), json!(status));
            m.insert("undo".into(), json!(format!("files undo path={dst}")));
        }
        _ => return None,
    }
    Some(Value::Object(m))
}

fn shell_entry(args: &Value, result: &Value) -> Option<Value> {
    // Only state-changing shells produce a receipt; read-only probes stay quiet.
    if result.get("mutating").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    if result.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    let command = result
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| arg_str(args, "command"));
    if command.trim().is_empty() {
        return None;
    }
    let mut m = obj();
    m.insert("action".into(), json!("shell"));
    m.insert("target".into(), json!(redact(command.trim())));
    m.insert("status".into(), json!("ok"));
    if let Some(cwd) = result
        .get("cwd")
        .and_then(|v| v.as_str())
        .or_else(|| Some(arg_str(args, "cwd")))
    {
        if !cwd.is_empty() {
            m.insert("cwd".into(), json!(cwd));
        }
    }
    if let Some(rc) = result.get("returncode") {
        m.insert("returncode".into(), rc.clone());
    }
    m.insert("reversible".into(), json!(false));
    Some(Value::Object(m))
}

fn act_entry(args: &Value, result: &Value) -> Option<Value> {
    let action = arg_str(args, "action").trim().to_lowercase();
    if action.is_empty() {
        return None;
    }
    // Read-only / inspection actions stay out of the journal.
    const NOTABLE: [&str; 12] = [
        "open",
        "window",
        "click",
        "double_click",
        "right_click",
        "drag",
        "scroll",
        "type",
        "hotkey",
        "visual_click",
        "system",
        "chain",
    ];
    if !NOTABLE.contains(&action.as_str()) {
        return None;
    }
    let status = result.get("status").and_then(|v| v.as_str())?;
    if status != "ok" && status != "typed" && status != "sent" && status != "scrolled" && status != "opened" {
        return None;
    }
    let mut m = obj();
    let mut action_label = action.clone();
    let mut target = String::new();
    match action.as_str() {
        "type" => {
            // Never store typed text — only its length across accepted input aliases.
            let typed = ["text", "value", "content", "query", "message"]
                .iter()
                .map(|k| arg_str(args, k))
                .find(|s| !s.is_empty())
                .unwrap_or("");
            m.insert("chars".into(), json!(typed.chars().count()));
            target = "focused field".to_string();
        }
        "hotkey" => {
            target = arg_str(args, "keys").to_string();
        }
        "click" | "double_click" | "right_click" | "visual_click" => {
            let name = ["target", "name", "id"]
                .iter()
                .map(|k| arg_str(args, k))
                .find(|s| !s.trim().is_empty())
                .unwrap_or("");
            target = if !name.is_empty() {
                name.to_string()
            } else {
                let x = args.get("x").map(|v| v.to_string()).unwrap_or_default();
                let y = args.get("y").map(|v| v.to_string()).unwrap_or_default();
                format!("{},{}", x.trim(), y.trim())
            };
        }
        "open" => {
            target = ["target", "app", "url"]
                .iter()
                .map(|k| arg_str(args, k))
                .find(|s| !s.trim().is_empty())
                .unwrap_or("")
                .to_string();
        }
        "system" => {
            let op = arg_str(args, "op").trim().to_lowercase();
            action_label = format!("system:{}", if op.is_empty() { "status" } else { &op });
            target = ["target", "value"]
                .iter()
                .map(|k| arg_str(args, k))
                .find(|s| !s.trim().is_empty())
                .unwrap_or("")
                .to_string();
        }
        "drag" => {
            target = format!(
                "{},{} -> {},{}",
                args.get("x1").map(|v| v.to_string()).unwrap_or_default(),
                args.get("y1").map(|v| v.to_string()).unwrap_or_default(),
                args.get("x2").map(|v| v.to_string()).unwrap_or_default(),
                args.get("y2").map(|v| v.to_string()).unwrap_or_default(),
            );
        }
        "scroll" => {
            target = format!(
                "{} {}",
                arg_str(args, "direction"),
                args.get("amount").map(|v| v.to_string()).unwrap_or_default()
            );
        }
        "chain" => {
            let n = args
                .get("actions")
                .or_else(|| args.get("steps"))
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            target = format!("{n} steps");
        }
        _ => {}
    }
    m.insert("action".into(), json!(redact(action_label.trim())));
    if !target.is_empty() {
        m.insert("target".into(), json!(redact(target.trim())));
    }
    m.insert("status".into(), json!(status));
    Some(Value::Object(m))
}

fn browser_entry(args: &Value, result: &Value) -> Option<Value> {
    let action = arg_str(args, "action").trim().to_lowercase();
    let action = if action.is_empty() { "snapshot".to_string() } else { action };
    const MUTATING: [&str; 9] = [
        "click", "fill", "type", "press", "select", "check", "upload", "drag", "close_tab",
    ];
    if !MUTATING.contains(&action.as_str()) {
        return None;
    }
    let status = result.get("status").and_then(|v| v.as_str())?;
    let mut m = obj();
    m.insert("action".into(), json!(action));
    m.insert("status".into(), json!(status));
    match action.as_str() {
        "fill" | "type" => {
            // Only length, never the value typed.
            let text = arg_str(args, "value");
            let text = if text.is_empty() { arg_str(args, "text") } else { text };
            m.insert("chars".into(), json!(text.chars().count()));
            if let Some(r) = args.get("ref").and_then(|v| v.as_str()) {
                m.insert("ref".into(), json!(r));
            }
        }
        "press" => {
            m.insert("key".into(), json!(arg_str(args, "key")));
        }
        _ => {
            if let Some(r) = args.get("ref") {
                m.insert("ref".into(), r.clone());
            }
        }
    }
    if let Some(url) = result
        .get("url")
        .and_then(|v| v.as_str())
        .or_else(|| args.get("url").and_then(|v| v.as_str()))
    {
        if !url.is_empty() {
            m.insert("url".into(), json!(redact(url)));
        }
    }
    Some(Value::Object(m))
}

fn self_inspect_entry(args: &Value, result: &Value) -> Option<Value> {
    let action = arg_str(args, "action").trim().to_lowercase();
    if action != "configure" {
        return None;
    }
    if result.get("status").and_then(|v| v.as_str()) != Some("ok") {
        return None;
    }
    let key = arg_str(args, "key").trim();
    if key.is_empty() {
        return None;
    }
    let mut m = obj();
    m.insert("action".into(), json!("configure"));
    m.insert("target".into(), json!(key));
    m.insert("status".into(), json!("ok"));
    Some(Value::Object(m))
}

fn remember_entry(args: &Value, result: &Value) -> Option<Value> {
    if result.get("error").is_some() {
        return None;
    }
    let forget_id = arg_str(args, "forget_id").trim();
    if !forget_id.is_empty() {
        let mut m = obj();
        m.insert("action".into(), json!("forget"));
        m.insert("target".into(), json!(forget_id));
        m.insert("status".into(), json!("forgotten"));
        return Some(Value::Object(m));
    }
    let text = arg_str(args, "text");
    if text.trim().is_empty() {
        return None;
    }
    let mut m = obj();
    m.insert("action".into(), json!("remember"));
    m.insert(
        "target".into(),
        json!(args.get("project").and_then(|v| v.as_str()).unwrap_or("default")),
    );
    m.insert("status".into(), json!("saved"));
    m.insert("chars".into(), json!(text.chars().count()));
    Some(Value::Object(m))
}

/// Build one receipt from a successful mutating call. `None` means the call is
/// read-only, failed, or not worth journaling.
pub fn build_entry(tool: &str, args: &Value, result: &Value, ts: &str) -> Option<Value> {
    if has_error(result) {
        return None;
    }
    let mut entry = match tool {
        "files" => files_entry(args, result)?,
        "shell" => shell_entry(args, result)?,
        "act" => act_entry(args, result)?,
        "browser" => browser_entry(args, result)?,
        "self_inspect" => self_inspect_entry(args, result)?,
        "remember" => remember_entry(args, result)?,
        _ => return None,
    };
    if let Value::Object(map) = &mut entry {
        map.insert("ts".into(), json!(ts));
        map.insert("tool".into(), json!(tool));
    }
    Some(entry)
}

/// Append one JSON line under a process-wide mutex, creating the parent folder on first use.
pub fn append_at(path: &Path, entry: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut line = serde_json::to_string(entry).unwrap_or_default();
    if line.is_empty() {
        return Ok(());
    }
    line.push('\n');
    let _guard = APPEND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())
}

/// Newest `limit` receipts, oldest first (chronological reading order).
pub fn recent_at(path: &Path, limit: usize) -> Vec<Value> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut rows: Vec<Value> = raw
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .take(limit)
        .collect();
    rows.reverse();
    rows
}

/// Latest entry (newest first) whose `tool`, `action`, and `target` match.
pub fn last_matching(path: &Path, tool: &str, action: &str, target: &str) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    for line in raw.lines().rev() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("tool").and_then(|x| x.as_str()) == Some(tool)
            && v.get("action").and_then(|x| x.as_str()) == Some(action)
            && v.get("target").and_then(|x| x.as_str()) == Some(target)
        {
            return Some(v);
        }
    }
    None
}

/// `recent` that never returns more than one line of junk per entry, and
/// defaults to `RECENT_DEFAULT` when `limit` is absent.
pub fn recent(limit: Option<usize>) -> Vec<Value> {
    let limit = limit.unwrap_or(RECENT_DEFAULT).min(200);
    recent_at(&journal_path(), limit)
}

/// Build + append to the live journal. Returns the entry when one was written.
pub fn record(tool: &str, args: &Value, result: &Value) -> Option<Value> {
    let entry = build_entry(tool, args, result, &iso_utc_now())?;
    let _ = append_at(&journal_path(), &entry);
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    fn tmp(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("hark_receipt_{}_{}_{}", tag, std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp dir");
        dir
    }

    #[test]
    fn iso_timestamp_has_utc_shape() {
        let ts = iso_utc_now();
        assert_eq!(ts.len(), 20, "{ts}");
        assert!(ts.ends_with('Z'), "{ts}");
        assert_eq!(&ts[4..5], "-");
        assert_eq!(&ts[10..11], "T");
    }

    #[test]
    fn files_write_builds_receipt_with_undo_hint() {
        let args = json!({"action": "write", "path": "/w/note.txt", "mode": "edit"});
        let result = json!({
            "status": "applied", "path": "/w/note.txt", "mode": "edit",
            "backup": "note.txt.bak-20261218094107", "digest": "abc123", "diff": "+x\n"
        });
        let e = build_entry("files", &args, &result, "2026-12-18T00:00:00Z").expect("entry");
        assert_eq!(e["tool"], "files");
        assert_eq!(e["action"], "write");
        assert_eq!(e["target"], "/w/note.txt");
        assert_eq!(e["backup"], "note.txt.bak-20261218094107");
        assert_eq!(e["digest"], "abc123");
        assert_eq!(e["undo"], "files undo path=/w/note.txt");
    }

    #[test]
    fn files_error_or_read_actions_produce_no_receipt() {
        let bad = json!({"error": "Path is outside allowed scope"});
        assert!(build_entry("files", &json!({"action":"write","path":"x"}), &bad, "t").is_none());
        let ok = json!({"status": "applied"});
        assert!(build_entry("files", &json!({"action":"read","path":"x"}), &ok, "t").is_none());
        assert!(build_entry("files", &json!({"action":"list"}), &ok, "t").is_none());
    }

    #[test]
    fn shell_receipt_only_for_mutating_success_and_redacts_secrets() {
        let args = json!({"command": "curl -H 'Authorization: Bearer AIzaSyABCDEFGH1234567890' x"});
        let ok = json!({"ok": true, "mutating": true, "command": args["command"], "returncode": 0, "cwd": "C:/w"});
        let e = build_entry("shell", &args, &ok, "t").expect("entry");
        assert_eq!(e["action"], "shell");
        assert_eq!(e["status"], "ok");
        let target = e["target"].as_str().unwrap();
        assert!(!target.contains("AIzaSy"), "secret leaked: {target}");
        assert!(target.contains("[redacted]"), "{target}");

        let readonly = json!({"ok": true, "mutating": false, "command": "git status"});
        assert!(build_entry("shell", &json!({"command":"git status"}), &readonly, "t").is_none());
        let failed = json!({"ok": false, "mutating": true, "command": "rm x", "error": "Command failed"});
        assert!(build_entry("shell", &json!({"command":"rm x"}), &failed, "t").is_none());
    }

    #[test]
    fn act_type_keeps_length_never_text() {
        let args = json!({"action": "type", "text": "my secret password"});
        let result = json!({"status": "typed"});
        let e = build_entry("act", &args, &result, "t").expect("entry");
        assert_eq!(e["action"], "type");
        assert_eq!(e["chars"], 18);
        let raw = serde_json::to_string(&e).unwrap();
        assert!(!raw.contains("password"), "typed text leaked: {raw}");
    }

    #[test]
    fn browser_fill_and_type_keep_length_never_value() {
        let args = json!({"action": "fill", "ref": "4", "value": "hunter2-secret"});
        let result = json!({"status": "ok", "url": "https://example.test/login"});
        let e = build_entry("browser", &args, &result, "t").expect("entry");
        assert_eq!(e["chars"], 14);
        let raw = serde_json::to_string(&e).unwrap();
        assert!(!raw.contains("hunter2"), "value leaked: {raw}");
        // read-only snapshot stays quiet
        assert!(build_entry("browser", &json!({"action":"snapshot"}), &json!({"status":"snapshot"}), "t").is_none());
    }

    #[test]
    fn journal_append_and_recent_round_trip_in_order() {
        let dir = tmp("roundtrip");
        let path = dir.join("actions.jsonl");
        for i in 0..5 {
            let e = json!({"ts": format!("t{i}"), "tool": "files", "action": "mkdir", "target": format!("d{i}")});
            append_at(&path, &e).expect("append");
        }
        let rows = recent_at(&path, 3);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["target"], "d2");
        assert_eq!(rows[2]["target"], "d4");
        // whole file has 5 valid JSON lines
        let raw = std::fs::read_to_string(&path).unwrap();
        assert_eq!(raw.lines().count(), 5);
        for l in raw.lines() {
            assert!(serde_json::from_str::<Value>(l).is_ok());
        }
        // missing journal = empty, no error
        assert!(recent_at(&dir.join("nope.jsonl"), 5).is_empty());
    }

    #[test]
    fn build_entry_attaches_tool_and_ts_only_when_recorded() {
        let e = build_entry("self_inspect", &json!({"action":"configure","key":"persona"}), &json!({"status":"ok"}), "2026-12-18T01:02:03Z").unwrap();
        assert_eq!(e["ts"], "2026-12-18T01:02:03Z");
        assert_eq!(e["target"], "persona");
        assert!(build_entry("self_inspect", &json!({"action":"status"}), &json!({"status":"ok"}), "t").is_none());
    }

    #[test]
    fn remember_forget_id_and_act_type_aliases_record_receipts_without_leaking_text() {
        let f = build_entry(
            "remember",
            &json!({"forget_id": "mem-42"}),
            &json!({"status": "forgotten", "id": "mem-42"}),
            "t",
        )
        .expect("forget receipt");
        assert_eq!(f["action"], "forget");
        assert_eq!(f["target"], "mem-42");
        assert_eq!(f["status"], "forgotten");

        let t = build_entry(
            "act",
            &json!({"action": "type", "content": "secret-alias-value"}),
            &json!({"status": "typed"}),
            "t",
        )
        .expect("type alias receipt");
        assert_eq!(t["chars"], 18);
        assert!(!serde_json::to_string(&t).unwrap().contains("secret-alias"));
    }

    #[test]
    fn concurrent_append_at_never_corrupts_jsonl_lines() {
        let dir = tmp("concurrent");
        let path = dir.join("actions.jsonl");
        let mut handles = Vec::new();
        for tid in 0..6 {
            let p = path.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..20 {
                    let e = json!({"ts": "t", "tool": "files", "action": "mkdir", "target": format!("t{tid}_{i}")});
                    append_at(&p, &e).expect("append");
                }
            }));
        }
        for h in handles {
            h.join().expect("join");
        }
        let raw = std::fs::read_to_string(&path).expect("read");
        assert_eq!(raw.lines().count(), 120);
        for line in raw.lines() {
            assert!(serde_json::from_str::<Value>(line).is_ok(), "corrupt line: {line}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
