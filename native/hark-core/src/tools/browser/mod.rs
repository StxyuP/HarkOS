//! `browser` — Browser page: tabs/switch_tab/close_tab/new_tab, open, read, snapshot, then ref-based click/fill/type/press/select.
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! Ported (CDP against the user's real Chromium-family browser, `HARK_BROWSER_CDP_URL`,
//! default `http://127.0.0.1:9222`):
//!   - HTTP `/json` endpoints through PowerShell `Invoke-WebRequest` (hark/tools/desktop_input.py
//!     `_ps_file` pattern): `tabs`, `switch_tab`, `close_tab`, `new_tab`.
//!   - `Runtime.evaluate` (and `Page.*`) through a minimal RFC6455 WebSocket client built on
//!     `std::net::TcpStream`: `open`, `read`, `snapshot`, `scroll`, `back`, `forward`, `reload`,
//!     `media_tab`. `read`/`snapshot` read the main frame only (child frames are reported via
//!     `iframes_skipped`), unlike Python which walks every frame.
//!   - Ref-based input over CDP `Input.*` / `DOM.*`: `click`, `fill`, `type`, `press`, `select`,
//!     `check`, `hover`, `drag`, `upload`. Refs are the `data-hark-ref` attribute the snapshot JS
//!     stamps on each element; trusted mouse/key events go through `Input.dispatchMouseEvent` /
//!     `Input.dispatchKeyEvent` / `Input.insertText`, uploads through `DOM.setFileInputFiles`.
//!     Result shapes follow hark/tools/browser_contract.py (`action_completed_result`,
//!     `action_rejected_result`, `action_unknown_result`) with `driver: "cdp"`.
//!   - `close` detaches only: it forgets the remembered active tab and snapshot and never closes
//!     the user's browser or tabs (Python closes its own Playwright context instead).
//! Not ported: nothing — every action in the enum is handled.

use super::Tool;
use fancy_regex::Regex;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};


mod cdp;
mod interact;
mod interact_input;
mod page;
#[cfg(test)]
mod tests;

use cdp::*;
use interact::*;
use interact_input::*;
use page::*;

pub struct Browser;

impl Tool for Browser {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "browser", "description": "Browser tabs, pages & web forms: open, read, snapshot (interactive refs), click/fill/type/press/select, scroll, tabs/switch_tab/close_tab/new_tab, media_tab, close.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["back", "check", "click", "close", "close_tab", "drag", "fill", "forward", "hover", "media_tab", "new_tab", "open", "press", "read", "reload", "scroll", "select", "snapshot", "switch_tab", "tabs", "type", "upload"]}, "url": {"type": "STRING"}, "tab": {"type": "STRING"}, "browser": {"type": "STRING"}, "ref": {"type": "INTEGER"}, "target_ref": {"type": "INTEGER"}, "key": {"type": "STRING"}, "text": {"type": "STRING"}, "direction": {"type": "STRING", "enum": ["up", "down", "top", "bottom"]}, "amount": {"type": "INTEGER"}, "media_action": {"type": "STRING", "enum": ["list_tracks", "mute", "next", "pause", "pick_track", "play", "previous", "search_in_tab", "seek", "status", "toggle", "unmute", "volume_down", "volume_up"]}, "seek": {"type": "STRING"}, "query": {"type": "STRING"}, "index": {"type": "INTEGER"}, "site": {"type": "STRING", "enum": ["youtube", "spotify", "auto"]}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Browser tabs, web pages, media_tab, and web forms (read, snapshot, click/fill/type/select, switch_tab/close_tab)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let mut action = or_empty(args, "action").trim().to_lowercase();
        if action.is_empty() {
            action = "snapshot".to_string();
        }
        if action == "media_action" {
            action = "media_tab".to_string();
        }
        const VALID: [&str; 22] = [
            "open", "read", "scroll", "tabs", "switch_tab", "snapshot", "click", "fill", "press",
            "select", "check", "upload", "hover", "drag", "type", "back", "forward", "reload",
            "new_tab", "close_tab", "media_tab", "close",
        ];
        if !VALID.contains(&action.as_str()) {
            return Ok(json!({"error": "browser action must be open, read, scroll, tabs, switch_tab, snapshot, click, fill, press, select, check, upload, hover, drag, type, back, forward, reload, new_tab, close_tab, media_tab, or close."}));
        }
        match action.as_str() {
            "open" => {
                let raw = ["url", "target", "query"]
                    .iter()
                    .map(|k| or_empty(args, k).trim().to_string())
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let (url, uerr) = normalize_http_url(&raw);
                let Some(url) = url else {
                    let msg = uerr.unwrap_or_else(|| "open needs an http(s) url.".to_string());
                    return Ok(json!({"error": format!("{msg} {}", open_instead(&raw))}));
                };
                match open_impl(&url) {
                    Ok(v) => Ok(v),
                    Err(e) if e.contains("No CDP browser is listening") => {
                        match super::act::open_url_in_default_browser(&url) {
                            Ok(()) => Ok(json!({
                                "status": "opened",
                                "url": url,
                                "opened_via": "default_browser",
                                "note": "CDP port 9222 is not running, so the URL was opened in your default browser instead. For tab/DOM control, launch Chrome/Brave/Edge with --remote-debugging-port=9222."
                            })),
                            Err(fe) => Ok(json!({"error": format!("browser open failed: {e} (default browser fallback also failed: {fe})")})),
                        }
                    }
                    Err(e) => Ok(run_action("open", Err(e))),
                }
            }
            "tabs" => Ok(run_action("tabs", tabs_impl())),
            "switch_tab" => {
                let target = tab_target_arg(args);
                Ok(run_action("switch_tab", switch_tab_impl(&target)))
            }
            "close_tab" => {
                let target = tab_target_arg(args);
                Ok(run_action("close_tab", close_tab_impl(&target)))
            }
            "new_tab" => {
                let raw = ["url", "target", "query"]
                    .iter()
                    .map(|k| or_empty(args, k).trim().to_string())
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let mut tab_url = String::new();
                if !raw.is_empty() {
                    let (url, uerr) = normalize_http_url(&raw);
                    match url {
                        Some(u) => tab_url = u,
                        None => {
                            let msg =
                                uerr.unwrap_or_else(|| "new_tab url must be http(s).".to_string());
                            return Ok(json!({"error": format!("{msg} {}", open_instead(&raw))}));
                        }
                    }
                }
                match new_tab_impl(&tab_url) {
                    Ok(v) => Ok(v),
                    Err(e) if !tab_url.is_empty() && e.contains("No CDP browser is listening") => {
                        match super::act::open_url_in_default_browser(&tab_url) {
                            Ok(()) => Ok(json!({
                                "status": "opened",
                                "url": tab_url,
                                "opened_via": "default_browser",
                                "note": "CDP port 9222 is not running, so the URL was opened in your default browser instead. For tab/DOM control, launch Chrome/Brave/Edge with --remote-debugging-port=9222."
                            })),
                            Err(fe) => Ok(json!({"error": format!("browser new_tab failed: {e} (default browser fallback also failed: {fe})")})),
                        }
                    }
                    Err(e) => Ok(run_action("new_tab", Err(e))),
                }
            }
            "read" => {
                let lim = match optional_int(args, "limit", 4000, "limit") {
                    Ok(v) => v,
                    Err(e) => return Ok(e),
                };
                Ok(run_action("read", read_impl(lim)))
            }
            "scroll" => {
                let amt = match optional_int(args, "amount", 600, "amount") {
                    Ok(v) => v,
                    Err(e) => return Ok(e),
                };
                let raw_dir = or_empty(args, "direction");
                let dir = if raw_dir.is_empty() {
                    "down".to_string()
                } else {
                    raw_dir
                };
                Ok(run_action("scroll", scroll_impl(&dir, amt)))
            }
            "snapshot" => {
                let lim = match optional_int(args, "limit", 60, "limit") {
                    Ok(v) => v,
                    Err(e) => return Ok(e),
                };
                Ok(run_action("snapshot", snapshot_impl(lim)))
            }
            "back" => Ok(run_action("back", history_impl(false))),
            "forward" => Ok(run_action("forward", history_impl(true))),
            "reload" => Ok(run_action("reload", reload_impl())),
            "media_tab" => Ok(run_action("media_tab", media_tab_impl(args))),
            // Ref-based input: validate the ref arguments here (browser_dispatch.py), then
            // resolve the snapshot ref and dispatch trusted input over CDP.
            "click" | "fill" | "select" | "check" | "upload" | "hover" | "type" => {
                let ref_raw = args
                    .get("ref")
                    .filter(|v| !v.is_null())
                    .or_else(|| args.get("target_ref").filter(|v| !v.is_null()));
                if ref_raw.is_none() {
                    return Ok(missing_ref_error(&action));
                }
                let Some(ref_index) = ref_arg(ref_raw) else {
                    return Ok(int_arg_error("ref"));
                };
                let res = match action.as_str() {
                    "click" => click_impl(ref_index),
                    "fill" => fill_impl(ref_index, &or_empty(args, "text")),
                    "select" => select_impl(ref_index, &or_empty(args, "text")),
                    "check" => {
                        let raw = or_empty(args, "text");
                        let state = if raw.is_empty() { "true".to_string() } else { raw };
                        check_impl(ref_index, &state)
                    }
                    "upload" => upload_impl(ref_index, args.get("text")),
                    "hover" => hover_impl(ref_index),
                    "type" => type_impl(ref_index, &or_empty(args, "text")),
                    _ => unreachable!("validated above"),
                };
                Ok(run_action(&action, res))
            }
            "drag" => {
                let ref_raw = args.get("ref");
                if ref_raw.map(|v| v.is_null()).unwrap_or(true) {
                    return Ok(missing_ref_error(&action));
                }
                let target_raw = args.get("target_ref");
                if target_raw.map(|v| v.is_null()).unwrap_or(true) {
                    return Ok(json!({"error": "target_ref is required: the drop-target ref number from the last snapshot."}));
                }
                let Some(ref_index) = ref_arg(ref_raw) else {
                    return Ok(int_arg_error("ref"));
                };
                let Some(target_index) = ref_arg(target_raw) else {
                    return Ok(json!({"error": "target_ref must be the integer ref number from the latest snapshot.", "code": "invalid_arg"}));
                };
                Ok(run_action("drag", drag_impl(ref_index, target_index)))
            }
            "press" => {
                // Python's validate checks the ref first, then the key.
                let ref_raw = args.get("ref");
                if ref_raw.map(|v| v.is_null()).unwrap_or(true)
                    || ref_raw.and_then(|v| v.as_str()) == Some("")
                {
                    return Ok(missing_ref_error("press"));
                }
                let Some(ref_index) = ref_arg(ref_raw) else {
                    return Ok(int_arg_error("ref"));
                };
                let key = or_empty(args, "key").trim().to_string();
                if key.is_empty() {
                    return Ok(json!({"error": "key is required for press, for example 'Enter' or 'Escape'."}));
                }
                Ok(run_action("press", press_impl(&key, Some(ref_index))))
            }
            // Detach only: forget the active tab and snapshot; never close the user's browser.
            "close" => Ok(close_impl()),
            _ => unreachable!("validated above"),
        }
    }
}

// ---------------------------------------------------------------------------
// argument helpers (port of browser_dispatch.py)
// ---------------------------------------------------------------------------

/// Python `str(value or "")` for the scalar shapes the browser args carry.
fn scalar_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".to_string()
            } else {
                String::new()
            }
        }
        Some(Value::Number(n)) => {
            if n.as_f64().map(|f| f == 0.0).unwrap_or(false) {
                String::new()
            } else {
                n.to_string()
            }
        }
        Some(_) => String::new(),
    }
}

fn or_empty(args: &Value, key: &str) -> String {
    scalar_string(args.get(key))
}

/// Python `_int_arg`: a whole number (int, integral float, or integer string), else None.
fn int_arg(val: Option<&Value>) -> Option<i64> {
    match val {
        None | Some(Value::Null) => None,
        Some(Value::Bool(_)) => None,
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Some(i)
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).ok()
            } else {
                let f = n.as_f64()?;
                if f.is_finite() && f.fract() == 0.0 {
                    Some(f as i64)
                } else {
                    None
                }
            }
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                t.parse::<i64>().ok()
            }
        }
        _ => None,
    }
}

/// Parses a snapshot ref as an integer or compact `@eN` / `eN` identifier.
pub(super) fn ref_arg(val: Option<&Value>) -> Option<i64> {
    if let Some(n) = int_arg(val) {
        return Some(n);
    }
    let s = val?.as_str()?.trim();
    let rest = s
        .strip_prefix("@e")
        .or_else(|| s.strip_prefix("@E"))
        .or_else(|| s.strip_prefix('e'))
        .or_else(|| s.strip_prefix('E'))?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<i64>().ok()
}

fn missing_ref_error(action: &str) -> Value {
    json!({
        "error": format!("browser {action} requires ref from the latest snapshot."),
        "code": "invalid_arg", "tool": "browser"
    })
}

/// Python `_int_arg_error(field)`.
fn int_arg_error(field: &str) -> Value {
    let message = match field {
        "limit" => "limit must be a whole number, for example 4000.",
        "amount" => "amount must be a whole number, for example 600.",
        "index" => "index must be a whole number, for example 1.",
        _ => "ref must be the integer ref number from the latest snapshot.",
    };
    json!({"error": message, "code": "invalid_arg"})
}

/// `args.get(key) in (None, "")` → default; otherwise `_int_arg` or the invalid_arg error.
fn optional_int(args: &Value, key: &str, default: i64, field: &str) -> Result<i64, Value> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) if s.is_empty() => Ok(default),
        Some(v) => match int_arg(Some(v)) {
            Some(i) => Ok(i),
            None => Err(int_arg_error(field)),
        },
    }
}

/// Python `str(args.get("tab") or args.get("url") or args.get("query") or "")`.
fn tab_target_arg(args: &Value) -> String {
    for key in ["tab", "url", "query"] {
        let v = or_empty(args, key);
        if !v.is_empty() {
            return v;
        }
    }
    String::new()
}

fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn run_action(action: &str, res: Result<Value, String>) -> Value {
    match res {
        Ok(v) => v,
        Err(e) => json!({"error": format!("browser {action} failed: {e}")}),
    }
}

// ---------------------------------------------------------------------------
// URL validation (port of browser.py normalize_http_url / browser_dispatch._open_instead)
// ---------------------------------------------------------------------------

fn scheme_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z][A-Za-z0-9+.-]*):").expect("scheme regex"))
}

fn domain_like_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9-]+)+(?:[:/?#].*)?$")
            .expect("domain regex")
    })
}

fn local_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(file:|[a-zA-Z]:[\\/]|\\\\|/)").expect("local path regex"))
}

fn has_netloc(text: &str, scheme: &str) -> bool {
    let rest = &text[scheme.len() + 1..];
    let Some(after) = rest.strip_prefix("//") else {
        return false;
    };
    let authority = after
        .split(|c| c == '/' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    !authority.is_empty()
}

/// Auto-prepend https:// to bare domains; strictly reject dangerous non-http(s) schemes.
fn normalize_http_url(raw: &str) -> (Option<String>, Option<String>) {
    let text = raw.trim();
    let generic = || Some("open needs an http(s) url.".to_string());
    if text.is_empty() {
        return (None, generic());
    }
    if text.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return (None, generic());
    }
    if let Ok(Some(caps)) = scheme_re().captures(text) {
        let scheme = caps
            .get(1)
            .map(|m| m.as_str().to_lowercase())
            .unwrap_or_default();
        if scheme == "http" || scheme == "https" {
            if !has_netloc(text, &scheme) {
                return (None, generic());
            }
            return (Some(text.to_string()), None);
        }
        return (
            None,
            Some(format!(
                "open needs an http(s) url (scheme '{scheme}:' is not allowed)."
            )),
        );
    }
    if domain_like_re().is_match(text).unwrap_or(false) && !text.contains(' ') {
        return (Some(format!("https://{text}")), None);
    }
    (None, generic())
}

/// What to call when browser open is handed something that is not http(s).
fn open_instead(raw: &str) -> String {
    let text = raw.trim();
    if text.is_empty() {
        return "browser open needs url=<http(s) url or bare domain>. To launch an app or a local file use act(action='open', target=<app name or path>).".to_string();
    }
    if local_path_re().is_match(text).unwrap_or(false) {
        return "browser cannot open local paths. Use act(action='open', target=<path>) to open it in its app, or files(action='read', path=<path>) to read the text here.".to_string();
    }
    "Pass a full http(s) url or a bare domain (example.com). To launch a local app or file use act(action='open', target=<app name or path>).".to_string()
}

// ---------------------------------------------------------------------------
// percent encoding helpers
// ---------------------------------------------------------------------------

fn percent_encode(s: &str, plus_space: bool, keep_slash: bool) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b'/' if keep_slash => out.push('/'),
            b' ' if plus_space => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Query for Chrome's `PUT /json/new?{url}`: Chrome takes the query as the URL, so keep it
/// readable and only escape what would break the request line or the URL itself.
fn encode_new_tab_query(url: &str) -> String {
    let mut out = String::new();
    for &b in url.as_bytes() {
        match b {
            b' ' => out.push_str("%20"),
            b'#' => out.push_str("%23"),
            0x21..=0x7E => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn new_tab_endpoint(base: &str, url: &str) -> String {
    let base = base.trim_end_matches('/');
    if url.is_empty() {
        format!("{base}/json/new")
    } else {
        format!("{base}/json/new?{}", encode_new_tab_query(url))
    }
}

// ---------------------------------------------------------------------------
// session state (active tab + last snapshot, mirrors BrowserSession fields)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct SessionState {
    active_tab: Option<String>,
    snapshot_url: Option<String>,
    snapshot_labels: Vec<String>,
    /// One flag per snapshot ref: false once an action consumed that ref (Python `_drop_ref`).
    snapshot_live: Vec<bool>,
    /// Optional CDP `backendDOMNodeId` for AXTree refs (pierces Shadow DOM).
    snapshot_backend_nodes: Vec<Option<i64>>,
}

fn state() -> &'static Mutex<SessionState> {
    static STATE: OnceLock<Mutex<SessionState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(SessionState::default()))
}

fn lock_state() -> std::sync::MutexGuard<'static, SessionState> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

fn current_active() -> Option<String> {
    lock_state().active_tab.clone()
}

fn set_active(id: Option<String>) {
    lock_state().active_tab = id.filter(|s| !s.is_empty());
}

fn clear_snapshot() {
    let mut st = lock_state();
    st.snapshot_url = None;
    st.snapshot_labels.clear();
    st.snapshot_live.clear();
    st.snapshot_backend_nodes.clear();
}

#[cfg(test)]
fn set_snapshot(url: String, labels: Vec<String>) {
    let nodes = vec![None; labels.len()];
    set_snapshot_with_nodes(url, labels, nodes);
}

fn set_snapshot_with_nodes(url: String, labels: Vec<String>, backend_nodes: Vec<Option<i64>>) {
    let mut st = lock_state();
    st.snapshot_url = Some(url);
    st.snapshot_live = vec![true; labels.len()];
    st.snapshot_labels = labels;
    st.snapshot_backend_nodes = backend_nodes;
}

fn backend_node_for_ref(index: i64) -> Option<i64> {
    if index < 0 {
        return None;
    }
    lock_state()
        .snapshot_backend_nodes
        .get(index as usize)
        .copied()
        .flatten()
}

/// Python `_drop_ref`: mark ref consumed before dispatch so an ambiguous outcome cannot replay it.
/// Keeps `snapshot_backend_nodes` intact until `clear_snapshot()` so in-flight post-dispatch reads
/// (`focus_ref`, `focus_select_ref`, `read_value`) still resolve Shadow-DOM elements.
fn drop_ref(index: i64) {
    if index < 0 {
        return;
    }
    let mut st = lock_state();
    if let Some(slot) = st.snapshot_live.get_mut(index as usize) {
        *slot = false;
    }
    if let Some(slot) = st.snapshot_labels.get_mut(index as usize) {
        slot.clear();
    }
}

// ---------------------------------------------------------------------------
// PowerShell bridge (port of screen.rs / desktop_input.py `_ps_file`)
// ---------------------------------------------------------------------------

