//! `ask_web` — Search the web for current facts or summarize a URL
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! Handler port notes (Python: `hark/tools/web_search.py` + `hark/tools/reader.py`):
//!
//! * URL mode is ported end to end: `browser.normalize_http_url` (scheme check,
//!   bare-domain -> https://), `reader._resolve_public_fetch_target` (no embedded
//!   credentials, ports 80/443 only, public hosts only), the page fetch through
//!   PowerShell `Invoke-WebRequest` (this core has no HTTP crate) and the
//!   `_TextExtractor` HTML -> (title, text) strip.
//! * Python then hands the page to the Gemini pool for a 2-4 sentence answer. The
//!   native core has no model pool, so the extracted page text itself is returned
//!   as `answer` (capped at the same 10 000 chars Python puts into its prompt) and
//!   `via` says `"fetch"` so a caller can tell it is raw page text.
//! * Query-only mode ports `web_search._search_snippets`: the DuckDuckGo lite
//!   HTML is fetched through the same PowerShell HTTP bridge and parsed by a
//!   hand-written scanner for `result-link` anchors / `result-snippet` cells.
//!   Python then hands the hits to the Gemini pool for a summary; the core has
//!   no model pool, so `answer` is built from the snippets themselves (and
//!   `via` is `"search"`, sources are the top three result URLs, as in Python).

use super::Tool;
use super::ps_bridge;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

mod fetch_html;
mod url_guard;
#[cfg(test)]
mod tests;

use fetch_html::*;
use url_guard::*;

/// Per-page text/HTML cap (Python `_READER_MAX_BYTES`).
pub(super) const READER_MAX_BYTES: usize = 1_500_000;
/// Python truncates the incoming query to 500 characters.
pub(super) const QUERY_MAX_CHARS: usize = 500;
/// Python slices the page text to 10 000 characters for the summary prompt.
pub(super) const ANSWER_MAX_CHARS: usize = 10_000;
/// Python `urlopen(..., timeout=15)`.
pub(super) const FETCH_TIMEOUT_SECS: i64 = 15;
/// Python reader User-Agent.
pub(super) const FETCH_USER_AGENT: &str = "hark-reader/1.0";
/// PowerShell budget: the 15 s request timeout plus process startup slack.
pub(super) const PS_TIMEOUT_SECS: f64 = 20.0;
/// Python `_search_snippets` endpoint and headers.
pub(super) const SEARCH_ENDPOINT: &str = "https://lite.duckduckgo.com/lite/?q=";
pub(super) const SEARCH_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";
pub(super) const SEARCH_TIMEOUT_SECS: i64 = 15;
/// Python slices the query to 300 chars before quoting it into the URL.
pub(super) const SEARCH_QUERY_MAX_CHARS: usize = 300;
/// Python `_search_snippets(query, limit=6)`.
pub(super) const SEARCH_LIMIT: usize = 6;
/// Python truncates each snippet to 400 chars.
pub(super) const SNIPPET_MAX_CHARS: usize = 400;

pub struct AskWeb;

impl Tool for AskWeb {
    fn name(&self) -> &'static str {
        "ask_web"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "ask_web", "description": "Search the web for current facts or summarize a URL.", "parameters": {"type": "OBJECT", "properties": {"query": {"type": "STRING", "description": "Search query or question."}, "url": {"type": "STRING", "description": "Optional URL to read."}}}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Quick web facts, news, weather, or summarizing a URL."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let query = query_arg(args);
        let raw_url = str_arg(args, "url").trim().to_string();
        if query.is_empty() && raw_url.is_empty() {
            // Python returns this payload (not an exception) for a missing arg.
            return Ok(json!({"error": "query or url is required.", "code": "missing_arg"}));
        }
        if !raw_url.is_empty() {
            return Ok(ask_url(&raw_url));
        }
        // Query-only: DuckDuckGo lite snippets, answered from the snippets
        // themselves (Python summarises the same hits with the model pool).
        ask_search(&query)
    }
}

/// One DuckDuckGo-lite hit, same shape as Python `_search_snippets` entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SearchHit {
    title: String,
    url: String,
    snippet: String,
}

/// Query-only mode: fetch DuckDuckGo lite through the same PowerShell bridge URL
/// mode uses, parse the hits and build the answer from them (the Python handler
/// would hand the same listing to the model pool).
pub(super) fn ask_search(query: &str) -> Result<Value, String> {
    let dir = make_scratch_dir()?;
    let out = ask_search_in(&dir, query);
    let _ = fs::remove_dir_all(&dir);
    out
}

pub(super) fn ask_search_in(dir: &Path, query: &str) -> Result<Value, String> {
    // Python quotes `str(query or "")[:300]` into the lite URL.
    let q = cap_chars(query, SEARCH_QUERY_MAX_CHARS);
    let url = format!("{}{}", SEARCH_ENDPOINT, percent_encode_query(&q));
    let body = match fetch_search_body_in(dir, &url) {
        Ok(body) => body,
        Err(err) => {
            // Python's search-failure payload; there is no grounding error here.
            return Ok(json!({
                "error": format!("Web lookup failed (search fallback: {}).", cap_chars(&err, 240))
            }));
        }
    };
    Ok(shape_search_result(&parse_search_html(&body, SEARCH_LIMIT)))
}

pub(super) fn search_payload(dir: &Path, url: &str) -> Value {
    json!({
        "url": url,
        "method": "Post",
        "user_agent": SEARCH_USER_AGENT,
        "timeout": SEARCH_TIMEOUT_SECS,
        "body_file": dir.join("search-body.bin").to_string_lossy(),
    })
}

/// GET/POST for search runs through `FETCH_PS` + `ps_file_in`, exactly like the
/// URL reader: the URL never appears in the script, only in `args.json`.
pub(super) fn fetch_search_body_in(dir: &Path, url: &str) -> Result<String, String> {
    let body_file = dir.join("search-body.bin");
    let out = ps_file_in(dir, FETCH_PS, &search_payload(dir, url), PS_TIMEOUT_SECS)?;
    if !out.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        let err = out
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        return Err(if err.is_empty() {
            "request failed".to_string()
        } else {
            err.to_string()
        });
    }
    let body = read_capped(&body_file, READER_MAX_BYTES)?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Python `urllib.parse.quote(q, safe='/')`: unreserved bytes and `/` pass
/// through, everything else becomes upper-case `%XX` (UTF-8 bytes).
pub(super) fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' | b'/' => {
                out.push(*b as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Python `urllib.parse.unquote` on the `uddg=` capture: percent bytes decode
/// as UTF-8 with replacement; `+` stays a literal plus.
pub(super) fn percent_decode_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Python `_plain`: replace each `<...>` tag with one space, unescape entities,
/// strip the edges. Entity decoding happens *after* tag removal.
pub(super) fn plain_fragment(fragment: &str) -> String {
    let chars: Vec<char> = fragment.chars().collect();
    let mut out = String::with_capacity(fragment.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '<' {
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == '>') {
                if rel >= 1 {
                    // re.sub(r"<[^>]+>", " ", fragment) — `<>` is not a tag.
                    i += rel + 2;
                    out.push(' ');
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    html_unescape(&out).trim().to_string()
}

/// Hand-written equivalent of Python's two lite-result regexes:
/// `<a[^>]*href="([^"]+)"[^>]*class='result-link'[^>]*>(.*?)</a>` and
/// `class='result-snippet'[^>]*>(.*?)</td>`, zipped in document order.
pub(super) fn parse_search_html(body: &str, limit: usize) -> Vec<SearchHit> {
    let mut links: Vec<(String, String)> = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = body[pos..].find("<a") {
        let start = pos + rel;
        let after = start + 2;
        if after >= body.len()
            || !matches!(body.as_bytes()[after], b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/')
        {
            pos = after;
            continue;
        }
        let tag_end = match body[after..].find('>') {
            Some(rel) => after + rel,
            None => break,
        };
        let tag = &body[start..tag_end];
        if let Some(href_rel) = tag.find("href=\"") {
            let href_start = href_rel + 6;
            if let Some(end_rel) = tag[href_start..].find('"') {
                let href_end = href_start + end_rel;
                if tag[href_end..].contains("class='result-link'") {
                    let inner_start = tag_end + 1;
                    if let Some(close_rel) = body[inner_start..].find("</a>") {
                        let inner_end = inner_start + close_rel;
                        links.push((
                            tag[href_start..href_end].to_string(),
                            body[inner_start..inner_end].to_string(),
                        ));
                        pos = inner_end + 4;
                        continue;
                    }
                }
            }
        }
        pos = tag_end + 1;
    }

    let mut snippets: Vec<String> = Vec::new();
    let mut pos = 0usize;
    const MARK: &str = "class='result-snippet'";
    while let Some(rel) = body[pos..].find(MARK) {
        let after_mark = pos + rel + MARK.len();
        let gt = match body[after_mark..].find('>') {
            Some(rel) => after_mark + rel,
            None => break,
        };
        let from = gt + 1;
        let end = match body[from..].find("</td>") {
            Some(rel) => from + rel,
            None => break,
        };
        snippets.push(body[from..end].to_string());
        pos = end + 5;
    }

    let mut hits = Vec::new();
    for ((href, title), snippet) in links.into_iter().zip(snippets.into_iter()) {
        let url = match href.find("uddg=") {
            Some(i) => {
                let rest = &href[i + 5..];
                let end = rest.find('&').unwrap_or(rest.len());
                if end > 0 {
                    percent_decode_component(&rest[..end])
                } else {
                    href.clone()
                }
            }
            None => href.clone(),
        };
        let hit = SearchHit {
            title: plain_fragment(&title),
            url,
            snippet: cap_chars(&plain_fragment(&snippet), SNIPPET_MAX_CHARS),
        };
        if hit.snippet.is_empty() {
            continue;
        }
        hits.push(hit);
        if hits.len() >= limit {
            break;
        }
    }
    hits
}

/// The native core has no model pool: `answer` is the exact listing Python
/// builds for its summariser prompt, with `sources` = the first three URLs.
/// `model: ""` and `via: "search"` flag that no LLM summary was applied.
pub(super) fn shape_search_result(hits: &[SearchHit]) -> Value {
    if hits.is_empty() {
        return json!({"error": "Web lookup failed: no results"});
    }
    let listing = hits
        .iter()
        .map(|h| format!("- {}: {} ({})", h.title, h.snippet, h.url))
        .collect::<Vec<_>>()
        .join("\n");
    json!({
        "answer": listing,
        "sources": hits.iter().take(3).map(|h| h.url.clone()).collect::<Vec<_>>(),
        "model": "",
        "via": "search",
    })
}

/// Python `str(args.get("query") or "").strip()[:500]`.
pub(super) fn query_arg(args: &Value) -> String {
    str_arg(args, "query")
        .trim()
        .chars()
        .take(QUERY_MAX_CHARS)
        .collect()
}

pub(super) fn str_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

pub(super) fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

// ---------------------------------------------------------------------------
// ask_web URL mode
// ---------------------------------------------------------------------------

/// Python URL branch: validate, fetch, strip; every failure is a payload, not
/// an `Err` (`{"error": "Could not fetch URL: ..."}`).
pub(super) fn ask_url(raw_url: &str) -> Value {
    let url = match validate_public_fetch_url(raw_url) {
        Ok(url) => url,
        Err(err) => return json!({"error": format!("Could not fetch URL: {err}")}),
    };
    match fetch_page(&url) {
        Ok(page) => shape_url_result(&page.title, &url, &page.text),
        Err(err) => json!({"error": format!("Could not fetch URL: {err}")}),
    }
}

/// Python response shape for a page: `answer`, `sources`, `model` (plus the
/// title/url/via this port adds because the answer is extracted text).
pub(super) fn shape_url_result(title: &str, url: &str, text: &str) -> Value {
    let source = if title.is_empty() {
        url.to_string()
    } else {
        title.to_string()
    };
    json!({
        "answer": cap_chars(text, ANSWER_MAX_CHARS),
        "sources": [source],
        "model": "",
        "title": title,
        "url": url,
        "via": "fetch",
    })
}

