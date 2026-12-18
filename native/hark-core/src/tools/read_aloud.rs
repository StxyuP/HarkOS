//! `read_aloud` — Read aloud: start (file/URL/clipboard), stop, next, previous, status, list
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct ReadAloud;

/// Per-story/chapter text cap (Python `_READER_MAX_BYTES`).
const READER_MAX_BYTES: usize = 1_500_000;
/// Default passage size in characters (Python `_READER_DEFAULT_CHARS`).
const READER_DEFAULT_CHARS: usize = 1200;

/// One open book: what is being read and where the queue position is.
#[derive(Debug, Clone)]
struct Book {
    source: String,
    title: String,
    chunks: Vec<String>,
    index: usize,
    chars: usize,
}

/// One saved reading bookmark (Python's `books[source]` entry).
#[derive(Debug, Clone)]
struct Bookmark {
    title: String,
    index: usize,
    total: usize,
    chars: usize,
    updated: u64,
}

/// The whole persisted state machine, stored in `read_aloud_state.json`.
#[derive(Debug, Default, Clone)]
struct State {
    book: Option<Book>,
    last: String,
    /// Ordered like Python's insertion-ordered dict of bookmarks.
    books: Vec<(String, Bookmark)>,
    /// True after a passage is delivered, cleared by `stop`.
    speaking: bool,
    /// PID of the background SAPI player when `speak == "local"`.
    pid: Option<u32>,
}

impl State {
    fn bookmark(&self, source: &str) -> Option<&Bookmark> {
        self.books
            .iter()
            .find(|(src, _)| src == source)
            .map(|(_, bm)| bm)
    }
}

/// Serialize the process-wide state machine (mirrors Python's `_READER_LOCK`).
static STATE_LOCK: Mutex<()> = Mutex::new(());

// ---------------------------------------------------------------------------
// state persistence
// ---------------------------------------------------------------------------

/// `HARK_HOME/read_aloud_state.json` when HARK_HOME is set, else
/// `<temp_dir>/hark/read_aloud_state.json`.
fn default_state_path() -> PathBuf {
    match std::env::var_os("HARK_HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join("read_aloud_state.json"),
        _ => std::env::temp_dir()
            .join("hark")
            .join("read_aloud_state.json"),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn state_to_value(state: &State) -> Value {
    let current = match &state.book {
        Some(book) => json!({
            "source": book.source,
            "title": book.title,
            "chunks": book.chunks,
            "index": book.index,
            "chars": book.chars,
        }),
        None => Value::Null,
    };
    let mut books = Map::new();
    for (source, bm) in &state.books {
        books.insert(
            source.clone(),
            json!({
                "title": bm.title,
                "index": bm.index,
                "total": bm.total,
                "chars": bm.chars,
                "updated": bm.updated,
            }),
        );
    }
    json!({
        "current": current,
        "last": state.last,
        "books": Value::Object(books),
        "speaking": state.speaking,
        "pid": state.pid,
    })
}

fn load_state(path: &Path) -> State {
    let mut state = State::default();
    let Ok(text) = fs::read_to_string(path) else {
        return state;
    };
    let Ok(doc) = serde_json::from_str::<Value>(&text) else {
        return state;
    };
    state.last = doc
        .get("last")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    state.speaking = doc
        .get("speaking")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    state.pid = doc
        .get("pid")
        .and_then(|v| v.as_u64())
        .map(|p| p as u32);
    if let Some(cur) = doc.get("current").and_then(|v| v.as_object()) {
        let source = cur.get("source").and_then(|v| v.as_str());
        let title = cur.get("title").and_then(|v| v.as_str());
        let chunks_arr = cur.get("chunks").and_then(|v| v.as_array());
        if let (Some(source), Some(title), Some(chunks_arr)) = (source, title, chunks_arr) {
            let chunks: Vec<String> = chunks_arr
                .iter()
                .filter_map(|c| c.as_str().map(|s| s.to_string()))
                .collect();
            if !chunks.is_empty() {
                let index = cur
                    .get("index")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                let chars = cur
                    .get("chars")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(READER_DEFAULT_CHARS as u64) as usize;
                state.book = Some(Book {
                    source: source.to_string(),
                    title: title.to_string(),
                    index: index.min(chunks.len() - 1),
                    chunks,
                    chars,
                });
            }
        }
    }
    if let Some(books) = doc.get("books").and_then(|v| v.as_object()) {
        for (source, info) in books {
            state.books.push((
                source.clone(),
                Bookmark {
                    title: info
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    index: info.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                    total: info.get("total").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                    chars: info
                        .get("chars")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(READER_DEFAULT_CHARS as u64) as usize,
                    updated: info
                        .get("updated")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                },
            ));
        }
    }
    state
}

fn save_state(path: &Path, state: &State) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&state_to_value(state)) {
        let _ = fs::write(path, text);
    }
}

fn save_bookmark(
    state: &mut State,
    source: &str,
    title: &str,
    index: usize,
    total: usize,
    chars: usize,
) {
    state.last = source.to_string();
    let bm = Bookmark {
        title: title.to_string(),
        index,
        total,
        chars,
        updated: now_secs(),
    };
    if let Some((_, existing)) = state.books.iter_mut().find(|(src, _)| src == source) {
        *existing = bm;
    } else {
        state.books.push((source.to_string(), bm));
    }
}

/// Python's `_bookmark_match`: canonical source for a bookmark whose title or
/// source the user just said.
fn bookmark_match(state: &State, name: &str) -> String {
    let want = name.trim().to_lowercase();
    if want.is_empty() {
        return String::new();
    }
    for (src, info) in &state.books {
        let title = info.title.trim().to_lowercase();
        if want == src.trim().to_lowercase() || want == title {
            return src.clone();
        }
    }
    String::new()
}

// ---------------------------------------------------------------------------
// argument helpers (Python `str(args.get(key) or "")` / `int(chars or default)`)
// ---------------------------------------------------------------------------

fn text_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".to_string()
            } else {
                String::new()
            }
        }
        Some(Value::Number(n)) => n.to_string(),
        Some(other) => other.to_string(),
    }
}

fn parse_chars(args: &Value, default_chunk: usize) -> Result<usize, ()> {
    let value = match args.get("chars") {
        None | Some(Value::Null) => return Ok(default_chunk),
        Some(v) => v,
    };
    let n: i64 = match value {
        Value::Bool(b) => {
            if *b {
                1
            } else {
                return Ok(default_chunk);
            }
        }
        Value::Number(num) => {
            if let Some(i) = num.as_i64() {
                i
            } else if let Some(f) = num.as_f64() {
                f.trunc() as i64
            } else {
                return Err(());
            }
        }
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Ok(default_chunk);
            }
            t.parse::<i64>().map_err(|_| ())?
        }
        _ => return Err(()),
    };
    if n == 0 {
        return Ok(default_chunk);
    }
    if n < 0 {
        return Ok(0);
    }
    Ok(n as usize)
}

// ---------------------------------------------------------------------------
// text chunking (Python `_split_chunks`, char-indexed for Thai/CJK safety)
// ---------------------------------------------------------------------------

fn last_char_index(haystack: &[char], needle: char) -> Option<usize> {
    haystack.iter().rposition(|c| *c == needle)
}

fn last_seq_index(haystack: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let mut found = None;
    for start in 0..=(haystack.len() - needle.len()) {
        if haystack[start..start + needle.len()] == *needle {
            found = Some(start);
        }
    }
    found
}

fn split_chunks(text: &str, chunk_chars: usize) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() || chunk_chars == 0 {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut chunks: Vec<String> = Vec::new();
    let mut pos = 0usize;
    while pos < n {
        let mut end = (pos + chunk_chars).min(n);
        if end < n {
            // Prefer paragraph break, then sentence/space break.
            let window = &chars[pos..end];
            let mut cut: i64 = match last_char_index(window, '\n') {
                Some(i) => i as i64,
                None => -1,
            };
            if cut < (chunk_chars / 3) as i64 {
                for sep in [". ", "! ", "? ", "ฯ ", " "] {
                    let sep_chars: Vec<char> = sep.chars().collect();
                    if let Some(idx) = last_seq_index(window, &sep_chars) {
                        if idx >= chunk_chars / 2 {
                            cut = (idx + sep_chars.len()) as i64;
                            break;
                        }
                    }
                }
            }
            if cut > 0 {
                end = pos + cut as usize;
            }
        }
        let piece: String = chars[pos..end].iter().collect();
        let piece = piece.trim();
        if !piece.is_empty() {
            chunks.push(piece.to_string());
        }
        pos = if end > pos { end } else { pos + chunk_chars };
    }
    chunks
}

// ---------------------------------------------------------------------------
// source loading (file / HTML / URL / clipboard)
// ---------------------------------------------------------------------------

fn html_unescape(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collapse_spaces_tabs(line: &str) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in line.chars() {
        if ch == ' ' || ch == '\t' {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

/// Strip scripts/styles/tags into clean speech-ready paragraphs, capturing the
/// document title (mirrors Python's `_TextExtractor` / `_strip_html`).
fn strip_html(raw: &str) -> (String, String) {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut skip = 0usize;
    let mut in_title = false;
    let mut title = String::new();
    let mut parts = String::new();
    let mut data_buf = String::new();
    let block_tags = ["p", "div", "br", "li", "h1", "h2", "h3", "h4", "blockquote"];
    let skip_tags = ["script", "style", "noscript", "svg", "nav", "footer"];

    let flush = |buf: &mut String,
                 in_title: bool,
                 title: &mut String,
                 skip: usize,
                 parts: &mut String| {
        if buf.is_empty() {
            return;
        }
        if in_title && title.is_empty() {
            let t = collapse_ws(buf);
            if !t.is_empty() {
                *title = t.chars().take(120).collect();
            }
        }
        if skip == 0 {
            parts.push_str(buf);
        }
        buf.clear();
    };

    while i < chars.len() {
        if chars[i] == '<' {
            flush(&mut data_buf, in_title, &mut title, skip, &mut parts);
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '>' {
                j += 1;
            }
            let tag: String = chars[i + 1..j.min(chars.len())].iter().collect();
            let tag_trim = tag.trim();
            let closing = tag_trim.starts_with('/');
            let name_raw = tag_trim
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
            let name = name_raw.trim_end_matches('/').to_lowercase();
            if skip_tags.contains(&name.as_str()) {
                if closing {
                    if skip > 0 {
                        skip -= 1;
                    }
                } else if !tag_trim.ends_with('/') {
                    skip += 1;
                }
            } else if name == "title" {
                in_title = !closing;
            } else if block_tags.contains(&name.as_str()) {
                parts.push('\n');
            }
            i = j + 1;
        } else {
            data_buf.push(chars[i]);
            i += 1;
        }
    }
    flush(&mut data_buf, in_title, &mut title, skip, &mut parts);

    let unescaped = html_unescape(&parts);
    let mut lines: Vec<String> = Vec::new();
    for line in unescaped.lines() {
        let cleaned = collapse_spaces_tabs(line);
        if !cleaned.is_empty() {
            lines.push(cleaned);
        }
    }
    (title, lines.join("\n"))
}

/// Fetch a public http(s) URL through PowerShell (no HTTP crate in this core).
fn fetch_url_text(url: &str) -> Result<(String, String), String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Only http:// and https:// web URLs are allowed (invalid url).".to_string());
    }
    let script = "$ProgressPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; $r = Invoke-WebRequest -UseBasicParsing -Uri $env:HARK_READ_ALOUD_URL -TimeoutSec 15; Write-Output ('X-CONTENT-TYPE: ' + [string]$r.Headers['Content-Type']); Write-Output ([string]$r.Content)";
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .env("HARK_READ_ALOUD_URL", url)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not fetch URL: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Could not fetch URL: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let (ctype, body) = match stdout.split_once('\n') {
        Some((head, rest)) => (
            head.trim()
                .trim_start_matches("X-CONTENT-TYPE:")
                .trim()
                .to_lowercase(),
            rest.to_string(),
        ),
        None => (String::new(), stdout),
    };
    let head: String = body.chars().take(400).collect::<String>().to_lowercase();
    let head2: String = body.chars().take(1000).collect::<String>().to_lowercase();
    if ctype.contains("html") || head.contains("<html") || head2.contains("<body") {
        let (title, text) = strip_html(&body);
        if !title.is_empty() {
            return Ok((title, text));
        }
        let fallback = url.rsplit('/').next().unwrap_or(url).to_string();
        return Ok((
            if fallback.is_empty() {
                url.to_string()
            } else {
                fallback
            },
            text,
        ));
    }
    let name = url
        .split('?')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or(url)
        .to_string();
    Ok((
        if name.is_empty() {
            url.to_string()
        } else {
            name
        },
        body,
    ))
}

/// Read the Windows clipboard as text via PowerShell.
fn read_clipboard_text() -> Result<String, String> {
    let out = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Clipboard -Raw",
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not read the clipboard: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Could not read the clipboard: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        return Err("Clipboard is empty.".to_string());
    }
    Ok(text)
}

/// Load `(title, text)` from a local file or http(s) URL.
fn load_source(source: &str) -> Result<(String, String), String> {
    let source = source.trim();
    if source.starts_with("http://") || source.starts_with("https://") {
        return fetch_url_text(source);
    }
    let raw_path = PathBuf::from(source);
    let target = if raw_path.is_absolute() {
        raw_path
    } else {
        std::env::current_dir()
            .map_err(|e| format!("No file at {source}. ({e})"))?
            .join(raw_path)
    };
    if !target.is_file() {
        return Err(format!("No file at {source}."));
    }
    let bytes = fs::read(&target).map_err(|e| format!("Could not read {source}: {e}"))?;
    let bytes = &bytes[..bytes.len().min(READER_MAX_BYTES)];
    if bytes.iter().take(4096).any(|b| *b == 0) {
        return Err("That is a binary file, not readable text.".to_string());
    }
    let text = String::from_utf8_lossy(bytes).to_string();
    let name = target
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| source.to_string());
    let lower = name.to_lowercase();
    if lower.ends_with(".html") || lower.ends_with(".htm") {
        let (title, clean) = strip_html(&text);
        return Ok((if title.is_empty() { name } else { title }, clean));
    }
    Ok((name, text))
}

// ---------------------------------------------------------------------------
// speaking (Windows SAPI through PowerShell) — never called by unit tests
// ---------------------------------------------------------------------------

/// Speak one passage with Windows SAPI in a background PowerShell process.
/// Text goes through a temp file + env var, never string interpolation, so
/// arbitrary passage text cannot inject PowerShell code.
fn speak_local(text: &str, state_path: &Path) -> Result<(String, Option<u32>), String> {
    let speech_file = state_path.with_file_name(format!(
        "read_aloud_speech_{}.txt",
        std::process::id()
    ));
    fs::write(&speech_file, text)
        .map_err(|e| format!("Could not write speech text: {e}"))?;
    let script = "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $t = [IO.File]::ReadAllText($env:HARK_READ_ALOUD_TEXT, [Text.Encoding]::UTF8); $s.Speak($t)";
    let child = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .env("HARK_READ_ALOUD_TEXT", &speech_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("No local TTS engine available on this machine. ({e})"))?;
    Ok(("sapi".to_string(), Some(child.id())))
}

/// Stop the background SAPI player, if one is recorded in state.
fn stop_speaking_pid(pid: Option<u32>) {
    if let Some(pid) = pid {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

// ---------------------------------------------------------------------------
// state machine helpers (state path is a parameter so tests use unique dirs)
// ---------------------------------------------------------------------------

/// Build the response for the currently open book and mark the reader active.
/// `mode` is only passed from the source/start branch, mirroring Python.
fn reading_response(
    path: &Path,
    state: &mut State,
    speak: &str,
    mode: Option<&str>,
) -> Result<Value, String> {
    let Some(book) = state.book.as_ref() else {
        return Err("read_aloud: no open book".to_string());
    };
    let title = book.title.clone();
    let idx = book.index;
    let total = book.chunks.len();
    let text = book.chunks[idx].clone();
    let has_more = idx + 1 < total;

    if speak == "local" {
        let (engine, pid) = match speak_local(&text, path) {
            Ok(v) => v,
            Err(msg) => {
                save_state(path, state);
                return Ok(json!({ "error": msg }));
            }
        };
        state.speaking = true;
        state.pid = pid;
        save_state(path, state);
        let note = if mode.is_some() {
            "Local TTS is reading this passage aloud on the computer. Confirm in a few words; do not read the passage yourself."
        } else {
            "Local TTS is reading this passage aloud on the computer. Confirm briefly; do not read it yourself."
        };
        let mut obj = json!({
            "status": "speaking_local",
            "engine": engine,
            "title": title,
            "chunk": idx + 1,
            "total_chunks": total,
            "has_more": has_more,
            "note": note,
        });
        if let Some(m) = mode {
            obj["mode"] = json!(m);
        }
        return Ok(obj);
    }

    state.speaking = true;
    state.pid = None;
    save_state(path, state);
    let note = if mode.is_some() {
        "Read this passage aloud naturally. Pause at the end and wait for the user to say continue, stop, or skip."
    } else {
        "Read this passage aloud naturally. Pause at the end and wait for the user."
    };
    let mut obj = json!({
        "status": "reading",
        "title": title,
        "chunk": idx + 1,
        "total_chunks": total,
        "has_more": has_more,
        "text": text,
        "note": note,
    });
    if let Some(m) = mode {
        obj["mode"] = json!(m);
    }
    Ok(obj)
}

/// `start` / `resume` / `next` with an explicit source: load it, split it into
/// passages, record it as the open book and bookmark it.
fn start_at(
    path: &Path,
    source_in: &str,
    action_in: &str,
    mode: &str,
    speak: &str,
    chunk_chars: usize,
) -> Result<Value, String> {
    let mut state = load_state(path);
    let mut source = source_in.trim().to_string();
    let mut action = action_in.to_string();

    let (title, full_text) = if source.eq_ignore_ascii_case("clipboard") {
        match read_clipboard_text() {
            Ok(text) => ("Clipboard".to_string(), text),
            Err(err) => return Ok(json!({ "error": err })),
        }
    } else {
        match load_source(&source) {
            Ok(v) => v,
            Err(exc) => {
                let saved = bookmark_match(&state, &source);
                if saved.is_empty() || saved == source {
                    return Ok(json!({
                        "error": exc,
                        "note": "No saved reading matches that name either. Call read_aloud with action='list' to see what is open.",
                    }));
                }
                source = saved;
                action = "resume".to_string();
                match load_source(&source) {
                    Ok(v) => v,
                    Err(again) => return Ok(json!({ "error": again })),
                }
            }
        }
    };

    // mode == "summary" needs the LLM summariser; the native core has none, so
    // the verbatim text is used (same as Python when summarise returns None).
    let _ = mode;

    let chunks = split_chunks(&full_text, chunk_chars);
    if chunks.is_empty() {
        return Ok(json!({ "error": "That source has no readable text." }));
    }
    let mut start_idx = 0usize;
    if action == "resume" && !source.eq_ignore_ascii_case("clipboard") {
        if let Some(saved) = state.bookmark(&source) {
            start_idx = saved.index.min(chunks.len() - 1);
        }
    }
    let total = chunks.len();
    state.book = Some(Book {
        source: source.clone(),
        title: title.clone(),
        chunks,
        index: start_idx,
        chars: chunk_chars,
    });
    if !source.eq_ignore_ascii_case("clipboard") {
        save_bookmark(&mut state, &source, &title, start_idx, total, chunk_chars);
    }
    reading_response(path, &mut state, speak, Some(mode))
}

fn stop_at(path: &Path) -> Result<Value, String> {
    let mut state = load_state(path);
    let was_speaking = state.speaking;
    stop_speaking_pid(state.pid);
    state.speaking = false;
    state.pid = None;
    save_state(path, &state);
    Ok(json!({
        "status": if was_speaking { "stopped" } else { "idle" }
    }))
}

fn list_at(path: &Path) -> Result<Value, String> {
    let state = load_state(path);
    let bookmarks: Vec<Value> = state
        .books
        .iter()
        .take(15)
        .map(|(source, info)| {
            let title = if info.title.is_empty() {
                source.clone()
            } else {
                info.title.clone()
            };
            json!({
                "source": source,
                "title": title,
                "chunk": info.index + 1,
                "total": info.total,
            })
        })
        .collect();
    Ok(json!({
        "status": "library",
        "last": state.last,
        "bookmarks": bookmarks,
        "files": Vec::<String>::new(),
    }))
}

/// Dispatch one `read_aloud` call against the state file at `path`.
fn handle_at(path: &Path, args: &Value) -> Result<Value, String> {
    let source = text_arg(args, "source").trim().to_string();
    let raw_action = text_arg(args, "action").trim().to_lowercase();
    let action = if raw_action.is_empty() {
        if source.is_empty() {
            "next".to_string()
        } else {
            "start".to_string()
        }
    } else {
        raw_action
    };
    let raw_mode = text_arg(args, "mode").trim().to_lowercase();
    let mode = if raw_mode.is_empty() {
        "verbatim".to_string()
    } else {
        raw_mode
    };
    let raw_speak = text_arg(args, "speak").trim().to_lowercase();
    let speak = if raw_speak.is_empty() {
        "voice".to_string()
    } else {
        raw_speak
    };

    if mode != "verbatim" && mode != "summary" {
        return Ok(json!({
            "error": "mode must be verbatim or summary.",
            "code": "invalid_arg",
        }));
    }
    if speak != "voice" && speak != "local" {
        return Ok(json!({
            "error": "speak must be voice or local.",
            "code": "invalid_arg",
        }));
    }
    if action == "stop" {
        return stop_at(path);
    }
    if action == "list" {
        return list_at(path);
    }

    let max_chunk = if speak == "local" { 6000 } else { 3000 };
    let default_chunk = if speak == "local" {
        3500
    } else {
        READER_DEFAULT_CHARS
    };
    let chunk_chars = match parse_chars(args, default_chunk) {
        Ok(c) => c.clamp(300, max_chunk),
        Err(()) => {
            return Ok(json!({
                "error": "chars must be a whole number of characters per passage, for example 3500.",
                "code": "invalid_arg",
            }))
        }
    };

    if !source.is_empty() && (action == "start" || action == "next" || action == "resume") {
        return start_at(path, &source, &action, &mode, &speak, chunk_chars);
    }

    let mut state = load_state(path);

    // No open book: try restoring the last bookmarked source, like Python.
    if state.book.is_none() && !state.last.is_empty() {
        let last_src = state.last.clone();
        let saved = state.bookmark(&last_src).cloned();
        let saved_chars = saved
            .as_ref()
            .map(|bm| if bm.chars > 0 { bm.chars } else { READER_DEFAULT_CHARS })
            .unwrap_or(READER_DEFAULT_CHARS)
            .clamp(300, max_chunk);
        if let Ok((title, full_text)) = load_source(&last_src) {
            let chunks = split_chunks(&full_text, saved_chars);
            if !chunks.is_empty() {
                let saved_idx = saved
                    .as_ref()
                    .map(|bm| bm.index)
                    .unwrap_or(0)
                    .min(chunks.len() - 1);
                state.book = Some(Book {
                    source: last_src,
                    title,
                    chunks,
                    index: saved_idx,
                    chars: saved_chars,
                });
            }
        }
    }

    if state.book.is_none() {
        return Ok(json!({
            "error": "Nothing is open to read yet. Pass a file path, web URL, 'clipboard', or action='list'."
        }));
    }

    match action.as_str() {
        "status" => {
            let book = state.book.as_ref().expect("book checked above");
            let idx = book.index;
            let total = book.chunks.len();
            Ok(json!({
                "status": "bookmarked",
                "title": book.title,
                "source": book.source,
                "chunk": idx + 1,
                "total_chunks": total,
                "has_more": idx + 1 < total,
            }))
        }
        "next" => {
            let (finished, title, total) = {
                let book = state.book.as_ref().expect("book checked above");
                (
                    book.index + 1 >= book.chunks.len(),
                    book.title.clone(),
                    book.chunks.len(),
                )
            };
            if finished {
                return Ok(json!({
                    "status": "finished",
                    "title": title,
                    "chunk": total,
                    "total_chunks": total,
                    "has_more": false,
                    "note": "Reached the end of this source.",
                }));
            }
            let (new_idx, source, title, total, chars) = {
                let book = state.book.as_mut().expect("book checked above");
                book.index += 1;
                (
                    book.index,
                    book.source.clone(),
                    book.title.clone(),
                    book.chunks.len(),
                    book.chars,
                )
            };
            if !source.eq_ignore_ascii_case("clipboard") {
                save_bookmark(&mut state, &source, &title, new_idx, total, chars);
            }
            reading_response(path, &mut state, &speak, None)
        }
        "previous" => {
            let (new_idx, source, title, total, chars) = {
                let book = state.book.as_mut().expect("book checked above");
                book.index = book.index.saturating_sub(1);
                (
                    book.index,
                    book.source.clone(),
                    book.title.clone(),
                    book.chunks.len(),
                    book.chars,
                )
            };
            if !source.eq_ignore_ascii_case("clipboard") {
                save_bookmark(&mut state, &source, &title, new_idx, total, chars);
            }
            reading_response(path, &mut state, &speak, None)
        }
        "start" => {
            let (source, title, total, chars) = {
                let book = state.book.as_mut().expect("book checked above");
                book.index = 0;
                (
                    book.source.clone(),
                    book.title.clone(),
                    book.chunks.len(),
                    book.chars,
                )
            };
            if !source.eq_ignore_ascii_case("clipboard") {
                save_bookmark(&mut state, &source, &title, 0, total, chars);
            }
            reading_response(path, &mut state, &speak, None)
        }
        "resume" => {
            let (source, title, idx, total, chars) = {
                let book = state.book.as_ref().expect("book checked above");
                (
                    book.source.clone(),
                    book.title.clone(),
                    book.index,
                    book.chunks.len(),
                    book.chars,
                )
            };
            if !source.eq_ignore_ascii_case("clipboard") {
                save_bookmark(&mut state, &source, &title, idx, total, chars);
            }
            reading_response(path, &mut state, &speak, None)
        }
        _ => Ok(json!({
            "error": "action must be start, resume, next, previous, status, or list."
        })),
    }
}

impl Tool for ReadAloud {
    fn name(&self) -> &'static str {
        "read_aloud"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "read_aloud", "description": "Speak text aloud: start (file name/path, webpage/URL, or clipboard ONLY when user asks to speak aloud: อ่าน…ให้ฟัง / อ่านออกเสียง; supports mode='verbatim'|'summary'), stop (ALWAYS call for หยุดอ่าน / ไม่ต้องอ่านต่อ), next, previous, status, list. Never use for อ่าน…ให้ดู (files/browser read) or อ่านคลิปบอร์ดให้ที (screen clipboard).", "parameters": {"type": "OBJECT", "properties": {"source": {"type": "STRING", "description": "File name/path, URL, 'page', or 'clipboard'."}, "action": {"type": "STRING", "enum": ["start", "resume", "next", "previous", "status", "list", "stop"]}, "mode": {"type": "STRING", "enum": ["verbatim", "summary"]}, "speak": {"type": "STRING", "enum": ["voice", "local"]}, "chars": {"type": "INTEGER"}}}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Speak text ALOUD ONLY — อ่านไฟล์/หน้าเว็บ…ให้ฟัง, อ่านออกเสียง, read it to me (pass filename directly; never files(find/read) or browser(read) first). ALWAYS call stop for หยุดอ่าน / ไม่ต้องอ่านต่อ. Do NOT use for อ่าน…ให้ดู (files/browser read), อ่านคลิปบอร์ดให้ที (screen clipboard), or หยุดฟังชั่วคราว/วางสาย (no tool)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let _guard = STATE_LOCK
            .lock()
            .map_err(|_| "read_aloud: state lock poisoned".to_string())?;
        handle_at(&default_state_path(), args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Unique scratch dir per test under `target/tmp` (this host's system temp
    /// dir is not writable from the test binary).
    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("read-aloud-{}-{}-{}", tag, std::process::id(), n));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn write_story(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, text).expect("write story");
        path
    }

    #[test]
    fn start_status_next_previous_stop_list_roundtrip() {
        let dir = scratch("roundtrip");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(
            &dir,
            "story.txt",
            &(1..=120)
                .map(|i| format!("Sentence number {i}. "))
                .collect::<String>(),
        );
        let source = story.to_string_lossy().to_string();

        let started = handle_at(
            &state_path,
            &json!({"source": source, "action": "start", "chars": 300}),
        )
        .unwrap();
        assert_eq!(started["status"], "reading");
        assert_eq!(started["title"], "story.txt");
        assert_eq!(started["mode"], "verbatim");
        assert_eq!(started["chunk"], 1);
        let total = started["total_chunks"].as_u64().unwrap();
        assert!(total >= 3, "expected multiple chunks, got {total}");
        assert_eq!(started["has_more"], true);
        assert!(!started["text"].as_str().unwrap().is_empty());
        assert!(state_path.is_file());

        let status = handle_at(&state_path, &json!({"action": "status"})).unwrap();
        assert_eq!(status["status"], "bookmarked");
        assert_eq!(status["title"], "story.txt");
        assert_eq!(status["source"], source);
        assert_eq!(status["chunk"], 1);
        assert_eq!(status["total_chunks"], total);
        assert_eq!(status["has_more"], true);

        let next = handle_at(&state_path, &json!({"action": "next"})).unwrap();
        assert_eq!(next["status"], "reading");
        assert_eq!(next["chunk"], 2);
        assert_eq!(next["total_chunks"], total);
        assert_ne!(next["text"], started["text"]);

        let prev = handle_at(&state_path, &json!({"action": "previous"})).unwrap();
        assert_eq!(prev["status"], "reading");
        assert_eq!(prev["chunk"], 1);
        assert_eq!(prev["text"], started["text"]);

        let stopped = handle_at(&state_path, &json!({"action": "stop"})).unwrap();
        assert_eq!(stopped["status"], "stopped");
        let idle = handle_at(&state_path, &json!({"action": "stop"})).unwrap();
        assert_eq!(idle["status"], "idle");

        let listed = handle_at(&state_path, &json!({"action": "list"})).unwrap();
        assert_eq!(listed["status"], "library");
        assert_eq!(listed["last"], source);
        let bookmarks = listed["bookmarks"].as_array().unwrap();
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(bookmarks[0]["source"], source);
        assert_eq!(bookmarks[0]["title"], "story.txt");
        assert_eq!(bookmarks[0]["chunk"], 1);
        assert_eq!(bookmarks[0]["total"], total);
        assert_eq!(listed["files"], json!([]));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_at_the_end_is_finished_and_previous_stops_at_first_chunk() {
        let dir = scratch("finished");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(&dir, "short.txt", "Hello there, this is a short story.");
        let source = story.to_string_lossy().to_string();

        let started = handle_at(&state_path, &json!({"source": source, "chars": 300})).unwrap();
        assert_eq!(started["status"], "reading");
        assert_eq!(started["chunk"], 1);
        assert_eq!(started["total_chunks"], 1);
        assert_eq!(started["has_more"], false);

        // previous on chunk 1 stays on chunk 1.
        let prev = handle_at(&state_path, &json!({"action": "previous"})).unwrap();
        assert_eq!(prev["chunk"], 1);

        let finished = handle_at(&state_path, &json!({"action": "next"})).unwrap();
        assert_eq!(finished["status"], "finished");
        assert_eq!(finished["title"], "short.txt");
        assert_eq!(finished["chunk"], 1);
        assert_eq!(finished["total_chunks"], 1);
        assert_eq!(finished["has_more"], false);
        assert_eq!(finished["note"], "Reached the end of this source.");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_actions_and_source_start_resets_to_first_chunk() {
        let dir = scratch("defaults");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(&dir, "book.txt", &"sentence. ".repeat(120));
        let source = story.to_string_lossy().to_string();

        // No action + source => start.
        let started = handle_at(&state_path, &json!({"source": source, "chars": 300})).unwrap();
        assert_eq!(started["status"], "reading");
        assert_eq!(started["chunk"], 1);
        assert!(started["total_chunks"].as_u64().unwrap() >= 2);

        // No action + no source => next.
        let next = handle_at(&state_path, &json!({})).unwrap();
        assert_eq!(next["status"], "reading");
        assert_eq!(next["chunk"], 2);

        // Explicit start without source rewinds to the first chunk.
        let restart = handle_at(&state_path, &json!({"action": "start"})).unwrap();
        assert_eq!(restart["status"], "reading");
        assert_eq!(restart["chunk"], 1);
        assert_eq!(restart["text"], started["text"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_file_persists_current_book_position_and_speaking_flag() {
        let dir = scratch("persist");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(&dir, "persist.txt", &"alpha beta gamma. ".repeat(80));
        let source = story.to_string_lossy().to_string();

        let _ = handle_at(
            &state_path,
            &json!({"source": source, "action": "start", "chars": 300}),
        )
        .unwrap();
        let _ = handle_at(&state_path, &json!({"action": "next"})).unwrap();

        let on_disk: Value =
            serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(on_disk["current"]["source"], source);
        assert_eq!(on_disk["current"]["index"], 1);
        assert_eq!(on_disk["current"]["chars"], 300);
        assert_eq!(on_disk["books"][&source]["index"], 1);
        assert_eq!(on_disk["last"], source);
        assert_eq!(on_disk["speaking"], true);

        let _ = handle_at(&state_path, &json!({"action": "stop"})).unwrap();
        let after_stop: Value =
            serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(after_stop["speaking"], false);
        assert_eq!(after_stop["current"]["index"], 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bookmark_title_match_resumes_at_the_saved_chunk() {
        let dir = scratch("resume");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(&dir, "resume-novel.txt", &"word ".repeat(240));
        let source = story.to_string_lossy().to_string();

        let _ = handle_at(
            &state_path,
            &json!({"source": source, "action": "start", "chars": 300}),
        )
        .unwrap();
        let next = handle_at(&state_path, &json!({"action": "next"})).unwrap();
        assert_eq!(next["chunk"], 2);

        // A relative name that does not resolve as a file falls back to the
        // saved bookmark whose title matches, resuming at chunk 2.
        let resumed = handle_at(
            &state_path,
            &json!({"source": "resume-novel.txt", "action": "start", "chars": 300}),
        )
        .unwrap();
        assert_eq!(resumed["status"], "reading");
        assert_eq!(resumed["title"], "resume-novel.txt");
        assert_eq!(resumed["chunk"], 2);

        let status = handle_at(&state_path, &json!({"action": "status"})).unwrap();
        assert_eq!(status["source"], source);
        assert_eq!(status["chunk"], 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_arguments_and_empty_state_errors_mirror_python() {
        let dir = scratch("invalid");
        let state_path = dir.join("read_aloud_state.json");

        let bad_mode =
            handle_at(&state_path, &json!({"action": "start", "source": "x", "mode": "loud"}))
                .unwrap();
        assert_eq!(bad_mode["code"], "invalid_arg");
        assert_eq!(bad_mode["error"], "mode must be verbatim or summary.");

        let bad_speak =
            handle_at(&state_path, &json!({"action": "start", "source": "x", "speak": "loud"}))
                .unwrap();
        assert_eq!(bad_speak["code"], "invalid_arg");
        assert_eq!(bad_speak["error"], "speak must be voice or local.");

        let bad_chars =
            handle_at(&state_path, &json!({"action": "start", "source": "x", "chars": "many"}))
                .unwrap();
        assert_eq!(bad_chars["code"], "invalid_arg");
        assert_eq!(
            bad_chars["error"],
            "chars must be a whole number of characters per passage, for example 3500."
        );

        let no_book = handle_at(&state_path, &json!({"action": "status"})).unwrap();
        assert_eq!(
            no_book["error"],
            "Nothing is open to read yet. Pass a file path, web URL, 'clipboard', or action='list'."
        );

        let story = write_story(&dir, "known.txt", &"word ".repeat(240));
        let source = story.to_string_lossy().to_string();
        let _ = handle_at(
            &state_path,
            &json!({"source": source, "action": "start", "chars": 300}),
        )
        .unwrap();
        let bogus = handle_at(&state_path, &json!({"action": "bogus"})).unwrap();
        assert_eq!(
            bogus["error"],
            "action must be start, resume, next, previous, status, or list."
        );

        let missing = handle_at(
            &state_path,
            &json!({"action": "start", "source": dir.join("nope.txt").to_string_lossy()}),
        )
        .unwrap();
        assert!(missing["error"].as_str().unwrap().starts_with("No file at "));
        assert!(missing["note"]
            .as_str()
            .unwrap()
            .contains("No saved reading matches that name either."));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn html_source_strips_markup_and_uses_document_title() {
        let dir = scratch("html");
        let state_path = dir.join("read_aloud_state.json");
        let html = "<html><head><title>My Page</title>\
                    <style>STYLE_SHOULD_SKIP{color:red}</style></head>\
                    <body><p>Hello <b>world</b></p>\
                    <script>SCRIPT_SHOULD_SKIP()</script></body></html>";
        let page = write_story(&dir, "page.html", html);
        let source = page.to_string_lossy().to_string();

        let started =
            handle_at(&state_path, &json!({"source": source, "action": "start"})).unwrap();
        assert_eq!(started["status"], "reading");
        assert_eq!(started["title"], "My Page");
        let text = started["text"].as_str().unwrap();
        assert!(text.contains("Hello world"), "text was {text:?}");
        assert!(!text.contains("STYLE_SHOULD_SKIP"));
        assert!(!text.contains("SCRIPT_SHOULD_SKIP"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_chunks_prefers_sentence_and_respects_char_count() {
        let text = "First sentence. Second sentence. Third sentence.";
        let chunks = split_chunks(text, 30);
        assert!(chunks.len() >= 2);
        assert!(chunks.iter().all(|c| c.chars().count() <= 30));
        assert_eq!(chunks.concat().replace(' ', ""), text.replace(' ', ""));

        // Thai text is split by chars, never by byte index.
        let thai = "สวัสดีครับ ".repeat(40);
        let chunks = split_chunks(&thai, 100);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.chars().count() <= 100));

        assert!(split_chunks("   ", 300).is_empty());
    }
}
