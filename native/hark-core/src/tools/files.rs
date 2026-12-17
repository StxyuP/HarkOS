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
            "write" | "undo" | "mkdir" | "move" => {
                Err(format!("files {action}: handler not ported yet"))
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
    fn call_routes_actions_and_reports_unported_edits() {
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

        for action in ["write", "undo", "mkdir", "move"] {
            let err = super::super::dispatch("files", &json!({"action": action, "path": r})).unwrap_err();
            assert_eq!(err, format!("files {action}: handler not ported yet"));
        }
        let edit_err = super::super::dispatch("files", &json!({"action": "edit", "path": r})).unwrap_err();
        assert_eq!(edit_err, "files write: handler not ported yet");

        let bogus = super::super::dispatch("files", &json!({"action": "dance"})).expect("unknown action is an error payload");
        assert!(bogus["error"].as_str().unwrap().contains("files action must be"), "{bogus}");

        let _ = fs::remove_dir_all(&root);
    }
}
