use super::*;
use fancy_regex::Regex;
use std::cmp::Ordering;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// argument helpers (Python `_safe_int` / truthiness)
// ---------------------------------------------------------------------------

pub(super) fn str_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// Python `str(args.get(key) or "")` for a string-ish value: empty is absent.
pub(super) fn nonempty_arg(args: &Value, key: &str) -> Option<String> {
    match args.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) if *b => Some("true".to_string()),
        _ => None,
    }
}

pub(super) fn int_arg(args: &Value, key: &str, default: i64) -> i64 {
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

pub(super) fn bool_arg(args: &Value, key: &str, default: bool) -> bool {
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

pub(super) use crate::home_dir;

/// Maps common folder aliases (`desktop`, `downloads`, `documents`, `pictures`, Thai variants)
/// to real Win32 Known Folder paths (handling OneDrive Desktop redirection automatically).
pub(super) fn resolve_known_folder_alias(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().replace('\\', "/");
    let (head, rest) = match trimmed.split_once('/') {
        Some((h, r)) => (h.trim(), r.trim_start_matches('/')),
        None => (trimmed.as_str(), ""),
    };
    let kind = match head.to_lowercase().as_str() {
        "desktop" | "เดสก์ท็อป" => "desktop",
        "downloads" | "download" | "ดาวน์โหลด" => "downloads",
        "documents" | "document" | "เอกสาร" => "documents",
        "pictures" | "picture" | "รูปภาพ" => "pictures",
        _ => return None,
    };
    let base = crate::win32_native::known_folder_path(kind)?;
    if rest.is_empty() {
        Some(base)
    } else {
        Some(base.join(rest))
    }
}

pub(super) fn expand_user(raw: &str) -> String {
    if raw == "~" {
        return home_dir().to_string_lossy().to_string();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        let lower_rest = rest.to_lowercase();
        if lower_rest == "desktop" || lower_rest.starts_with("desktop/") || lower_rest.starts_with("desktop\\") {
            let direct = home_dir().join(rest);
            if !direct.exists() {
                if let Some(real_dt) = resolve_known_folder_alias(rest) {
                    return real_dt.to_string_lossy().to_string();
                }
            }
        }
        return home_dir().join(rest).to_string_lossy().to_string();
    }
    if let Some(alias_path) = resolve_known_folder_alias(raw) {
        return alias_path.to_string_lossy().to_string();
    }
    raw.to_string()
}

pub(super) fn is_secret_path<P: AsRef<Path>>(path: P) -> bool {
    crate::policy::is_secret_path(path)
}

/// Case-insensitive path key on Windows, used for containment checks.
pub(super) fn path_key(p: &Path) -> String {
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

pub(super) fn within(target: &Path, root: &Path) -> bool {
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
pub(super) fn normalize_path(p: &Path) -> PathBuf {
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
pub(super) fn base_root() -> PathBuf {
    std::env::current_dir()
        .map(|p| normalize_path(&p))
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// Python `_allowed_roots` default (`user_home` mode): home, workspace, project.
pub(super) fn allowed_roots(base: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for r in [normalize_path(&home_dir()), normalize_path(base)] {
        if !out.iter().any(|o| path_key(o) == path_key(&r)) {
            out.push(r);
        }
    }
    for kind in ["desktop", "downloads", "documents", "pictures"] {
        if let Some(p) = crate::win32_native::known_folder_path(kind) {
            let np = normalize_path(&p);
            if !out.iter().any(|o| path_key(o) == path_key(&np)) {
                out.push(np);
            }
        }
    }
    if out.is_empty() {
        out.push(base.to_path_buf());
    }
    out
}

/// Python `resolve_scoped_path`: relative paths join the base, secrets are blocked,
/// `..` escapes and paths outside the allowed roots are refused.
pub(super) fn resolve_scoped_path(raw: &str) -> Result<PathBuf, String> {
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
        let direct = base.join(&raw_p);
        if !direct.exists() {
            if let Some(base_name) = base.file_name().and_then(|s| s.to_str()) {
                let mut comps = raw_p.components();
                if let Some(Component::Normal(first)) = comps.next() {
                    if first.to_string_lossy().eq_ignore_ascii_case(base_name) {
                        let rest: PathBuf = comps.collect();
                        if rest.as_os_str().is_empty() {
                            base.clone()
                        } else {
                            base.join(rest)
                        }
                    } else {
                        direct
                    }
                } else {
                    direct
                }
            } else {
                direct
            }
        } else {
            direct
        }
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

pub(super) fn is_symlink(p: &Path) -> bool {
    fs::symlink_metadata(p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// POSIX-style path relative to `base` (what the Python tool reports as `rel`).
pub(super) fn rel_posix(path: &Path, base: &Path) -> String {
    match path.strip_prefix(base) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

pub(super) fn file_name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Python `str.splitlines()` over the common line boundaries.
pub(super) fn split_lines(text: &str) -> Vec<String> {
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
pub(super) fn norm(text: &str) -> String {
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

pub(super) fn is_backup(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let rx = RE.get_or_init(|| Regex::new(r"\.(?:bak|redo)-\d+").expect("backup regex"));
    rx.is_match(name).unwrap_or(false)
}

/// Similarity ratio (2 * LCS / total length) — a difflib SequenceMatcher stand-in.
pub(super) fn ratio(a: &str, b: &str) -> f64 {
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

pub(super) fn close_matches(pattern: &str, names: &[String], n: usize, cutoff: f64) -> Vec<String> {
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
pub(super) fn near_misses(target: &Path, limit: usize) -> Vec<String> {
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
pub(super) fn fnmatch(name: &str, pat: &str) -> bool {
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

pub(super) fn fnmatch_to_regex(pat: &str) -> String {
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

