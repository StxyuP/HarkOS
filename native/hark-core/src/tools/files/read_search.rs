use super::*;
use fancy_regex::Regex;
use serde_json::Map;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// read
// ---------------------------------------------------------------------------

pub(super) fn fs_read(path: &str, offset: i64, limit: i64) -> Value {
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
            if start <= idx && idx < start + lim {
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

pub(super) fn fs_list(path: &str, depth: i64, include_hidden: bool, offset: i64) -> Value {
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

/// Recursively lists entries under `cur` up to `max_depth`, reusing `DirEntry::file_type`.
pub(super) fn walk_list(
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
    let mut kids: Vec<(PathBuf, String, bool)> = match fs::read_dir(cur) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let ft = e.file_type().ok()?;
                if ft.is_symlink() {
                    return None;
                }
                let name = e.file_name().to_string_lossy().to_string();
                if !include_hidden && name.starts_with('.') {
                    return None;
                }
                let path = e.path();
                if is_secret_path(&path) {
                    return None;
                }
                let is_dir = ft.is_dir();
                if is_dir && SKIP_DIRS.contains(&name.as_str()) {
                    return None;
                }
                Some((path, name, is_dir))
            })
            .collect(),
        Err(_) => return,
    };
    // Directories first, then case-insensitive name (Python: (not is_dir, name.lower())).
    kids.sort_by(|a, b| (!a.2, a.1.to_lowercase()).cmp(&(!b.2, b.1.to_lowercase())));
    for (ch, _name, is_dir) in kids {
        if entries.len() >= want {
            return;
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

pub(super) fn stem_lower(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| name.to_lowercase())
}

/// Finds files by name/glob (BFS, cached `DirEntry::file_type`, 1.5s budget) with optional content fallback.
pub(super) fn fs_find(pattern: &str, root: &str, limit: i64, content: bool) -> Value {
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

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
    let deadline = Instant::now() + Duration::from_millis(1500);

    // BFS finds shallow user files before diving into huge nested repos (e.g. OneDrive/GitHub).
    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    queue.push_back(base.clone());
    while let Some(dir) = queue.pop_front() {
        if Instant::now() >= deadline {
            capped = true;
            break;
        }
        let rd = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let mut dirs: Vec<(PathBuf, String)> = Vec::new();
        let mut files: Vec<(PathBuf, String)> = Vec::new();
        for entry in rd.filter_map(|e| e.ok()) {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let p = entry.path();
            if is_secret_path(&p) {
                continue;
            }
            if ft.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    dirs.push((p, name));
                }
            } else {
                files.push((p, name));
            }
        }
        dirs.sort_by(|a, b| a.1.cmp(&b.1));
        for (d, _) in dirs {
            queue.push_back(d);
        }
        files.sort_by(|a, b| a.1.cmp(&b.1));
        for (fp, name) in files {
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
            // Skip extra stat() syscalls once a filename match already exists (content fallback won't run).
            if content && scored.is_empty() && candidates.len() < 400 {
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
        } else if sugg.is_empty() {
            out.insert(
                "hint".into(),
                json!("No matching files found. Do not loop with repeated find/list/grep calls; tell the user honestly that the file was not found."),
            );
        }
    }
    Value::Object(out)
}

/// Python `_content_hits`: first matching line per candidate file, budgeted at 8 MB read.
pub(super) fn content_hits(base: &Path, needle: &str, candidates: &[PathBuf], limit: usize) -> Vec<Value> {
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
pub(super) fn regex_escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if !(c.is_alphanumeric() || c == '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub(super) fn fs_grep(pattern: &str, root: &str, glob: &str, ignore_case: bool, limit: i64) -> Value {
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

