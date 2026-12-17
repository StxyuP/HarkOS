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
use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Per-page text/HTML cap (Python `_READER_MAX_BYTES`).
const READER_MAX_BYTES: usize = 1_500_000;
/// Python truncates the incoming query to 500 characters.
const QUERY_MAX_CHARS: usize = 500;
/// Python slices the page text to 10 000 characters for the summary prompt.
const ANSWER_MAX_CHARS: usize = 10_000;
/// Python `urlopen(..., timeout=15)`.
const FETCH_TIMEOUT_SECS: i64 = 15;
/// Python reader User-Agent.
const FETCH_USER_AGENT: &str = "hark-reader/1.0";
/// PowerShell budget: the 15 s request timeout plus process startup slack.
const PS_TIMEOUT_SECS: f64 = 20.0;
/// Python `_search_snippets` endpoint and headers.
const SEARCH_ENDPOINT: &str = "https://lite.duckduckgo.com/lite/?q=";
const SEARCH_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";
const SEARCH_TIMEOUT_SECS: i64 = 15;
/// Python slices the query to 300 chars before quoting it into the URL.
const SEARCH_QUERY_MAX_CHARS: usize = 300;
/// Python `_search_snippets(query, limit=6)`.
const SEARCH_LIMIT: usize = 6;
/// Python truncates each snippet to 400 chars.
const SNIPPET_MAX_CHARS: usize = 400;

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
struct SearchHit {
    title: String,
    url: String,
    snippet: String,
}

/// Query-only mode: fetch DuckDuckGo lite through the same PowerShell bridge URL
/// mode uses, parse the hits and build the answer from them (the Python handler
/// would hand the same listing to the model pool).
fn ask_search(query: &str) -> Result<Value, String> {
    let dir = make_scratch_dir()?;
    let out = ask_search_in(&dir, query);
    let _ = fs::remove_dir_all(&dir);
    out
}

fn ask_search_in(dir: &Path, query: &str) -> Result<Value, String> {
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

fn search_payload(dir: &Path, url: &str) -> Value {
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
fn fetch_search_body_in(dir: &Path, url: &str) -> Result<String, String> {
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
fn percent_encode_query(s: &str) -> String {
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
fn percent_decode_component(s: &str) -> String {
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

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Python `_plain`: replace each `<...>` tag with one space, unescape entities,
/// strip the edges. Entity decoding happens *after* tag removal.
fn plain_fragment(fragment: &str) -> String {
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
fn parse_search_html(body: &str, limit: usize) -> Vec<SearchHit> {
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
fn shape_search_result(hits: &[SearchHit]) -> Value {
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
fn query_arg(args: &Value) -> String {
    str_arg(args, "query")
        .trim()
        .chars()
        .take(QUERY_MAX_CHARS)
        .collect()
}

fn str_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

// ---------------------------------------------------------------------------
// ask_web URL mode
// ---------------------------------------------------------------------------

/// Python URL branch: validate, fetch, strip; every failure is a payload, not
/// an `Err` (`{"error": "Could not fetch URL: ..."}`).
fn ask_url(raw_url: &str) -> Value {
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
fn shape_url_result(title: &str, url: &str, text: &str) -> Value {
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

// ---------------------------------------------------------------------------
// URL validation (browser.normalize_http_url + reader._resolve_public_fetch_target)
// ---------------------------------------------------------------------------

/// Python `browser.normalize_http_url`: auto-prepend https:// to bare domains;
/// strictly reject non-http(s) schemes.
fn normalize_http_url(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() || text.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err("open needs an http(s) url.".to_string());
    }
    if let Some(scheme) = scheme_of(text) {
        let lower = scheme.to_ascii_lowercase();
        if lower == "http" || lower == "https" {
            match authority_of(text) {
                Some(authority) if !authority.is_empty() => return Ok(text.to_string()),
                _ => return Err("open needs an http(s) url.".to_string()),
            }
        }
        return Err(format!(
            "open needs an http(s) url (scheme '{lower}:' is not allowed)."
        ));
    }
    if is_domain_like(text) && !text.contains(' ') {
        return Ok(format!("https://{text}"));
    }
    Err("open needs an http(s) url.".to_string())
}

/// `^([A-Za-z][A-Za-z0-9+.-]*):` — returns the scheme without the colon.
fn scheme_of(text: &str) -> Option<&str> {
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    for (i, c) in chars {
        if c.is_ascii_alphanumeric() || c == '+' || c == '.' || c == '-' {
            continue;
        }
        if c == ':' {
            return Some(&text[..i]);
        }
        return None;
    }
    None
}

/// The `//host...` authority of a URL, `""` when the `//` is missing/empty.
fn authority_of(url: &str) -> Option<&str> {
    let colon = url.find(':')?;
    let rest = url[colon + 1..].strip_prefix("//")?;
    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

/// `^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9-]+)+(?:[:/?#].*)?$`
fn is_domain_like(text: &str) -> bool {
    let head_end = text
        .find(|c| c == ':' || c == '/' || c == '?' || c == '#')
        .unwrap_or(text.len());
    let labels: Vec<&str> = text[..head_end].split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for (idx, label) in labels.iter().enumerate() {
        if label.is_empty() {
            return false;
        }
        if !label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return false;
        }
        if idx == 0 {
            let bytes = label.as_bytes();
            if bytes.len() > 63 {
                return false;
            }
            if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric()
            {
                return false;
            }
        }
    }
    true
}

struct UrlParts {
    scheme: String,
    host: String,
    port: Option<u32>,
    has_credentials: bool,
}

fn parse_url_parts(url: &str) -> Result<UrlParts, String> {
    let no_creds = || "Web fetch requires a public http(s) URL without embedded credentials.".to_string();
    let colon = url.find(':').ok_or_else(no_creds)?;
    let scheme = url[..colon].to_ascii_lowercase();
    let rest = url[colon + 1..].strip_prefix("//").ok_or_else(no_creds)?;
    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let (has_credentials, hostport) = match authority.rfind('@') {
        Some(i) => (true, &authority[i + 1..]),
        None => (false, authority),
    };
    let (host_raw, port_raw): (&str, Option<&str>) =
        if let Some(stripped) = hostport.strip_prefix('[') {
            match stripped.find(']') {
                Some(i) => {
                    let host = &stripped[..i];
                    let after = &stripped[i + 1..];
                    if after.is_empty() {
                        (host, None)
                    } else if let Some(p) = after.strip_prefix(':') {
                        (host, Some(p))
                    } else {
                        return Err("Web fetch URL has an invalid host.".to_string());
                    }
                }
                None => return Err("Web fetch URL has an invalid host.".to_string()),
            }
        } else if let Some((h, p)) = hostport.rsplit_once(':') {
            (h, Some(p))
        } else {
            (hostport, None)
        };
    let host = host_raw.trim_end_matches('.').to_ascii_lowercase();
    let port = match port_raw {
        None | Some("") => None,
        Some(p) => match p.parse::<u32>() {
            Ok(n) if n <= 65535 => Some(n),
            _ => return Err("Web fetch URL has an invalid port.".to_string()),
        },
    };
    Ok(UrlParts {
        scheme,
        host,
        port,
        has_credentials,
    })
}

/// Python `reader._resolve_public_fetch_target` validation: http(s) only, no
/// embedded credentials, ports 80/443, no local/private hosts or addresses.
/// Python pins the resolved IP for the socket; `Invoke-WebRequest` cannot, so
/// the DNS check here cannot rule out a rebinding race.
fn validate_public_fetch_url(raw: &str) -> Result<String, String> {
    let url = normalize_http_url(raw)
        .map_err(|err| format!("Only http:// and https:// web URLs are allowed ({err})."))?;
    let parts = parse_url_parts(&url)?;
    if parts.host.is_empty() || parts.has_credentials {
        return Err(
            "Web fetch requires a public http(s) URL without embedded credentials.".to_string(),
        );
    }
    let default_port = if parts.scheme == "https" { 443 } else { 80 };
    let port = parts.port.unwrap_or(default_port);
    if port != 80 && port != 443 {
        return Err("Web fetch only allows standard HTTP/HTTPS ports (80 and 443).".to_string());
    }
    let host = parts.host.as_str();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".lan")
        || host.ends_with(".home")
    {
        return Err("Web fetch cannot access local or private network hosts.".to_string());
    }
    let ip_host = host.split('%').next().unwrap_or(host);
    if let Ok(ip) = ip_host.parse::<IpAddr>() {
        if !is_global_ip(ip) {
            return Err("Web fetch cannot access local or private network addresses.".to_string());
        }
        return Ok(url);
    }
    let mut addrs: Vec<IpAddr> = Vec::new();
    match (host, port as u16).to_socket_addrs() {
        Ok(iter) => {
            for addr in iter {
                if !addrs.contains(&addr.ip()) {
                    addrs.push(addr.ip());
                }
            }
        }
        Err(_) => {
            return Err(format!(
                "Web fetch could not resolve the public host: {host}"
            ))
        }
    }
    if addrs.is_empty() || addrs.iter().any(|ip| !is_global_ip(*ip)) {
        return Err("Web fetch cannot access local or private network addresses.".to_string());
    }
    Ok(url)
}

fn is_global_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_global_v4(v4),
        IpAddr::V6(v6) => is_global_v6(v6),
    }
}

/// Python `IPv4Address.is_global` is false for every special-purpose block.
fn is_global_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let a = o[0];
    if a == 0 || a == 10 || a == 127 || a >= 224 {
        return false; // this-net, private, loopback, multicast/reserved/broadcast
    }
    if a == 100 && (o[1] & 0xc0) == 64 {
        return false; // 100.64.0.0/10 carrier-grade NAT
    }
    if a == 169 && o[1] == 254 {
        return false; // link-local
    }
    if a == 172 && (o[1] & 0xf0) == 16 {
        return false; // 172.16.0.0/12
    }
    if a == 192 && o[1] == 168 {
        return false; // 192.168.0.0/16
    }
    if a == 192 && o[1] == 0 && (o[2] == 0 || o[2] == 2) {
        return false; // 192.0.0.0/24, 192.0.2.0/24
    }
    if a == 198 && (o[1] == 18 || o[1] == 19) {
        return false; // 198.18.0.0/15 benchmarking
    }
    if a == 198 && o[1] == 51 && o[2] == 100 {
        return false; // 198.51.100.0/24 documentation
    }
    if a == 203 && o[1] == 0 && o[2] == 113 {
        return false; // 203.0.113.0/24 documentation
    }
    true
}

fn is_global_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_global_v4(v4);
    }
    if ip.is_unspecified() || ip.is_loopback() {
        return false;
    }
    let seg = ip.segments();
    if (seg[0] & 0xfe00) == 0xfc00 {
        return false; // fc00::/7 unique local
    }
    if (seg[0] & 0xffc0) == 0xfe80 || (seg[0] & 0xffc0) == 0xfec0 {
        return false; // fe80::/10 link-local, fec0::/10 site-local
    }
    if (seg[0] & 0xff00) == 0xff00 {
        return false; // ff00::/8 multicast
    }
    if seg[0] == 0x2001 && seg[1] == 0x0db8 {
        return false; // 2001:db8::/32 documentation
    }
    true
}

// ---------------------------------------------------------------------------
// HTML -> text (port of reader._TextExtractor / _strip_html)
// ---------------------------------------------------------------------------

fn html_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < s.len() {
        let ch = s[i..].chars().next().unwrap();
        if ch == '&' {
            if let Some((decoded, consumed)) = decode_entity(&s[i..]) {
                out.push_str(&decoded);
                i += consumed;
                continue;
            }
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Decode one `&...;` entity at the start of `rest`; returns (text, bytes used).
fn decode_entity(rest: &str) -> Option<(String, usize)> {
    let bytes = rest.as_bytes();
    if bytes.first() != Some(&b'&') {
        return None;
    }
    let limit = rest.len().min(16);
    let semi = (1..limit).find(|&j| bytes[j] == b';')?;
    let body = &rest[1..semi];
    if body.is_empty() {
        return None;
    }
    let consumed = semi + 1;
    if let Some(num) = body.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        let ch = char::from_u32(code)?;
        return Some((ch.to_string(), consumed));
    }
    let named = match body.to_ascii_lowercase().as_str() {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "bull" => "•",
        "middot" => "·",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "deg" => "°",
        "euro" => "€",
        "pound" => "£",
        "yen" => "¥",
        "times" => "×",
        "divide" => "÷",
        "laquo" => "«",
        "raquo" => "»",
        "sect" => "§",
        "para" => "¶",
        "plusmn" => "±",
        "frac12" => "½",
        "frac14" => "¼",
        "frac34" => "¾",
        "sup2" => "²",
        "sup3" => "³",
        "micro" => "µ",
        "rarr" => "→",
        "larr" => "←",
        "harr" => "↔",
        "check" => "✓",
        _ => return None,
    };
    Some((named.to_string(), consumed))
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
    const SKIP_TAGS: &[&str] = &["script", "style", "noscript", "svg", "nav", "footer"];
    const BLOCK_TAGS: &[&str] = &["p", "div", "br", "li", "h1", "h2", "h3", "h4", "blockquote"];
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut skip = 0usize;
    let mut in_title = false;
    let mut title = String::new();
    let mut parts = String::new();
    let mut buf = String::new();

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
            // Python's HTMLParser only starts a tag on `<letter`, `</`, `<!` or `<?`;
            // a bare `<` (as in "a < b") stays text.
            let starts_tag = matches!(
                chars.get(i + 1),
                Some(c) if c.is_ascii_alphabetic() || *c == '/' || *c == '!' || *c == '?'
            );
            if !starts_tag {
                buf.push('<');
                i += 1;
                continue;
            }
            flush(&mut buf, in_title, &mut title, skip, &mut parts);
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '>' {
                j += 1;
            }
            if j >= chars.len() {
                // Unterminated tag: Python's HTMLParser emits it as data.
                buf.push('<');
                i += 1;
                continue;
            }
            let tag: String = chars[i + 1..j].iter().collect();
            let tag_trim = tag.trim();
            let closing = tag_trim.starts_with('/');
            let name_raw = tag_trim
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
            let name = name_raw.trim_end_matches('/').to_lowercase();
            if SKIP_TAGS.contains(&name.as_str()) {
                if closing {
                    if skip > 0 {
                        skip -= 1;
                    }
                } else if !tag_trim.ends_with('/') {
                    skip += 1;
                }
            } else if name == "title" {
                in_title = !closing;
            } else if BLOCK_TAGS.contains(&name.as_str()) {
                parts.push('\n');
            }
            i = j + 1;
        } else {
            buf.push(chars[i]);
            i += 1;
        }
    }
    flush(&mut buf, in_title, &mut title, skip, &mut parts);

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

/// Python `_fetch_url_text` post-processing: HTML gets stripped, anything else
/// keeps its text and is titled with the final URL's file name.
fn extract_page(final_url: &str, content_type: &str, body: &str) -> (String, String) {
    let ctype = content_type.to_lowercase();
    let head400: String = body.chars().take(400).collect::<String>().to_lowercase();
    let head1000: String = body.chars().take(1000).collect::<String>().to_lowercase();
    if ctype.contains("html") || head400.contains("<html") || head1000.contains("<body") {
        return strip_html(body);
    }
    (path_file_name(final_url), body.to_string())
}

/// `urlsplit(url).path.rsplit("/", 1)[-1] or url`
fn path_file_name(url: &str) -> String {
    let after_scheme = match url.find("://") {
        Some(i) => &url[i + 3..],
        None => url,
    };
    let path = match after_scheme.find(|c| c == '/' || c == '?' || c == '#') {
        Some(i) if after_scheme.as_bytes()[i] == b'/' => {
            let rest = &after_scheme[i..];
            let end = rest.find(|c| c == '?' || c == '#').unwrap_or(rest.len());
            &rest[..end]
        }
        _ => "",
    };
    let name = path.rsplit('/').next().unwrap_or("");
    if name.is_empty() {
        url.to_string()
    } else {
        name.to_string()
    }
}

// ---------------------------------------------------------------------------
// page fetch through PowerShell (no HTTP crate in this core)
// ---------------------------------------------------------------------------

struct Page {
    title: String,
    text: String,
}

fn fetch_page(url: &str) -> Result<Page, String> {
    let dir = make_scratch_dir()?;
    let res = fetch_page_in(&dir, url);
    let _ = fs::remove_dir_all(&dir);
    res
}

fn fetch_page_in(dir: &Path, url: &str) -> Result<Page, String> {
    let body_file = dir.join("body.bin");
    let payload = json!({
        "url": url,
        "user_agent": FETCH_USER_AGENT,
        "timeout": FETCH_TIMEOUT_SECS,
        "body_file": body_file.to_string_lossy(),
    });
    let out = ps_file_in(dir, FETCH_PS, &payload, PS_TIMEOUT_SECS)?;
    if !out.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        let err = out
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        return Err(if err.is_empty() {
            "request failed".to_string()
        } else {
            err
        });
    }
    let content_type = out
        .get("content_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let final_url = out
        .get("final_url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(url)
        .to_string();
    // Python reads `_READER_MAX_BYTES + 1` bytes and keeps at most the cap; the
    // response body arrives in a file so binary/non-UTF-8 bytes survive intact.
    let body = read_capped(&body_file, READER_MAX_BYTES).unwrap_or_default();
    let text = String::from_utf8_lossy(&body).into_owned();
    let (title, clean) = extract_page(&final_url, &content_type, &text);
    Ok(Page {
        title,
        text: clean,
    })
}

fn read_capped(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| format!("response body unavailable: {e}"))?;
    let mut buf = Vec::new();
    file.take(max as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("response body unavailable: {e}"))?;
    Ok(buf)
}

/// Windows PowerShell 5.1 writes stdout in the console code page (CP874 here), which
/// turns Thai UI labels into replacement characters, so the child is told to emit UTF-8.
const PS_UTF8_PREAMBLE: &str = "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n";

/// `param()` must stay the script's first statement, so the encoding lines go right
/// after it (or at the top when the script has no param block).
fn with_utf8_preamble(script_body: &str) -> String {
    let stripped = script_body.trim_start();
    if stripped.starts_with("param") {
        let lead_len = script_body.len() - stripped.len();
        let lead = &script_body[..lead_len];
        match stripped.find('\n') {
            Some(i) => format!(
                "{}{}\n{}{}",
                lead,
                &stripped[..i],
                PS_UTF8_PREAMBLE,
                &stripped[i + 1..]
            ),
            None => format!("{}{}\n{}", lead, stripped, PS_UTF8_PREAMBLE),
        }
    } else {
        format!("{}{}", PS_UTF8_PREAMBLE, script_body)
    }
}

/// Parse the last stdout line as JSON (PowerShell emits one JSON line after any noise).
fn parse_last_json_line(raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    let last = raw.lines().last().unwrap_or("").trim();
    match serde_json::from_str::<Value>(last) {
        Ok(v) => Ok(v),
        Err(_) => Err(cap_chars(raw, 400)),
    }
}

fn unique_scratch_name() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("hark-askweb-{}-{}-{}", std::process::id(), n, nanos)
}

/// Bases tried in order: `HARK_PS_TMP`, the OS temp dir, then the crate's `target/tmp`
/// (this host's system temp dir refuses directory creation from the cargo test binary).
fn scratch_candidates() -> Vec<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("HARK_PS_TMP") {
        if !v.is_empty() {
            bases.push(PathBuf::from(v));
        }
    }
    bases.push(std::env::temp_dir());
    bases.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp"),
    );
    bases
}

fn make_scratch_dir() -> Result<PathBuf, String> {
    let name = unique_scratch_name();
    let mut last_err = String::new();
    for base in scratch_candidates() {
        let dir = base.join(&name);
        match fs::create_dir_all(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!(
        "PowerShell launch failed: could not create scratch dir: {last_err}"
    ))
}

struct PsRun {
    stdout: String,
    stderr: String,
}

/// Spawn the process hidden, read both pipes on threads so a grandchild holding a pipe
/// cannot block the caller past the deadline, and kill it on timeout.
fn run_ps_process(argv: &[String], timeout_s: f64, temp_dir: Option<&Path>) -> Result<PsRun, String> {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = temp_dir {
        // Point the child's %TEMP% at our writable scratch dir: this host's system
        // temp dir can refuse writes from the cargo test binary / spawned children.
        cmd.env("TEMP", dir).env("TMP", dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + Duration::from_secs_f64(timeout_s.max(0.0));
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("PowerShell timed out after {:.0}s", timeout_s));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("PowerShell launch failed: {e}")),
        }
    }
    let out = out_handle.join().unwrap_or_default();
    let err = err_handle.join().unwrap_or_default();
    Ok(PsRun {
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
    })
}

/// Write the script + JSON payload into `dir`, run it hidden, parse the JSON line.
fn ps_file_in(dir: &Path, script_body: &str, payload: &Value, timeout: f64) -> Result<Value, String> {
    let ps1 = dir.join("run.ps1");
    let argf = dir.join("args.json");
    let text = with_utf8_preamble(script_body);
    let mut bytes = Vec::with_capacity(text.len() + 3);
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]); // utf-8-sig, as Python writes it
    bytes.extend_from_slice(text.as_bytes());
    fs::write(&ps1, bytes).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let args_json =
        serde_json::to_string(payload).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    fs::write(&argf, args_json.as_bytes()).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let argv = vec![
        "powershell".to_string(),
        "-NoProfile".to_string(),
        "-NonInteractive".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-File".to_string(),
        ps1.to_string_lossy().to_string(),
        argf.to_string_lossy().to_string(),
    ];
    let run = run_ps_process(&argv, timeout, Some(dir))?;
    let raw = run.stdout.trim();
    if raw.is_empty() {
        let err = run.stderr.trim();
        return Err(if err.is_empty() {
            "PowerShell returned nothing".to_string()
        } else {
            cap_chars(err, 400)
        });
    }
    parse_last_json_line(raw)
}

/// One HTTP GET with `Invoke-WebRequest`; the raw body goes to `$cfg.body_file`
/// (so binary/non-UTF-8 pages survive), metadata comes back as one JSON line.
/// The URL is passed through the JSON arg file, never interpolated into the script.
const FETCH_PS: &str = r#"
param([string]$ArgFile)
$ProgressPreference = 'SilentlyContinue'
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch { }
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$out = @{ ok = $false; error = ''; status = 0; content_type = ''; final_url = '' }
try {
  $method = 'Get'
  try { if ($cfg.method) { $method = [string]$cfg.method } } catch { }
  $r = Invoke-WebRequest -UseBasicParsing -Uri ([string]$cfg.url) -Method $method -UserAgent ([string]$cfg.user_agent) -TimeoutSec ([int]$cfg.timeout)
  $out.status = [int]$r.StatusCode
  $out.content_type = [string]$r.Headers['Content-Type']
  try { $out.final_url = [string]$r.BaseResponse.ResponseUri.AbsoluteUri } catch { $out.final_url = [string]$cfg.url }
  $bodyFile = [string]$cfg.body_file
  $stream = $null
  try { $stream = $r.RawContentStream } catch { $stream = $null }
  if ($stream -ne $null) {
    if ($stream -is [System.IO.MemoryStream]) {
      [System.IO.File]::WriteAllBytes($bodyFile, $stream.ToArray())
    } else {
      if ($stream.CanSeek) { $stream.Position = 0 }
      $fs = [System.IO.File]::Create($bodyFile)
      $stream.CopyTo($fs)
      $fs.Close()
    }
  } else {
    [System.IO.File]::WriteAllText($bodyFile, [string]$r.Content, (New-Object System.Text.UTF8Encoding($false)))
  }
  $out.ok = $true
} catch {
  $out.error = [string]$_.Exception.Message
  try { if ($_.Exception.Response -ne $null) { $out.status = [int]$_.Exception.Response.StatusCode } } catch { }
}
$out | ConvertTo-Json -Compress
"#;

// ---------------------------------------------------------------------------
// tests (pure helpers + argument validation; nothing here touches the network
// except the #[ignore] live fetch test)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::Tool;

    #[test]
    fn missing_query_and_url_returns_missing_arg_payload() {
        let out = AskWeb.call(&json!({})).unwrap();
        assert_eq!(out["error"], "query or url is required.");
        assert_eq!(out["code"], "missing_arg");

        let blank = AskWeb.call(&json!({"query": "   ", "url": "  "})).unwrap();
        assert_eq!(blank["code"], "missing_arg");

        let nulls = AskWeb.call(&json!({"query": null, "url": null})).unwrap();
        assert_eq!(nulls["code"], "missing_arg");
    }

    const SAMPLE_LITE_HTML: &str = r#"<html><body>
<a rel="nofollow" href="/l/?uddg=https%3A%2F%2Fexample.com%2Fa%3Fx%3D1%26y%3D2&amp;rut=x" class='result-link'><b>First</b> &amp; best</a>
<table><tr><td class='result-snippet'>  Snippet <b>one</b> &mdash; here  </td></tr></table>
<a rel="nofollow" href="https://second.example/page" class='result-link'>Second</a>
<td class='result-snippet'>Two &amp; more</td>
<a href="https://no-snippet.example/" class='result-link'>Third</a>
<td class='result-snippet'>   </td>
<a class='result-link' href="https://wrong-order.example/">Wrong order</a>
<td class='result-snippet'>Should not appear</td>
</body></html>"#;

    #[test]
    fn query_only_search_builds_snippet_answer_without_llm() {
        // The exact listing Python builds before its (unavailable) LLM call.
        let hits = parse_search_html(SAMPLE_LITE_HTML, SEARCH_LIMIT);
        let out = shape_search_result(&hits);
        let expected = concat!(
            "- First  & best: Snippet  one  — here (https://example.com/a?x=1&y=2)\n",
            "- Second: Two & more (https://second.example/page)"
        );
        assert_eq!(out["answer"], expected);
        assert_eq!(
            out["sources"],
            json!(["https://example.com/a?x=1&y=2", "https://second.example/page"])
        );
        assert_eq!(out["model"], "");
        assert_eq!(out["via"], "search");
        assert!(out.get("error").is_none(), "{out}");
    }

    #[test]
    fn parse_search_html_matches_python_lite_regexes() {
        assert_eq!(
            parse_search_html(SAMPLE_LITE_HTML, SEARCH_LIMIT),
            vec![
                SearchHit {
                    title: "First  & best".to_string(),
                    url: "https://example.com/a?x=1&y=2".to_string(),
                    snippet: "Snippet  one  — here".to_string(),
                },
                SearchHit {
                    title: "Second".to_string(),
                    url: "https://second.example/page".to_string(),
                    snippet: "Two & more".to_string(),
                },
            ]
        );
        assert!(parse_search_html("<html>no results here</html>", SEARCH_LIMIT).is_empty());
    }

    #[test]
    fn parse_search_html_honours_limit_and_snippet_cap() {
        let mut html = String::new();
        for i in 0..8 {
            html.push_str("<a href=\"");
            html.push_str(&format!("https://example.com/{i}"));
            html.push_str("\" class='result-link'>Title ");
            html.push_str(&i.to_string());
            html.push_str("</a>\n<td class='result-snippet'>");
            html.push_str(&"x".repeat(SNIPPET_MAX_CHARS + 50));
            html.push_str("</td>\n");
        }
        let hits = parse_search_html(&html, SEARCH_LIMIT);
        assert_eq!(hits.len(), SEARCH_LIMIT);
        assert_eq!(hits[0].url, "https://example.com/0");
        assert_eq!(hits[0].snippet.chars().count(), SNIPPET_MAX_CHARS);
        assert_eq!(hits[5].url, "https://example.com/5");
        assert_eq!(parse_search_html(&html, 2).len(), 2);
    }

    #[test]
    fn percent_encode_query_matches_python_quote() {
        assert_eq!(percent_encode_query("weather in Bangkok"), "weather%20in%20Bangkok");
        assert_eq!(percent_encode_query("a/b?c=1&d"), "a/b%3Fc%3D1%26d");
        assert_eq!(percent_encode_query("~._-AZ09"), "~._-AZ09");
        assert_eq!(
            percent_encode_query("กรุงเทพ"),
            "%E0%B8%81%E0%B8%A3%E0%B8%B8%E0%B8%87%E0%B9%80%E0%B8%97%E0%B8%9E"
        );
    }

    #[test]
    fn percent_decode_component_matches_python_unquote() {
        assert_eq!(
            percent_decode_component("https%3A%2F%2Fexample.com%2Fa%3Fx%3D1%26y%3D2"),
            "https://example.com/a?x=1&y=2"
        );
        assert_eq!(percent_decode_component("%e0%b8%81"), "ก");
        assert_eq!(percent_decode_component("a+b%2Bc%ZZ%"), "a+b+c%ZZ%");
        assert_eq!(percent_decode_component("%FF"), "\u{FFFD}");
    }

    #[test]
    fn plain_fragment_matches_python_plain() {
        assert_eq!(plain_fragment("  <b>First</b> &amp; best  "), "First  & best");
        assert_eq!(plain_fragment("a &lt;b&gt; c"), "a <b> c");
        assert_eq!(plain_fragment("<> x"), "<> x");
        assert_eq!(plain_fragment("a<!-- c -->b"), "a b");
    }

    #[test]
    fn shape_search_result_caps_sources_and_reports_no_results() {
        let hits: Vec<SearchHit> = (0..5)
            .map(|i| SearchHit {
                title: format!("T{i}"),
                url: format!("https://example.com/{i}"),
                snippet: format!("S{i}"),
            })
            .collect();
        let out = shape_search_result(&hits);
        assert_eq!(
            out["sources"],
            json!(["https://example.com/0", "https://example.com/1", "https://example.com/2"])
        );
        assert_eq!(out["answer"].as_str().unwrap().lines().count(), 5);
        assert_eq!(
            shape_search_result(&[]),
            json!({"error": "Web lookup failed: no results"})
        );
    }

    #[test]
    fn query_caps_and_payload_follow_python() {
        let long = "x".repeat(900);
        let mut padded = String::from("  ");
        padded.push_str(&long);
        padded.push_str("  ");
        assert_eq!(
            query_arg(&json!({"query": padded})).chars().count(),
            QUERY_MAX_CHARS
        );
        assert!(query_arg(&json!({"query": null})).is_empty());
        let thai = query_arg(&json!({"query": "ก".repeat(400)}));
        assert_eq!(thai.chars().count(), 400);
        assert_eq!(
            cap_chars(&thai, SEARCH_QUERY_MAX_CHARS).chars().count(),
            SEARCH_QUERY_MAX_CHARS
        );
        let url = format!(
            "{}{}",
            SEARCH_ENDPOINT,
            percent_encode_query(&cap_chars(&thai, SEARCH_QUERY_MAX_CHARS))
        );
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("tmp");
        let payload = search_payload(&dir, &url);
        assert_eq!(payload["url"], url);
        assert_eq!(payload["method"], "Post");
        assert_eq!(payload["user_agent"], SEARCH_USER_AGENT);
        assert_eq!(
            payload["body_file"].as_str().unwrap(),
            dir.join("search-body.bin").to_string_lossy().as_ref()
        );
        // The query lives only in args.json, never in the PowerShell script.
        assert!(!FETCH_PS.contains("duckduckgo"), "{FETCH_PS}");
        assert!(FETCH_PS.contains("Get-Content -Raw -Encoding UTF8 $ArgFile"));
    }

    #[test]
    fn normalize_http_url_matches_python_rules() {
        assert_eq!(
            normalize_http_url("example.com/notes").unwrap(),
            "https://example.com/notes"
        );
        assert_eq!(
            normalize_http_url("  https://example.com/a?b=1  ").unwrap(),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            normalize_http_url("http://example.com:8080/x").unwrap(),
            "http://example.com:8080/x"
        );
        assert!(normalize_http_url("").unwrap_err().contains("open needs an http(s) url."));
        assert!(normalize_http_url("   ").unwrap_err().contains("open needs an http(s) url."));
        assert!(normalize_http_url("example.com\nx").is_err());
        assert!(normalize_http_url("localhost").is_err());
        assert!(normalize_http_url("not a url").is_err());
        assert!(normalize_http_url("http://").is_err());
        assert!(normalize_http_url("https:///path").is_err());
        let js = normalize_http_url("javascript:alert(1)").unwrap_err();
        assert!(js.contains("scheme 'javascript:' is not allowed"), "{js}");
        let file = normalize_http_url("file:///etc/passwd").unwrap_err();
        assert!(file.contains("scheme 'file:' is not allowed"), "{file}");
        // Python's scheme regex swallows a dotted bare host with a port.
        let dotted = normalize_http_url("example.com:8080").unwrap_err();
        assert!(dotted.contains("scheme 'example.com:' is not allowed"), "{dotted}");
    }

    #[test]
    fn validate_public_fetch_url_blocks_private_and_odd_targets() {
        let cases = [
            ("http://127.0.0.1/x", "cannot access local or private network addresses"),
            ("http://10.0.0.5/", "cannot access local or private network addresses"),
            ("http://172.16.4.4/", "cannot access local or private network addresses"),
            ("http://192.168.1.1/", "cannot access local or private network addresses"),
            ("http://169.254.169.254/latest/meta-data", "cannot access local or private network addresses"),
            ("http://[::1]/", "cannot access local or private network addresses"),
            ("http://[fd00::1]/", "cannot access local or private network addresses"),
            ("http://localhost:80/", "cannot access local or private network hosts"),
            ("http://printer.local/", "cannot access local or private network hosts"),
            ("https://box.internal/", "cannot access local or private network hosts"),
            ("https://example.com:8443/", "only allows standard HTTP/HTTPS ports (80 and 443)"),
            ("http://user:pw@93.184.216.34/", "without embedded credentials"),
            ("https://example.com:abc/", "invalid port"),
            ("ftp://example.com/x", "Only http:// and https:// web URLs are allowed"),
            ("javascript:alert(1)", "Only http:// and https:// web URLs are allowed"),
        ];
        for (raw, want) in cases {
            let err = validate_public_fetch_url(raw).unwrap_err();
            assert!(err.contains(want), "{raw} -> {err}");
        }
        // Public IP literals pass without any DNS lookup.
        assert_eq!(
            validate_public_fetch_url("http://93.184.216.34/notes").unwrap(),
            "http://93.184.216.34/notes"
        );
        assert_eq!(
            validate_public_fetch_url("8.8.8.8").unwrap(),
            "https://8.8.8.8"
        );
    }

    #[test]
    fn ip_global_classification_covers_special_blocks() {
        let global: &[&str] = &["8.8.8.8", "93.184.216.34", "1.1.1.1", "2606:4700:4700::1111"];
        let local: &[&str] = &[
            "0.0.0.0", "10.1.2.3", "100.64.0.1", "127.0.0.1", "169.254.1.1", "172.16.0.1",
            "172.31.255.255", "192.168.0.1", "192.0.2.1", "198.18.0.1", "198.51.100.1",
            "203.0.113.1", "224.0.0.1", "255.255.255.255", "::", "::1", "fc00::1", "fe80::1",
            "ff02::1", "2001:db8::1", "::ffff:127.0.0.1",
        ];
        for s in global {
            let ip: IpAddr = s.parse().unwrap();
            assert!(is_global_ip(ip), "{s} should be global");
        }
        for s in local {
            let ip: IpAddr = s.parse().unwrap();
            assert!(!is_global_ip(ip), "{s} should not be global");
        }
        assert!(is_global_v4(Ipv4Addr::new(172, 32, 0, 1)));
        assert!(is_global_v6("2404:6800:4004:800::200e".parse().unwrap()));
    }

    #[test]
    fn strip_html_extracts_title_and_drops_chrome() {
        let html = r#"<!DOCTYPE html>
<html><head><title>  Release   Notes  </title>
<style>body { color: red; }</style>
<script>var secret = "do not read";</script>
</head>
<body>
<nav>Home | About</nav>
<h1>Version 2.0</h1>
<p>Adds &amp; improves voice mode.</p>
<div>Line&nbsp;two &mdash; &#39;quoted&#39; &#x2014; done</div>
<footer>Copyright</footer>
<ul><li>First</li><li>Second</li></ul>
<!-- hidden comment -->
</body></html>"#;
        let (title, text) = strip_html(html);
        assert_eq!(title, "Release Notes");
        assert!(!text.contains("color: red"), "{text}");
        assert!(!text.contains("do not read"), "{text}");
        assert!(!text.contains("Home | About"), "{text}");
        assert!(!text.contains("Copyright"), "{text}");
        assert!(!text.contains("hidden comment"), "{text}");
        assert!(text.contains("Version 2.0"), "{text}");
        assert!(text.contains("Adds & improves voice mode."), "{text}");
        // Python's `_TextExtractor` appends title data too (skip == 0), so the title
        // is the first line of the text. `&nbsp;` becomes a plain space (Python
        // keeps U+00A0), which reads the same.
        assert!(text.contains("Line two — 'quoted' — done"), "{text}");
        assert!(text.contains("First\nSecond"), "{text}");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Release Notes");
        assert_eq!(lines[1], "Version 2.0");
        assert!(lines.iter().all(|l| !l.contains("  ")), "{text}");
    }

    #[test]
    fn strip_html_caps_title_and_treats_unterminated_tag_as_text() {
        let long_title = format!("<title>{}</title><p>body</p>", "A".repeat(300));
        let (title, text) = strip_html(&long_title);
        assert_eq!(title.chars().count(), 120);
        // The title cap applies to `title` only; the body keeps the full text.
        assert_eq!(text, format!("{}\nbody", "A".repeat(300)));

        let (_, text) = strip_html("<p>a < b and c</p>");
        assert_eq!(text, "a < b and c");
    }

    #[test]
    fn html_unescape_handles_named_numeric_and_unknown_entities() {
        assert_eq!(
            html_unescape("&amp; &lt;b&gt; &quot;x&quot; &#39;q&#39; &#x2014; &mdash; &nbsp;"),
            "& <b> \"x\" 'q' — —  "
        );
        assert_eq!(html_unescape("&unknown; &; &#;"), "&unknown; &; &#;");
        assert_eq!(html_unescape("plain text"), "plain text");
        assert_eq!(html_unescape("&#8217;"), "\u{2019}");
    }

    #[test]
    fn extract_page_detects_html_and_names_plain_files() {
        let html = "<html><head><title>Notes</title></head><body><p>Hello</p></body></html>";
        // Title data stays in the body, exactly as Python's `_strip_html` returns it.
        let (title, text) = extract_page("https://example.com/notes", "text/html; charset=utf-8", html);
        assert_eq!(title, "Notes");
        assert_eq!(text, "Notes\nHello");

        // No HTML content type, but the body sniffs as HTML.
        let (title, text) = extract_page("https://example.com/notes", "text/plain", html);
        assert_eq!(title, "Notes");
        assert_eq!(text, "Notes\nHello");

        // Plain text keeps its body and takes the final URL's file name.
        let (title, text) = extract_page(
            "https://example.com/docs/notes.txt?raw=1",
            "text/plain",
            "line one\nline two",
        );
        assert_eq!(title, "notes.txt");
        assert_eq!(text, "line one\nline two");

        // No path: the whole URL stands in for the title.
        let (title, _) = extract_page("https://example.com/", "application/json", "{}");
        assert_eq!(title, "https://example.com/");
    }

    #[test]
    fn shape_url_result_uses_title_or_url_and_caps_the_answer() {
        let out = shape_url_result("Release Notes", "https://example.com/notes", "Version 2.0 adds voice mode.");
        assert_eq!(out["answer"], "Version 2.0 adds voice mode.");
        assert_eq!(out["sources"], json!(["Release Notes"]));
        assert_eq!(out["model"], "");
        assert_eq!(out["title"], "Release Notes");
        assert_eq!(out["url"], "https://example.com/notes");
        assert_eq!(out["via"], "fetch");

        let untitled = shape_url_result("", "https://example.com/notes", "body");
        assert_eq!(untitled["sources"], json!(["https://example.com/notes"]));

        let long = "ก".repeat(ANSWER_MAX_CHARS + 500);
        let capped = shape_url_result("T", "https://example.com/", &long);
        assert_eq!(capped["answer"].as_str().unwrap().chars().count(), ANSWER_MAX_CHARS);
    }

    #[test]
    fn url_mode_reports_validation_failures_as_error_payloads_without_network() {
        let bad_scheme = AskWeb.call(&json!({"query": "what", "url": "ftp://example.com/x"})).unwrap();
        let msg = bad_scheme["error"].as_str().unwrap();
        assert!(msg.starts_with("Could not fetch URL: "), "{msg}");
        assert!(msg.contains("Only http:// and https:// web URLs are allowed"), "{msg}");

        let private = AskWeb.call(&json!({"url": "http://127.0.0.1:80/secret"})).unwrap();
        let msg = private["error"].as_str().unwrap();
        assert!(msg.contains("cannot access local or private network addresses"), "{msg}");

        let local = AskWeb.call(&json!({"url": "localhost"})).unwrap();
        let msg = local["error"].as_str().unwrap();
        assert!(msg.contains("Could not fetch URL: Only http:// and https:// web URLs are allowed"), "{msg}");
    }

    #[test]
    fn parse_last_json_line_reads_the_final_line_and_keeps_preamble_noise_out() {
        let v = parse_last_json_line("WARNING: something\r\n{\"ok\":true,\"status\":200}\r\n").unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["status"], 200);
        assert!(parse_last_json_line("not json at all").is_err());
    }

    #[test]
    fn with_utf8_preamble_keeps_param_first() {
        let script = "param([string]$ArgFile)\nWrite-Output 'x'\n";
        let out = with_utf8_preamble(script);
        assert!(out.starts_with("param([string]$ArgFile)\n"), "{out}");
        assert!(out.contains("OutputEncoding"), "{out}");
        assert!(out.trim_end().ends_with("Write-Output 'x'"), "{out}");
        let plain = with_utf8_preamble("Write-Output 'x'\n");
        assert!(plain.starts_with("[Console]::OutputEncoding"), "{plain}");
    }

    #[test]
    #[ignore = "live network: fetches https://example.com through PowerShell"]
    fn live_fetch_example_com() {
        let out = AskWeb
            .call(&json!({"query": "What is this page?", "url": "https://example.com"}))
            .unwrap();
        assert!(out.get("error").is_none(), "{out}");
        let answer = out["answer"].as_str().unwrap();
        assert!(answer.contains("Example Domain"), "{out}");
        assert_eq!(out["sources"], json!(["Example Domain"]));
        assert_eq!(out["via"], "fetch");
        assert_eq!(out["url"], "https://example.com");
    }

    #[test]
    #[ignore = "live network: DuckDuckGo lite search through PowerShell"]
    fn live_search_returns_snippet_answer() {
        let out = AskWeb
            .call(&json!({"query": "weather in Bangkok"}))
            .unwrap();
        println!("live ask_web search result: {out}");
        if let Some(err) = out.get("error") {
            // DuckDuckGo may answer with an anomaly/challenge page (zero hits);
            // Python reports that as a `Web lookup failed` payload too.
            let err = err.as_str().expect("string error payload");
            assert!(err.starts_with("Web lookup failed"), "{err}");
            assert_ne!(err, "ask_web search: handler not ported yet");
            return;
        }
        assert_eq!(out["via"], "search");
        assert!(out["answer"].as_str().unwrap().starts_with("- "));
        assert_eq!(out["sources"].as_array().unwrap().len(), 3);
    }

    #[test]
    #[ignore = "live network: fetches a missing page through PowerShell"]
    fn live_fetch_reports_http_error() {
        let out = AskWeb
            .call(&json!({"url": "https://example.com/definitely-not-here-404"}))
            .unwrap();
        let msg = out["error"].as_str().expect("error payload");
        assert!(msg.starts_with("Could not fetch URL: "), "{msg}");
    }
}
