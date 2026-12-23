use super::*;
use fancy_regex::Regex;
use std::cmp::Ordering;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// argument helpers (Python `_safe_int` / truthiness)
// ---------------------------------------------------------------------------

pub(super) use crate::tools::args::str_arg;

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
        let direct = home_dir().join(rest);
        if !direct.exists() {
            // Fall back to Win32 Known Folders when Desktop/Documents/Downloads/Pictures are redirected to OneDrive.
            if let Some(real_known) = resolve_known_folder_alias(rest) {
                return real_known.to_string_lossy().to_string();
            }
        }
        return direct.to_string_lossy().to_string();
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

/// Zero-regex glob matcher supporting `*`, `?`, `[seq]`, `[!seq]`, and `[a-z]` ranges
/// (case-insensitive on Windows, matching Python `fnmatch` / `os.path.normcase`).
pub(super) fn fnmatch(name: &str, pat: &str) -> bool {
    if pat == "*" {
        return true;
    }
    if name.is_ascii() && pat.is_ascii() {
        return fnmatch_ascii(name.as_bytes(), pat.as_bytes(), cfg!(windows));
    }
    let name_chars: Vec<char> = if cfg!(windows) {
        name.to_lowercase().chars().collect()
    } else {
        name.chars().collect()
    };
    let pat_chars: Vec<char> = if cfg!(windows) {
        pat.to_lowercase().chars().collect()
    } else {
        pat.chars().collect()
    };
    fnmatch_slice(&name_chars, &pat_chars)
}

/// Zero-allocation ASCII glob matcher with iterative `*` backtracking.
fn fnmatch_ascii(name: &[u8], pat: &[u8], icase: bool) -> bool {
    let norm = |b: u8| if icase { b.to_ascii_lowercase() } else { b };
    let (mut ni, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut star_ni) = (None, 0usize);
    while ni < name.len() {
        if pi < pat.len() && pat[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ni = ni;
        } else if pi < pat.len() && pat[pi] == b'?' {
            ni += 1;
            pi += 1;
        } else if pi < pat.len() && pat[pi] == b'[' {
            if let Some((matched, next_pi)) = match_ascii_class(pat, pi, norm(name[ni]), icase) {
                if matched {
                    ni += 1;
                    pi = next_pi;
                    continue;
                }
            } else if norm(name[ni]) == b'[' {
                ni += 1;
                pi += 1;
                continue;
            }
            if let Some(sp) = star_pi {
                pi = sp + 1;
                star_ni += 1;
                ni = star_ni;
            } else {
                return false;
            }
        } else if pi < pat.len() && norm(pat[pi]) == norm(name[ni]) {
            ni += 1;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ni += 1;
            ni = star_ni;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

/// Matches a `[...]` ASCII character class starting at `pat[pi] == b'['`; returns `None` if unclosed.
fn match_ascii_class(pat: &[u8], pi: usize, ch: u8, icase: bool) -> Option<(bool, usize)> {
    let norm = |b: u8| if icase { b.to_ascii_lowercase() } else { b };
    let mut j = pi + 1;
    let mut neg = false;
    if j < pat.len() && (pat[j] == b'!' || pat[j] == b'^') {
        neg = true;
        j += 1;
    }
    let start = j;
    if j < pat.len() && pat[j] == b']' {
        j += 1;
    }
    while j < pat.len() && pat[j] != b']' {
        j += 1;
    }
    if j >= pat.len() {
        return None;
    }
    let mut hit = false;
    let mut k = start;
    while k < j {
        if k + 2 < j && pat[k + 1] == b'-' {
            let lo = norm(pat[k]);
            let hi = norm(pat[k + 2]);
            if lo <= ch && ch <= hi {
                hit = true;
            }
            k += 3;
        } else {
            if norm(pat[k]) == ch {
                hit = true;
            }
            k += 1;
        }
    }
    Some((hit ^ neg, j + 1))
}

/// Unicode fallback glob matcher with identical `*`, `?`, `[seq]` semantics.
fn fnmatch_slice(name: &[char], pat: &[char]) -> bool {
    let (mut ni, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut star_ni) = (None, 0usize);
    while ni < name.len() {
        if pi < pat.len() && pat[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ni = ni;
        } else if pi < pat.len() && pat[pi] == '?' {
            ni += 1;
            pi += 1;
        } else if pi < pat.len() && pat[pi] == '[' {
            let mut j = pi + 1;
            let mut neg = false;
            if j < pat.len() && (pat[j] == '!' || pat[j] == '^') {
                neg = true;
                j += 1;
            }
            let start = j;
            if j < pat.len() && pat[j] == ']' {
                j += 1;
            }
            while j < pat.len() && pat[j] != ']' {
                j += 1;
            }
            if j >= pat.len() {
                if name[ni] == '[' {
                    ni += 1;
                    pi += 1;
                    continue;
                }
            } else {
                let mut hit = false;
                let mut k = start;
                while k < j {
                    if k + 2 < j && pat[k + 1] == '-' {
                        if pat[k] <= name[ni] && name[ni] <= pat[k + 2] {
                            hit = true;
                        }
                        k += 3;
                    } else {
                        if pat[k] == name[ni] {
                            hit = true;
                        }
                        k += 1;
                    }
                }
                if hit ^ neg {
                    ni += 1;
                    pi = j + 1;
                    continue;
                }
            }
            if let Some(sp) = star_pi {
                pi = sp + 1;
                star_ni += 1;
                ni = star_ni;
            } else {
                return false;
            }
        } else if pi < pat.len() && pat[pi] == name[ni] {
            ni += 1;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ni += 1;
            ni = star_ni;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnmatch_covers_wildcards_char_classes_and_case_rules() {
        assert!(fnmatch("main.rs", "*.rs"));
        assert!(fnmatch("MAIN.RS", "*.rs"));
        assert!(!fnmatch("main.ts", "*.rs"));
        assert!(fnmatch("file_7a.txt", "file_[0-9]?.txt"));
        assert!(!fnmatch("file_xa.txt", "file_[0-9]?.txt"));
        assert!(fnmatch("9_notes.md", "[!a-z]*.md"));
        assert!(!fnmatch("a_notes.md", "[!a-z]*.md"));
        assert!(fnmatch("a[b", "a[b"));
        assert!(fnmatch("foo.bar.baz", "foo.*.baz"));
        assert!(fnmatch("anything", "*"));
        assert!(fnmatch("รายงาน_2026.pdf", "รายงาน_*.pdf"));
    }

    #[test]
    fn fnmatch_hot_path_benchmark() {
        let cases: &[(&str, &str)] = &[
            ("win32_native.rs", "*.rs"),
            ("README.md", "*.rs"),
            ("privacy_mask.rs", "*mask*"),
            ("file_4z.txt", "file_[0-9]?.txt"),
            ("9_report.md", "[!a-z]*.md"),
            ("Cargo.toml", "cargo.toml"),
            ("notes_2026_12.log", "notes_????_??.log"),
            ("unmatched_very_long_filename_test.json", "*.yaml"),
        ];
        let start = std::time::Instant::now();
        let mut matched = 0usize;
        for _ in 0..500 {
            for &(name, pat) in cases {
                if fnmatch(name, pat) {
                    matched += 1;
                }
            }
        }
        let elapsed = start.elapsed();
        eprintln!(
            "[bench] fnmatch 4000 calls: {:.2}ms (matched={})",
            elapsed.as_secs_f64() * 1000.0,
            matched
        );
        assert_eq!(matched, 3000);
    }
}


