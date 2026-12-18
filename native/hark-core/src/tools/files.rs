//! `files` — Files
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use fancy_regex::Regex;
use serde_json::{json, Map, Value};
use std::cmp::Ordering;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Read cap for one `read` call (lines), matching Python `_FILE_MAX_LINES`.
const FILE_MAX_LINES: i64 = 400;
/// Files larger than this are streamed line-numbered instead of split into a Vec.
const FILE_MAX_BYTES: u64 = 512_000;
/// Directory names never walked by list/find/grep.
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "__pycache__",
    ".venv",
    "venv",
    "dist",
    "build",
    ".mypy_cache",
    ".pytest_cache",
];

pub struct Files;

impl Tool for Files {
    fn name(&self) -> &'static str {
        "files"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "files", "description": "Files. read = show a file's text · list = one folder · find = search file NAMES only · grep = search text inside files · write/undo/mkdir/move = edits.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["read", "list", "find", "grep", "write", "undo", "mkdir", "move"]}, "path": {"type": "STRING"}, "dst": {"type": "STRING"}, "pattern": {"type": "STRING"}, "mode": {"type": "STRING", "enum": ["edit", "create", "append"]}, "old": {"type": "STRING"}, "new": {"type": "STRING"}, "edits": {"type": "ARRAY", "items": {"type": "OBJECT", "properties": {"old": {"type": "STRING"}, "new": {"type": "STRING"}, "replace_all": {"type": "BOOLEAN"}}}}, "glob": {"type": "STRING"}, "offset": {"type": "INTEGER"}, "limit": {"type": "INTEGER"}, "depth": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Workspace files. read = show a file's text (path). list = one folder. find = search file NAMES only. grep = text inside files. write/undo/mkdir/move = edits. Never speaks text aloud (read_aloud does)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let raw_action = str_arg(args, "action").trim().to_lowercase();
        let action = if raw_action.is_empty() { "list".to_string() } else { raw_action };
        let action = if action == "edit" { "write".to_string() } else { action };
        let path = str_arg(args, "path").trim().to_string();
        match action.as_str() {
            "read" => {
                if path.is_empty() {
                    return Ok(json!({"error": "files action='read' requires path.", "code": "missing_arg"}));
                }
                let offset = int_arg(args, "offset", 1);
                let limit = int_arg(args, "limit", FILE_MAX_LINES);
                Ok(fs_read(&path, offset, limit))
            }
            "list" => {
                let depth = int_arg(args, "depth", 2);
                let offset = int_arg(args, "offset", 0);
                let include_hidden = bool_arg(args, "include_hidden", false);
                Ok(fs_list(&path, depth, include_hidden, offset))
            }
            "find" => {
                let pat = nonempty_arg(args, "pattern")
                    .or_else(|| nonempty_arg(args, "glob"))
                    .unwrap_or_default();
                let root = if !path.is_empty() { path.clone() } else { str_arg(args, "root").trim().to_string() };
                let limit = int_arg(args, "limit", 40);
                let content = bool_arg(args, "content", true);
                Ok(fs_find(&pat, &root, limit, content))
            }
            "grep" => {
                let pattern = nonempty_arg(args, "pattern")
                    .or_else(|| nonempty_arg(args, "word"))
                    .unwrap_or_default();
                let root = if !path.is_empty() { path.clone() } else { str_arg(args, "root").trim().to_string() };
                let glob = nonempty_arg(args, "glob").unwrap_or_else(|| "*".to_string());
                let ignore_case = bool_arg(args, "ignore_case", true);
                let limit = int_arg(args, "limit", 30);
                Ok(fs_grep(&pattern, &root, &glob, ignore_case, limit))
            }
            "write" => {
                if path.is_empty() {
                    return Ok(json!({"error": "files action='write' requires path.", "code": "missing_arg"}));
                }
                let raw_mode = str_arg(args, "mode");
                let mode = if raw_mode.is_empty() {
                    "edit".to_string()
                } else {
                    raw_mode.trim().to_lowercase()
                };
                let old = str_arg(args, "old");
                let new = str_arg(args, "new");
                let edits = args.get("edits").and_then(|v| v.as_array()).cloned();
                // hark_tools.py::_files_validate — create/append without content is refused.
                if (mode == "create" || mode == "append")
                    && new.is_empty()
                    && !edits.as_ref().map(|e| !e.is_empty()).unwrap_or(false)
                {
                    return Ok(json!({
                        "error": format!("files write mode='{mode}' requires new content."),
                        "code": "invalid_arg"
                    }));
                }
                let expected = args
                    .get("expected_digest")
                    .filter(|v| !v.is_null())
                    .map(|v| v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string()));
                Ok(fs_write(&path, &mode, &old, &new, edits.as_deref(), expected.as_deref()))
            }
            "undo" => {
                if path.is_empty() {
                    return Ok(json!({"error": "files action='undo' requires path.", "code": "missing_arg"}));
                }
                Ok(fs_undo(&path))
            }
            "mkdir" => {
                if path.is_empty() {
                    return Ok(json!({"error": "files action='mkdir' requires path.", "code": "missing_arg"}));
                }
                Ok(fs_mkdir(&path))
            }
            "move" => {
                let dst = str_arg(args, "dst").trim().to_string();
                if path.is_empty() || dst.is_empty() {
                    return Ok(json!({
                        "error": "files action='move' requires path and dst.",
                        "code": "missing_arg"
                    }));
                }
                Ok(fs_move(&path, &dst))
            }
            _ => Ok(json!({
                "error": "files action must be list, find, read, grep, write, undo, mkdir, or move (edit is accepted as write with mode=edit)."
            })),
        }
    }
}

// ---------------------------------------------------------------------------
// argument helpers (Python `_safe_int` / truthiness)
// ---------------------------------------------------------------------------

fn str_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// Python `str(args.get(key) or "")` for a string-ish value: empty is absent.
fn nonempty_arg(args: &Value, key: &str) -> Option<String> {
    match args.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) if *b => Some("true".to_string()),
        _ => None,
    }
}

fn int_arg(args: &Value, key: &str, default: i64) -> i64 {
    match args.get(key) {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(default),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(|f| f as i64))
            .unwrap_or(default),
        _ => default,
    }
}

fn bool_arg(args: &Value, key: &str, default: bool) -> bool {
    match args.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().map(|i| i != 0).unwrap_or(default),
        Some(Value::String(s)) => {
            let t = s.trim().to_lowercase();
            !(t.is_empty() || t == "false" || t == "0" || t == "no")
        }
        Some(Value::Null) => false,
        Some(_) => true,
        None => default,
    }
}

// ---------------------------------------------------------------------------
// path resolution + hard secret blocklist (ported from hark/core/policy.py)
// ---------------------------------------------------------------------------

const SECRET_BLOCKLIST_RULES: &[&str] = &[
    r"(^|/)[^/]*\.env(\.[^/]*)?$",
    r"(^|/)[^/]*secret[^/]*(/|$)",
    r"(^|/)[^/]*credential[^/]*(/|$)",
    r"(^|/)keys\.json$",
    r"(^|/)\.ssh(/|$)",
    r"(^|/)\.gnupg(/|$)",
    r"(^|/)\.aws(/|$)",
    r"(^|/)(login data( for account)?|cookies(\.sqlite)?|web data|local state|logins\.json|key[34]\.db)$",
    r"\.(pem|key|pfx|p12|kdbx)$",
    r"(^|/)id_(rsa|dsa|ecdsa|ed25519)(\.pub)?$",
    r"(^|/)(\.netrc|\.npmrc|\.pypirc|\.git-credentials|master\.key)$",
];

fn secret_rules() -> &'static Vec<Regex> {
    static RULES: OnceLock<Vec<Regex>> = OnceLock::new();
    RULES.get_or_init(|| {
        SECRET_BLOCKLIST_RULES
            .iter()
            .map(|p| Regex::new(&format!("(?i){p}")).expect("secret blocklist rule compiles"))
            .collect()
    })
}

fn home_dir() -> PathBuf {
    for key in ["USERPROFILE", "HOME"] {
        if let Ok(v) = std::env::var(key) {
            if !v.trim().is_empty() {
                return PathBuf::from(v);
            }
        }
    }
    std::env::temp_dir()
}

fn expand_user(raw: &str) -> String {
    if raw == "~" {
        return home_dir().to_string_lossy().to_string();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home_dir().join(rest).to_string_lossy().to_string();
    }
    raw.to_string()
}

/// Python `_normalize_path_for_check`: quotes stripped, `~` expanded, backslashes to
/// slashes, `//` collapsed, `.` segments dropped.
fn normalize_for_secret(raw: &str) -> String {
    let text = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    if text.is_empty() {
        return String::new();
    }
    let expanded = expand_user(text);
    let mut posix = expanded.replace('\\', "/");
    while posix.contains("//") {
        posix = posix.replace("//", "/");
    }
    let is_abs = posix.starts_with('/');
    let parts: Vec<&str> = posix
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let mut out = if is_abs { "/".to_string() } else { String::new() };
    out.push_str(&parts.join("/"));
    out
}

fn is_secret_path<P: AsRef<Path>>(path: P) -> bool {
    let raw = path.as_ref().to_string_lossy();
    let norm = normalize_for_secret(&raw);
    if norm.is_empty() {
        return false;
    }
    secret_rules()
        .iter()
        .any(|rx| rx.is_match(&norm).unwrap_or(false))
}

/// Case-insensitive path key on Windows, used for containment checks.
fn path_key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let trimmed = s.trim_end_matches('/');
    let base = if trimmed.is_empty() && s.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    };
    if cfg!(windows) {
        base.to_lowercase()
    } else {
        base
    }
}

fn within(target: &Path, root: &Path) -> bool {
    let t = path_key(target);
    let r = path_key(root);
    if r.is_empty() {
        return false;
    }
    if r == "/" {
        return t.starts_with('/');
    }
    t == r || t.starts_with(&format!("{r}/"))
}

/// Lexical path normalization (`.` dropped, `..` popped) — Python `Path.resolve()`
/// without touching the filesystem.
fn normalize_path(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Base root for relative paths: the current working directory (the Rust core has no
/// per-call ctx, so cwd stands in for Python's project_root/workspace_root).
fn base_root() -> PathBuf {
    std::env::current_dir()
        .map(|p| normalize_path(&p))
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// Python `_allowed_roots` default (`user_home` mode): home, workspace, project.
fn allowed_roots(base: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for r in [normalize_path(&home_dir()), normalize_path(base)] {
        if !out.iter().any(|o| path_key(o) == path_key(&r)) {
            out.push(r);
        }
    }
    if out.is_empty() {
        out.push(base.to_path_buf());
    }
    out
}

/// Python `resolve_scoped_path`: relative paths join the base, secrets are blocked,
/// `..` escapes and paths outside the allowed roots are refused.
fn resolve_scoped_path(raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    let base = base_root();
    let expanded = expand_user(raw);
    let raw_p = if expanded.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(&expanded)
    };
    let is_abs = !expanded.is_empty() && raw_p.is_absolute();
    let joined = if expanded.is_empty() {
        base.clone()
    } else if is_abs {
        raw_p.clone()
    } else {
        base.join(&raw_p)
    };
    let target = normalize_path(&joined);
    if is_secret_path(raw) || is_secret_path(&target) {
        return Err(format!("Access denied by secret blocklist: {raw}"));
    }
    let has_parent = raw_p
        .components()
        .any(|c| matches!(c, Component::ParentDir));
    if !is_abs && has_parent && !within(&target, &base) {
        return Err(format!(
            "Relative path traversal '..' outside workspace is blocked: {raw}"
        ));
    }
    let roots = allowed_roots(&base);
    if !roots.iter().any(|r| within(&target, r)) {
        return Err(format!(
            "Path is outside allowed scope ({}): {raw}",
            roots[0].display()
        ));
    }
    Ok(target)
}

// ---------------------------------------------------------------------------
// small shared helpers
// ---------------------------------------------------------------------------

fn is_symlink(p: &Path) -> bool {
    fs::symlink_metadata(p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// POSIX-style path relative to `base` (what the Python tool reports as `rel`).
fn rel_posix(path: &Path, base: &Path) -> String {
    match path.strip_prefix(base) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

fn file_name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Python `str.splitlines()` over the common line boundaries.
fn split_lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => out.push(std::mem::take(&mut cur)),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(std::mem::take(&mut cur));
            }
            '\u{000b}' | '\u{000c}' | '\u{001c}' | '\u{001d}' | '\u{001e}' | '\u{0085}'
            | '\u{2028}' | '\u{2029}' => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Python `_norm`: lowercase, separators (`_ - . / \` + whitespace) collapse to one space.
fn norm(text: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for c in text.to_lowercase().chars() {
        if c.is_whitespace() || matches!(c, '_' | '-' | '.' | '/' | '\\') {
            sep = true;
        } else {
            if sep && !out.is_empty() {
                out.push(' ');
            }
            sep = false;
            out.push(c);
        }
    }
    out
}

fn is_backup(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let rx = RE.get_or_init(|| Regex::new(r"\.(?:bak|redo)-\d+").expect("backup regex"));
    rx.is_match(name).unwrap_or(false)
}

/// Similarity ratio (2 * LCS / total length) — a difflib SequenceMatcher stand-in.
fn ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    let mut prev = vec![0usize; b.len() + 1];
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            cur[j] = if a[i - 1] == b[j - 1] {
                prev[j - 1] + 1
            } else {
                cur[j - 1].max(prev[j])
            };
        }
        std::mem::swap(&mut prev, &mut cur);
        for v in cur.iter_mut() {
            *v = 0;
        }
    }
    2.0 * prev[b.len()] as f64 / total as f64
}

fn close_matches(pattern: &str, names: &[String], n: usize, cutoff: f64) -> Vec<String> {
    let mut scored: Vec<(f64, String)> = Vec::new();
    for name in names {
        let r = ratio(pattern, name);
        if r >= cutoff {
            scored.push((r, name.clone()));
        }
    }
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
    scored.into_iter().take(n).map(|(_, s)| s).collect()
}

/// Python `_near_misses`: closest sibling filenames when a path does not exist.
fn near_misses(target: &Path, limit: usize) -> Vec<String> {
    let wanted = file_name_of(target).to_lowercase();
    let floor = base_root();
    let mut parents: Vec<&Path> = vec![target];
    parents.extend(target.ancestors().skip(1));
    for parent in parents.into_iter().take(8) {
        if !parent.is_dir() {
            continue;
        }
        if within(target, &floor) && !within(parent, &floor) {
            break;
        }
        let kids: Vec<PathBuf> = match fs::read_dir(parent) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_file() && !is_secret_path(p))
                .collect(),
            Err(_) => return Vec::new(),
        };
        let mut scored: Vec<(f64, String)> = kids
            .iter()
            .map(|p| (ratio(&wanted, &file_name_of(p).to_lowercase()), p.to_string_lossy().to_string()))
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
        return scored
            .into_iter()
            .take(limit)
            .filter(|(s, _)| *s >= 0.5)
            .map(|(_, p)| p)
            .collect();
    }
    Vec::new()
}

/// fnmatch: `*`, `?`, `[seq]`, `[!seq]` (case-insensitive on Windows, like os.path.normcase).
fn fnmatch(name: &str, pat: &str) -> bool {
    let (name, pat) = if cfg!(windows) {
        (name.to_lowercase(), pat.to_lowercase())
    } else {
        (name.to_string(), pat.to_string())
    };
    let src = format!("(?s)^{}$", fnmatch_to_regex(&pat));
    match Regex::new(&src) {
        Ok(rx) => rx.is_match(&name).unwrap_or(false),
        Err(_) => false,
    }
}

fn fnmatch_to_regex(pat: &str) -> String {
    let chars: Vec<char> = pat.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' => out.push_str(".*"),
            '?' => out.push('.'),
            '[' => {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '!' || chars[j] == '^') {
                    j += 1;
                }
                if j < chars.len() && chars[j] == ']' {
                    j += 1;
                }
                while j < chars.len() && chars[j] != ']' {
                    j += 1;
                }
                if j >= chars.len() {
                    out.push_str("\\[");
                } else {
                    let mut stuff: String = chars[i + 1..j].iter().collect();
                    if stuff.starts_with('!') {
                        stuff = format!("^{}", &stuff[1..]);
                    }
                    out.push('[');
                    out.push_str(&stuff.replace('\\', "\\\\"));
                    out.push(']');
                    i = j;
                }
            }
            _ => {
                if matches!(c, '.' | '+' | '(' | ')' | '|' | '^' | '$' | '{' | '}' | '\\') {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// read
// ---------------------------------------------------------------------------

fn fs_read(path: &str, offset: i64, limit: i64) -> Value {
    let target = match resolve_scoped_path(path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    if !target.is_file() {
        if target.is_dir() {
            return json!({
                "error": format!("Path is a directory, not a file: {path}. Use files action='list' to inspect it.")
            });
        }
        let near = near_misses(&target, 5);
        let mut err = format!("File not found: {path} (resolved to {})", target.display());
        let mut out = Map::new();
        out.insert("error".into(), Value::String(err.clone()));
        if !near.is_empty() {
            out.insert("suggestions".into(), json!(near));
            err = format!("{err}. Did you mean: {}?", near.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
            out.insert("error".into(), Value::String(err));
        }
        return Value::Object(out);
    }

    let lim = limit.clamp(1, FILE_MAX_LINES);
    let suf = target
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if suf == "docx" {
        return json!({"error": "Could not read .docx file: native core does not extract .docx text yet."});
    }
    if suf == "pdf" {
        return json!({"error": "Could not read PDF: native core does not extract PDF text yet."});
    }

    let size = match fs::metadata(&target) {
        Ok(m) => m.len(),
        Err(e) => return json!({"error": format!("Could not read file: {e}")}),
    };
    // Binary sniff: a NUL byte in the first 4096 bytes means "not text".
    match fs::File::open(&target) {
        Ok(mut fh) => {
            let mut head = [0u8; 4096];
            let n = fh.read(&mut head).unwrap_or(0);
            if head[..n].contains(&0) {
                return json!({"error": "Binary file cannot be read as text."});
            }
        }
        Err(e) => return json!({"error": format!("Could not read file: {e}")}),
    }
    let bytes = match fs::read(&target) {
        Ok(b) => b,
        Err(e) => return json!({"error": format!("Could not read file: {e}")}),
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines = split_lines(&text);

    if size > FILE_MAX_BYTES {
        let start = offset.clamp(1, 10_000_000);
        let mut total: i64 = 0;
        let mut win: Vec<String> = Vec::new();
        for (idx, raw_line) in lines.iter().enumerate() {
            let idx = idx as i64 + 1;
            total = idx;
            if start <= idx && idx <= start + lim - 1 {
                win.push(format!("{:>5}  {}", idx, raw_line));
            }
        }
        let to = if win.is_empty() { start } else { start + win.len() as i64 - 1 };
        return json!({
            "path": target.to_string_lossy(),
            "lines": total,
            "from": start,
            "to": to,
            "text": win.join("\n"),
        });
    }

    let total = lines.len() as i64;
    let start = offset.clamp(1, total.max(1)) as usize;
    let win: Vec<&String> = lines.iter().skip(start - 1).take(lim as usize).collect();
    let to = if win.is_empty() { start as i64 } else { start as i64 + win.len() as i64 - 1 };
    let body = win
        .iter()
        .enumerate()
        .map(|(i, ln)| format!("{:>5}  {}", start + i, ln))
        .collect::<Vec<_>>()
        .join("\n");
    json!({
        "path": target.to_string_lossy(),
        "lines": total,
        "from": start,
        "to": to,
        "text": body,
    })
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

fn fs_list(path: &str, depth: i64, include_hidden: bool, offset: i64) -> Value {
    let root = match resolve_scoped_path(path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    if !root.exists() {
        let near = near_misses(&root, 5);
        let shown = if path.is_empty() { root.display().to_string() } else { path.to_string() };
        let mut err = format!("Path not found: {shown} (resolved to {})", root.display());
        let mut out = Map::new();
        out.insert("error".into(), Value::String(err.clone()));
        if !near.is_empty() {
            out.insert("suggestions".into(), json!(near));
            err = format!("{err}. Did you mean: {}?", near.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
            out.insert("error".into(), Value::String(err));
        }
        return Value::Object(out);
    }
    if root.is_file() {
        let size = fs::metadata(&root).map(|m| m.len()).unwrap_or(0);
        return json!({
            "root": root.to_string_lossy(),
            "count": 1,
            "entries": [{"path": file_name_of(&root), "type": "file", "size": size}],
        });
    }

    let max_depth = depth.clamp(1, 6);
    let cap: usize = 300;
    let start = offset.max(0) as usize;
    let want = cap + start;
    let mut entries: Vec<Value> = Vec::new();
    walk_list(&root, &root, 1, max_depth, include_hidden, want, &mut entries);
    let page: Vec<Value> = entries.iter().skip(start).take(cap).cloned().collect();
    let more = entries.len() > start + page.len();
    let mut out = Map::new();
    out.insert("root".into(), json!(root.to_string_lossy()));
    out.insert("count".into(), json!(page.len()));
    out.insert("truncated".into(), json!(more));
    out.insert("entries".into(), Value::Array(page.clone()));
    if start > 0 {
        out.insert("offset".into(), json!(start));
    }
    if more {
        out.insert("next_offset".into(), json!(start + page.len()));
    }
    Value::Object(out)
}

fn walk_list(
    root: &Path,
    cur: &Path,
    level: i64,
    max_depth: i64,
    include_hidden: bool,
    want: usize,
    entries: &mut Vec<Value>,
) {
    if level > max_depth || entries.len() >= want {
        return;
    }
    let mut kids: Vec<PathBuf> = match fs::read_dir(cur) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
        Err(_) => return,
    };
    // Directories first, then case-insensitive name (Python: (not is_dir, name.lower())).
    kids.sort_by(|a, b| {
        let ka = (!a.is_dir(), file_name_of(a).to_lowercase());
        let kb = (!b.is_dir(), file_name_of(b).to_lowercase());
        ka.cmp(&kb)
    });
    for ch in kids {
        if entries.len() >= want {
            return;
        }
        let name = file_name_of(&ch);
        if is_symlink(&ch) || (!include_hidden && name.starts_with('.')) || is_secret_path(&ch) {
            continue;
        }
        let is_dir = ch.is_dir();
        if is_dir && SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        let rel = rel_posix(&ch, root);
        if is_dir {
            entries.push(json!({"path": format!("{rel}/"), "type": "dir", "depth": level}));
            walk_list(root, &ch, level + 1, max_depth, include_hidden, want, entries);
        } else {
            let size = fs::metadata(&ch).map(|m| m.len()).unwrap_or(0);
            entries.push(json!({"path": rel, "type": "file", "size": size, "depth": level}));
        }
    }
}

// ---------------------------------------------------------------------------
// find
// ---------------------------------------------------------------------------

fn stem_lower(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| name.to_lowercase())
}

fn fs_find(pattern: &str, root: &str, limit: i64, content: bool) -> Value {
    let pat = pattern.trim();
    if pat.is_empty() {
        return json!({"error": "A search pattern is required."});
    }
    let base = match resolve_scoped_path(root) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    if !base.is_dir() {
        let shown = if root.is_empty() { base.display().to_string() } else { root.to_string() };
        return json!({"error": format!("Search root is not a directory: {shown}")});
    }
    let max_hits = limit.clamp(1, 200) as usize;
    let is_glob = pat.chars().any(|c| matches!(c, '*' | '?' | '[' | ']'));
    let pat_low = pat.to_lowercase();
    let tokens: Vec<String> = norm(pat)
        .split(' ')
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect();

    // (score, depth, name length, rel, payload)
    let mut scored: Vec<(i64, usize, usize, String, Value)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut scanned: usize = 0;
    let mut capped = false;

    let mut stack: Vec<PathBuf> = vec![base.clone()];
    while let Some(dir) = stack.pop() {
        let rd = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut files: Vec<PathBuf> = Vec::new();
        for entry in rd.filter_map(|e| e.ok()) {
            let p = entry.path();
            if p.is_dir() {
                dirs.push(p);
            } else {
                files.push(p);
            }
        }
        dirs.sort_by(|a, b| file_name_of(a).cmp(&file_name_of(b)));
        dirs.retain(|d| {
            let name = file_name_of(d);
            !SKIP_DIRS.contains(&name.as_str()) && !is_symlink(d) && !is_secret_path(d)
        });
        for d in dirs.iter().rev() {
            stack.push(d.clone());
        }
        files.sort_by(|a, b| file_name_of(a).cmp(&file_name_of(b)));
        for fp in files {
            let name = file_name_of(&fp);
            if is_symlink(&fp) || is_secret_path(&fp) {
                continue;
            }
            scanned += 1;
            if scanned > 20_000 {
                capped = true;
                break;
            }
            if is_backup(&name) {
                continue;
            }
            let low = name.to_lowercase();
            let rel = rel_posix(&fp, &base);
            names.push(name.clone());
            if content && candidates.len() < 400 {
                if let Ok(md) = fs::metadata(&fp) {
                    if md.len() > 0 && md.len() <= FILE_MAX_BYTES {
                        candidates.push(fp.clone());
                    }
                }
            }
            let score: i64;
            if is_glob {
                if !fnmatch(&low, &pat_low) {
                    continue;
                }
                score = 3;
            } else {
                let hay_name = norm(&low);
                let hay_rel = norm(&rel);
                if low == pat_low {
                    score = 5;
                } else if stem_lower(&name) == pat_low {
                    score = 6;
                } else if low.starts_with(&pat_low) {
                    score = 4;
                } else if low.contains(&pat_low) {
                    score = 3;
                } else if !tokens.is_empty() && tokens.iter().all(|t| hay_name.contains(t.as_str())) {
                    score = 2;
                } else if hay_rel.contains(&pat_low)
                    || (!tokens.is_empty() && tokens.iter().all(|t| hay_rel.contains(t.as_str())))
                {
                    score = 1;
                } else {
                    continue;
                }
            }
            scored.push((
                score,
                rel.matches('/').count(),
                name.chars().count(),
                rel.clone(),
                json!({"path": fp.to_string_lossy(), "rel": rel, "name": name}),
            ));
        }
        if capped {
            break;
        }
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.cmp(&b.3))
    });
    let total = scored.len();
    let matches: Vec<Value> = scored.iter().take(max_hits).map(|r| r.4.clone()).collect();

    let mut out = Map::new();
    out.insert("root".into(), json!(base.to_string_lossy()));
    out.insert("pattern".into(), json!(pat));
    out.insert("count".into(), json!(matches.len()));
    out.insert("total".into(), json!(total));
    out.insert("truncated".into(), json!(total > max_hits));
    out.insert("matches".into(), Value::Array(matches.clone()));
    if capped {
        out.insert("scan_capped".into(), json!(true));
    }
    if matches.is_empty() {
        let sugg = close_matches(pat, &names, 5, 0.5);
        out.insert("suggestions".into(), json!(sugg));
        if content {
            let hits = content_hits(&base, &pat_low, &candidates, max_hits);
            out.insert("content_hits".into(), Value::Array(hits));
            out.insert(
                "note".into(),
                json!("No filename matched; content_hits lists files whose text contains the pattern."),
            );
        }
    }
    Value::Object(out)
}

/// Python `_content_hits`: first matching line per candidate file, budgeted at 8 MB read.
fn content_hits(base: &Path, needle: &str, candidates: &[PathBuf], limit: usize) -> Vec<Value> {
    let mut hits: Vec<Value> = Vec::new();
    let mut budget: i64 = 8_000_000;
    for fp in candidates {
        if budget <= 0 {
            break;
        }
        let raw = match fs::read(fp) {
            Ok(r) => r,
            Err(_) => continue,
        };
        budget -= raw.len() as i64;
        if raw[..raw.len().min(2048)].contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&raw);
        for (idx, line) in split_lines(&text).iter().enumerate() {
            if line.to_lowercase().contains(needle) {
                let cut: String = line.chars().take(200).collect();
                hits.push(json!({
                    "path": fp.to_string_lossy(),
                    "rel": rel_posix(fp, base),
                    "line": idx + 1,
                    "text": cut,
                }));
                break;
            }
        }
        if hits.len() >= limit {
            break;
        }
    }
    hits
}

// ---------------------------------------------------------------------------
// grep
// ---------------------------------------------------------------------------

/// Escape regex metacharacters (Python `re.escape` equivalent for our purposes).
fn regex_escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if !(c.is_alphanumeric() || c == '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn fs_grep(pattern: &str, root: &str, glob: &str, ignore_case: bool, limit: i64) -> Value {
    if pattern.is_empty() {
        return json!({"error": "A search pattern is required."});
    }
    let base = match resolve_scoped_path(root) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    if !base.is_file() && !base.is_dir() {
        let shown = if root.is_empty() { base.display().to_string() } else { root.to_string() };
        return json!({"error": format!("Search root is not a directory: {shown}")});
    }

    let mut regex_note = String::new();
    let wrap = |src: &str| if ignore_case { format!("(?i){src}") } else { src.to_string() };
    let rx = match Regex::new(&wrap(pattern)) {
        Ok(r) => r,
        Err(exc) => {
            // Invalid regex: search literally AND say so, so a typo cannot look like "no matches".
            match Regex::new(&wrap(&regex_escape(pattern))) {
                Ok(r) => {
                    regex_note = format!("invalid regex ({exc}); searched literally");
                    r
                }
                Err(e2) => return json!({"error": format!("invalid regex ({e2})")}),
            }
        }
    };
    let max_hits = limit.clamp(1, 200) as usize;

    let mut files: Vec<PathBuf> = Vec::new();
    if base.is_file() {
        files.push(base.clone());
    }
    if base.is_dir() {
        let mut stack: Vec<PathBuf> = vec![base.clone()];
        while let Some(dir) = stack.pop() {
            let rd = match fs::read_dir(&dir) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let mut dirs: Vec<PathBuf> = Vec::new();
            let mut fns: Vec<PathBuf> = Vec::new();
            for entry in rd.filter_map(|e| e.ok()) {
                let p = entry.path();
                if p.is_dir() {
                    dirs.push(p);
                } else {
                    fns.push(p);
                }
            }
            dirs.sort_by(|a, b| file_name_of(a).cmp(&file_name_of(b)));
            dirs.retain(|d| {
                let name = file_name_of(d);
                !SKIP_DIRS.contains(&name.as_str()) && !is_symlink(d) && !is_secret_path(d)
            });
            for d in dirs.iter().rev() {
                stack.push(d.clone());
            }
            fns.sort_by(|a, b| file_name_of(a).cmp(&file_name_of(b)));
            for fp in fns {
                let name = file_name_of(&fp);
                if is_symlink(&fp) || is_secret_path(&fp) || is_backup(&name) || !fnmatch(&name, glob) {
                    continue;
                }
                files.push(fp);
            }
        }
    }

    let is_dir_base = base.is_dir();
    let mut hits: Vec<Value> = Vec::new();
    for fp in &files {
        let md = match fs::metadata(fp) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if md.len() > FILE_MAX_BYTES {
            continue;
        }
        let raw = match fs::read(fp) {
            Ok(r) => r,
            Err(_) => continue,
        };
        if raw[..raw.len().min(2048)].contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&raw);
        let rel = if is_dir_base {
            rel_posix(fp, &base)
        } else {
            file_name_of(fp)
        };
        for (idx, line) in split_lines(&text).iter().enumerate() {
            if rx.is_match(line).unwrap_or(false) {
                let cut: String = line.chars().take(240).collect();
                hits.push(json!({
                    "path": fp.to_string_lossy(),
                    "rel": rel,
                    "line": idx + 1,
                    "text": cut,
                }));
                if hits.len() >= max_hits {
                    let mut out = Map::new();
                    out.insert("root".into(), json!(base.to_string_lossy()));
                    out.insert("pattern".into(), json!(pattern));
                    out.insert("count".into(), json!(hits.len()));
                    out.insert("truncated".into(), json!(true));
                    out.insert("hits".into(), Value::Array(hits));
                    if !regex_note.is_empty() {
                        out.insert("note".into(), json!(regex_note));
                    }
                    return Value::Object(out);
                }
            }
        }
    }

    let mut out = Map::new();
    out.insert("root".into(), json!(base.to_string_lossy()));
    out.insert("pattern".into(), json!(pattern));
    out.insert("count".into(), json!(hits.len()));
    out.insert("truncated".into(), json!(false));
    out.insert("hits".into(), Value::Array(hits));
    if !regex_note.is_empty() {
        out.insert("note".into(), json!(regex_note));
    }
    Value::Object(out)
}

// ---------------------------------------------------------------------------
// write / undo / mkdir / move (ported from hark/tools/files.py)
// ---------------------------------------------------------------------------

/// Microsecond UTC stamp in Python's `%Y%m%d-%H%M%S-%f` shape (local time in Python;
/// the core has no tz database, so UTC stands in — ordering by name is unaffected).
fn now_stamp() -> String {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs() as i64;
    let micros = d.subsec_micros();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, dd) = civil_from_days(days);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:06}",
        y,
        m,
        dd,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        micros
    )
}

/// Howard Hinnant's civil-from-days (days since 1970-01-01 -> y, m, d).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Python `_sha256(text)` — hex digest of the UTF-8 bytes (hand-rolled, no new crates).
fn sha256_hex(text: &str) -> String {
    let data = text.as_bytes();
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

/// Python `_apply_hunks`: create / append / one-or-many `old -> new` hunks.
fn apply_hunks(
    original: &str,
    op: &str,
    old: &str,
    new: &str,
    edits: Option<&[Value]>,
) -> Result<String, String> {
    if op == "create" {
        return Ok(new.to_string());
    }
    if op == "append" {
        let sep = if original.is_empty() || original.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        return Ok(format!("{original}{sep}{new}"));
    }
    let hunks: Vec<(String, String, bool)> = match edits {
        Some(list) if !list.is_empty() => list
            .iter()
            .map(|h| {
                (
                    str_arg(h, "old"),
                    str_arg(h, "new"),
                    bool_arg(h, "replace_all", false),
                )
            })
            .collect(),
        _ => vec![(old.to_string(), new.to_string(), false)],
    };
    let mut updated = original.to_string();
    for (idx, (tgt, rep, replace_all)) in hunks.iter().enumerate() {
        let idx = idx + 1;
        if tgt.is_empty() {
            return Err(format!("Edit hunk #{idx} requires non-empty 'old' text."));
        }
        let cnt = updated.matches(tgt.as_str()).count();
        if cnt == 0 {
            return Err(format!("Edit hunk #{idx} target not found."));
        }
        if cnt > 1 && !*replace_all {
            return Err(format!(
                "Edit hunk #{idx} matched {cnt} times; provide more context or replace_all=True."
            ));
        }
        updated = if *replace_all {
            updated.replace(tgt.as_str(), rep)
        } else {
            updated.replacen(tgt.as_str(), rep, 1)
        };
    }
    Ok(updated)
}

/// Python `str.splitlines(keepends=True)` over the common line boundaries.
fn split_keepends(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => {
                cur.push('\n');
                out.push(std::mem::take(&mut cur));
            }
            '\r' => {
                cur.push('\r');
                if chars.peek() == Some(&'\n') {
                    cur.push(chars.next().unwrap());
                }
                out.push(std::mem::take(&mut cur));
            }
            '\u{000b}' | '\u{000c}' | '\u{001c}' | '\u{001d}' | '\u{001e}' | '\u{0085}'
            | '\u{2028}' | '\u{2029}' => {
                cur.push(c);
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// One diff opcode, difflib-shaped: tag 0 equal, 1 replace, 2 delete, 3 insert.
#[derive(Clone, Copy)]
struct DiffOp {
    tag: u8,
    i1: usize,
    i2: usize,
    j1: usize,
    j2: usize,
}

/// Line opcodes from an LCS over the differing middle (common prefix/suffix trimmed).
fn diff_opcodes(a: &[String], b: &[String]) -> Vec<DiffOp> {
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        suf += 1;
    }
    let am = &a[pre..a.len() - suf];
    let bm = &b[pre..b.len() - suf];

    // (tag, a index, b index) per line of the middle section.
    let mut mid: Vec<(u8, usize, usize)> = Vec::new();
    if am.len().saturating_mul(bm.len()) <= 4_000_000 {
        let (n, m) = (am.len(), bm.len());
        let mut lcs = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i * (m + 1) + j] = if am[i] == bm[j] {
                    lcs[(i + 1) * (m + 1) + j + 1] + 1
                } else {
                    lcs[(i + 1) * (m + 1) + j].max(lcs[i * (m + 1) + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < n && j < m {
            if am[i] == bm[j] {
                mid.push((0, i, j));
                i += 1;
                j += 1;
            } else if lcs[(i + 1) * (m + 1) + j] >= lcs[i * (m + 1) + j + 1] {
                mid.push((2, i, j));
                i += 1;
            } else {
                mid.push((3, i, j));
                j += 1;
            }
        }
        while i < n {
            mid.push((2, i, j));
            i += 1;
        }
        while j < m {
            mid.push((3, i, j));
            j += 1;
        }
    } else {
        // Too big for the DP table: one whole-block replacement hunk.
        for i in 0..am.len() {
            mid.push((2, i, 0));
        }
        for j in 0..bm.len() {
            mid.push((3, am.len(), j));
        }
    }

    let mut ops: Vec<DiffOp> = Vec::new();
    if pre > 0 {
        ops.push(DiffOp { tag: 0, i1: 0, i2: pre, j1: 0, j2: pre });
    }
    let mut k = 0usize;
    while k < mid.len() {
        if mid[k].0 == 0 {
            let mut e = k;
            while e + 1 < mid.len() && mid[e + 1].0 == 0 {
                e += 1;
            }
            ops.push(DiffOp {
                tag: 0,
                i1: mid[k].1 + pre,
                i2: mid[e].1 + pre + 1,
                j1: mid[k].2 + pre,
                j2: mid[e].2 + pre + 1,
            });
            k = e + 1;
        } else {
            let a_start = mid[k].1 + pre;
            let b_start = mid[k].2 + pre;
            let (mut dels, mut inss) = (0usize, 0usize);
            let mut e = k;
            while e < mid.len() && mid[e].0 != 0 {
                if mid[e].0 == 2 {
                    dels += 1;
                } else {
                    inss += 1;
                }
                e += 1;
            }
            let tag = if dels > 0 && inss > 0 {
                1
            } else if dels > 0 {
                2
            } else {
                3
            };
            ops.push(DiffOp {
                tag,
                i1: a_start,
                i2: a_start + dels,
                j1: b_start,
                j2: b_start + inss,
            });
            k = e;
        }
    }
    if suf > 0 {
        ops.push(DiffOp {
            tag: 0,
            i1: a.len() - suf,
            i2: a.len(),
            j1: b.len() - suf,
            j2: b.len(),
        });
    }
    ops
}

/// difflib `_format_range_unified`.
fn format_range(start: usize, stop: usize) -> String {
    let start = start as i64;
    let stop = stop as i64;
    let mut beginning = start + 1;
    let length = stop - start;
    if length == 1 {
        return beginning.to_string();
    }
    if length == 0 {
        beginning -= 1;
    }
    format!("{beginning},{length}")
}

/// difflib `SequenceMatcher.get_grouped_opcodes(n)` over the opcode list.
fn grouped_opcodes(codes: &[DiffOp], n: usize) -> Vec<Vec<DiffOp>> {
    let mut codes: Vec<DiffOp> = if codes.is_empty() {
        vec![DiffOp { tag: 0, i1: 0, i2: 1, j1: 0, j2: 1 }]
    } else {
        codes.to_vec()
    };
    if codes[0].tag == 0 {
        let c = codes[0];
        codes[0] = DiffOp {
            tag: 0,
            i1: c.i1.max(c.i2.saturating_sub(n)),
            i2: c.i2,
            j1: c.j1.max(c.j2.saturating_sub(n)),
            j2: c.j2,
        };
    }
    let last_idx = codes.len() - 1;
    if codes[last_idx].tag == 0 {
        let c = codes[last_idx];
        codes[last_idx] = DiffOp {
            tag: 0,
            i1: c.i1,
            i2: c.i2.min(c.i1 + n),
            j1: c.j1,
            j2: c.j2.min(c.j1 + n),
        };
    }
    let nn = n + n;
    let mut groups: Vec<Vec<DiffOp>> = Vec::new();
    let mut group: Vec<DiffOp> = Vec::new();
    for mut op in codes {
        if op.tag == 0 && op.i2 - op.i1 > nn {
            group.push(DiffOp {
                tag: 0,
                i1: op.i1,
                i2: (op.i1 + n).min(op.i2),
                j1: op.j1,
                j2: (op.j1 + n).min(op.j2),
            });
            groups.push(std::mem::take(&mut group));
            op.i1 = op.i1.max(op.i2.saturating_sub(n));
            op.j1 = op.j1.max(op.j2.saturating_sub(n));
        }
        group.push(op);
    }
    if !(group.len() == 1 && group[0].tag == 0) {
        groups.push(group);
    }
    groups
}

/// difflib `unified_diff(..., n=3)` over two texts (header uses `a/{name}` / `b/{name}`).
fn unified_diff(original: &str, updated: &str, name: &str) -> String {
    let a = split_keepends(original);
    let b = split_keepends(updated);
    let groups = grouped_opcodes(&diff_opcodes(&a, &b), 3);
    let mut out = String::new();
    for (gi, group) in groups.iter().enumerate() {
        if gi == 0 {
            out.push_str(&format!("--- a/{name}\n+++ b/{name}\n"));
        }
        let first = group[0];
        let last = group[group.len() - 1];
        out.push_str(&format!(
            "@@ -{} +{} @@\n",
            format_range(first.i1, last.i2),
            format_range(first.j1, last.j2)
        ));
        for op in group {
            match op.tag {
                0 => {
                    for line in &a[op.i1..op.i2] {
                        out.push(' ');
                        out.push_str(line);
                    }
                }
                2 => {
                    for line in &a[op.i1..op.i2] {
                        out.push('-');
                        out.push_str(line);
                    }
                }
                3 => {
                    for line in &b[op.j1..op.j2] {
                        out.push('+');
                        out.push_str(line);
                    }
                }
                _ => {
                    for line in &a[op.i1..op.i2] {
                        out.push('-');
                        out.push_str(line);
                    }
                    for line in &b[op.j1..op.j2] {
                        out.push('+');
                        out.push_str(line);
                    }
                }
            }
        }
    }
    out
}

/// Python `Path.read_text(encoding="utf-8", errors="replace")` without newline translation.
fn read_text_lossy(path: &Path) -> Result<String, String> {
    let raw = fs::read(path).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&raw).to_string())
}

fn fs_write(
    path: &str,
    op: &str,
    old: &str,
    new: &str,
    edits: Option<&[Value]>,
    expected_digest: Option<&str>,
) -> Value {
    if !matches!(op, "edit" | "create" | "append") {
        return json!({"error": format!("Unsupported mode '{op}'. Use edit, create, or append.")});
    }
    let target = match resolve_scoped_path(path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    let existed = target.is_file();
    if op == "edit" && !existed {
        return json!({"error": format!("Cannot edit missing file: {path}")});
    }
    if op == "create" && existed {
        return json!({
            "error": format!(
                "File already exists: {path}. Use mode='edit' or 'append' to change it, or 'move' it aside first."
            )
        });
    }
    let original = if existed {
        match read_text_lossy(&target) {
            Ok(t) => t,
            Err(e) => return json!({"error": format!("Could not read file: {e}")}),
        }
    } else {
        String::new()
    };
    let digest = sha256_hex(&original);
    let updated = match apply_hunks(&original, op, old, new, edits) {
        Ok(u) => u,
        Err(e) => return json!({"error": e}),
    };
    let name = file_name_of(&target);
    let diff_text: String = unified_diff(&original, &updated, &name).chars().take(4000).collect();
    if let Some(want) = expected_digest {
        if want != digest {
            return json!({
                "error": "File changed since preview (TOCTOU digest mismatch). Re-read and retry."
            });
        }
    }
    let mut backup_name: Option<String> = None;
    let written: Result<(), String> = (|| {
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        if existed {
            // Backup lives beside the target: `<name>.bak-<stamp>` (fs_undo reads these).
            let backup = target.with_file_name(format!("{name}.bak-{}", now_stamp()));
            fs::write(&backup, original.as_bytes()).map_err(|e| e.to_string())?;
            backup_name = Some(file_name_of(&backup));
        }
        fs::write(&target, updated.as_bytes()).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = written {
        return json!({"error": format!("Could not write file: {e}")});
    }
    json!({
        "status": "applied",
        "path": target.to_string_lossy(),
        "mode": op,
        "backup": backup_name,
        "digest": sha256_hex(&updated),
        "diff": diff_text,
    })
}

fn fs_mkdir(path: &str) -> Value {
    let target = match resolve_scoped_path(path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    if target.is_file() {
        return json!({"error": format!("Cannot create directory over existing file: {path}")});
    }
    if target.is_dir() {
        return json!({"status": "exists", "path": target.to_string_lossy()});
    }
    if let Err(e) = fs::create_dir_all(&target) {
        return json!({"error": format!("Could not create directory: {e}")});
    }
    json!({"status": "created", "path": target.to_string_lossy()})
}

fn fs_move(src_path: &str, dst_path: &str) -> Value {
    let src = match resolve_scoped_path(src_path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    let dst = match resolve_scoped_path(dst_path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    if !src.exists() {
        return json!({"error": format!("Source not found: {src_path}")});
    }
    if dst.exists() {
        return json!({
            "error": format!("Destination already exists (move will not overwrite): {dst_path}")
        });
    }
    let moved: Result<(), String> = (|| {
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::rename(&src, &dst).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = moved {
        return json!({"error": format!("Could not move: {e}")});
    }
    json!({
        "status": "moved",
        "path": src.to_string_lossy(),
        "dst": dst.to_string_lossy(),
    })
}

fn fs_undo(path: &str) -> Value {
    let target = match resolve_scoped_path(path) {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    let parent = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let name = file_name_of(&target);
    let prefix = format!("{name}.bak-");
    // Python: sorted(parent.glob(f"{name}.bak-*")) minus `.used`, files, not symlinks.
    let mut backups: Vec<PathBuf> = Vec::new();
    if let Ok(rd) = fs::read_dir(&parent) {
        for entry in rd.filter_map(|e| e.ok()) {
            let p = entry.path();
            let fname = file_name_of(&p);
            if !fname.starts_with(&prefix) || fname.ends_with(".used") {
                continue;
            }
            if p.is_file() && !is_symlink(&p) {
                backups.push(p);
            }
        }
    }
    let sort_key = |p: &PathBuf| {
        let n = file_name_of(p);
        if cfg!(windows) {
            n.to_lowercase()
        } else {
            n
        }
    };
    backups.sort_by_key(sort_key);
    let newest = match backups.pop() {
        Some(b) => b,
        None => return fs_undo_from_journal(path, &target),
    };
    let newest_name = file_name_of(&newest);
    let restored: Result<(), String> = (|| {
        if target.is_file() {
            // Keep what is being replaced aside as `<name>.redo-<stamp>`.
            let current = fs::read(&target).map_err(|e| e.to_string())?;
            let redo = target.with_file_name(format!("{name}.redo-{}", now_stamp()));
            fs::write(&redo, &current).map_err(|e| e.to_string())?;
        }
        let content = fs::read(&newest).map_err(|e| e.to_string())?;
        if let Some(p) = target.parent() {
            if !p.as_os_str().is_empty() {
                fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
        }
        fs::write(&target, &content).map_err(|e| e.to_string())?;
        let used = newest.with_file_name(format!("{newest_name}.used"));
        fs::rename(&newest, &used).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = restored {
        return json!({"error": format!("Could not restore backup: {e}")});
    }
    json!({
        "status": "restored",
        "path": target.to_string_lossy(),
        "from": newest_name,
    })
}

/// Undo for actions that leave no `.bak-*` file: a recorded `move` is moved
/// back, a recorded `mkdir` is removed only when still empty.
fn fs_undo_from_journal(raw_path: &str, target: &Path) -> Value {
    let journal = crate::receipt::journal_path();
    let target_str = target.to_string_lossy().to_string();

    if let Some(entry) = crate::receipt::last_matching(&journal, "files", "move", &target_str) {
        let Some(from) = entry.get("from").and_then(|v| v.as_str()) else {
            return json!({"error": format!("Undo record for {raw_path} has no source path.")});
        };
        let src = PathBuf::from(from);
        if !target.exists() {
            return json!({"error": format!("Nothing to undo: {raw_path} no longer exists at the recorded destination.")});
        }
        if src.exists() {
            return json!({"error": format!("Cannot move back: source path already exists: {from}")});
        }
        if let Some(parent) = src.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(e) = fs::create_dir_all(parent) {
                    return json!({"error": format!("Could not move back: {e}")});
                }
            }
        }
        if let Err(e) = fs::rename(target, &src) {
            return json!({"error": format!("Could not move back: {e}")});
        }
        return json!({
            "status": "restored",
            "kind": "move",
            "path": src.to_string_lossy(),
            "from": target_str,
        });
    }

    if let Some(_entry) = crate::receipt::last_matching(&journal, "files", "mkdir", &target_str) {
        if !target.exists() {
            return json!({"error": format!("Nothing to undo: directory is already gone: {raw_path}")});
        }
        if !target.is_dir() {
            return json!({"error": format!("Cannot undo mkdir: not a directory: {raw_path}")});
        }
        let empty = fs::read_dir(target)
            .map(|mut rd| rd.next().is_none())
            .unwrap_or(false);
        if !empty {
            return json!({
                "error": format!("Directory is not empty — not removed: {raw_path}"),
                "code": "not_empty",
            });
        }
        if let Err(e) = fs::remove_dir(target) {
            return json!({"error": format!("Could not remove directory: {e}")});
        }
        return json!({
            "status": "removed",
            "kind": "mkdir",
            "path": target_str,
        });
    }

    json!({"error": format!("No backup found for {raw_path}.")})
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Scratch base for tests: `target/tmp` inside the crate. `std::env::temp_dir()` is not
    /// writable from the cargo test binary on this host (TMP=/tmp resolves to an unwritable C:\tmp).
    fn temp_base() -> PathBuf {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("tmp");
        fs::create_dir_all(&base).expect("create target/tmp");
        base
    }

    fn make_temp(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = temp_base().join(format!("hark_files_test_{}_{}_{}", tag, std::process::id(), nanos));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir parent");
        }
        fs::write(&p, body).expect("write fixture");
    }

    /// Build the fixture tree shared by the read/list/find/grep tests.
    fn fixture(tag: &str) -> PathBuf {
        let root = make_temp(tag);
        write(&root, "alpha.txt", "hello world\nsecond line\nthird needle line\n");
        write(&root, "beta.md", "Needle in markdown\nother\n");
        write(&root, "sub/gamma.txt", "gamma content\n");
        write(&root, "sub/deep/delta.txt", "deep needle\n");
        write(&root, ".hidden.txt", "hidden\n");
        write(&root, ".git/config", "[core]\n");
        write(&root, "alpha.txt.bak-123", "backup\n");
        write(&root, "blob.dat", "abc\0def");
        root
    }

    #[test]
    fn read_returns_numbered_lines_and_windows() {
        let root = fixture("read");
        let p = root.join("alpha.txt").to_string_lossy().to_string();

        let out = fs_read(&p, 1, 400);
        assert_eq!(out["lines"], 3, "{out}");
        assert_eq!(out["from"], 1);
        assert_eq!(out["to"], 3);
        let text = out["text"].as_str().unwrap();
        assert_eq!(text, "    1  hello world\n    2  second line\n    3  third needle line");

        let win = fs_read(&p, 2, 1);
        assert_eq!(win["from"], 2);
        assert_eq!(win["to"], 2);
        assert_eq!(win["text"], "    2  second line");

        let binary = fs_read(&root.join("blob.dat").to_string_lossy(), 1, 400);
        assert!(binary["error"].as_str().unwrap().contains("Binary file"), "{binary}");

        let missing = fs_read(&root.join("nope.txt").to_string_lossy(), 1, 400);
        assert!(missing["error"].as_str().unwrap().contains("File not found"), "{missing}");

        let dir = fs_read(&root.to_string_lossy(), 1, 400);
        assert!(dir["error"].as_str().unwrap().contains("Path is a directory"), "{dir}");

        // Hard secret blocklist applies to read.
        write(&root, "api_secret.txt", "top secret\n");
        let blocked = fs_read(&root.join("api_secret.txt").to_string_lossy(), 1, 400);
        assert!(
            blocked["error"].as_str().unwrap().contains("Access denied by secret blocklist"),
            "{blocked}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_walks_sorted_and_skips_hidden_and_skip_dirs() {
        let root = fixture("list");
        let out = fs_list(&root.to_string_lossy(), 2, false, 0);
        assert_eq!(out["truncated"], false);
        let entries = out["entries"].as_array().unwrap();
        let paths: Vec<&str> = entries.iter().map(|e| e["path"].as_str().unwrap()).collect();
        assert_eq!(
            paths,
            vec![
                "sub/",
                "sub/deep/",
                "sub/gamma.txt",
                "alpha.txt",
                "alpha.txt.bak-123",
                "beta.md",
                "blob.dat"
            ],
            "{out}"
        );
        // Dirs first, with depth and trailing slash; files carry size + depth.
        assert_eq!(entries[0]["type"], "dir");
        assert_eq!(entries[0]["depth"], 1);
        assert_eq!(entries[1]["depth"], 2);
        assert_eq!(entries[2]["type"], "file");
        assert_eq!(entries[2]["depth"], 2);
        assert_eq!(entries[3]["path"], "alpha.txt");
        assert_eq!(entries[3]["size"], 42);
        assert_eq!(entries[3]["depth"], 1);
        assert_eq!(entries[5]["depth"], 1);
        assert_eq!(out["count"], 7);

        // offset pages through the same ordered list.
        let page = fs_list(&root.to_string_lossy(), 1, false, 2);
        assert_eq!(page["offset"], 2);
        let paged: Vec<&str> = page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect();
        assert_eq!(paged, vec!["alpha.txt.bak-123", "beta.md", "blob.dat"], "{page}");

        // include_hidden surfaces dotfiles but still skips .git.
        let hidden = fs_list(&root.to_string_lossy(), 2, true, 0);
        let hpaths: Vec<&str> = hidden["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect();
        assert!(hpaths.contains(&".hidden.txt"), "{hidden}");
        assert!(!hpaths.iter().any(|p| p.starts_with(".git")), "{hidden}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn find_ranks_names_and_reports_no_match_content_hits() {
        let root = fixture("find");
        let r = root.to_string_lossy().to_string();

        // Exact name wins; stem match next.
        let out = fs_find("alpha", &r, 40, true);
        let matches = out["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 1, "{out}");
        assert_eq!(matches[0]["rel"], "alpha.txt");
        assert_eq!(matches[0]["name"], "alpha.txt");

        // Substring ranking: depth then name length then rel (dotfiles are candidates).
        let sub = fs_find("txt", &r, 40, true);
        let rels: Vec<&str> = sub["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["rel"].as_str().unwrap())
            .collect();
        assert_eq!(
            rels,
            vec!["alpha.txt", ".hidden.txt", "sub/gamma.txt", "sub/deep/delta.txt"],
            "{sub}"
        );
        assert_eq!(sub["total"], 4);

        // Backups are skipped and hidden dirs are not walked.
        let bak = fs_find("bak", &r, 40, false);
        assert_eq!(bak["count"], 0, "{bak}");
        assert!(bak["suggestions"].is_array(), "{bak}");

        // No filename match: content_hits finds the text inside files.
        let miss = fs_find("needle", &r, 40, true);
        // "needle" is not in any filename, but is inside alpha.txt / beta.md / sub/deep/delta.txt.
        assert_eq!(miss["count"], 0, "{miss}");
        let hits = miss["content_hits"].as_array().unwrap();
        let hit_rels: Vec<&str> = hits.iter().map(|h| h["rel"].as_str().unwrap()).collect();
        assert!(hit_rels.contains(&"alpha.txt"), "{miss}");
        assert!(hit_rels.contains(&"beta.md"), "{miss}");
        assert!(hit_rels.contains(&"sub/deep/delta.txt"), "{miss}");
        assert_eq!(hits[0]["line"], 3, "{miss}");

        // Glob mode matches filenames directly.
        let glob = fs_find("*.md", &r, 40, false);
        assert_eq!(glob["count"], 1, "{glob}");
        assert_eq!(glob["matches"][0]["rel"], "beta.md");

        // limit clamps and marks truncation.
        let lim = fs_find("txt", &r, 1, false);
        assert_eq!(lim["count"], 1);
        assert_eq!(lim["truncated"], true);
        assert_eq!(lim["total"], 4);

        let empty = fs_find("  ", &r, 40, true);
        assert!(empty["error"].as_str().unwrap().contains("search pattern"), "{empty}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn grep_searches_text_inside_files() {
        let root = fixture("grep");
        let r = root.to_string_lossy().to_string();

        // ignore_case defaults to true, so "Needle" in beta.md matches.
        let out = fs_grep("needle", &r, "*", true, 30);
        assert_eq!(out["truncated"], false);
        let hits = out["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 3, "{out}");
        let rels: Vec<&str> = hits.iter().map(|h| h["rel"].as_str().unwrap()).collect();
        assert!(rels.contains(&"alpha.txt"), "{out}");
        assert!(rels.contains(&"beta.md"), "{out}");
        assert!(rels.contains(&"sub/deep/delta.txt"), "{out}");
        let alpha = hits.iter().find(|h| h["rel"] == "alpha.txt").unwrap();
        assert_eq!(alpha["line"], 3);
        assert_eq!(alpha["text"], "third needle line");
        assert!(alpha["path"].as_str().unwrap().ends_with("alpha.txt"));

        // glob narrows the file set; backups/binary/hidden are never searched.
        let md = fs_grep("needle", &r, "*.md", true, 30);
        assert_eq!(md["count"], 1, "{md}");
        assert_eq!(md["hits"][0]["rel"], "beta.md");

        // Regex works; case-sensitive when ignore_case=false.
        let rx = fs_grep("n[eE]edle\\s+line", &r, "*", false, 30);
        assert!(rx["count"].as_u64().unwrap() >= 1, "{rx}");
        let sensitive = fs_grep("Needle", &r, "*", false, 30);
        assert_eq!(sensitive["count"], 1, "{sensitive}");

        // limit truncates.
        let lim = fs_grep("needle", &r, "*", true, 1);
        assert_eq!(lim["count"], 1);
        assert_eq!(lim["truncated"], true);

        // Invalid regex falls back to a literal search and says so.
        let bad = fs_grep("[", &r, "*", true, 30);
        assert_eq!(bad["count"], 0, "{bad}");
        assert!(
            bad["note"].as_str().unwrap().contains("searched literally"),
            "{bad}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn call_routes_actions_and_edit_alias() {
        let root = fixture("call");
        let r = root.to_string_lossy().to_string();

        let read = super::super::dispatch("files", &json!({"action": "read", "path": root.join("alpha.txt").to_string_lossy()}))
            .expect("read ok");
        assert_eq!(read["from"], 1, "{read}");
        assert_eq!(read["lines"], 3);

        let list = super::super::dispatch("files", &json!({"action": "list", "path": r, "depth": 1})).expect("list ok");
        assert!(list["entries"].as_array().unwrap().len() >= 4, "{list}");

        let find = super::super::dispatch("files", &json!({"action": "find", "path": r, "pattern": "gamma"})).expect("find ok");
        assert_eq!(find["matches"][0]["rel"], "sub/gamma.txt");

        let grep = super::super::dispatch("files", &json!({"action": "grep", "path": r, "word": "gamma"})).expect("grep ok");
        assert_eq!(grep["hits"][0]["rel"], "sub/gamma.txt");

        let missing = super::super::dispatch("files", &json!({"action": "read"})).expect("missing path is an error payload");
        assert_eq!(missing["code"], "missing_arg");

        // write -> undo -> mkdir -> move all run through dispatch now.
        let target = root.join("call_edit.txt").to_string_lossy().to_string();
        let created = super::super::dispatch("files", &json!({"action": "write", "path": target, "mode": "create", "new": "one\n"}))
            .expect("write ok");
        assert_eq!(created["status"], "applied", "{created}");
        let edited = super::super::dispatch("files", &json!({"action": "edit", "path": target, "old": "one", "new": "two"}))
            .expect("edit alias ok");
        assert_eq!(edited["status"], "applied", "{edited}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "two\n");
        let undone = super::super::dispatch("files", &json!({"action": "undo", "path": target})).expect("undo ok");
        assert_eq!(undone["status"], "restored", "{undone}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "one\n");
        let made = super::super::dispatch("files", &json!({"action": "mkdir", "path": root.join("call_dir").to_string_lossy()}))
            .expect("mkdir ok");
        assert_eq!(made["status"], "created", "{made}");
        let moved = super::super::dispatch("files", &json!({
            "action": "move",
            "path": root.join("call_dir").to_string_lossy(),
            "dst": root.join("call_dir2").to_string_lossy()
        }))
        .expect("move ok");
        assert_eq!(moved["status"], "moved", "{moved}");

        let bogus = super::super::dispatch("files", &json!({"action": "dance"})).expect("unknown action is an error payload");
        assert!(bogus["error"].as_str().unwrap().contains("files action must be"), "{bogus}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_create_edit_append_roundtrip_with_read() {
        let root = make_temp("write");
        let p = root.join("note.txt").to_string_lossy().to_string();

        // create: no backup, digest of the new text.
        let created = fs_write(&p, "create", "", "hello world\nsecond line\n", None, None);
        assert_eq!(created["status"], "applied", "{created}");
        assert_eq!(created["mode"], "create");
        assert!(created["backup"].is_null(), "{created}");
        assert_eq!(created["digest"], sha256_hex("hello world\nsecond line\n"));
        let back = fs_read(&p, 1, 400);
        assert_eq!(back["lines"], 2, "{back}");
        assert!(back["text"].as_str().unwrap().contains("hello world"));

        // edit: old -> new, backup keeps the previous text.
        let edited = fs_write(&p, "edit", "second line", "SECOND line", None, None);
        assert_eq!(edited["status"], "applied", "{edited}");
        let backup = edited["backup"].as_str().expect("backup name");
        assert!(backup.starts_with("note.txt.bak-"), "{backup}");
        let backup_text = fs::read_to_string(root.join(backup)).unwrap();
        assert_eq!(backup_text, "hello world\nsecond line\n");
        assert_eq!(fs::read_to_string(&p).unwrap(), "hello world\nSECOND line\n");
        let diff = edited["diff"].as_str().unwrap();
        assert!(diff.starts_with("--- a/note.txt\n+++ b/note.txt\n@@ -"), "{diff}");
        assert!(diff.contains("-second line\n+SECOND line\n"), "{diff}");

        // append adds a newline separator when the file does not end with one.
        let appended = fs_write(&p, "append", "", "third", None, None);
        assert_eq!(appended["status"], "applied", "{appended}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "hello world\nSECOND line\nthird");

        // create over an existing file is refused; edit of a missing file too.
        let again = fs_write(&p, "create", "", "x", None, None);
        assert!(
            again["error"].as_str().unwrap().starts_with("File already exists: "),
            "{again}"
        );
        let missing = fs_write(&root.join("nope.txt").to_string_lossy(), "edit", "a", "b", None, None);
        assert!(
            missing["error"].as_str().unwrap().starts_with("Cannot edit missing file: "),
            "{missing}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_edits_list_hunk_errors_and_digest_guard() {
        let root = make_temp("hunks");
        let p = root.join("multi.txt").to_string_lossy().to_string();
        fs_write(&p, "create", "", "a one\nb two\nc two\nd three\n", None, None);

        // Multi-hunk edits, second hunk replaces every occurrence.
        let edits = json!([
            {"old": "a one", "new": "A ONE"},
            {"old": "two", "new": "TWO", "replace_all": true}
        ]);
        let ok = fs_write(&p, "edit", "", "", Some(edits.as_array().unwrap()), None);
        assert_eq!(ok["status"], "applied", "{ok}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "A ONE\nb TWO\nc TWO\nd three\n");

        // Hunk errors mirror the Python texts.
        let miss = fs_write(&p, "edit", "zzz", "y", None, None);
        assert_eq!(miss["error"], "Edit hunk #1 target not found.", "{miss}");
        let dup = fs_write(&p, "edit", "TWO", "x", None, None);
        assert_eq!(
            dup["error"],
            "Edit hunk #1 matched 2 times; provide more context or replace_all=True.",
            "{dup}"
        );
        let empty = fs_write(&p, "edit", "", "x", None, None);
        assert_eq!(empty["error"], "Edit hunk #1 requires non-empty 'old' text.", "{empty}");
        let bad_mode = fs_write(&p, "replace", "a", "b", None, None);
        assert_eq!(bad_mode["error"], "Unsupported mode 'replace'. Use edit, create, or append.", "{bad_mode}");

        // TOCTOU guard: a stale expected_digest refuses the write and leaves the file alone.
        let stale = fs_write(&p, "edit", "d three", "d FOUR", None, Some("deadbeef"));
        assert_eq!(
            stale["error"],
            "File changed since preview (TOCTOU digest mismatch). Re-read and retry.",
            "{stale}"
        );
        assert_eq!(fs::read_to_string(&p).unwrap(), "A ONE\nb TWO\nc TWO\nd three\n");
        let good_digest = sha256_hex("A ONE\nb TWO\nc TWO\nd three\n");
        let fresh = fs_write(&p, "edit", "d three", "d FOUR", None, Some(&good_digest));
        assert_eq!(fresh["status"], "applied", "{fresh}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "A ONE\nb TWO\nc TWO\nd FOUR\n");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn undo_restores_newest_backup_and_marks_it_used() {
        let root = make_temp("undo");
        let p = root.join("doc.txt").to_string_lossy().to_string();
        fs_write(&p, "create", "", "v1\n", None, None);
        let w2 = fs_write(&p, "edit", "v1", "v2", None, None);
        let bak2 = w2["backup"].as_str().unwrap().to_string();
        let w3 = fs_write(&p, "edit", "v2", "v3", None, None);
        let bak3 = w3["backup"].as_str().unwrap().to_string();
        assert_ne!(bak2, bak3, "each write stamps its own backup");
        assert_eq!(fs::read_to_string(&p).unwrap(), "v3\n");

        // Newest backup wins: v3 -> v2, and a .redo-* copy of v3 is kept aside.
        let first = fs_undo(&p);
        assert_eq!(first["status"], "restored", "{first}");
        assert_eq!(first["from"], bak3.as_str());
        assert_eq!(fs::read_to_string(&p).unwrap(), "v2\n");
        assert!(root.join(format!("{bak3}.used")).is_file(), "backup marked used");
        let redos: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("doc.txt.redo-"))
            .collect();
        assert_eq!(redos.len(), 1, "{redos:?}");
        assert_eq!(fs::read_to_string(root.join(&redos[0])).unwrap(), "v3\n");

        // Second undo falls back to the older backup (v2 -> v1).
        let second = fs_undo(&p);
        assert_eq!(second["status"], "restored", "{second}");
        assert_eq!(second["from"], bak2.as_str());
        assert_eq!(fs::read_to_string(&p).unwrap(), "v1\n");

        // Nothing left to restore.
        let third = fs_undo(&p);
        assert_eq!(third["error"], format!("No backup found for {p}."), "{third}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mkdir_creates_parents_and_reports_existing() {
        let root = make_temp("mkdir");
        let deep = root.join("a").join("b").join("c");
        let made = fs_mkdir(&deep.to_string_lossy());
        assert_eq!(made["status"], "created", "{made}");
        assert!(deep.is_dir());

        let again = fs_mkdir(&deep.to_string_lossy());
        assert_eq!(again["status"], "exists", "{again}");

        write(&root, "plain.txt", "x\n");
        let over_file = fs_mkdir(&root.join("plain.txt").to_string_lossy());
        assert_eq!(
            over_file["error"].as_str().unwrap(),
            format!("Cannot create directory over existing file: {}", root.join("plain.txt").to_string_lossy()),
            "{over_file}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn undo_uses_receipt_journal_for_move_and_mkdir() {
        let root = make_temp("undo_journal");
        let journal = make_temp("journal").join("actions.jsonl");
        crate::receipt::with_journal(journal, || {
            // move -> undo moves the file back where it came from
            write(&root, "a.txt", "payload\n");
            let src = root.join("a.txt").to_string_lossy().to_string();
            let dst = root.join("moved").join("b.txt").to_string_lossy().to_string();
            let moved = super::super::dispatch("files", &json!({"action":"move","path":src,"dst":dst})).unwrap();
            assert_eq!(moved["status"], "moved", "{moved}");
            let entry = crate::receipt::record(
                "files",
                &json!({"action":"move","path":src,"dst":dst}),
                &moved,
            )
            .expect("move receipt");
            assert_eq!(entry["undo"], format!("files undo path={dst}"));

            let undone = super::super::dispatch("files", &json!({"action":"undo","path":dst})).unwrap();
            assert_eq!(undone["status"], "restored", "{undone}");
            assert_eq!(undone["kind"], "move");
            assert!(root.join("a.txt").is_file());
            assert!(!root.join("moved").join("b.txt").exists());

            // undo twice -> nothing left to undo
            let again = super::super::dispatch("files", &json!({"action":"undo","path":dst})).unwrap();
            assert!(again["error"].as_str().unwrap().contains("Nothing to undo"), "{again}");

            // mkdir -> undo removes an empty directory
            let dir = root.join("newdir");
            let dir_s = dir.to_string_lossy().to_string();
            let made = super::super::dispatch("files", &json!({"action":"mkdir","path":dir_s})).unwrap();
            assert_eq!(made["status"], "created", "{made}");
            crate::receipt::record("files", &json!({"action":"mkdir","path":dir_s}), &made)
                .expect("mkdir receipt");
            let removed = super::super::dispatch("files", &json!({"action":"undo","path":dir_s})).unwrap();
            assert_eq!(removed["status"], "removed", "{removed}");
            assert!(!dir.exists());

            // non-empty mkdir is refused, and the folder stays put
            let full = root.join("full");
            let full_s = full.to_string_lossy().to_string();
            let made_full = super::super::dispatch("files", &json!({"action":"mkdir","path":full_s})).unwrap();
            write(&full, "keep.txt", "x\n");
            crate::receipt::record("files", &json!({"action":"mkdir","path":full_s}), &made_full)
                .expect("mkdir receipt");
            let refused = super::super::dispatch("files", &json!({"action":"undo","path":full_s})).unwrap();
            assert_eq!(refused["code"], "not_empty", "{refused}");
            assert!(full.join("keep.txt").is_file());
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_renames_files_and_dirs_without_overwriting() {
        let root = make_temp("move");
        write(&root, "src.txt", "payload\n");
        write(&root, "keep.txt", "keep\n");
        write(&root, "dir/inner.txt", "inner\n");

        // File rename into a not-yet-existing folder.
        let src = root.join("src.txt").to_string_lossy().to_string();
        let dst = root.join("nested").join("dst.txt").to_string_lossy().to_string();
        let moved = fs_move(&src, &dst);
        assert_eq!(moved["status"], "moved", "{moved}");
        assert_eq!(moved["dst"], dst.as_str());
        assert!(!root.join("src.txt").exists());
        assert_eq!(fs::read_to_string(&dst).unwrap(), "payload\n");

        // Directory rename.
        let dir_src = root.join("dir").to_string_lossy().to_string();
        let dir_dst = root.join("dir2").to_string_lossy().to_string();
        let dir_moved = fs_move(&dir_src, &dir_dst);
        assert_eq!(dir_moved["status"], "moved", "{dir_moved}");
        assert!(root.join("dir2").join("inner.txt").is_file());

        // Refusals: destination exists, source missing.
        let clash = fs_move(&dst, &root.join("keep.txt").to_string_lossy());
        assert!(
            clash["error"].as_str().unwrap().starts_with("Destination already exists (move will not overwrite): "),
            "{clash}"
        );
        let absent = fs_move(&root.join("ghost.txt").to_string_lossy(), &root.join("ghost2.txt").to_string_lossy());
        assert!(
            absent["error"].as_str().unwrap().starts_with("Source not found: "),
            "{absent}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn secret_paths_are_refused_for_every_mutation() {
        let root = make_temp("secret");
        let env = root.join(".env").to_string_lossy().to_string();
        let secret_dir = root.join("my_secret_notes").join("a.txt").to_string_lossy().to_string();

        let w = fs_write(&env, "create", "", "KEY=1\n", None, None);
        assert_eq!(w["error"], format!("Access denied by secret blocklist: {env}"), "{w}");
        assert!(!root.join(".env").exists());

        let w2 = fs_write(&secret_dir, "create", "", "x\n", None, None);
        assert!(w2["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{w2}");

        let m = fs_mkdir(&root.join("keys.json").to_string_lossy());
        assert!(m["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{m}");
        assert!(!root.join("keys.json").exists());

        write(&root, "ok.txt", "fine\n");
        let mv = fs_move(&root.join("ok.txt").to_string_lossy(), &root.join("id_rsa").to_string_lossy());
        assert!(mv["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{mv}");
        let mv2 = fs_move(&env, &root.join("plain.txt").to_string_lossy());
        assert!(mv2["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{mv2}");

        let u = fs_undo(&root.join("credentials").to_string_lossy());
        assert!(u["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{u}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn call_reports_missing_args_for_mutations() {
        let root = make_temp("missing");
        let p = root.join("f.txt").to_string_lossy().to_string();

        for action in ["write", "undo", "mkdir"] {
            let out = super::super::dispatch("files", &json!({"action": action})).expect("payload");
            assert_eq!(out["code"], "missing_arg", "{out}");
            assert_eq!(out["error"], format!("files action='{action}' requires path."), "{out}");
        }
        let move_no_dst = super::super::dispatch("files", &json!({"action": "move", "path": p})).expect("payload");
        assert_eq!(move_no_dst["code"], "missing_arg", "{move_no_dst}");
        assert_eq!(move_no_dst["error"], "files action='move' requires path and dst.");
        let move_no_path = super::super::dispatch("files", &json!({"action": "move", "dst": p})).expect("payload");
        assert_eq!(move_no_path["error"], "files action='move' requires path and dst.");

        // create/append without content is refused before touching the disk.
        let no_new = super::super::dispatch("files", &json!({"action": "write", "path": p, "mode": "create"}))
            .expect("payload");
        assert_eq!(no_new["error"], "files write mode='create' requires new content.", "{no_new}");
        assert!(!root.join("f.txt").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sha256_and_unified_diff_match_known_shapes() {
        // SHA-256 test vectors (FIPS 180-2).
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        // Identical texts produce no diff at all (difflib yields nothing).
        assert_eq!(unified_diff("same\n", "same\n", "x.txt"), "");

        // Single-line change with context lines around it.
        let d = unified_diff("l1\nl2\nl3\nl4\nl5\n", "l1\nl2\nL3\nl4\nl5\n", "x.txt");
        assert_eq!(
            d,
            "--- a/x.txt\n+++ b/x.txt\n@@ -1,5 +1,5 @@\n l1\n l2\n-l3\n+L3\n l4\n l5\n"
        );

        // Two changes far apart split into two hunks.
        let long_a: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        let long_b = long_a.replacen("line 2\n", "LINE 2\n", 1).replacen("line 19\n", "LINE 19\n", 1);
        let d2 = unified_diff(&long_a, &long_b, "long.txt");
        assert_eq!(d2.matches("@@ -").count(), 2, "{d2}");
        assert!(d2.contains("-line 2\n+LINE 2\n"), "{d2}");
        assert!(d2.contains("-line 19\n+LINE 19\n"), "{d2}");

        // Timestamp helper: fixed epoch days map to the right calendar date.
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        let stamp = now_stamp();
        assert_eq!(stamp.len(), 22, "{stamp}");
        assert_eq!(stamp.chars().nth(8), Some('-'));
        assert_eq!(stamp.chars().nth(15), Some('-'));
        assert!(stamp.chars().enumerate().all(|(i, c)| i == 8 || i == 15 || c.is_ascii_digit()), "{stamp}");
    }
}
