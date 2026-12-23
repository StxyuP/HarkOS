//! `read_aloud` — Read aloud: start (file/URL/clipboard), stop, next, previous, status, list
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};


mod source_tts;
#[cfg(test)]
mod tests;

use source_tts::*;

pub struct ReadAloud;

/// Per-story/chapter text cap (Python `_READER_MAX_BYTES`).
pub(super) const READER_MAX_BYTES: usize = 1_500_000;
/// Default passage size in characters (Python `_READER_DEFAULT_CHARS`).
pub(super) const READER_DEFAULT_CHARS: usize = 1200;

/// One open book: what is being read and where the queue position is.
#[derive(Debug, Clone)]
pub(super) struct Book {
    source: String,
    title: String,
    chunks: Vec<String>,
    index: usize,
    chars: usize,
}

/// One saved reading bookmark (Python's `books[source]` entry).
#[derive(Debug, Clone)]
pub(super) struct Bookmark {
    title: String,
    index: usize,
    total: usize,
    chars: usize,
    updated: u64,
}

/// The whole persisted state machine, stored in `read_aloud_state.json`.
#[derive(Debug, Default, Clone)]
pub(super) struct State {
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
/// In-memory fallback cache keyed by path so read_aloud stays stateful even if disk writes are denied.
static MEM_STATE: Mutex<Option<(PathBuf, State)>> = Mutex::new(None);

// ---------------------------------------------------------------------------
// state persistence
// ---------------------------------------------------------------------------

/// `HARK_HOME/read_aloud_state.json` when HARK_HOME is set, else
/// `<temp_dir>/hark/read_aloud_state.json`.
pub(super) fn default_state_path() -> PathBuf {
    crate::state_dir().join("read_aloud_state.json")
}

pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(super) fn state_to_value(state: &State) -> Value {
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

pub(super) fn load_state(path: &Path) -> State {
    let mut state = State::default();
    let Ok(text) = fs::read_to_string(path) else {
        if let Ok(guard) = MEM_STATE.lock() {
            if let Some((p, cached)) = guard.as_ref() {
                if p == path {
                    return cached.clone();
                }
            }
        }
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

pub(super) fn save_state(path: &Path, state: &State) {
    if let Ok(mut guard) = MEM_STATE.lock() {
        *guard = Some((path.to_path_buf(), state.clone()));
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&state_to_value(state)) {
        let _ = fs::write(path, text);
    }
}

pub(super) fn save_bookmark(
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
pub(super) fn bookmark_match(state: &State, name: &str) -> String {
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

pub(super) fn text_arg(args: &Value, key: &str) -> String {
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

pub(super) fn parse_chars(args: &Value, default_chunk: usize) -> Result<usize, ()> {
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
// state machine helpers (state path is a parameter so tests use unique dirs)
// ---------------------------------------------------------------------------

/// Build the response for the currently open book and mark the reader active.
/// `mode` is only passed from the source/start branch, mirroring Python.
pub(super) fn reading_response(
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

/// Returns true when `source` looks like spoken prose rather than a file path or URL.
fn looks_like_inline_text(source: &str) -> bool {
    let t = source.trim();
    if t.is_empty() || t.contains("://") || t.contains('\\') || t.contains('/') {
        return false;
    }
    let lower = t.to_lowercase();
    for ext in [
        ".txt", ".md", ".pdf", ".html", ".htm", ".docx", ".epub", ".json", ".csv", ".log", ".rs",
        ".py",
    ] {
        if lower.ends_with(ext) {
            return false;
        }
    }
    t.chars().any(char::is_whitespace) || t.chars().any(|c| ('\u{0E00}'..='\u{0E7F}').contains(&c))
}

/// Returns true when `source` asks to read the currently open browser tab.
fn is_browser_page_source(source: &str) -> bool {
    matches!(
        source.trim().to_lowercase().as_str(),
        "page" | "browser" | "tab" | "current_page" | "webpage" | "หน้าเว็บ" | "แท็บนี้"
    )
}

/// `start` / `resume` / `next` with an explicit source: load it, split it into
/// passages, record it as the open book and bookmark it.
pub(super) fn start_at(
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
    let mut ephemeral = false;

    let (title, full_text) = if source.eq_ignore_ascii_case("clipboard") {
        ephemeral = true;
        match read_clipboard_text() {
            Ok(text) => ("Clipboard".to_string(), text),
            Err(err) => return Ok(json!({ "error": err })),
        }
    } else if is_browser_page_source(&source) {
        ephemeral = true;
        let read_res = crate::tools::browser::Browser.call(&json!({"action": "read", "limit": 4000}))?;
        let text = ["text", "content", "markdown"]
            .iter()
            .filter_map(|k| read_res.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        if text.is_empty() {
            let err = read_res
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("No readable browser page text found.");
            return Ok(json!({ "error": err }));
        }
        let page_title = read_res
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Browser Page")
            .to_string();
        (page_title, text)
    } else {
        match load_source(&source) {
            Ok(v) => v,
            Err(exc) => {
                let saved = bookmark_match(&state, &source);
                if saved.is_empty() || saved == source {
                    if looks_like_inline_text(&source) {
                        ephemeral = true;
                        ("Inline Text".to_string(), source.clone())
                    } else {
                        return Ok(json!({
                            "error": exc,
                            "note": "No saved reading matches that name either. Call read_aloud with action='list' to see what is open.",
                        }));
                    }
                } else {
                    source = saved;
                    action = "resume".to_string();
                    match load_source(&source) {
                        Ok(v) => v,
                        Err(again) => return Ok(json!({ "error": again })),
                    }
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
    if action == "resume" && !ephemeral {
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
    if !ephemeral {
        save_bookmark(&mut state, &source, &title, start_idx, total, chunk_chars);
    }
    reading_response(path, &mut state, speak, Some(mode))
}

pub(super) fn stop_at(path: &Path) -> Result<Value, String> {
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

pub(super) fn list_at(path: &Path) -> Result<Value, String> {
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
pub(super) fn handle_at(path: &Path, args: &Value) -> Result<Value, String> {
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
        serde_json::from_str(r#"{"name": "read_aloud", "description": "Speak text aloud (อ่าน…ให้ฟัง / อ่านออกเสียง): start (file, URL, 'page', or 'clipboard'; mode='verbatim'|'summary'), stop, next, previous, status, list.", "parameters": {"type": "OBJECT", "properties": {"source": {"type": "STRING", "description": "File name/path, URL, 'page', or 'clipboard'."}, "action": {"type": "STRING", "enum": ["start", "resume", "next", "previous", "status", "list", "stop"]}, "mode": {"type": "STRING", "enum": ["verbatim", "summary"]}, "speak": {"type": "STRING", "enum": ["voice", "local"]}, "chars": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Speak text ALOUD — อ่าน…ให้ฟัง / อ่านออกเสียง (start with file/URL/clipboard, stop, next, previous, status, list)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let _guard = STATE_LOCK
            .lock()
            .map_err(|_| "read_aloud: state lock poisoned".to_string())?;
        handle_at(&default_state_path(), args)
    }
}

