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

pub struct Browser;

impl Tool for Browser {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "browser", "description": "Browser page & web forms: tabs (list), switch_tab (switch directly by name — no tabs first), close_tab, new_tab, open, read (extract page text: อ่านหน้านี้ให้ดู), snapshot (scan interactive buttons/inputs/links & ref numbers on the page), scroll, media_tab (control music/video in a tab directly — no tabs first), close (close/detach browser automation), and click/fill/type/press/select on web form elements (fill = กรอกฟอร์ม/ชื่อผู้ใช้ — never look first).", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["back", "check", "click", "close", "close_tab", "drag", "fill", "forward", "hover", "media_tab", "new_tab", "open", "press", "read", "reload", "scroll", "select", "snapshot", "switch_tab", "tabs", "type", "upload"]}, "url": {"type": "STRING"}, "tab": {"type": "STRING"}, "browser": {"type": "STRING"}, "ref": {"type": "INTEGER"}, "target_ref": {"type": "INTEGER"}, "key": {"type": "STRING"}, "text": {"type": "STRING"}, "direction": {"type": "STRING", "enum": ["up", "down", "top", "bottom"]}, "amount": {"type": "INTEGER"}, "media_action": {"type": "STRING", "enum": ["list_tracks", "mute", "next", "pause", "pick_track", "play", "previous", "search_in_tab", "seek", "status", "toggle", "unmute", "volume_down", "volume_up"]}, "seek": {"type": "STRING"}, "query": {"type": "STRING"}, "index": {"type": "INTEGER"}, "site": {"type": "STRING", "enum": ["youtube", "spotify", "auto"]}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Browser pages, tabs, media tabs, and web forms: switch_tab/close_tab/new_tab/media_tab act directly (never call tabs first); read = show article/page text (อ่านหน้านี้ให้ดู); snapshot = scan interactive buttons/inputs/links & refs (สแกนปุ่ม/ช่องกรอกบนหน้าเว็บ); close = close/detach automated browser; fill = enter text into a web form (never look first). Typing into a non-web app/email uses act(type)."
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
                let raw = or_empty(args, "url").trim().to_string();
                let (url, uerr) = normalize_http_url(&raw);
                let Some(url) = url else {
                    let msg = uerr.unwrap_or_else(|| "open needs an http(s) url.".to_string());
                    return Ok(json!({"error": format!("{msg} {}", open_instead(&raw))}));
                };
                Ok(run_action("open", open_impl(&url)))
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
                let raw = or_empty(args, "url").trim().to_string();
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
                Ok(run_action("new_tab", new_tab_impl(&tab_url)))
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
                let Some(ref_index) = int_arg(ref_raw) else {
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
                let Some(ref_index) = int_arg(ref_raw) else {
                    return Ok(int_arg_error("ref"));
                };
                let Some(target_index) = int_arg(target_raw) else {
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
                let Some(ref_index) = int_arg(ref_raw) else {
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

#[allow(dead_code)]
#[derive(Default)]
struct SessionState {
    active_tab: Option<String>,
    snapshot_url: Option<String>,
    snapshot_labels: Vec<String>,
    /// One flag per snapshot ref: false once an action consumed that ref (Python `_drop_ref`).
    snapshot_live: Vec<bool>,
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
}

fn set_snapshot(url: String, labels: Vec<String>) {
    let mut st = lock_state();
    st.snapshot_url = Some(url);
    st.snapshot_live = vec![true; labels.len()];
    st.snapshot_labels = labels;
}

/// Python `_drop_ref`: remove one ref before dispatch so an ambiguous outcome cannot replay it.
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

const PS_UTF8_PREAMBLE: &str = "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n";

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
    format!("hark-browser-ps-{}-{}-{}", std::process::id(), n, nanos)
}

/// Bases tried in order: `HARK_PS_TMP`, the crate's `target/tmp`, then the OS temp dir
/// (this host's system temp dir can refuse writes from the cargo test binary).
fn scratch_candidates() -> Vec<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("HARK_PS_TMP") {
        if !v.is_empty() {
            bases.push(PathBuf::from(v));
        }
    }
    bases.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp"),
    );
    bases.push(std::env::temp_dir());
    bases
}

fn make_scratch_dir() -> Result<PathBuf, String> {
    let name = unique_scratch_name();
    let mut last_err = String::new();
    for base in scratch_candidates() {
        let dir = base.join(&name);
        match std::fs::create_dir_all(&dir) {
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

fn run_ps_process(argv: &[String], timeout_s: f64, temp_dir: Option<&Path>) -> Result<PsRun, String> {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = temp_dir {
        // The child's %TEMP% points at our own writable scratch dir.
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

fn ps_json(script_body: &str, payload: &Value, timeout_s: f64) -> Result<Value, String> {
    let dir = make_scratch_dir()?;
    let res = ps_json_in(&dir, script_body, payload, timeout_s);
    let _ = std::fs::remove_dir_all(&dir);
    res
}

fn ps_json_in(dir: &Path, script_body: &str, payload: &Value, timeout_s: f64) -> Result<Value, String> {
    let ps1 = dir.join("run.ps1");
    let argf = dir.join("args.json");
    let text = with_utf8_preamble(script_body);
    let mut bytes = Vec::with_capacity(text.len() + 3);
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(text.as_bytes());
    std::fs::write(&ps1, bytes).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    let args_json =
        serde_json::to_string(payload).map_err(|e| format!("PowerShell launch failed: {e}"))?;
    std::fs::write(&argf, args_json.as_bytes())
        .map_err(|e| format!("PowerShell launch failed: {e}"))?;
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
    let run = run_ps_process(&argv, timeout_s, Some(dir))?;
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

/// One HTTP call to the CDP `/json` endpoints (GET /json/list, GET /json/close/<id>,
/// GET /json/activate/<id>, PUT /json/new?<url>).
const HTTP_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
$method = [string]$cfg.method
$url = [string]$cfg.url
$timeout = 10
if ($null -ne $cfg.timeout) { $timeout = [int]$cfg.timeout }
try {
  $resp = Invoke-WebRequest -UseBasicParsing -Uri $url -Method $method -TimeoutSec $timeout
  $body = $resp.Content
  if ($body -is [byte[]]) { $body = [System.Text.Encoding]::UTF8.GetString($body) }
  @{ ok = $true; status = [int]$resp.StatusCode; body = [string]$body } | ConvertTo-Json -Compress
} catch {
  @{ ok = $false; error = [string]$_.Exception.Message } | ConvertTo-Json -Compress
}
"#;

fn http_request(method: &str, url: &str) -> Result<String, String> {
    let payload = json!({"method": method, "url": url, "timeout": 10});
    let out = ps_json(HTTP_PS, &payload, 20.0)?;
    if out.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(out
            .get("body")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string())
    } else {
        let err = out
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("request failed");
        Err(cap_chars(err.trim(), 300))
    }
}

// ---------------------------------------------------------------------------
// CDP endpoint + target listing (HTTP)
// ---------------------------------------------------------------------------

fn cdp_base() -> Result<String, String> {
    match std::env::var("HARK_BROWSER_CDP_URL") {
        Ok(v) if !v.trim().is_empty() => Ok(v.trim().trim_end_matches('/').to_string()),
        Ok(_) => Err("browser CDP endpoint is not configured (HARK_BROWSER_CDP_URL is empty)".to_string()),
        Err(_) => Ok("http://127.0.0.1:9222".to_string()),
    }
}

fn page_targets(arr: &[Value]) -> Vec<Value> {
    arr.iter()
        .filter(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
        .cloned()
        .collect()
}

fn list_targets(base: &str) -> Result<Vec<Value>, String> {
    let body = http_request("GET", &format!("{base}/json/list"))?;
    let v: Value = serde_json::from_str(body.trim())
        .map_err(|e| format!("unexpected /json/list response: {e}"))?;
    let arr = v.as_array().cloned().unwrap_or_default();
    Ok(page_targets(&arr))
}

fn active_or_first(targets: &[Value]) -> Result<Value, String> {
    if targets.is_empty() {
        return Err("no open browser tab (no CDP page targets); use browser action='new_tab' first".to_string());
    }
    if let Some(id) = current_active() {
        if let Some(t) = targets.iter().find(|t| t["id"].as_str() == Some(id.as_str())) {
            return Ok(t.clone());
        }
    }
    Ok(targets[0].clone())
}

fn tab_rows(targets: &[Value]) -> Vec<Value> {
    targets
        .iter()
        .map(|t| {
            json!({
                "id": t.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                "url": t.get("url").and_then(|v| v.as_str()).unwrap_or(""),
                "title": t.get("title").and_then(|v| v.as_str()).unwrap_or(""),
            })
        })
        .collect()
}

/// The tab to treat as active: the remembered one when still open, else the first page.
fn resolve_active_id(rows: &[Value], preferred: Option<&str>) -> String {
    if let Some(p) = preferred {
        if let Some(r) = rows.iter().find(|r| r["id"].as_str() == Some(p)) {
            return r["id"].as_str().unwrap_or("").to_string();
        }
    }
    rows.first()
        .and_then(|r| r["id"].as_str())
        .unwrap_or("")
        .to_string()
}

enum TabMatch {
    One(Value),
    Ambiguous(Vec<Value>),
    None,
}

/// Resolve a tab target: exact id first, then a case-insensitive title/url keyword.
fn resolve_tab(rows: &[Value], target: &str, url_only: bool) -> TabMatch {
    let t = target.trim();
    if !t.is_empty() {
        if let Some(row) = rows.iter().find(|r| r["id"].as_str() == Some(t)) {
            return TabMatch::One(row.clone());
        }
    }
    let needle = t.to_lowercase();
    let matches: Vec<Value> = rows
        .iter()
        .filter(|r| {
            let url_hit = r["url"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .contains(&needle);
            let title_hit = !url_only
                && r["title"]
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&needle);
            url_hit || title_hit
        })
        .cloned()
        .collect();
    match matches.len() {
        0 => TabMatch::None,
        1 => TabMatch::One(matches[0].clone()),
        _ => TabMatch::Ambiguous(
            matches
                .iter()
                .map(|r| json!({"id": r["id"], "title": r["title"], "url": r["url"]}))
                .collect(),
        ),
    }
}

// ---------------------------------------------------------------------------
// HTTP-backed tab actions
// ---------------------------------------------------------------------------

fn tabs_impl() -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let rows = tab_rows(&targets);
    let active_id = resolve_active_id(&rows, current_active().as_deref());
    if !active_id.is_empty() {
        set_active(Some(active_id.clone()));
    }
    let tabs: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r["id"],
                "url": r["url"],
                "title": r["title"],
                "active": r["id"].as_str() == Some(active_id.as_str()),
            })
        })
        .collect();
    let count = tabs.len();
    Ok(json!({"status": "ok", "driver": "cdp", "tabs": tabs, "count": count}))
}

fn switch_tab_impl(target: &str) -> Result<Value, String> {
    let t = target.trim();
    if t.is_empty() {
        return Ok(json!({"error": "tab id or title/domain keyword is required."}));
    }
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let rows = tab_rows(&targets);
    match resolve_tab(&rows, t, false) {
        TabMatch::One(row) => {
            let id = row["id"].as_str().unwrap_or("").to_string();
            http_request(
                "GET",
                &format!("{base}/json/activate/{}", percent_encode(&id, false, false)),
            )?;
            set_active(Some(id.clone()));
            clear_snapshot();
            Ok(json!({
                "status": "switched", "driver": "cdp", "tab_id": id,
                "url": row["url"], "title": row["title"],
            }))
        }
        TabMatch::Ambiguous(matches) => {
            Ok(json!({"error": "Tab target is ambiguous; use an exact tab id.", "matches": matches}))
        }
        TabMatch::None => Ok(json!({
            "error": format!("No matching tab found for '{t}'. Refresh the tab list and choose an open tab."),
        })),
    }
}

fn close_tab_impl(target: &str) -> Result<Value, String> {
    let t = target.trim();
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let rows = tab_rows(&targets);
    let active = current_active();
    let resolved_active = resolve_active_id(&rows, active.as_deref());
    let chosen = if t.is_empty() {
        rows.iter()
            .find(|r| r["id"].as_str() == Some(resolved_active.as_str()))
            .cloned()
    } else {
        match resolve_tab(&rows, t, true) {
            TabMatch::One(row) => Some(row),
            TabMatch::Ambiguous(_) => {
                return Ok(json!({"error": "Tab target is ambiguous; use an exact tab id from tabs()."}));
            }
            TabMatch::None => {
                return Ok(json!({
                    "error": format!("No matching tab found for '{t}'. Refresh the tab list and choose an open tab."),
                }));
            }
        }
    };
    let Some(row) = chosen else {
        return Ok(json!({
            "error": format!("No matching tab found for '{t}'. Refresh the tab list and choose an open tab."),
        }));
    };
    if rows.len() <= 1 {
        return Ok(json!({
            "error": "Cannot close the last tab; use browser action='close' to end the session.",
        }));
    }
    let id = row["id"].as_str().unwrap_or("").to_string();
    http_request(
        "GET",
        &format!("{base}/json/close/{}", percent_encode(&id, false, false)),
    )?;
    let was_active = resolved_active == id;
    if was_active {
        let remaining: Vec<&Value> = rows
            .iter()
            .filter(|r| r["id"].as_str() != Some(id.as_str()))
            .collect();
        set_active(
            remaining
                .first()
                .and_then(|r| r["id"].as_str())
                .map(|s| s.to_string()),
        );
        clear_snapshot();
    }
    Ok(json!({"status": "closed_tab", "tab_id": id, "url": row["url"]}))
}

fn new_tab_impl(url: &str) -> Result<Value, String> {
    let base = cdp_base()?;
    let endpoint = new_tab_endpoint(&base, url);
    let body = http_request("PUT", &endpoint)?;
    let trimmed = body.trim();
    let v: Value = serde_json::from_str(trimmed)
        .map_err(|_| format!("unexpected /json/new response: {}", cap_chars(trimmed, 200)))?;
    let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
    if id.is_empty() {
        return Err(format!(
            "unexpected /json/new response: {}",
            cap_chars(trimmed, 200)
        ));
    }
    set_active(Some(id.clone()));
    clear_snapshot();
    let tab_url = v
        .get("url")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            if url.is_empty() {
                "about:blank".to_string()
            } else {
                url.to_string()
            }
        });
    let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string();
    Ok(json!({"status": "opened_tab", "driver": "cdp", "tab_id": id, "url": tab_url, "title": title}))
}

// ---------------------------------------------------------------------------
// Minimal RFC6455 WebSocket client over std::net::TcpStream
// ---------------------------------------------------------------------------

struct WsUrl {
    host: String,
    port: u16,
    path: String,
}

fn parse_ws_url(raw: &str) -> Result<WsUrl, String> {
    let s = raw.trim();
    let rest = s
        .strip_prefix("ws://")
        .ok_or_else(|| format!("unsupported websocket url (only ws:// is supported): {s}"))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rfind(':') {
        Some(i)
            if i + 1 < authority.len()
                && authority[i + 1..].chars().all(|c| c.is_ascii_digit()) =>
        {
            (
                authority[..i].to_string(),
                authority[i + 1..]
                    .parse::<u16>()
                    .map_err(|_| format!("bad websocket port in {s}"))?,
            )
        }
        _ => (authority.to_string(), 80),
    };
    if host.is_empty() {
        return Err(format!("bad websocket url: {s}"));
    }
    Ok(WsUrl {
        host,
        port,
        path: path.to_string(),
    })
}

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn pseudo_random_bytes(n: usize) -> Vec<u8> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 32)
        ^ COUNTER
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    if seed == 0 {
        seed = 0x2545_F491_4F6C_DD1D;
    }
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        out.push((seed & 0xFF) as u8);
    }
    out
}

struct WsConn {
    stream: TcpStream,
}

impl WsConn {
    fn connect(url: &WsUrl, timeout: Duration) -> Result<WsConn, String> {
        let addr = (url.host.as_str(), url.port)
            .to_socket_addrs()
            .map_err(|e| format!("cannot resolve {}: {e}", url.host))?
            .next()
            .ok_or_else(|| format!("cannot resolve {}", url.host))?;
        let stream = TcpStream::connect_timeout(&addr, timeout)
            .map_err(|e| format!("websocket connect {}:{}: {e}", url.host, url.port))?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let key = base64_encode(&pseudo_random_bytes(16));
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: {}:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\r\n",
            url.path, url.host, url.port, key
        );
        let mut conn = WsConn { stream };
        conn.stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("websocket handshake write: {e}"))?;
        let mut head: Vec<u8> = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            conn.stream
                .read_exact(&mut byte)
                .map_err(|e| format!("websocket handshake read: {e}"))?;
            head.push(byte[0]);
            if head.len() >= 4 && head[head.len() - 4..] == *b"\r\n\r\n" {
                break;
            }
            if head.len() > 16 * 1024 {
                return Err("websocket handshake: response headers too large".to_string());
            }
        }
        let head_text = String::from_utf8_lossy(&head);
        let status_line = head_text.lines().next().unwrap_or("");
        if !status_line.contains(" 101") {
            return Err(format!("websocket handshake rejected: {status_line}"));
        }
        Ok(conn)
    }

    fn set_read_timeout(&self, d: Duration) {
        let _ = self.stream.set_read_timeout(Some(d));
    }

    fn read_exact_n(&mut self, n: usize) -> Result<Vec<u8>, String> {
        let mut buf = vec![0u8; n];
        self.stream
            .read_exact(&mut buf)
            .map_err(|e| format!("websocket read: {e}"))?;
        Ok(buf)
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut frame: Vec<u8> = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0F));
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | len as u8);
        } else if len <= 0xFFFF {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask = pseudo_random_bytes(4);
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.stream
            .write_all(&frame)
            .map_err(|e| format!("websocket write: {e}"))
    }

    /// Read one complete text message, answering pings and skipping pongs along the way.
    fn read_message(&mut self) -> Result<String, String> {
        let mut data: Vec<u8> = Vec::new();
        loop {
            let h = self.read_exact_n(2)?;
            let fin = h[0] & 0x80 != 0;
            let opcode = h[0] & 0x0F;
            let masked = h[1] & 0x80 != 0;
            let len = match h[1] & 0x7F {
                126 => {
                    let b = self.read_exact_n(2)?;
                    u16::from_be_bytes([b[0], b[1]]) as u64
                }
                127 => {
                    let b = self.read_exact_n(8)?;
                    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
                }
                n => n as u64,
            };
            if len > 64 * 1024 * 1024 {
                return Err("websocket frame too large".to_string());
            }
            let mask = if masked {
                Some(self.read_exact_n(4)?)
            } else {
                None
            };
            let mut payload = self.read_exact_n(len as usize)?;
            if let Some(m) = mask {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i % 4];
                }
            }
            match opcode {
                0x9 => {
                    // ping -> pong with the same payload
                    self.send_frame(0xA, &payload)?;
                    continue;
                }
                0xA => continue,
                0x8 => return Err("websocket closed by browser".to_string()),
                0x1 | 0x2 | 0x0 => {
                    data.extend_from_slice(&payload);
                    if fin {
                        return Ok(String::from_utf8_lossy(&data).into_owned());
                    }
                }
                _ => continue,
            }
        }
    }
}

fn ws_from_http(base: &str) -> Option<String> {
    let b = base.trim().trim_end_matches('/');
    if let Some(rest) = b.strip_prefix("http://") {
        Some(format!("ws://{rest}"))
    } else if let Some(rest) = b.strip_prefix("https://") {
        Some(format!("wss://{rest}"))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// CDP over WebSocket (Runtime.evaluate + a few Page commands)
// ---------------------------------------------------------------------------

const CDP_READ_TIMEOUT: Duration = Duration::from_secs(30);

struct Cdp {
    ws: WsConn,
    next_id: i64,
    events: Vec<Value>,
}

impl Cdp {
    fn new(ws: WsConn) -> Cdp {
        Cdp {
            ws,
            next_id: 0,
            events: Vec::new(),
        }
    }

    fn connect(target: &Value, base: &str, timeout: Duration) -> Result<Cdp, String> {
        let ws_url = match target.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => {
                let id = target
                    .get("id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "browser target has no id or webSocketDebuggerUrl".to_string())?;
                let ws_base = ws_from_http(base)
                    .ok_or_else(|| format!("cannot derive a websocket url from {base}"))?;
                format!("{ws_base}/devtools/page/{id}")
            }
        };
        let parsed = parse_ws_url(&ws_url)?;
        let ws = WsConn::connect(&parsed, timeout)?;
        Ok(Cdp::new(ws))
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let msg = json!({"id": id, "method": method, "params": params});
        let text = serde_json::to_string(&msg).map_err(|e| format!("CDP encode: {e}"))?;
        self.ws.set_read_timeout(CDP_READ_TIMEOUT);
        self.ws.send_frame(0x1, text.as_bytes())?;
        loop {
            let text = self.ws.read_message()?;
            let v: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if v.get("id").and_then(|i| i.as_i64()) == Some(id) {
                if let Some(err) = v.get("error") {
                    let m = err
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("unknown error");
                    return Err(format!("CDP {method} failed: {m}"));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
            // Events (and responses to other ids) are buffered for wait_any_event.
            if v.get("method").is_some() {
                self.events.push(v);
            }
        }
    }

    fn wait_any_event(&mut self, methods: &[&str], deadline: Instant) -> Result<String, String> {
        let is_wanted = |e: &Value| {
            e.get("method")
                .and_then(|m| m.as_str())
                .map(|m| methods.contains(&m))
                .unwrap_or(false)
        };
        if let Some(pos) = self.events.iter().position(is_wanted) {
            let ev = self.events.remove(pos);
            return Ok(ev["method"].as_str().unwrap_or("").to_string());
        }
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(format!("timed out waiting for {}", methods.join("/")));
            }
            self.ws.set_read_timeout(deadline - now);
            let text = self.ws.read_message()?;
            let v: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if let Some(m) = v.get("method").and_then(|m| m.as_str()) {
                if methods.contains(&m) {
                    return Ok(m.to_string());
                }
            }
            self.events.push(v);
        }
    }

    /// `Runtime.evaluate` with returnByValue; returns the JSON value of the expression.
    fn eval(&mut self, expr: &str) -> Result<Value, String> {
        let res = self.call(
            "Runtime.evaluate",
            json!({
                "expression": expr,
                "returnByValue": true,
                "awaitPromise": false,
                "userGesture": true,
            }),
        )?;
        if let Some(ex) = res.get("exceptionDetails") {
            let desc = ex
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(|d| d.as_str())
                .or_else(|| ex.get("text").and_then(|t| t.as_str()))
                .unwrap_or("evaluation failed");
            return Err(format!("page script error: {}", cap_chars(desc, 200)));
        }
        let obj = res.get("result").cloned().unwrap_or(Value::Null);
        Ok(obj.get("value").cloned().unwrap_or(Value::Null))
    }
}

// ---------------------------------------------------------------------------
// Page scripts (copied from hark/tools/browser.py)
// ---------------------------------------------------------------------------

const MAX_ELEMENTS: i64 = 80;

const ELEMENTS: &str = r#"a, button, input, select, textarea, [draggable=true], [dropzone], [data-drop], [data-dropzone], [data-drop-target], .dropzone, [class*="dropzone"], [ondrop], [ondragover], [role=button], [role=link], [role=tab], [role=menuitem], [role=option], [role=combobox], [role=switch], [role=checkbox], [role=radio], [contenteditable=true]"#;

const SNAPSHOT_JS: &str = r#"({selector, maxRows, startRef}) => {
  document.querySelectorAll('[data-hark-ref]').forEach(el => el.removeAttribute('data-hark-ref'));
  const nodes = Array.from(document.querySelectorAll(selector));
  const candidates = [];
  for (let i = 0; i < nodes.length; i++) {
    const el = nodes[i];
    const tag = (el.tagName || '').toLowerCase();
    const inputType = tag === 'input' ? (el.type || '').toLowerCase() : '';
    const isFile = inputType === 'file';
    if (!isFile) {
      const style = window.getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') continue;
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) continue;
    }
    let name = (el.getAttribute('aria-label') || el.innerText || '').trim();
    if (!name) name = (el.getAttribute('placeholder') || el.getAttribute('name') || el.getAttribute('title') || '').trim();
    name = name.replace(/\s+/g, ' ').slice(0, 120);
    if (!name && !isFile && tag !== 'input' && tag !== 'textarea' && tag !== 'select') continue;
    let prio = 2;
    if (el.matches('a#video-title, h1 a, h2 a, h3 a, article a, main a, [role="main"] a, ytd-video-renderer a#video-title, ytd-compact-video-renderer a')) {
      prio = 0;
    } else if (tag === 'input' || tag === 'textarea' || tag === 'select' || el.isContentEditable) {
      prio = 1;
    } else if (el.closest('main, [role="main"], article, #contents')) {
      prio = 1;
    }
    candidates.push({el, tag, name, prio, idx: i, inputType});
  }
  candidates.sort((a, b) => (a.prio - b.prio) || (a.idx - b.idx));
  const picked = candidates.slice(0, maxRows);
  const out = [];
  for (let i = 0; i < picked.length; i++) {
    const c = picked[i];
    const ref = startRef + i;
    c.el.setAttribute('data-hark-ref', String(ref));
    const role = (c.el.getAttribute('role') || '').toLowerCase();
    const ariaChecked = c.el.getAttribute('aria-checked') || '';
    const effective = (c.inputType === 'checkbox' || c.inputType === 'radio')
      ? c.inputType
      : ((role === 'switch' || role === 'checkbox' || role === 'radio') ? role : '');
    const row = {ref, tag: c.tag, name: c.name};
    if (effective) {
      row.type = effective;
      if (typeof c.el.checked === 'boolean') row.checked = c.el.checked;
      else if (ariaChecked === 'true' || ariaChecked === 'false') row.checked = ariaChecked === 'true';
    } else if (c.inputType === 'file') {
      row.type = 'file';
      if (c.el.accept) row.accept = String(c.el.accept).slice(0, 120);
      if (c.el.multiple) row.multiple = true;
    }
    out.push(row);
  }
  return out;
}"#;

const VISIBLE_TEXT_JS: &str = r#"() => {
  const start = document.body || document.documentElement;
  let out = '';
  const stack = [start];
  while (stack.length) {
    const cur = stack.pop();
    if (typeof cur === 'string') { out += cur; continue; }
    const kids = cur === start ? cur.childNodes : (cur.shadowRoot || cur).childNodes;
    for (let i = kids.length - 1; i >= 0; i--) {
      const n = kids[i];
      if (n.nodeType === 3) { stack.push(n.textContent); continue; }
      if (n.nodeType !== 1) continue;
      const cs = getComputedStyle(n);
      const rect = n.getBoundingClientRect();
      if (cs.display === 'none' || cs.visibility === 'hidden' || (rect.width === 0 && rect.height === 0)) continue;
      if (n.tagName === 'SCRIPT' || n.tagName === 'STYLE') continue;
      const block = cs.display === 'block' || cs.display === 'flex' || cs.display === 'grid' || cs.display === 'list-item';
      if (block) stack.push(String.fromCharCode(10));
      stack.push(n.shadowRoot || n);
    }
  }
  return out;
}"#;

const PAGE_INFO_JS: &str = "({url: String(location.href || ''), title: String(document.title || '')})";
const IFRAME_COUNT_JS: &str = "document.querySelectorAll('iframe').length";
const AUDIBLE_JS: &str = "(() => { const m = document.querySelector('video, audio'); return !!(m && !m.paused); })()";
const MEDIA_LEVEL_JS: &str = "(() => { const v = document.querySelector('video, audio'); return v ? {volume: v.volume, muted: !!v.muted} : null; })()";

const MEDIA_ACTIONS: [&str; 14] = [
    "list_tracks",
    "mute",
    "next",
    "pause",
    "pick_track",
    "play",
    "previous",
    "search_in_tab",
    "seek",
    "status",
    "toggle",
    "unmute",
    "volume_down",
    "volume_up",
];

/// hark/tools/browser.py `_MEDIA_SELECTOR_DEFAULTS` (the Forge adapter overrides are not
/// available to the Rust core; the defaults are used).
fn media_selectors() -> Value {
    json!({
        "list_tracks": "a#video-title, ytd-compact-video-renderer a#thumbnail, [data-testid=\"tracklist-row\"]",
        "pick_track": "a#video-title, ytd-compact-video-renderer a#video-title, [data-testid=\"tracklist-row\"] button",
        "next_button": ".ytp-next-button, [data-testid=\"control-button-skip-forward\"]",
        "prev_button": ".ytp-prev-button, [data-testid=\"control-button-skip-back\"]",
    })
}

const MEDIA_JS_TEMPLATE: &str = r#"(() => { const p = __PAYLOAD__; const sel = p.selectors || {}; const v = document.querySelector('video, audio'); if (p.action === 'list_tracks') { const els = Array.from(document.querySelectorAll(sel.list_tracks || 'a#video-title')); const items = els.slice(0, 12).map((el, i) => ({index: i+1, title: (el.getAttribute('title') || el.innerText || '').trim().slice(0, 100)})).filter(x => x.title); return {ok: true, tracks: items, title: document.title}; } if (p.action === 'pick_track') { const els = Array.from(document.querySelectorAll(sel.pick_track || 'a#video-title')); let target = null; if (p.query) { const q = p.query.toLowerCase(); target = els.find(el => ((el.getAttribute('title')||el.innerText||'').toLowerCase()).includes(q)); } if (!target) target = els[Math.max(0, (p.index || 1) - 1)]; if (!target) return {ok: false, error: 'No matching track in tab.'}; target.click(); return {ok: true, picked: (target.getAttribute('title') || target.innerText || '').trim().slice(0, 100)}; } if (p.action === 'next') { const b = document.querySelector(sel.next_button || '.ytp-next-button'); if (!b) return {ok: false, error: 'No next button found in tab.'}; b.click(); return {ok: true, action: 'next'}; } if (p.action === 'previous') { const b = document.querySelector(sel.prev_button || '.ytp-prev-button'); if (!b) return {ok: false, error: 'No previous button found in tab.'}; b.click(); return {ok: true, action: 'previous'}; } if (!v) return {ok: false, error: 'No video/audio element found in tab.', title: document.title}; if (p.action === 'play') v.play(); else if (p.action === 'pause') v.pause(); else if (p.action === 'toggle') { if (v.paused) v.play(); else v.pause(); } else if (p.action === 'seek') { const nextT = p.mode === 'delta' ? (v.currentTime + p.seconds) : p.seconds; v.currentTime = Math.max(0, Math.min(v.duration || nextT, nextT)); } else if (p.action === 'mute') v.muted = true; else if (p.action === 'unmute') v.muted = false; else if (p.action === 'volume_down') { v.muted = false; v.volume = Math.max(0, Math.min(1, (v.volume || 0) - 0.1)); } else if (p.action === 'volume_up') { v.muted = false; v.volume = Math.max(0, Math.min(1, (v.volume || 0) + 0.1)); } return {ok: true, title: document.title, paused: v.paused, muted: !!v.muted, volume: Math.round((v.volume || 0) * 100) / 100, currentTime: Math.round(v.currentTime || 0), duration: Math.round(v.duration || 0)}; })()"#;

// ---------------------------------------------------------------------------
// read / snapshot shaping (pure)
// ---------------------------------------------------------------------------

/// Port of `BrowserSession.read` head/tail capping.
fn clip_read_text(raw: &str, limit: i64) -> (String, usize, bool) {
    let cap = if limit == 0 { 4000 } else { limit }.clamp(200, 16000) as usize;
    let chars = raw.chars().count();
    if chars <= cap {
        return (raw.to_string(), chars, false);
    }
    let cut = cap - 28;
    let head = ((cut * 2) / 3).max(1);
    let tail = (cut - head).max(1);
    let head_str: String = raw.chars().take(head).collect();
    let tail_str: String = raw
        .chars()
        .skip(chars.saturating_sub(tail))
        .collect();
    let omitted = chars - head - tail;
    let clipped = format!("{head_str}\n\u{2026}[{omitted} chars omitted]\u{2026}\n{tail_str}");
    (clipped, chars, true)
}

fn snapshot_expr(max_rows: i64) -> String {
    let call_args = json!({"selector": ELEMENTS, "maxRows": max_rows, "startRef": 0});
    format!("({SNAPSHOT_JS})({call_args})")
}

/// Port of the snapshot row re-indexing: refs are 0..n in row order, names capped at 120
/// chars, optional type/checked/accept/multiple carried through.
fn shape_snapshot_rows(val: &Value, max_rows: usize) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    let Some(items) = val.as_array() else {
        return rows;
    };
    for item in items {
        if rows.len() >= max_rows {
            break;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let actual_ref = rows.len();
        let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let label: String = name.chars().take(120).collect();
        let mut row = serde_json::Map::new();
        row.insert("ref".to_string(), json!(actual_ref));
        row.insert(
            "tag".to_string(),
            json!(obj.get("tag").and_then(|v| v.as_str()).unwrap_or("")),
        );
        row.insert("name".to_string(), json!(label));
        if let Some(t) = obj.get("type") {
            if !t.is_null() {
                row.insert("type".to_string(), t.clone());
            }
        }
        if let Some(c) = obj.get("checked") {
            if !c.is_null() {
                row.insert("checked".to_string(), json!(truthy(c)));
            }
        }
        if let Some(a) = obj.get("accept") {
            if let Some(s) = a.as_str() {
                if !s.is_empty() {
                    row.insert("accept".to_string(), json!(s.chars().take(120).collect::<String>()));
                }
            }
        }
        if obj.get("multiple").map(truthy).unwrap_or(false) {
            row.insert("multiple".to_string(), json!(true));
        }
        rows.push(Value::Object(row));
    }
    rows
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

// ---------------------------------------------------------------------------
// WebSocket-backed actions
// ---------------------------------------------------------------------------

fn page_info(cdp: &mut Cdp) -> Result<(String, String), String> {
    let v = cdp.eval(PAGE_INFO_JS)?;
    Ok((
        v.get("url").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    ))
}

/// Navigate one target and wait for DOMContentLoaded (cross-document navigations only).
fn navigate_target(base: &str, target: &Value, url: &str, timeout: Duration) -> Result<Cdp, String> {
    let mut cdp = Cdp::connect(target, base, Duration::from_secs(5))?;
    cdp.call("Page.enable", json!({}))?;
    let res = cdp.call("Page.navigate", json!({"url": url}))?;
    if let Some(err) = res.get("errorText").and_then(|v| v.as_str()) {
        if !err.is_empty() {
            return Err(format!("navigation failed: {err}"));
        }
    }
    let cross_doc = res.get("loaderId").map(|v| !v.is_null()).unwrap_or(false);
    if cross_doc {
        cdp.wait_any_event(&["Page.domContentEventFired"], Instant::now() + timeout)?;
    }
    Ok(cdp)
}

fn open_impl(url: &str) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let id = target["id"].as_str().unwrap_or("").to_string();
    clear_snapshot();
    let mut cdp = navigate_target(&base, &target, url, Duration::from_secs(20))?;
    set_active(Some(id));
    let (u, title) = page_info(&mut cdp)?;
    Ok(json!({"status": "opened", "url": u, "title": title}))
}

fn read_impl(limit: i64) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    let (url, title) = page_info(&mut cdp)?;
    let text_val = cdp.eval(&format!("({VISIBLE_TEXT_JS})()"))?;
    let raw = text_val.as_str().unwrap_or("").trim().to_string();
    let (clipped, chars, truncated) = clip_read_text(&raw, limit);
    let iframes = cdp
        .eval(IFRAME_COUNT_JS)
        .ok()
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let mut out = json!({
        "status": "ok", "url": url, "title": title, "text": clipped, "chars": chars,
        "frames": if raw.is_empty() { 0 } else { 1 },
    });
    if truncated {
        out["truncated"] = json!(true);
    }
    if iframes > 0 {
        out["iframes_skipped"] = json!(iframes);
    }
    Ok(out)
}

fn snapshot_impl(limit: i64) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    clear_snapshot();
    let (url, title) = page_info(&mut cdp)?;
    if url.is_empty() || url == "about:blank" {
        return Ok(json!({
            "status": "snapshot", "url": url, "title": title, "count": 0, "elements": [],
            "note": "no page is open (about:blank); run browser action='open' with a URL first",
        }));
    }
    let max_rows = limit.clamp(1, MAX_ELEMENTS);
    let rows_val = cdp.eval(&snapshot_expr(max_rows))?;
    let rows = shape_snapshot_rows(&rows_val, max_rows as usize);
    let labels: Vec<String> = rows
        .iter()
        .map(|r| r["name"].as_str().unwrap_or("").to_string())
        .collect();
    set_snapshot(url.clone(), labels);
    let iframes = cdp
        .eval(IFRAME_COUNT_JS)
        .ok()
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let count = rows.len();
    let mut out = json!({
        "status": "snapshot", "url": url, "title": title, "count": count, "elements": rows,
    });
    if iframes > 0 {
        out["iframes_skipped"] = json!(iframes);
    }
    Ok(out)
}

fn scroll_impl(direction: &str, amount: i64) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    let d = direction.trim().to_lowercase();
    let d = if d.is_empty() { "down".to_string() } else { d };
    let amt = if amount == 0 { 600 } else { amount.abs() };
    let js = if d == "top" {
        "(() => { window.scrollTo(0, 0); return String(location.href || ''); })()".to_string()
    } else if d == "bottom" {
        "(() => { window.scrollTo(0, document.body ? document.body.scrollHeight : 0); return String(location.href || ''); })()".to_string()
    } else {
        let dy = if d == "up" { -amt } else { amt };
        format!("(() => {{ window.scrollBy(0, {dy}); return String(location.href || ''); }})()")
    };
    let url = cdp.eval(&js)?.as_str().unwrap_or("").to_string();
    Ok(json!({"status": "scrolled", "direction": d, "url": url}))
}

fn history_impl(forward: bool) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    clear_snapshot();
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    let (before_url, _) = page_info(&mut cdp)?;
    let hist = cdp.call("Page.getNavigationHistory", json!({}))?;
    let idx = hist.get("currentIndex").and_then(|v| v.as_i64()).unwrap_or(0);
    let entries = hist
        .get("entries")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let new_idx = if forward { idx + 1 } else { idx - 1 };
    let status = if forward { "forward" } else { "back" };
    if new_idx < 0 || new_idx as usize >= entries.len() {
        return Ok(json!({
            "status": status, "url": before_url, "navigated": false, "snapshot_consumed": true,
        }));
    }
    let entry_id = entries[new_idx as usize]
        .get("id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    cdp.call("Page.navigateToHistoryEntry", json!({"entryId": entry_id}))?;
    drop(cdp);
    std::thread::sleep(Duration::from_millis(250));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut fresh = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    loop {
        match page_info(&mut fresh) {
            Ok((u, t)) => {
                if u != before_url || Instant::now() >= deadline {
                    return Ok(json!({
                        "status": status, "url": u, "title": t, "navigated": true,
                        "snapshot_consumed": true,
                    }));
                }
            }
            Err(e) => {
                if Instant::now() >= deadline {
                    return Err(format!("history navigation did not settle: {e}"));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn reload_impl() -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    clear_snapshot();
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    cdp.call("Page.enable", json!({}))?;
    cdp.call("Page.reload", json!({}))?;
    let waited = cdp.wait_any_event(&["Page.domContentEventFired"], Instant::now() + Duration::from_secs(20));
    if waited.is_err() {
        // The read may have timed out mid-frame; read the page info on a fresh connection.
        std::thread::sleep(Duration::from_millis(250));
        let mut fresh = Cdp::connect(&target, &base, Duration::from_secs(5))?;
        let (u, t) = page_info(&mut fresh)?;
        return Ok(json!({"status": "reloaded", "url": u, "title": t, "snapshot_consumed": true}));
    }
    let (u, t) = page_info(&mut cdp)?;
    Ok(json!({"status": "reloaded", "url": u, "title": t, "snapshot_consumed": true}))
}

// ---------------------------------------------------------------------------
// media_tab (port of BrowserSession.media_tab)
// ---------------------------------------------------------------------------

/// Parse '+30', '-15', '120', or '2:15' into ('delta'|'abs', seconds).
fn parse_seek_delta(seek: &str) -> Result<(String, f64), String> {
    const BAD: &str = "seek must be a time such as '+30', '-15', '120', or '2:15'.";
    let s = seek.trim().to_lowercase();
    let s = s.trim_end_matches('s');
    if s.is_empty() {
        return Ok(("delta".to_string(), 0.0));
    }
    let first = s.chars().next().unwrap_or(' ');
    if first == '+' || first == '-' {
        return match s.parse::<f64>() {
            Ok(v) => Ok(("delta".to_string(), v)),
            Err(_) => Err(BAD.to_string()),
        };
    }
    if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        let mut nums: Vec<f64> = Vec::with_capacity(parts.len());
        for p in &parts {
            match p.trim().parse::<f64>() {
                Ok(v) => nums.push(v),
                Err(_) => return Err(BAD.to_string()),
            }
        }
        if nums.len() == 2 {
            return Ok(("abs".to_string(), nums[0] * 60.0 + nums[1]));
        }
        if nums.len() == 3 {
            return Ok((
                "abs".to_string(),
                nums[0] * 3600.0 + nums[1] * 60.0 + nums[2],
            ));
        }
        return Err(BAD.to_string());
    }
    match s.parse::<f64>() {
        Ok(v) => Ok(("abs".to_string(), v)),
        Err(_) => Err(BAD.to_string()),
    }
}

fn url_host(url: &str) -> String {
    let s = url.trim();
    let after_scheme = match s.find("://") {
        Some(i) => &s[i + 3..],
        None => s,
    };
    let authority = after_scheme
        .split(|c| c == '/' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    let host = if hostport.starts_with('[') {
        hostport
    } else {
        hostport.split(':').next().unwrap_or("")
    };
    host.to_lowercase().trim_end_matches('.').to_string()
}

fn host_matches(url: &str, domains: &[&str]) -> bool {
    let host = url_host(url);
    if host.is_empty() {
        return false;
    }
    domains
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

fn media_domains(site: &str) -> Option<&'static [&'static str]> {
    match site {
        "youtube" => Some(&["youtube.com", "youtu.be"]),
        "spotify" => Some(&["open.spotify.com"]),
        "auto" => Some(&["youtube.com", "youtu.be", "open.spotify.com"]),
        _ => None,
    }
}

fn media_search_url(site_is_spotify: bool, query: &str) -> String {
    if site_is_spotify {
        format!(
            "https://open.spotify.com/search/{}",
            percent_encode(query, false, true)
        )
    } else {
        format!(
            "https://www.youtube.com/results?search_query={}",
            percent_encode(query, true, false)
        )
    }
}

fn media_tab_impl(args: &Value) -> Result<Value, String> {
    let act = {
        let s = or_empty(args, "media_action").trim().to_lowercase();
        if s.is_empty() {
            "status".to_string()
        } else {
            s
        }
    };
    if !MEDIA_ACTIONS.contains(&act.as_str()) {
        return Ok(json!({
            "error": format!("media_action must be one of: {}.", MEDIA_ACTIONS.join(", ")),
            "code": "invalid_arg",
        }));
    }
    let site = {
        let s = or_empty(args, "site").trim().to_lowercase();
        if s.is_empty() {
            "auto".to_string()
        } else {
            s
        }
    };
    let index: Option<i64> = match args.get("index") {
        None | Some(Value::Null) => None,
        Some(v) => match int_arg(Some(v)) {
            Some(i) => Some(i),
            None => return Ok(int_arg_error("index")),
        },
    };
    let (mode, sec) = match parse_seek_delta(&or_empty(args, "seek")) {
        Ok(x) => x,
        Err(e) => return Ok(json!({"error": e, "code": "invalid_arg"})),
    };
    let query = or_empty(args, "query");

    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let mut page: Option<Value> = None;
    if let Some(domains) = media_domains(&site) {
        for t in &targets {
            if host_matches(t.get("url").and_then(|v| v.as_str()).unwrap_or(""), domains) {
                page = Some(t.clone());
                break;
            }
        }
    }
    if page.is_none() && site == "auto" {
        for t in &targets {
            let Ok(mut cdp) = Cdp::connect(t, &base, Duration::from_secs(3)) else {
                continue;
            };
            if let Ok(v) = cdp.eval(AUDIBLE_JS) {
                if v.as_bool() == Some(true) {
                    page = Some(t.clone());
                    break;
                }
            }
        }
    }
    let Some(page) = page else {
        if act == "search_in_tab" && !query.trim().is_empty() {
            let target_url = media_search_url(site == "spotify", &query);
            let active = active_or_first(&targets)?;
            let id = active["id"].as_str().unwrap_or("").to_string();
            clear_snapshot();
            navigate_target(&base, &active, &target_url, Duration::from_secs(20))?;
            set_active(Some(id.clone()));
            return Ok(json!({
                "ok": true, "status": "navigated", "driver": "cdp", "same_tab": false,
                "url": target_url, "tab_id": id,
            }));
        }
        return Ok(json!({
            "error": format!("No open {site} media tab found. Use media_action='search_in_tab' with a query to open one."),
        }));
    };
    let page_id = page.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let tab_url = page.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    set_active(Some(page_id.clone()));
    clear_snapshot();
    if act == "search_in_tab" {
        if query.trim().is_empty() {
            return Ok(json!({"error": "query is required for search_in_tab."}));
        }
        let is_spotify = site == "spotify" || tab_url.to_lowercase().contains("spotify.com");
        let target_url = media_search_url(is_spotify, &query);
        navigate_target(&base, &page, &target_url, Duration::from_secs(20))?;
        return Ok(json!({
            "ok": true, "status": "navigated", "driver": "cdp", "same_tab": true,
            "url": target_url, "tab_id": page_id,
        }));
    }
    let payload = json!({
        "action": act,
        "mode": mode,
        "seconds": sec,
        "index": index.unwrap_or(1),
        "query": query,
        "selectors": media_selectors(),
    });
    let payload_json = serde_json::to_string(&payload).map_err(|e| format!("payload: {e}"))?;
    let js = MEDIA_JS_TEMPLATE.replace("__PAYLOAD__", &payload_json);
    let mut cdp = Cdp::connect(&page, &base, Duration::from_secs(5))?;
    let track_change = act == "next" || act == "previous" || act == "pick_track";
    let pre_level: Option<Value> = if track_change {
        cdp.eval(MEDIA_LEVEL_JS).ok().filter(|v| v.is_object())
    } else {
        None
    };
    let data = match cdp.eval(&js) {
        Ok(v) => v,
        Err(e) => {
            return Ok(json!({"error": format!("cdp media action failed: {e}"), "driver": "cdp"}))
        }
    };
    clear_snapshot();
    if !data.is_object() {
        return Ok(json!({
            "error": "cdp media action returned no structured result.", "driver": "cdp",
            "raw": cap_chars(&data.to_string(), 400),
        }));
    }
    let mut out = serde_json::Map::new();
    out.insert("driver".to_string(), json!("cdp"));
    if let Some(obj) = data.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    if track_change && data.get("ok") == Some(&json!(true)) {
        if let Some(pre) = pre_level.filter(|p| p.get("volume").and_then(|v| v.as_f64()).is_some()) {
            let pre_json = serde_json::to_string(&pre).unwrap_or_else(|_| "{}".to_string());
            let set_js = format!(
                "((args) => {{ const v = document.querySelector('video, audio'); if (v) {{ v.volume = Math.max(0, Math.min(1, Number(args.volume))); v.muted = !!args.muted; }} }})({pre_json})"
            );
            for _attempt in 0..20 {
                match cdp.eval(MEDIA_LEVEL_JS) {
                    Ok(level) if level.is_object() => {
                        if cdp.eval(&set_js).is_ok() {
                            out.insert("volume_preserved".to_string(), pre["volume"].clone());
                            out.insert(
                                "muted_preserved".to_string(),
                                json!(pre.get("muted").and_then(|v| v.as_bool()).unwrap_or(false)),
                            );
                        }
                        break;
                    }
                    _ => std::thread::sleep(Duration::from_millis(250)),
                }
            }
        }
    }
    Ok(Value::Object(out))
}

// ---------------------------------------------------------------------------
// Ref-based input over CDP (port of BrowserSession.click/fill/type/press/
// select/check/hover/drag/upload + browser_contract.py result shapes)
// ---------------------------------------------------------------------------

const MAX_UPLOAD_FILES: usize = 20;

fn js_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn ref_selector(ref_index: i64) -> String {
    format!("[data-hark-ref=\"{ref_index}\"]")
}

// --- result contract (browser_contract.py) ---------------------------------

fn completed_result(
    action: &str,
    target: i64,
    driver: &str,
    reported_ok: Option<bool>,
    effect_confirmed: bool,
    verification: Value,
) -> Value {
    let confirmed = effect_confirmed;
    let mut checks = match verification {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    };
    checks.insert("command_completed".to_string(), json!(true));
    checks.insert("reported_ok".to_string(), json!(reported_ok));
    checks.insert("effect_confirmed".to_string(), json!(confirmed));
    checks.insert(
        "verification_level".to_string(),
        json!(if confirmed {
            "effect_confirmed"
        } else {
            "command_acknowledged"
        }),
    );
    let mut result = serde_json::Map::new();
    result.insert(
        "status".to_string(),
        json!(if action == "click" { "clicked" } else { "filled" }),
    );
    result.insert("driver".to_string(), json!(driver));
    result.insert("ref".to_string(), json!(target));
    result.insert(
        "outcome".to_string(),
        json!(if confirmed {
            "effect_confirmed"
        } else {
            "command_completed_unverified"
        }),
    );
    result.insert("dispatch_state".to_string(), json!("dispatched"));
    result.insert("retry_safe".to_string(), json!(false));
    result.insert("retryable".to_string(), json!(false));
    result.insert(
        "recovery_action".to_string(),
        json!(if confirmed { "none" } else { "snapshot_and_inspect" }),
    );
    result.insert("verification".to_string(), Value::Object(checks));
    if !confirmed {
        result.insert(
            "recovery_hint".to_string(),
            json!("The command completed but the page-level effect is not confirmed. Take a fresh snapshot and inspect the current page state; do not repeat the action automatically."),
        );
    }
    Value::Object(result)
}

/// `BrowserActionRejected.as_result()` wrapped by browser_dispatch's error prefix.
fn rejected_result(action: &str, detail: &str, target: i64) -> Value {
    let mut result = serde_json::Map::new();
    result.insert(
        "error".to_string(),
        json!(format!(
            "browser {action} failed: BrowserActionRejected: {detail}"
        )),
    );
    result.insert(
        "code".to_string(),
        json!("browser_action_rejected_before_dispatch"),
    );
    result.insert("action".to_string(), json!(action));
    result.insert("outcome".to_string(), json!("rejected_before_dispatch"));
    result.insert("dispatch_state".to_string(), json!("not_dispatched"));
    result.insert("action_dispatched".to_string(), json!(false));
    result.insert("retry_safe".to_string(), json!(false));
    result.insert("retryable".to_string(), json!(false));
    result.insert("recovery_action".to_string(), json!("snapshot_and_inspect"));
    result.insert(
        "recovery_hint".to_string(),
        json!("No input was dispatched. Take a fresh snapshot, inspect the target and its current state, then make a new decision before acting."),
    );
    result.insert(
        "verification".to_string(),
        json!({
            "command_completed": false, "reported_ok": null, "effect_confirmed": false,
            "verification_level": "validation_rejected",
        }),
    );
    result.insert("driver".to_string(), json!("cdp"));
    result.insert("ref".to_string(), json!(target));
    Value::Object(result)
}

/// `BrowserActionOutcomeUnknown.as_result()` wrapped by browser_dispatch's error prefix.
fn unknown_result(action: &str, detail: &str, target: i64) -> Value {
    let mut result = serde_json::Map::new();
    result.insert(
        "error".to_string(),
        json!(format!(
            "browser {action} failed: BrowserActionOutcomeUnknown: {action} outcome unknown: {detail}"
        )),
    );
    result.insert(
        "code".to_string(),
        json!("browser_action_outcome_unknown"),
    );
    result.insert("action".to_string(), json!(action));
    result.insert("outcome".to_string(), json!("unknown"));
    result.insert("dispatch_state".to_string(), json!("unknown"));
    result.insert("retry_safe".to_string(), json!(false));
    result.insert("retryable".to_string(), json!(false));
    result.insert("recovery_action".to_string(), json!("snapshot_and_inspect"));
    result.insert(
        "recovery_hint".to_string(),
        json!("The action may have completed before the error. Take a fresh snapshot and inspect the current page state; do not repeat the action automatically."),
    );
    result.insert(
        "verification".to_string(),
        json!({
            "command_completed": false, "reported_ok": null, "effect_confirmed": false,
            "verification_level": "unknown",
        }),
    );
    result.insert("driver".to_string(), json!("cdp"));
    result.insert("ref".to_string(), json!(target));
    Value::Object(result)
}

/// Python `BrowserSession._consumed`: refs are dead, take a fresh snapshot.
fn consumed(mut result: Value) -> Value {
    if let Some(obj) = result.as_object_mut() {
        obj.insert("snapshot_consumed".to_string(), json!(true));
    }
    result
}

// --- page scripts (each carries a /*hark:<name>:<ref>*/ token the tests match) ---

fn elem_probe_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:probe:{ref}*/ const el = document.querySelector({sel}); if (!el) return {{found: false}}; const r = el.getBoundingClientRect(); const a = el.getAttribute('aria-checked'); const checked = (typeof el.checked === 'boolean') ? !!el.checked : (a === 'true' ? true : (a === 'false' ? false : null)); return {{found: true, connected: !!el.isConnected, tag: (el.tagName || '').toLowerCase(), type: String(el.type || ''), role: String(el.getAttribute('role') || ''), readOnly: !!el.readOnly, disabled: !!el.disabled, contentEditable: !!el.isContentEditable, x: r.x + r.width / 2, y: r.y + r.height / 2, width: r.width, height: r.height, visible: !!(r.width > 0 && r.height > 0), checked: checked}}; }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

fn focus_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:focus:{ref}*/ const el = document.querySelector({sel}); if (!el) return false; el.focus(); return true; }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

fn focus_select_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:focus-select:{ref}*/ const el = document.querySelector({sel}); if (!el) return false; el.focus(); const tag = (el.tagName || '').toLowerCase(); if (tag === 'input' || tag === 'textarea') {{ if (typeof el.select === 'function') el.select(); else if (typeof el.setSelectionRange === 'function') el.setSelectionRange(0, String(el.value || '').length); }} else {{ const r = document.createRange(); r.selectNodeContents(el); const s = window.getSelection(); if (s) {{ s.removeAllRanges(); s.addRange(r); }} }} return true; }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

fn value_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:value:{ref}*/ const el = document.querySelector({sel}); if (!el) return null; const v = (el.value !== undefined && el.value !== null) ? el.value : ((el.innerText !== undefined && el.innerText !== null) ? el.innerText : ''); return String(v); }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

fn options_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:options:{ref}*/ const el = document.querySelector({sel}); if (!el) return []; return Array.from(el.options || []).map(o => ({{value: String(o.value ?? ''), label: String(o.label ?? o.text ?? '').trim(), disabled: !!o.disabled}})); }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

fn set_select_value_expr(ref_index: i64, value: &str) -> String {
    format!(
        r#"(() => {{ /*hark:set-value:{ref}*/ const el = document.querySelector({sel}); if (!el) return false; el.value = {val}; el.dispatchEvent(new Event('input', {{bubbles: true}})); el.dispatchEvent(new Event('change', {{bubbles: true}})); return true; }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
        val = js_quote(value),
    )
}

fn upload_kind_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:upload-kind:{ref}*/ const el = document.querySelector({sel}); if (!el) return ''; return [el.tagName.toLowerCase(), el.type || '', el.disabled ? 'dis' : '', el.multiple ? 'multi' : '', el.accept || ''].join('|'); }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

fn files_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:files:{ref}*/ const el = document.querySelector({sel}); if (!el) return []; return Array.from(el.files || []).map(f => String(f.name || '')); }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

// --- ref resolution ---------------------------------------------------------

#[derive(Debug, Clone)]
struct RefElement {
    tag: String,
    etype: String,
    role: String,
    read_only: bool,
    disabled: bool,
    content_editable: bool,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    visible: bool,
    checked: Option<bool>,
}

fn ref_element_from_probe(v: &Value) -> Option<RefElement> {
    if v.get("found").and_then(|x| x.as_bool()) != Some(true) {
        return None;
    }
    if v.get("connected").and_then(|x| x.as_bool()) == Some(false) {
        return None;
    }
    Some(RefElement {
        tag: v
            .get("tag")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        etype: v
            .get("type")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        role: v
            .get("role")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        read_only: v.get("readOnly").and_then(|x| x.as_bool()).unwrap_or(false),
        disabled: v.get("disabled").and_then(|x| x.as_bool()).unwrap_or(false),
        content_editable: v
            .get("contentEditable")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        x: v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0),
        y: v.get("y").and_then(|x| x.as_f64()).unwrap_or(0.0),
        width: v.get("width").and_then(|x| x.as_f64()).unwrap_or(0.0),
        height: v.get("height").and_then(|x| x.as_f64()).unwrap_or(0.0),
        visible: v.get("visible").and_then(|x| x.as_bool()).unwrap_or(false),
        checked: v.get("checked").and_then(|x| x.as_bool()),
    })
}

/// Python `_handle_for_ref`: snapshot must be current, the ref live, the element connected.
fn lookup_ref(cdp: &mut Cdp, page_url: &str, ref_index: i64) -> Result<RefElement, String> {
    let (snap_url, live) = {
        let st = lock_state();
        (
            st.snapshot_url.clone(),
            if ref_index >= 0 {
                st.snapshot_live
                    .get(ref_index as usize)
                    .copied()
                    .unwrap_or(false)
            } else {
                false
            },
        )
    };
    if snap_url.is_none() || snap_url.as_deref() != Some(page_url) {
        clear_snapshot();
        return Err("Snapshot is stale; take a new snapshot before acting.".to_string());
    }
    if !live {
        return Err("Unknown or stale ref; take a new snapshot and use one of its refs.".to_string());
    }
    let v = cdp.eval(&elem_probe_expr(ref_index))?;
    match ref_element_from_probe(&v) {
        Some(e) => Ok(e),
        None => {
            drop_ref(ref_index);
            Err("Ref is stale: its element was replaced in the page; take a new snapshot.".to_string())
        }
    }
}

/// Python `_invalidate_if_navigated`: drop the snapshot when the page moved away from it.
fn invalidate_if_navigated(cdp: &mut Cdp) -> bool {
    let snap_url = lock_state().snapshot_url.clone();
    let Some(snap_url) = snap_url else {
        return false;
    };
    match page_info(cdp) {
        Ok((u, _)) => {
            if u != snap_url {
                clear_snapshot();
                true
            } else {
                false
            }
        }
        Err(_) => false,
    }
}

fn probe_visible(cdp: &mut Cdp, ref_index: i64) -> bool {
    match cdp.eval(&elem_probe_expr(ref_index)) {
        Ok(v) => ref_element_from_probe(&v)
            .map(|e| e.visible)
            .unwrap_or(false),
        Err(_) => false,
    }
}

fn focus_ref(cdp: &mut Cdp, ref_index: i64) -> Result<(), String> {
    match cdp.eval(&focus_expr(ref_index))? {
        Value::Bool(true) => Ok(()),
        _ => Err("element is no longer in the page".to_string()),
    }
}

fn focus_select_ref(cdp: &mut Cdp, ref_index: i64) -> Result<(), String> {
    match cdp.eval(&focus_select_expr(ref_index))? {
        Value::Bool(true) => Ok(()),
        _ => Err("element is no longer in the page".to_string()),
    }
}

/// Read `el.value ?? el.innerText ?? ''`; None when the element is gone or the read fails.
fn read_value(cdp: &mut Cdp, ref_index: i64) -> Option<String> {
    match cdp.eval(&value_expr(ref_index)) {
        Ok(Value::String(s)) => Some(s),
        Ok(Value::Null) | Err(_) => None,
        Ok(other) => Some(other.to_string()),
    }
}

// --- mouse / keyboard input -------------------------------------------------

fn mouse_move(cdp: &mut Cdp, x: f64, y: f64, buttons: i64) -> Result<(), String> {
    cdp.call(
        "Input.dispatchMouseEvent",
        json!({"type": "mouseMoved", "x": x, "y": y, "button": "none", "buttons": buttons}),
    )?;
    Ok(())
}

fn mouse_press(cdp: &mut Cdp, x: f64, y: f64) -> Result<(), String> {
    cdp.call(
        "Input.dispatchMouseEvent",
        json!({"type": "mousePressed", "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": 1}),
    )?;
    Ok(())
}

fn mouse_release(cdp: &mut Cdp, x: f64, y: f64) -> Result<(), String> {
    cdp.call(
        "Input.dispatchMouseEvent",
        json!({"type": "mouseReleased", "x": x, "y": y, "button": "left", "buttons": 0, "clickCount": 1}),
    )?;
    Ok(())
}

fn click_point(cdp: &mut Cdp, x: f64, y: f64) -> Result<(), String> {
    mouse_move(cdp, x, y, 0)?;
    mouse_press(cdp, x, y)?;
    mouse_release(cdp, x, y)
}

#[derive(Debug, Clone, PartialEq)]
struct KeySpec {
    key: String,
    code: String,
    vk: i64,
    text: Option<String>,
    modifiers: i64,
}

/// CDP modifiers bitmask: Alt=1, Ctrl=2, Meta=4, Shift=8 (ControlOrMeta = Control on Windows).
fn modifier_bit(name: &str) -> Option<i64> {
    match name.trim().to_lowercase().as_str() {
        "alt" => Some(1),
        "control" | "ctrl" | "controlormeta" | "commandormeta" => Some(2),
        "meta" | "command" | "cmd" => Some(4),
        "shift" => Some(8),
        _ => None,
    }
}

fn char_key_spec(c: char) -> KeySpec {
    let mut code = String::new();
    let mut vk: i64 = 0;
    if c.is_ascii_alphabetic() {
        code = format!("Key{}", c.to_ascii_uppercase());
        vk = c.to_ascii_uppercase() as i64;
    } else if c.is_ascii_digit() {
        code = format!("Digit{c}");
        vk = c as i64;
    } else if c == ' ' {
        code = "Space".to_string();
        vk = 32;
    }
    KeySpec {
        key: c.to_string(),
        code,
        vk,
        text: Some(c.to_string()),
        modifiers: 0,
    }
}

fn named_key_spec(name: &str) -> Option<KeySpec> {
    let lower = name.trim().to_lowercase();
    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=12).contains(&n) {
                return Some(KeySpec {
                    key: format!("F{n}"),
                    code: format!("F{n}"),
                    vk: 111 + n as i64,
                    text: None,
                    modifiers: 0,
                });
            }
        }
    }
    let (key, code, vk, text): (&str, &str, i64, Option<&str>) = match lower.as_str() {
        "enter" | "return" => ("Enter", "Enter", 13, Some("\r")),
        "escape" | "esc" => ("Escape", "Escape", 27, None),
        "tab" => ("Tab", "Tab", 9, None),
        "backspace" => ("Backspace", "Backspace", 8, None),
        "delete" | "del" => ("Delete", "Delete", 46, None),
        "insert" => ("Insert", "Insert", 45, None),
        "home" => ("Home", "Home", 36, None),
        "end" => ("End", "End", 35, None),
        "pageup" => ("PageUp", "PageUp", 33, None),
        "pagedown" => ("PageDown", "PageDown", 34, None),
        "arrowup" | "up" => ("ArrowUp", "ArrowUp", 38, None),
        "arrowdown" | "down" => ("ArrowDown", "ArrowDown", 40, None),
        "arrowleft" | "left" => ("ArrowLeft", "ArrowLeft", 37, None),
        "arrowright" | "right" => ("ArrowRight", "ArrowRight", 39, None),
        "space" => (" ", "Space", 32, Some(" ")),
        "shift" => ("Shift", "ShiftLeft", 16, None),
        "control" | "ctrl" => ("Control", "ControlLeft", 17, None),
        "alt" => ("Alt", "AltLeft", 18, None),
        "meta" | "command" | "cmd" => ("Meta", "MetaLeft", 91, None),
        _ => return None,
    };
    Some(KeySpec {
        key: key.to_string(),
        code: code.to_string(),
        vk,
        text: text.map(|s| s.to_string()),
        modifiers: 0,
    })
}

/// Parse one Playwright-style key/chord: `Enter`, `a`, `Control+a`, `Shift+Tab`, `+`.
fn parse_key_spec(spec: &str) -> Result<KeySpec, String> {
    let s = spec.trim();
    if s.is_empty() {
        // A bare space is the Space key; Python/Playwright accepts it as " ".
        if !spec.is_empty() && spec.chars().all(|c| c == ' ') {
            return Ok(char_key_spec(' '));
        }
        return Err("empty key".to_string());
    }
    let (mod_part, key_name): (String, String) = if s == "+" {
        (String::new(), "+".to_string())
    } else if let Some(stripped) = s.strip_suffix("++") {
        (stripped.to_string(), "+".to_string())
    } else {
        match s.rfind('+') {
            Some(i) => (s[..i].to_string(), s[i + 1..].to_string()),
            None => (String::new(), s.to_string()),
        }
    };
    let mut modifiers: i64 = 0;
    if !mod_part.is_empty() {
        for part in mod_part.split('+') {
            match modifier_bit(part) {
                Some(bit) => modifiers |= bit,
                None => return Err(format!("unknown key: {spec}")),
            }
        }
    }
    let key_name = key_name.trim();
    let mut out = if key_name.chars().count() == 1 {
        char_key_spec(key_name.chars().next().unwrap())
    } else {
        named_key_spec(key_name).ok_or_else(|| format!("unknown key: {spec}"))?
    };
    out.modifiers = modifiers;
    if modifiers & 8 != 0 {
        // Shift+letter produces the uppercase character (key and text).
        if out.key.chars().count() == 1 {
            let c = out.key.chars().next().unwrap();
            if c.is_ascii_alphabetic() {
                out.key = c.to_ascii_uppercase().to_string();
                if let Some(t) = out.text.clone() {
                    if t.chars().count() == 1 {
                        let tc = t.chars().next().unwrap();
                        if tc.is_ascii_alphabetic() {
                            out.text = Some(tc.to_ascii_uppercase().to_string());
                        }
                    }
                }
            }
        }
    }
    if modifiers & (1 | 2 | 4) != 0 {
        out.text = None;
    }
    Ok(out)
}

/// Comma-separated press sequence: `Control+a, Enter` -> ["Control+a", "Enter"].
fn parse_key_sequence(key: &str) -> Vec<String> {
    key.split(',')
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .collect()
}

fn dispatch_key(cdp: &mut Cdp, spec: &KeySpec) -> Result<(), String> {
    let mut down = json!({
        "type": "keyDown", "key": spec.key, "code": spec.code,
        "windowsVirtualKeyCode": spec.vk, "nativeVirtualKeyCode": spec.vk,
        "modifiers": spec.modifiers,
    });
    if let Some(t) = &spec.text {
        down["text"] = json!(t);
        down["unmodifiedText"] = json!(t);
    }
    cdp.call("Input.dispatchKeyEvent", down)?;
    cdp.call(
        "Input.dispatchKeyEvent",
        json!({
            "type": "keyUp", "key": spec.key, "code": spec.code,
            "windowsVirtualKeyCode": spec.vk, "nativeVirtualKeyCode": spec.vk,
            "modifiers": spec.modifiers,
        }),
    )?;
    Ok(())
}

/// Type text key-by-key (key events fire, unlike fill).
fn type_chars(cdp: &mut Cdp, text: &str) -> Result<(), String> {
    for ch in text.chars() {
        let spec = match ch {
            '\n' | '\r' => parse_key_spec("Enter")?,
            '\t' => parse_key_spec("Tab")?,
            c => char_key_spec(c),
        };
        dispatch_key(cdp, &spec)?;
    }
    Ok(())
}

// --- per-action validation (pure; mirrors BrowserSession.* pre-dispatch checks) ---

fn fill_rejection(e: &RefElement) -> Option<String> {
    if e.tag == "select" {
        return Some("ref points to a <select>; fill cannot set dropdowns — use browser action='select' with ref and text=<option label or value>.".to_string());
    }
    if e.disabled {
        return Some("ref points to a disabled element; it cannot be filled.".to_string());
    }
    if e.read_only {
        return Some("ref points to a readonly element; it cannot be filled.".to_string());
    }
    let etype = e.etype.as_str();
    if matches!(etype, "checkbox" | "radio" | "file")
        || matches!(e.role.as_str(), "switch" | "checkbox" | "radio")
    {
        let label = if matches!(etype, "checkbox" | "radio" | "file") {
            etype
        } else {
            e.role.as_str()
        };
        let hint = if label == "file" {
            "use browser action='upload' with ref and text=<local file path; comma-separate paths for multiple>"
        } else {
            "use browser action='check' with ref and text='true' or 'false' (or click only to toggle)"
        };
        return Some(format!("ref points to a {label}; fill cannot set it — {hint}."));
    }
    if etype == "password" {
        return Some("ref points to a password field; browser fill refuses to type secrets. Ask the user to type it, or use press on visible fields only.".to_string());
    }
    None
}

fn type_rejection(e: &RefElement) -> Option<String> {
    let tag = e.tag.as_str();
    if tag != "input" && tag != "textarea" && !e.content_editable {
        return Some("ref does not point to a text entry (input, textarea, or contenteditable). Use fill to set a value, click to activate, or press with ref for keys.".to_string());
    }
    if tag == "select" {
        return Some("ref points to a <select>; type cannot set dropdowns — use browser action='select' with ref and text=<option label or value>.".to_string());
    }
    if matches!(e.etype.as_str(), "checkbox" | "radio" | "file") {
        let hint = if e.etype == "file" {
            "use browser action='upload' with ref and text=<local file path>"
        } else {
            "use browser action='check' with ref and text='true' or 'false'"
        };
        return Some(format!(
            "ref points to a {}; type cannot set it — {hint}.",
            e.etype
        ));
    }
    if e.disabled {
        return Some("ref points to a disabled element; it cannot be typed into.".to_string());
    }
    if e.read_only {
        return Some("ref points to a readonly element; it cannot be typed into.".to_string());
    }
    if e.etype == "password" {
        return Some("ref points to a password field; browser type refuses to type secrets. Ask the user to type it, or use press on visible fields only.".to_string());
    }
    None
}

fn effective_check_kind(e: &RefElement) -> String {
    if e.tag == "input" && (e.etype == "checkbox" || e.etype == "radio") {
        return e.etype.clone();
    }
    match e.role.as_str() {
        "switch" | "checkbox" | "radio" => e.role.clone(),
        _ => String::new(),
    }
}

fn check_state_arg(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "true" | "1" | "yes" | "on" | "check" | "checked" => Some(true),
        "false" | "0" | "no" | "off" | "uncheck" | "unchecked" => Some(false),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
struct SelectOption {
    value: String,
    label: String,
    disabled: bool,
}

fn parse_select_options(v: &Value) -> Vec<SelectOption> {
    let mut out = Vec::new();
    let Some(items) = v.as_array() else {
        return out;
    };
    for item in items {
        if !item.is_object() {
            continue;
        }
        out.push(SelectOption {
            value: item
                .get("value")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            label: item
                .get("label")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            disabled: item
                .get("disabled")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        });
    }
    out
}

/// Pick one option: exact value, then exact label, then case-insensitive label.
fn choose_option(options: &[SelectOption], wanted: &str) -> Result<SelectOption, String> {
    let exact_value: Vec<&SelectOption> = options.iter().filter(|o| o.value == wanted).collect();
    let exact_label: Vec<&SelectOption> = options.iter().filter(|o| o.label == wanted).collect();
    let folded: Vec<&SelectOption> = options
        .iter()
        .filter(|o| o.label.to_lowercase() == wanted.to_lowercase())
        .collect();
    let matches = if !exact_value.is_empty() {
        exact_value
    } else if !exact_label.is_empty() {
        exact_label
    } else {
        folded
    };
    let available = options
        .iter()
        .take(20)
        .map(|o| format!("{}={}", o.label, o.value))
        .collect::<Vec<_>>()
        .join(", ");
    if matches.is_empty() {
        return Err(format!("no option matching '{wanted}'. Available: {available}."));
    }
    let mut values: Vec<&str> = matches.iter().map(|o| o.value.as_str()).collect();
    values.sort_unstable();
    values.dedup();
    if values.len() > 1 {
        return Err(format!(
            "option '{wanted}' is ambiguous (more than one value matches). Available: {available}. Use an exact option value."
        ));
    }
    let chosen = matches[0].clone();
    if chosen.disabled {
        return Err(format!(
            "option '{}' is disabled and cannot be selected.",
            chosen.label
        ));
    }
    Ok(chosen)
}

fn parse_upload_paths(text: Option<&Value>) -> Vec<String> {
    let raw: Vec<String> = match text {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| scalar_string(Some(v)).trim().to_string())
            .collect(),
        other => scalar_string(other)
            .split(',')
            .map(|p| p.trim().to_string())
            .collect(),
    };
    raw.into_iter().filter(|p| !p.is_empty()).collect()
}

/// ntpath.isabs-like: `/x`, `\\server\share`, `C:\x`, `C:/x`.
fn is_abs_path(p: &str) -> bool {
    if p.starts_with('/') || p.starts_with('\\') {
        return true;
    }
    let b = p.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')
}

fn parse_upload_kind(v: &Value) -> (bool, String) {
    let s = v.as_str().unwrap_or("");
    let parts: Vec<&str> = s.split('|').collect();
    let multi = parts.get(3).copied() == Some("multi");
    let accept = if parts.len() > 4 {
        parts[4..].join("|")
    } else {
        String::new()
    };
    (multi, accept)
}

// --- CDP action cores (take an open Cdp; exercised by the mock-server tests) ---

fn click_cdp(cdp: &mut Cdp, ref_index: i64) -> Result<Value, String> {
    let (before_url, before_title) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &before_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("click", &detail, ref_index)),
    };
    // Consume the snapshot before dispatch: a timeout may happen after the click landed.
    clear_snapshot();
    if let Err(e) = click_point(cdp, elem.x, elem.y) {
        clear_snapshot();
        return Ok(unknown_result("click", &e, ref_index));
    }
    std::thread::sleep(Duration::from_millis(150));
    let target_visible = probe_visible(cdp, ref_index);
    let (after_url, after_title) = match page_info(cdp) {
        Ok(x) => x,
        Err(e) => {
            clear_snapshot();
            return Ok(unknown_result("click", &e, ref_index));
        }
    };
    clear_snapshot();
    let url_changed = after_url != before_url;
    let title_changed = after_title != before_title;
    let mut result = completed_result(
        "click",
        ref_index,
        "cdp",
        Some(true),
        false,
        json!({
            "dispatched": true,
            "url_changed": url_changed,
            "title_changed": title_changed,
            "target_visible": target_visible,
            "observable_change": url_changed || title_changed || !target_visible,
        }),
    );
    result["url"] = json!(after_url);
    Ok(consumed(result))
}

fn hover_cdp(cdp: &mut Cdp, ref_index: i64) -> Result<Value, String> {
    let (before_url, before_title) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &before_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("hover", &detail, ref_index)),
    };
    // Hover only reveals UI; keep the snapshot so revealed items stay reachable.
    if let Err(e) = mouse_move(cdp, elem.x, elem.y, 0) {
        return Ok(unknown_result("hover", &e, ref_index));
    }
    std::thread::sleep(Duration::from_millis(150));
    let target_visible = probe_visible(cdp, ref_index);
    let (after_url, after_title) = match page_info(cdp) {
        Ok(x) => x,
        Err(e) => return Ok(unknown_result("hover", &e, ref_index)),
    };
    let url_changed = after_url != before_url;
    let title_changed = after_title != before_title;
    let mut result = completed_result(
        "hover",
        ref_index,
        "cdp",
        Some(true),
        false,
        json!({
            "dispatched": true,
            "url_changed": url_changed,
            "title_changed": title_changed,
            "target_visible": target_visible,
            "observable_change": url_changed || title_changed || !target_visible,
        }),
    );
    result["url"] = json!(after_url);
    Ok(result)
}

fn type_cdp(cdp: &mut Cdp, ref_index: i64, text: &str) -> Result<Value, String> {
    let (page_url, _) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &page_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("type", &detail, ref_index)),
    };
    if let Some(detail) = type_rejection(&elem) {
        return Ok(rejected_result("type", &detail, ref_index));
    }
    drop_ref(ref_index);
    if let Err(e) = focus_ref(cdp, ref_index) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("type", &e, ref_index));
    }
    if let Err(e) = type_chars(cdp, text) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("type", &e, ref_index));
    }
    let value = read_value(cdp, ref_index);
    let value_observed = value.is_some();
    let value = value.unwrap_or_default();
    let navigated = invalidate_if_navigated(cdp);
    // Typing appends; success is that the typed text is present.
    let confirmed = value_observed && value.contains(text);
    let result = completed_result(
        "type",
        ref_index,
        "cdp",
        Some(confirmed),
        confirmed,
        json!({"ok": confirmed, "value": value, "typed": text, "value_observed": value_observed}),
    );
    Ok(if navigated { consumed(result) } else { result })
}

fn fill_cdp(cdp: &mut Cdp, ref_index: i64, text: &str) -> Result<Value, String> {
    let (page_url, _) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &page_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("fill", &detail, ref_index)),
    };
    if let Some(detail) = fill_rejection(&elem) {
        return Ok(rejected_result("fill", &detail, ref_index));
    }
    // Drop only this ref before dispatch so an ambiguous timeout cannot replay it.
    drop_ref(ref_index);
    if let Err(e) = focus_select_ref(cdp, ref_index) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("fill", &e, ref_index));
    }
    let inserted = if text.is_empty() {
        // Clear the selection with a Backspace key event (insertText ignores empty text).
        parse_key_spec("Backspace").and_then(|spec| dispatch_key(cdp, &spec))
    } else {
        cdp.call("Input.insertText", json!({"text": text})).map(|_| ())
    };
    if let Err(e) = inserted {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("fill", &e, ref_index));
    }
    let value = read_value(cdp, ref_index);
    let value_observed = value.is_some();
    let value = value.unwrap_or_default();
    let navigated = invalidate_if_navigated(cdp);
    let value_matches = value_observed && value == text;
    let result = completed_result(
        "fill",
        ref_index,
        "cdp",
        Some(value_matches),
        value_matches,
        json!({"ok": value_matches, "value": value, "value_observed": value_observed}),
    );
    Ok(if navigated { consumed(result) } else { result })
}

fn select_cdp(cdp: &mut Cdp, ref_index: i64, text: &str) -> Result<Value, String> {
    let wanted = text.trim().to_string();
    if wanted.is_empty() {
        return Ok(rejected_result(
            "select",
            "text is required: the option label or value shown in the snapshot.",
            ref_index,
        ));
    }
    let (page_url, _) = page_info(cdp)?;
    if let Err(detail) = lookup_ref(cdp, &page_url, ref_index) {
        return Ok(rejected_result("select", &detail, ref_index));
    }
    let raw_options = cdp.eval(&options_expr(ref_index)).unwrap_or(Value::Null);
    let options = parse_select_options(&raw_options);
    if options.is_empty() {
        return Ok(rejected_result(
            "select",
            "ref does not point to a native <select> with options. Use fill for text inputs or click for checkboxes, radios, and custom dropdowns.",
            ref_index,
        ));
    }
    let choice = match choose_option(&options, &wanted) {
        Ok(c) => c,
        Err(detail) => return Ok(rejected_result("select", &detail, ref_index)),
    };
    drop_ref(ref_index);
    if let Err(e) = cdp.eval(&set_select_value_expr(ref_index, &choice.value)) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("select", &e, ref_index));
    }
    let observed = read_value(cdp, ref_index).unwrap_or_default();
    let confirmed = observed == choice.value;
    let navigated = invalidate_if_navigated(cdp);
    let result = completed_result(
        "select",
        ref_index,
        "cdp",
        Some(confirmed),
        confirmed,
        json!({
            "ok": confirmed,
            "value": observed,
            "label": choice.label,
            "requested": wanted,
            "value_observed": !observed.is_empty() || confirmed,
        }),
    );
    Ok(if navigated { consumed(result) } else { result })
}

fn check_cdp(cdp: &mut Cdp, ref_index: i64, text: &str) -> Result<Value, String> {
    let Some(wanted) = check_state_arg(text) else {
        return Ok(rejected_result(
            "check",
            "text must be 'true' or 'false' (the desired checked state).",
            ref_index,
        ));
    };
    let (page_url, _) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &page_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("check", &detail, ref_index)),
    };
    let effective = effective_check_kind(&elem);
    if effective.is_empty() {
        return Ok(rejected_result(
            "check",
            "ref does not point to a checkbox, radio, or switch. Use fill for text inputs, select for native dropdowns, or click to toggle.",
            ref_index,
        ));
    }
    if elem.disabled {
        return Ok(rejected_result(
            "check",
            "ref points to a disabled element; it cannot be changed.",
            ref_index,
        ));
    }
    if effective == "radio" && !wanted {
        return Ok(rejected_result(
            "check",
            "a radio cannot be unchecked directly; check another radio in the same group instead.",
            ref_index,
        ));
    }
    drop_ref(ref_index);
    let current = elem.checked.unwrap_or(false);
    if current != wanted {
        if let Err(e) = click_point(cdp, elem.x, elem.y) {
            invalidate_if_navigated(cdp);
            return Ok(unknown_result("check", &e, ref_index));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let after = cdp
        .eval(&elem_probe_expr(ref_index))
        .ok()
        .and_then(|v| ref_element_from_probe(&v));
    let (checked, observed_ok) = match after {
        Some(e) => (e.checked.unwrap_or(false), true),
        None => (false, false),
    };
    let confirmed = observed_ok && checked == wanted;
    let navigated = invalidate_if_navigated(cdp);
    let result = completed_result(
        "check",
        ref_index,
        "cdp",
        Some(confirmed),
        confirmed,
        json!({
            "ok": confirmed,
            "checked": checked,
            "type": effective,
            "requested": wanted,
            "value_observed": observed_ok,
        }),
    );
    Ok(if navigated { consumed(result) } else { result })
}

fn set_file_input(cdp: &mut Cdp, ref_index: i64, paths: &[String]) -> Result<(), String> {
    let doc = cdp.call("DOM.getDocument", json!({"depth": 0}))?;
    let root = doc
        .get("root")
        .and_then(|r| r.get("nodeId"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if root <= 0 {
        return Err("DOM.getDocument returned no root node".to_string());
    }
    let q = cdp.call(
        "DOM.querySelector",
        json!({"nodeId": root, "selector": ref_selector(ref_index)}),
    )?;
    let node_id = q.get("nodeId").and_then(|v| v.as_i64()).unwrap_or(0);
    if node_id <= 0 {
        return Err("file input element not found for upload".to_string());
    }
    cdp.call(
        "DOM.setFileInputFiles",
        json!({"files": paths, "nodeId": node_id}),
    )?;
    Ok(())
}

fn upload_cdp(cdp: &mut Cdp, ref_index: i64, text: Option<&Value>) -> Result<Value, String> {
    let paths = parse_upload_paths(text);
    if paths.is_empty() {
        return Ok(rejected_result(
            "upload",
            "text is required: a local file path (comma-separate paths, or pass a list, for multiple files).",
            ref_index,
        ));
    }
    if paths.len() > MAX_UPLOAD_FILES {
        return Ok(rejected_result(
            "upload",
            &format!(
                "too many files ({}); upload at most {MAX_UPLOAD_FILES} at once.",
                paths.len()
            ),
            ref_index,
        ));
    }
    let (page_url, _) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &page_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("upload", &detail, ref_index)),
    };
    if elem.tag != "input" || elem.etype != "file" {
        return Ok(rejected_result(
            "upload",
            "ref does not point to a file input. Use fill for text inputs, select for native dropdowns, check for checkbox/radio/switch, or click to toggle.",
            ref_index,
        ));
    }
    if elem.disabled {
        return Ok(rejected_result(
            "upload",
            "ref points to a disabled file input; it cannot receive files.",
            ref_index,
        ));
    }
    let kind = cdp.eval(&upload_kind_expr(ref_index)).unwrap_or(Value::Null);
    let (multi, accept) = parse_upload_kind(&kind);
    if !multi && paths.len() > 1 {
        return Ok(rejected_result(
            "upload",
            &format!(
                "this file input accepts a single file, but {} paths were given. Pass one path or use a multiple file input.",
                paths.len()
            ),
            ref_index,
        ));
    }
    // Validate every local path before dispatch: a partially valid upload must never
    // become an ambiguous outcome.
    for path in &paths {
        if !is_abs_path(path) {
            return Ok(rejected_result(
                "upload",
                &format!(
                    "file path must be absolute: '{path}'. Resolve it first (for example with files action='list')."
                ),
                ref_index,
            ));
        }
        if !Path::new(path).is_file() {
            return Ok(rejected_result(
                "upload",
                &format!("file path does not exist or is not a file: {path}."),
                ref_index,
            ));
        }
    }
    let names: Vec<String> = paths
        .iter()
        .map(|p| {
            Path::new(p)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        })
        .collect();
    drop_ref(ref_index);
    if let Err(e) = set_file_input(cdp, ref_index, &paths) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("upload", &e, ref_index));
    }
    let (observed, observed_ok) = match cdp.eval(&files_expr(ref_index)) {
        Ok(Value::Array(items)) => (
            items
                .iter()
                .map(|x| x.as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>(),
            true,
        ),
        _ => (Vec::new(), false),
    };
    let confirmed = observed_ok && observed == names;
    let navigated = invalidate_if_navigated(cdp);
    let result = completed_result(
        "upload",
        ref_index,
        "cdp",
        Some(confirmed),
        confirmed,
        json!({
            "ok": confirmed,
            "files": observed,
            "requested": names,
            "accept": accept,
            "multiple": multi,
            "value_observed": observed_ok,
        }),
    );
    Ok(if navigated { consumed(result) } else { result })
}

fn drag_cdp(cdp: &mut Cdp, ref_index: i64, target_ref: i64) -> Result<Value, String> {
    let (before_url, before_title) = page_info(cdp)?;
    let src = match lookup_ref(cdp, &before_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("drag", &detail, ref_index)),
    };
    let dst = match lookup_ref(cdp, &before_url, target_ref) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("drag", &detail, ref_index)),
    };
    if ref_index == target_ref {
        return Ok(rejected_result(
            "drag",
            "source and target refs are the same element.",
            ref_index,
        ));
    }
    clear_snapshot();
    let dispatched = (|| -> Result<(), String> {
        if src.width <= 0.0 || src.height <= 0.0 || dst.width <= 0.0 || dst.height <= 0.0 {
            return Err("source or target has no bounding box (not visible).".to_string());
        }
        mouse_move(cdp, src.x, src.y, 0)?;
        mouse_press(cdp, src.x, src.y)?;
        std::thread::sleep(Duration::from_millis(60));
        let steps = 12;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let x = src.x + (dst.x - src.x) * t;
            let y = src.y + (dst.y - src.y) * t;
            mouse_move(cdp, x, y, 1)?;
        }
        std::thread::sleep(Duration::from_millis(60));
        mouse_release(cdp, dst.x, dst.y)?;
        std::thread::sleep(Duration::from_millis(150));
        Ok(())
    })();
    if let Err(e) = dispatched {
        clear_snapshot();
        return Ok(unknown_result("drag", &e, ref_index));
    }
    let (after_url, after_title) = match page_info(cdp) {
        Ok(x) => x,
        Err(e) => {
            clear_snapshot();
            return Ok(unknown_result("drag", &e, ref_index));
        }
    };
    clear_snapshot();
    let url_changed = after_url != before_url;
    let title_changed = after_title != before_title;
    let mut result = completed_result(
        "drag",
        ref_index,
        "cdp",
        Some(true),
        false,
        json!({
            "dispatched": true,
            "target_ref": target_ref,
            "url_changed": url_changed,
            "title_changed": title_changed,
            "observable_change": url_changed || title_changed,
        }),
    );
    result["url"] = json!(after_url);
    Ok(consumed(result))
}

fn press_cdp(cdp: &mut Cdp, key: &str, ref_index: Option<i64>) -> Result<Value, String> {
    let pressed_key = key.trim().to_string();
    let keys = parse_key_sequence(&pressed_key);
    let specs: Vec<KeySpec> = keys
        .iter()
        .map(|k| parse_key_spec(k))
        .collect::<Result<Vec<_>, _>>()?;
    match ref_index {
        None => {
            clear_snapshot();
            for spec in &specs {
                dispatch_key(cdp, spec)?;
            }
            let (url, _) = page_info(cdp)?;
            let out = json!({"status": "pressed", "key": pressed_key, "keys": keys, "url": url});
            Ok(consumed(out))
        }
        Some(idx) => {
            let (before_url, before_title) = page_info(cdp)?;
            if let Err(detail) = lookup_ref(cdp, &before_url, idx) {
                return Ok(rejected_result("press", &detail, idx));
            }
            clear_snapshot();
            if let Err(e) = focus_ref(cdp, idx) {
                clear_snapshot();
                return Ok(unknown_result("press", &e, idx));
            }
            for spec in &specs {
                if let Err(e) = dispatch_key(cdp, spec) {
                    clear_snapshot();
                    return Ok(unknown_result("press", &e, idx));
                }
            }
            std::thread::sleep(Duration::from_millis(150));
            let (after_url, after_title) = match page_info(cdp) {
                Ok(x) => x,
                Err(e) => {
                    clear_snapshot();
                    return Ok(unknown_result("press", &e, idx));
                }
            };
            clear_snapshot();
            let url_changed = after_url != before_url;
            let title_changed = after_title != before_title;
            let mut result = completed_result(
                "press",
                idx,
                "cdp",
                Some(true),
                false,
                json!({
                    "dispatched": true,
                    "key": pressed_key,
                    "keys": keys,
                    "url_changed": url_changed,
                    "title_changed": title_changed,
                }),
            );
            result["url"] = json!(after_url);
            Ok(consumed(result))
        }
    }
}

// --- action entry points (connect to the active tab, then run the CDP core) ---

fn with_active_cdp<F>(f: F) -> Result<Value, String>
where
    F: FnOnce(&mut Cdp) -> Result<Value, String>,
{
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    f(&mut cdp)
}

fn click_impl(ref_index: i64) -> Result<Value, String> {
    with_active_cdp(|cdp| click_cdp(cdp, ref_index))
}

fn hover_impl(ref_index: i64) -> Result<Value, String> {
    with_active_cdp(|cdp| hover_cdp(cdp, ref_index))
}

fn type_impl(ref_index: i64, text: &str) -> Result<Value, String> {
    with_active_cdp(|cdp| type_cdp(cdp, ref_index, text))
}

fn fill_impl(ref_index: i64, text: &str) -> Result<Value, String> {
    with_active_cdp(|cdp| fill_cdp(cdp, ref_index, text))
}

fn select_impl(ref_index: i64, text: &str) -> Result<Value, String> {
    with_active_cdp(|cdp| select_cdp(cdp, ref_index, text))
}

fn check_impl(ref_index: i64, text: &str) -> Result<Value, String> {
    with_active_cdp(|cdp| check_cdp(cdp, ref_index, text))
}

fn upload_impl(ref_index: i64, text: Option<&Value>) -> Result<Value, String> {
    with_active_cdp(|cdp| upload_cdp(cdp, ref_index, text))
}

fn drag_impl(ref_index: i64, target_ref: i64) -> Result<Value, String> {
    with_active_cdp(|cdp| drag_cdp(cdp, ref_index, target_ref))
}

fn press_impl(key: &str, ref_index: Option<i64>) -> Result<Value, String> {
    with_active_cdp(|cdp| press_cdp(cdp, key, ref_index))
}

/// `browser close`: detach only. The CDP driver does not own the user's browser, so closing
/// it would kill their real tabs; forget the remembered active tab and snapshot instead.
fn close_impl() -> Value {
    clear_snapshot();
    set_active(None);
    json!({"status": "closed", "driver": "cdp"})
}

// ---------------------------------------------------------------------------
// tests (pure helpers + local mock servers; no live browser in the default run)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    fn read_http_request(stream: &mut TcpStream) -> String {
        let mut buf: Vec<u8> = Vec::new();
        let mut b = [0u8; 1];
        loop {
            match stream.read(&mut b) {
                Ok(0) => break,
                Ok(_) => {
                    buf.push(b[0]);
                    if buf.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn read_client_frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
        let mut h = [0u8; 2];
        stream.read_exact(&mut h).expect("frame header");
        let opcode = h[0] & 0x0F;
        let masked = h[1] & 0x80 != 0;
        let mut len = (h[1] & 0x7F) as usize;
        if len == 126 {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b).expect("len16");
            len = u16::from_be_bytes(b) as usize;
        } else if len == 127 {
            let mut b = [0u8; 8];
            stream.read_exact(&mut b).expect("len64");
            len = u64::from_be_bytes(b) as usize;
        }
        let mut mask = [0u8; 4];
        if masked {
            stream.read_exact(&mut mask).expect("mask");
        }
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).expect("payload");
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        (opcode, payload)
    }

    fn write_server_frame(stream: &mut TcpStream, fin: bool, opcode: u8, payload: &[u8]) {
        let mut frame: Vec<u8> = Vec::new();
        frame.push((if fin { 0x80 } else { 0 }) | (opcode & 0x0F));
        let len = payload.len();
        if len < 126 {
            frame.push(len as u8);
        } else if len <= 0xFFFF {
            frame.push(126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        stream.write_all(&frame).expect("server frame");
    }

    // --- argument helpers ---

    #[test]
    fn int_arg_matches_python_rules() {
        assert_eq!(int_arg(Some(&json!(7))), Some(7));
        assert_eq!(int_arg(Some(&json!(-3))), Some(-3));
        assert_eq!(int_arg(Some(&json!(2.0))), Some(2));
        assert_eq!(int_arg(Some(&json!(2.5))), None);
        assert_eq!(int_arg(Some(&json!(" 42 "))), Some(42));
        assert_eq!(int_arg(Some(&json!("+5"))), Some(5));
        assert_eq!(int_arg(Some(&json!("1.0"))), None);
        assert_eq!(int_arg(Some(&json!(""))), None);
        assert_eq!(int_arg(Some(&json!(true))), None);
        assert_eq!(int_arg(Some(&Value::Null)), None);
        assert_eq!(int_arg(None), None);
        assert_eq!(int_arg_error("limit")["code"], "invalid_arg");
        assert_eq!(
            int_arg_error("ref")["error"],
            "ref must be the integer ref number from the latest snapshot."
        );
        assert_eq!(
            optional_int(&json!({}), "limit", 4000, "limit"),
            Ok(4000)
        );
        assert_eq!(
            optional_int(&json!({"limit": ""}), "limit", 4000, "limit"),
            Ok(4000)
        );
        assert_eq!(
            optional_int(&json!({"limit": "x"}), "limit", 4000, "limit")
                .unwrap_err()["error"],
            "limit must be a whole number, for example 4000."
        );
    }

    // --- URL validation ---

    #[test]
    fn normalize_http_url_accepts_and_rejects_like_python() {
        assert_eq!(
            normalize_http_url("example.com"),
            (Some("https://example.com".to_string()), None)
        );
        assert_eq!(
            normalize_http_url("  sub.domain.co.th/path?q=1 "),
            (Some("https://sub.domain.co.th/path?q=1".to_string()), None)
        );
        assert_eq!(
            normalize_http_url("https://example.com/a"),
            (Some("https://example.com/a".to_string()), None)
        );
        assert_eq!(
            normalize_http_url("http://example.com"),
            (Some("http://example.com".to_string()), None)
        );
        let (u, e) = normalize_http_url("javascript:alert(1)");
        assert!(u.is_none());
        assert_eq!(
            e.unwrap(),
            "open needs an http(s) url (scheme 'javascript:' is not allowed)."
        );
        let (u, e) = normalize_http_url("file:///C:/secret.txt");
        assert!(u.is_none());
        assert!(e.unwrap().contains("scheme 'file:' is not allowed"));
        let (u, e) = normalize_http_url("http:///path");
        assert!(u.is_none());
        assert_eq!(e.unwrap(), "open needs an http(s) url.");
        let (u, e) = normalize_http_url("not a domain");
        assert!(u.is_none());
        assert_eq!(e.unwrap(), "open needs an http(s) url.");
        let (u, e) = normalize_http_url("example.com\r\nX-Injected: 1");
        assert!(u.is_none());
        assert_eq!(e.unwrap(), "open needs an http(s) url.");
        let (u, _) = normalize_http_url("");
        assert!(u.is_none());
        // no dot -> not a bare domain, same as Python
        let (u, _) = normalize_http_url("localhost:3000");
        assert!(u.is_none());
    }

    #[test]
    fn open_instead_messages() {
        assert!(open_instead("").starts_with("browser open needs url=<http(s) url or bare domain>."));
        assert!(open_instead("file:///C:/x").starts_with("browser cannot open local paths."));
        assert!(open_instead("C:\\Users\\x.txt").starts_with("browser cannot open local paths."));
        assert!(open_instead("\\\\server\\share").starts_with("browser cannot open local paths."));
        assert!(open_instead("/home/x").starts_with("browser cannot open local paths."));
        assert!(open_instead("nonsense")
            .starts_with("Pass a full http(s) url or a bare domain (example.com)."));
    }

    #[test]
    fn new_tab_endpoint_builds_put_url() {
        let base = "http://127.0.0.1:9222/";
        assert_eq!(new_tab_endpoint(base, ""), "http://127.0.0.1:9222/json/new");
        assert_eq!(
            new_tab_endpoint(base, "https://example.com/a b?x=1&y=2#frag"),
            "http://127.0.0.1:9222/json/new?https://example.com/a%20b?x=1&y=2%23frag"
        );
        assert_eq!(encode_new_tab_query("a b#c"), "a%20b%23c");
    }

    #[test]
    fn percent_encode_matches_quote_and_quote_plus() {
        assert_eq!(percent_encode("a b/c?d=1", false, true), "a%20b/c%3Fd%3D1");
        assert_eq!(percent_encode("a b/c", true, false), "a+b%2Fc");
        assert_eq!(percent_encode("ไทย", false, true), "%E0%B9%84%E0%B8%97%E0%B8%A2");
        assert_eq!(
            media_search_url(false, "lo-fi beats"),
            "https://www.youtube.com/results?search_query=lo-fi+beats"
        );
        assert_eq!(
            media_search_url(true, "jazz/rock"),
            "https://open.spotify.com/search/jazz/rock"
        );
    }

    // --- tabs shaping ---

    fn sample_targets() -> Vec<Value> {
        json!([
            {"id": "A", "type": "page", "url": "https://example.com/", "title": "Example"},
            {"id": "B", "type": "page", "url": "https://docs.rs/serde", "title": "Serde Docs"},
            {"id": "C", "type": "page", "url": "https://youtube.com/watch?v=1", "title": "Example Video"},
            {"id": "S", "type": "service_worker", "url": "https://example.com/sw.js", "title": "sw"},
        ])
        .as_array()
        .unwrap()
        .clone()
    }

    #[test]
    fn page_targets_filters_and_tabs_shape() {
        let all = sample_targets();
        let pages = page_targets(&all);
        assert_eq!(pages.len(), 3);
        let rows = tab_rows(&pages);
        assert_eq!(rows[0]["id"], "A");
        assert_eq!(rows[1]["title"], "Serde Docs");
        assert_eq!(resolve_active_id(&rows, Some("B")), "B");
        // unknown remembered id falls back to the first page
        assert_eq!(resolve_active_id(&rows, Some("gone")), "A");
        assert_eq!(resolve_active_id(&rows, None), "A");
        assert_eq!(resolve_active_id(&[], Some("A")), "");
    }

    #[test]
    fn resolve_tab_exact_keyword_ambiguous_and_missing() {
        let rows = tab_rows(&page_targets(&sample_targets()));
        match resolve_tab(&rows, "B", false) {
            TabMatch::One(r) => assert_eq!(r["id"], "B"),
            _ => panic!("exact id should match"),
        }
        match resolve_tab(&rows, "serde docs", false) {
            TabMatch::One(r) => assert_eq!(r["id"], "B"),
            _ => panic!("title keyword should match case-insensitively"),
        }
        match resolve_tab(&rows, "EXAMPLE", false) {
            TabMatch::Ambiguous(m) => assert_eq!(m.len(), 2),
            _ => panic!("two matches should be ambiguous"),
        }
        // close_tab resolves on the url only: the title-only hit does not match
        match resolve_tab(&rows, "serde docs", true) {
            TabMatch::None => {}
            _ => panic!("url-only match must ignore titles"),
        }
        match resolve_tab(&rows, "docs.rs", true) {
            TabMatch::One(r) => assert_eq!(r["id"], "B"),
            _ => panic!("url substring should match"),
        }
        match resolve_tab(&rows, "nope", false) {
            TabMatch::None => {}
            _ => panic!("missing target"),
        }
    }

    // --- read / snapshot shaping ---

    #[test]
    fn clip_read_text_caps_head_and_tail() {
        let (text, chars, truncated) = clip_read_text("hello world", 4000);
        assert_eq!(text, "hello world");
        assert_eq!(chars, 11);
        assert!(!truncated);

        let raw = "a".repeat(1000);
        let (clipped, chars, truncated) = clip_read_text(&raw, 200);
        assert_eq!(chars, 1000);
        assert!(truncated);
        assert!(clipped.contains("\n\u{2026}[828 chars omitted]\u{2026}\n"), "{clipped:?}");
        let head = clipped.split('\n').next().unwrap();
        assert_eq!(head.chars().count(), 114);
        let tail = clipped.rsplit('\n').next().unwrap();
        assert_eq!(tail.chars().count(), 58);

        // limit 0 falls back to 4000 (Python `limit or 4000`)
        let raw = "b".repeat(5000);
        let (_, chars, truncated) = clip_read_text(&raw, 0);
        assert_eq!(chars, 5000);
        assert!(truncated);
        // limit above 16000 is capped at 16000
        let raw = "c".repeat(20000);
        let (clipped, _, truncated) = clip_read_text(&raw, 99999);
        assert!(truncated);
        assert!(clipped.contains("[4028 chars omitted]"), "{clipped:?}");
        // small limits clamp to 200, never below
        let raw = "d".repeat(500);
        let (clipped, _, truncated) = clip_read_text(&raw, 5);
        assert!(truncated);
        assert!(clipped.contains("[328 chars omitted]"), "{clipped:?}");
        // char (not byte) counting for Thai text
        let (text, chars, truncated) = clip_read_text("สวัสดี", 4000);
        assert_eq!(text, "สวัสดี");
        assert_eq!(chars, 6);
        assert!(!truncated);
    }

    #[test]
    fn shape_snapshot_rows_renumbers_and_truncates() {
        let long_name = "x".repeat(200);
        let raw = json!([
            {"ref": 0, "tag": "a", "name": "Home"},
            {"ref": 1, "tag": "input", "name": "Agree", "type": "checkbox", "checked": true},
            {"ref": 2, "tag": "input", "name": long_name, "type": "file", "accept": "image/*", "multiple": true},
            {"ref": 3, "tag": "button", "name": "Third"},
            "junk",
        ]);
        let rows = shape_snapshot_rows(&raw, 80);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["ref"], 0);
        assert_eq!(rows[0]["name"], "Home");
        assert!(rows[0].get("type").is_none());
        assert_eq!(rows[1]["type"], "checkbox");
        assert_eq!(rows[1]["checked"], true);
        assert_eq!(rows[2]["name"].as_str().unwrap().chars().count(), 120);
        assert_eq!(rows[2]["type"], "file");
        assert_eq!(rows[2]["accept"], "image/*");
        assert_eq!(rows[2]["multiple"], true);
        assert_eq!(rows[3]["ref"], 3);
        // maxRows caps the list
        let capped = shape_snapshot_rows(&raw, 2);
        assert_eq!(capped.len(), 2);
        // non-array input yields nothing
        assert!(shape_snapshot_rows(&json!({"error": "x"}), 10).is_empty());
    }

    #[test]
    fn snapshot_expr_is_a_called_arrow_with_args() {
        let expr = snapshot_expr(5);
        assert!(expr.starts_with("(({selector, maxRows, startRef}) => {"), "{expr}");
        assert!(expr.contains(r#"{"selector":"a, button, input"#), "{expr}");
        assert!(expr.contains(r#""maxRows":5"#), "{expr}");
        assert!(expr.contains(r#""startRef":0"#), "{expr}");
        assert!(expr.ends_with("})"));
    }

    // --- media helpers ---

    #[test]
    fn parse_seek_delta_forms() {
        assert_eq!(parse_seek_delta("").unwrap(), ("delta".to_string(), 0.0));
        assert_eq!(parse_seek_delta("+30").unwrap(), ("delta".to_string(), 30.0));
        assert_eq!(parse_seek_delta("-15s").unwrap(), ("delta".to_string(), -15.0));
        assert_eq!(parse_seek_delta("120").unwrap(), ("abs".to_string(), 120.0));
        assert_eq!(parse_seek_delta("2:15").unwrap(), ("abs".to_string(), 135.0));
        assert_eq!(parse_seek_delta("1:00:30").unwrap(), ("abs".to_string(), 3630.0));
        assert!(parse_seek_delta("abc").is_err());
        assert!(parse_seek_delta("1:2:3:4").is_err());
        assert_eq!(
            parse_seek_delta("abc").unwrap_err(),
            "seek must be a time such as '+30', '-15', '120', or '2:15'."
        );
    }

    #[test]
    fn media_host_matching() {
        let yt = media_domains("youtube").unwrap();
        assert!(host_matches("https://www.youtube.com/watch?v=1", yt));
        assert!(host_matches("https://youtube.com/", yt));
        assert!(host_matches("https://youtu.be/abc", yt));
        assert!(!host_matches("https://notyoutube.com/", yt));
        assert!(!host_matches("", yt));
        assert!(host_matches("https://open.spotify.com/track/1", media_domains("spotify").unwrap()));
        assert!(!host_matches("https://open.spotify.com/track/1", yt));
        assert!(media_domains("auto").unwrap().contains(&"open.spotify.com"));
        assert!(media_domains("vimeo").is_none());
        assert_eq!(url_host("https://user@Example.COM.:443/x"), "example.com");
    }

    // --- dispatch validation (no browser touched) ---

    #[test]
    fn dispatch_validates_like_python_before_any_browser_call() {
        let out = Browser.call(&json!({"action": "explode"})).unwrap();
        assert!(out["error"]
            .as_str()
            .unwrap()
            .starts_with("browser action must be open, read, scroll"));

        for action in ["click", "fill", "type", "select", "check", "hover", "upload"] {
            let out = Browser.call(&json!({"action": action})).unwrap();
            assert_eq!(
                out["error"],
                format!("browser {action} requires ref from the latest snapshot."),
                "{action}"
            );
            assert_eq!(out["code"], "invalid_arg");
            let out = Browser.call(&json!({"action": action, "ref": "abc"})).unwrap();
            assert_eq!(out["code"], "invalid_arg", "{action}");
            assert_eq!(
                out["error"], "ref must be the integer ref number from the latest snapshot.",
                "{action}"
            );
        }
        let out = Browser.call(&json!({"action": "drag", "ref": 1})).unwrap();
        assert_eq!(
            out["error"],
            "target_ref is required: the drop-target ref number from the last snapshot."
        );
        let out = Browser.call(&json!({"action": "drag", "ref": 1, "target_ref": "z"})).unwrap();
        assert_eq!(out["code"], "invalid_arg");
        assert_eq!(
            out["error"],
            "target_ref must be the integer ref number from the latest snapshot."
        );
        let out = Browser.call(&json!({"action": "drag", "target_ref": 2})).unwrap();
        assert_eq!(
            out["error"],
            "browser drag requires ref from the latest snapshot."
        );
        let out = Browser.call(&json!({"action": "drag", "ref": "x", "target_ref": 2})).unwrap();
        assert_eq!(out["code"], "invalid_arg");
        // Python validates ref before key for press (differential harness caught this).
        assert_eq!(
            Browser.call(&json!({"action": "press"})).unwrap()["error"],
            "browser press requires ref from the latest snapshot."
        );
        let out = Browser.call(&json!({"action": "press", "key": "Enter", "ref": "x"})).unwrap();
        assert_eq!(out["code"], "invalid_arg");
        assert_eq!(
            out["error"],
            "ref must be the integer ref number from the latest snapshot."
        );
    }

    #[test]
    fn dispatch_rejects_bad_urls_and_numbers_without_touching_the_browser() {
        let out = Browser.call(&json!({"action": "open", "url": "javascript:alert(1)"})).unwrap();
        let err = out["error"].as_str().unwrap();
        assert!(err.contains("(scheme 'javascript:' is not allowed)."), "{err}");
        assert!(err.contains("Pass a full http(s) url or a bare domain"), "{err}");

        let out = Browser.call(&json!({"action": "open", "url": "file:///C:/x"})).unwrap();
        assert!(out["error"]
            .as_str()
            .unwrap()
            .contains("browser cannot open local paths."));

        let out = Browser.call(&json!({"action": "open"})).unwrap();
        assert!(out["error"]
            .as_str()
            .unwrap()
            .starts_with("open needs an http(s) url. browser open needs url="));

        let out = Browser.call(&json!({"action": "new_tab", "url": "not a url"})).unwrap();
        assert!(out["error"]
            .as_str()
            .unwrap()
            .contains("Pass a full http(s) url or a bare domain"));

        let out = Browser.call(&json!({"action": "read", "limit": "abc"})).unwrap();
        assert_eq!(out["error"], "limit must be a whole number, for example 4000.");
        let out = Browser.call(&json!({"action": "scroll", "amount": "abc"})).unwrap();
        assert_eq!(out["error"], "amount must be a whole number, for example 600.");
        let out = Browser.call(&json!({"action": "snapshot", "limit": 1.5})).unwrap();
        assert_eq!(out["error"], "limit must be a whole number, for example 4000.");
    }

    #[test]
    fn media_action_alias_and_validation() {
        let out = Browser.call(&json!({"action": "media_action", "media_action": "bogus"})).unwrap();
        assert_eq!(out["code"], "invalid_arg");
        let err = out["error"].as_str().unwrap();
        assert!(err.starts_with("media_action must be one of: list_tracks, mute, next"), "{err}");
        assert!(err.contains("volume_up."), "{err}");

        // bad seek fails before any CDP call
        let out = Browser.call(&json!({"action": "media_tab", "media_action": "seek", "seek": "abc"})).unwrap();
        assert_eq!(out["code"], "invalid_arg");
        assert!(out["error"].as_str().unwrap().starts_with("seek must be a time"));

        // bad index fails before any CDP call
        let out = Browser.call(&json!({"action": "media_tab", "media_action": "pick_track", "index": "two"})).unwrap();
        assert_eq!(out["code"], "invalid_arg");
        assert_eq!(out["error"], "index must be a whole number, for example 1.");
    }

    // --- WebSocket client against a local mock CDP server ---

    #[test]
    fn ws_url_parsing_and_base64() {
        let u = parse_ws_url("ws://127.0.0.1:9222/devtools/page/ABC").unwrap();
        assert_eq!(u.host, "127.0.0.1");
        assert_eq!(u.port, 9222);
        assert_eq!(u.path, "/devtools/page/ABC");
        let u = parse_ws_url("ws://example.test").unwrap();
        assert_eq!(u.port, 80);
        assert_eq!(u.path, "/");
        assert!(parse_ws_url("wss://example.test/x").is_err());
        assert!(parse_ws_url("http://example.test/x").is_err());
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(&[0, 1, 2]), "AAEC");
        assert_eq!(base64_encode(&[0xFF]), "/w==");
        assert_eq!(base64_encode(&pseudo_random_bytes(16)).len(), 24);
        assert_eq!(ws_from_http("http://127.0.0.1:9222/").as_deref(), Some("ws://127.0.0.1:9222"));
        assert!(ws_from_http("ftp://x").is_none());
    }

    #[test]
    fn ws_cdp_eval_round_trip_handles_ping_events_and_fragments() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("GET /devtools/page/T1 HTTP/1.1"), "{req}");
            assert!(req.contains("Sec-WebSocket-Key: "), "{req}");
            assert!(req.contains("Sec-WebSocket-Version: 13"), "{req}");
            stream
                .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: dummy\r\n\r\n")
                .unwrap();
            let (opcode, payload) = read_client_frame(&mut stream);
            assert_eq!(opcode, 1, "client must send a masked text frame");
            let msg: Value = serde_json::from_slice(&payload).unwrap();
            assert_eq!(msg["method"], "Runtime.evaluate");
            assert_eq!(msg["params"]["expression"], "6*7");
            assert_eq!(msg["params"]["returnByValue"], true);
            let id = msg["id"].as_i64().unwrap();
            // a ping the client must answer, an unrelated event it must skip, then a
            // fragmented response it must reassemble
            write_server_frame(&mut stream, true, 0x9, b"hi");
            write_server_frame(
                &mut stream,
                true,
                0x1,
                br#"{"method":"Runtime.executionContextCreated","params":{}}"#,
            );
            let body = format!(
                r#"{{"id":{},"result":{{"result":{{"type":"number","value":42}}}}}}"#,
                id
            );
            let (a, b) = body.split_at(body.len() / 2);
            write_server_frame(&mut stream, false, 0x1, a.as_bytes());
            write_server_frame(&mut stream, true, 0x0, b.as_bytes());
            let (op2, p2) = read_client_frame(&mut stream);
            assert_eq!(op2, 0xA, "client must answer the ping with a pong");
            assert_eq!(p2, b"hi");
        });
        let url = parse_ws_url(&format!("ws://127.0.0.1:{port}/devtools/page/T1")).unwrap();
        let ws = WsConn::connect(&url, Duration::from_secs(3)).expect("connect");
        let mut cdp = Cdp::new(ws);
        let v = cdp.eval("6*7").expect("eval");
        assert_eq!(v.as_i64(), Some(42));
        handle.join().unwrap();
    }

    #[test]
    fn ws_cdp_eval_surfaces_exception_details() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = read_http_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
                .unwrap();
            let (_, payload) = read_client_frame(&mut stream);
            let msg: Value = serde_json::from_slice(&payload).unwrap();
            let id = msg["id"].as_i64().unwrap();
            let body = format!(
                r#"{{"id":{},"result":{{"result":{{"type":"object","subtype":"error"}},"exceptionDetails":{{"text":"Uncaught","exception":{{"description":"ReferenceError: nope is not defined"}}}}}}}}"#,
                id
            );
            write_server_frame(&mut stream, true, 0x1, body.as_bytes());
        });
        let url = parse_ws_url(&format!("ws://127.0.0.1:{port}/devtools/page/T1")).unwrap();
        let ws = WsConn::connect(&url, Duration::from_secs(3)).expect("connect");
        let mut cdp = Cdp::new(ws);
        let err = cdp.eval("nope").expect_err("exception");
        assert!(err.contains("page script error: ReferenceError: nope is not defined"), "{err}");
        handle.join().unwrap();
    }

    #[test]
    fn ws_eval_times_out_when_server_never_answers() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = read_http_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
                .unwrap();
            let _ = read_client_frame(&mut stream);
            std::thread::sleep(Duration::from_millis(700));
        });
        let url = parse_ws_url(&format!("ws://127.0.0.1:{port}/devtools/page/T1")).unwrap();
        let ws = WsConn::connect(&url, Duration::from_millis(250)).expect("connect");
        let mut cdp = Cdp::new(ws);
        let err = cdp.eval("1+1").expect_err("timeout");
        assert!(err.contains("websocket read"), "{err}");
        let _ = handle.join();
    }

    // --- ref-based input: pure helpers ---

    fn test_state_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn ref_elem(tag: &str, etype: &str, role: &str) -> RefElement {
        RefElement {
            tag: tag.to_string(),
            etype: etype.to_string(),
            role: role.to_string(),
            read_only: false,
            disabled: false,
            content_editable: false,
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            visible: true,
            checked: None,
        }
    }

    #[test]
    fn result_contract_shapes_match_python() {
        let c = completed_result("click", 3, "cdp", Some(true), false, json!({"dispatched": true}));
        assert_eq!(c["status"], "clicked");
        assert_eq!(c["driver"], "cdp");
        assert_eq!(c["ref"], 3);
        assert_eq!(c["outcome"], "command_completed_unverified");
        assert_eq!(c["dispatch_state"], "dispatched");
        assert_eq!(c["retry_safe"], false);
        assert_eq!(c["retryable"], false);
        assert_eq!(c["recovery_action"], "snapshot_and_inspect");
        assert!(c["recovery_hint"]
            .as_str()
            .unwrap()
            .starts_with("The command completed but the page-level effect is not confirmed."));
        assert_eq!(c["verification"]["command_completed"], true);
        assert_eq!(c["verification"]["reported_ok"], true);
        assert_eq!(c["verification"]["effect_confirmed"], false);
        assert_eq!(c["verification"]["verification_level"], "command_acknowledged");
        assert_eq!(c["verification"]["dispatched"], true);

        let c2 = completed_result("fill", 1, "cdp", Some(true), true, json!({"ok": true}));
        assert_eq!(c2["status"], "filled", "Python contract: non-click status is filled");
        assert_eq!(c2["outcome"], "effect_confirmed");
        assert_eq!(c2["recovery_action"], "none");
        assert!(c2.get("recovery_hint").is_none());
        assert_eq!(c2["verification"]["verification_level"], "effect_confirmed");
        assert_eq!(c2["verification"]["effect_confirmed"], true);

        let r = rejected_result("click", "Snapshot is stale; take a new snapshot before acting.", 2);
        assert_eq!(
            r["error"],
            "browser click failed: BrowserActionRejected: Snapshot is stale; take a new snapshot before acting."
        );
        assert_eq!(r["code"], "browser_action_rejected_before_dispatch");
        assert_eq!(r["action"], "click");
        assert_eq!(r["outcome"], "rejected_before_dispatch");
        assert_eq!(r["dispatch_state"], "not_dispatched");
        assert_eq!(r["action_dispatched"], false);
        assert_eq!(r["retry_safe"], false);
        assert_eq!(r["retryable"], false);
        assert_eq!(r["recovery_action"], "snapshot_and_inspect");
        assert!(r["recovery_hint"]
            .as_str()
            .unwrap()
            .starts_with("No input was dispatched."));
        assert_eq!(r["verification"]["verification_level"], "validation_rejected");
        assert_eq!(r["verification"]["command_completed"], false);
        assert_eq!(r["verification"]["reported_ok"], Value::Null);
        assert_eq!(r["driver"], "cdp");
        assert_eq!(r["ref"], 2);

        let u = unknown_result("click", "websocket read: timed out", 4);
        assert_eq!(
            u["error"],
            "browser click failed: BrowserActionOutcomeUnknown: click outcome unknown: websocket read: timed out"
        );
        assert_eq!(u["code"], "browser_action_outcome_unknown");
        assert_eq!(u["action"], "click");
        assert_eq!(u["outcome"], "unknown");
        assert_eq!(u["dispatch_state"], "unknown");
        assert_eq!(u["recovery_action"], "snapshot_and_inspect");
        assert_eq!(u["verification"]["verification_level"], "unknown");
        assert_eq!(u["driver"], "cdp");
        assert_eq!(u["ref"], 4);

        let mut res = json!({"status": "pressed"});
        res = consumed(res);
        assert_eq!(res["snapshot_consumed"], true);
    }

    #[test]
    fn key_specs_parse_named_chords_and_chars() {
        let enter = parse_key_spec("Enter").unwrap();
        assert_eq!(enter.key, "Enter");
        assert_eq!(enter.code, "Enter");
        assert_eq!(enter.vk, 13);
        assert_eq!(enter.text.as_deref(), Some("\r"));
        assert_eq!(enter.modifiers, 0);

        let chord = parse_key_spec("Control+a").unwrap();
        assert_eq!(chord.key, "a");
        assert_eq!(chord.code, "KeyA");
        assert_eq!(chord.vk, 65);
        assert_eq!(chord.modifiers, 2);
        assert!(chord.text.is_none(), "ctrl suppresses text");

        let shifted = parse_key_spec("Shift+Tab").unwrap();
        assert_eq!(shifted.key, "Tab");
        assert_eq!(shifted.code, "Tab");
        assert_eq!(shifted.modifiers, 8);

        let upper = parse_key_spec("Shift+b").unwrap();
        assert_eq!(upper.key, "B");
        assert_eq!(upper.text.as_deref(), Some("B"));
        assert_eq!(upper.modifiers, 8);

        let plain = parse_key_spec("x").unwrap();
        assert_eq!(plain.key, "x");
        assert_eq!(plain.text.as_deref(), Some("x"));
        assert_eq!(plain.modifiers, 0);

        assert_eq!(parse_key_spec("ArrowDown").unwrap().vk, 40);
        assert_eq!(parse_key_spec("Escape").unwrap().vk, 27);
        assert_eq!(parse_key_spec("F5").unwrap().vk, 116);
        assert_eq!(parse_key_spec(" ").unwrap().code, "Space");
        assert_eq!(parse_key_spec("+").unwrap().key, "+");
        let ctrl_plus = parse_key_spec("Control++").unwrap();
        assert_eq!(ctrl_plus.key, "+");
        assert_eq!(ctrl_plus.modifiers, 2);
        assert!(parse_key_spec("NotAKey").is_err());
        assert!(parse_key_spec("Bogus+a").is_err());
        assert!(parse_key_spec("").is_err());

        assert_eq!(
            parse_key_sequence(" Control+a , Enter ,, "),
            vec!["Control+a".to_string(), "Enter".to_string()]
        );
        assert!(parse_key_sequence("").is_empty());
    }

    #[test]
    fn fill_type_and_check_validation_messages_match_python() {
        // fill
        assert_eq!(
            fill_rejection(&ref_elem("select", "select-one", "")).unwrap(),
            "ref points to a <select>; fill cannot set dropdowns — use browser action='select' with ref and text=<option label or value>."
        );
        let mut disabled = ref_elem("input", "text", "");
        disabled.disabled = true;
        assert_eq!(
            fill_rejection(&disabled).unwrap(),
            "ref points to a disabled element; it cannot be filled."
        );
        let mut ro = ref_elem("input", "text", "");
        ro.read_only = true;
        assert_eq!(
            fill_rejection(&ro).unwrap(),
            "ref points to a readonly element; it cannot be filled."
        );
        assert_eq!(
            fill_rejection(&ref_elem("input", "checkbox", "")).unwrap(),
            "ref points to a checkbox; fill cannot set it — use browser action='check' with ref and text='true' or 'false' (or click only to toggle)."
        );
        assert_eq!(
            fill_rejection(&ref_elem("input", "file", "")).unwrap(),
            "ref points to a file; fill cannot set it — use browser action='upload' with ref and text=<local file path; comma-separate paths for multiple>."
        );
        assert_eq!(
            fill_rejection(&ref_elem("div", "", "switch")).unwrap(),
            "ref points to a switch; fill cannot set it — use browser action='check' with ref and text='true' or 'false' (or click only to toggle)."
        );
        assert_eq!(
            fill_rejection(&ref_elem("input", "password", "")).unwrap(),
            "ref points to a password field; browser fill refuses to type secrets. Ask the user to type it, or use press on visible fields only."
        );
        assert!(fill_rejection(&ref_elem("input", "text", "")).is_none());
        assert!(fill_rejection(&ref_elem("textarea", "", "")).is_none());

        // type
        assert_eq!(
            type_rejection(&ref_elem("button", "", "")).unwrap(),
            "ref does not point to a text entry (input, textarea, or contenteditable). Use fill to set a value, click to activate, or press with ref for keys."
        );
        assert_eq!(
            type_rejection(&ref_elem("input", "file", "")).unwrap(),
            "ref points to a file; type cannot set it — use browser action='upload' with ref and text=<local file path>."
        );
        assert_eq!(
            type_rejection(&ref_elem("input", "radio", "")).unwrap(),
            "ref points to a radio; type cannot set it — use browser action='check' with ref and text='true' or 'false'."
        );
        assert_eq!(
            type_rejection(&disabled).unwrap(),
            "ref points to a disabled element; it cannot be typed into."
        );
        assert_eq!(
            type_rejection(&ro).unwrap(),
            "ref points to a readonly element; it cannot be typed into."
        );
        assert_eq!(
            type_rejection(&ref_elem("input", "password", "")).unwrap(),
            "ref points to a password field; browser type refuses to type secrets. Ask the user to type it, or use press on visible fields only."
        );
        assert!(type_rejection(&ref_elem("input", "text", "")).is_none());
        let mut ce = ref_elem("div", "", "");
        ce.content_editable = true;
        assert!(type_rejection(&ce).is_none());

        // check state + kind
        assert_eq!(check_state_arg("true"), Some(true));
        assert_eq!(check_state_arg(" YES "), Some(true));
        assert_eq!(check_state_arg("on"), Some(true));
        assert_eq!(check_state_arg("false"), Some(false));
        assert_eq!(check_state_arg("0"), Some(false));
        assert_eq!(check_state_arg("unchecked"), Some(false));
        assert_eq!(check_state_arg("maybe"), None);
        assert_eq!(effective_check_kind(&ref_elem("input", "checkbox", "")), "checkbox");
        assert_eq!(effective_check_kind(&ref_elem("input", "radio", "")), "radio");
        assert_eq!(effective_check_kind(&ref_elem("div", "", "switch")), "switch");
        assert_eq!(effective_check_kind(&ref_elem("input", "text", "checkbox")), "checkbox");
        assert_eq!(effective_check_kind(&ref_elem("input", "text", "")), "");
        assert_eq!(effective_check_kind(&ref_elem("button", "", "")), "");
    }

    #[test]
    fn select_option_matching_and_upload_paths() {
        let options = parse_select_options(&json!([
            {"value": "th", "label": "Thailand", "disabled": false},
            {"value": "jp", "label": "Japan", "disabled": false},
            {"value": "jp2", "label": "japan", "disabled": false},
            {"value": "old", "label": "Retired", "disabled": true}
        ]));
        assert_eq!(options.len(), 4);
        assert_eq!(choose_option(&options, "th").unwrap().label, "Thailand");
        assert_eq!(choose_option(&options, "Thailand").unwrap().value, "th");
        // case-insensitive label matches two distinct values -> ambiguous
        let err = choose_option(&options, "JAPAN").unwrap_err();
        assert_eq!(
            err,
            "option 'JAPAN' is ambiguous (more than one value matches). Available: Thailand=th, Japan=jp, japan=jp2, Retired=old. Use an exact option value."
        );
        // exact label resolves the tie
        assert_eq!(choose_option(&options, "Japan").unwrap().value, "jp");
        assert_eq!(
            choose_option(&options, "Narnia").unwrap_err(),
            "no option matching 'Narnia'. Available: Thailand=th, Japan=jp, japan=jp2, Retired=old."
        );
        assert_eq!(
            choose_option(&options, "old").unwrap_err(),
            "option 'Retired' is disabled and cannot be selected."
        );
        assert!(parse_select_options(&json!({"nope": 1})).is_empty());
        assert!(parse_select_options(&json!([1, "x"])).is_empty());

        assert_eq!(
            parse_upload_paths(Some(&json!(" C:/a.txt , D:/b.txt ,, "))),
            vec!["C:/a.txt".to_string(), "D:/b.txt".to_string()]
        );
        assert_eq!(
            parse_upload_paths(Some(&json!(["C:/a.txt", "", " D:/b.txt "]))),
            vec!["C:/a.txt".to_string(), "D:/b.txt".to_string()]
        );
        assert!(parse_upload_paths(Some(&Value::Null)).is_empty());
        assert!(parse_upload_paths(None).is_empty());
        assert!(parse_upload_paths(Some(&json!("  ,  "))).is_empty());

        assert!(is_abs_path("C:/x/a.txt"));
        assert!(is_abs_path("C:\\x\\a.txt"));
        assert!(is_abs_path("/home/a.txt"));
        assert!(is_abs_path("\\\\server\\share\\a.txt"));
        assert!(!is_abs_path("a.txt"));
        assert!(!is_abs_path("sub/a.txt"));
        assert!(!is_abs_path("C:a.txt"));
        assert_eq!(parse_upload_kind(&json!("input|file||multi|image/*")), (true, "image/*".to_string()));
        assert_eq!(parse_upload_kind(&json!("input|file||")), (false, String::new()));
        assert_eq!(parse_upload_kind(&Value::Null), (false, String::new()));
    }

    #[test]
    fn probe_expr_and_element_parsing() {
        let expr = elem_probe_expr(3);
        assert!(expr.starts_with("(() => { /*hark:probe:3*/"), "{expr}");
        assert!(expr.contains(r#"document.querySelector("[data-hark-ref=\"3\"]")"#), "{expr}");
        assert!(expr.contains("getBoundingClientRect"), "{expr}");
        assert!(focus_expr(1).contains("/*hark:focus:1*/"));
        assert!(focus_select_expr(1).contains("/*hark:focus-select:1*/"));
        assert!(value_expr(1).contains("/*hark:value:1*/"));
        assert!(options_expr(1).contains("/*hark:options:1*/"));
        assert!(set_select_value_expr(1, "jp").contains("/*hark:set-value:1*/"));
        assert!(set_select_value_expr(1, "jp").contains("\"jp\""));
        assert!(upload_kind_expr(1).contains("/*hark:upload-kind:1*/"));
        assert!(files_expr(1).contains("/*hark:files:1*/"));

        assert!(ref_element_from_probe(&json!({"found": false})).is_none());
        assert!(ref_element_from_probe(&json!({"found": true, "connected": false})).is_none());
        let e = ref_element_from_probe(&json!({
            "found": true, "connected": true, "tag": "input", "type": "checkbox", "role": "",
            "readOnly": false, "disabled": false, "contentEditable": false,
            "x": 5.0, "y": 6.0, "width": 10.0, "height": 4.0, "visible": true, "checked": true
        }))
        .unwrap();
        assert_eq!(e.tag, "input");
        assert_eq!(e.etype, "checkbox");
        assert_eq!(e.x, 5.0);
        assert_eq!(e.y, 6.0);
        assert_eq!(e.width, 10.0);
        assert_eq!(e.checked, Some(true));
    }

    // --- ref-based input: local mock CDP server ---

    fn try_read_client_frame(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
        let mut h = [0u8; 2];
        stream.read_exact(&mut h).ok()?;
        let opcode = h[0] & 0x0F;
        let masked = h[1] & 0x80 != 0;
        let mut len = (h[1] & 0x7F) as usize;
        if len == 126 {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b).ok()?;
            len = u16::from_be_bytes(b) as usize;
        } else if len == 127 {
            let mut b = [0u8; 8];
            stream.read_exact(&mut b).ok()?;
            len = u64::from_be_bytes(b) as usize;
        }
        let mut mask = [0u8; 4];
        if masked {
            stream.read_exact(&mut mask).ok()?;
        }
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).ok()?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        Some((opcode, payload))
    }

    type MockCalls = Arc<Mutex<Vec<Value>>>;

    /// One-connection CDP mock: the handler returns the `result` object for each request
    /// (or `{"__cdp_error": "message"}` to answer with a CDP error).
    fn spawn_mock_cdp<F>(handler: F) -> (String, MockCalls, std::thread::JoinHandle<()>)
    where
        F: Fn(&Value) -> Value + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let calls: MockCalls = Arc::new(Mutex::new(Vec::new()));
        let calls_thread = calls.clone();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = read_http_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
                .expect("handshake reply");
            while let Some((opcode, payload)) = try_read_client_frame(&mut stream) {
                if opcode == 0x8 {
                    break;
                }
                if opcode != 0x1 {
                    continue;
                }
                let Ok(msg) = serde_json::from_slice::<Value>(&payload) else {
                    continue;
                };
                let id = msg.get("id").cloned().unwrap_or(Value::Null);
                calls_thread.lock().unwrap().push(msg.clone());
                let result = handler(&msg);
                let resp = match result.get("__cdp_error").and_then(|v| v.as_str()) {
                    Some(err) => json!({"id": id, "error": {"message": err}}),
                    None => json!({"id": id, "result": result}),
                };
                let text = serde_json::to_string(&resp).expect("encode reply");
                write_server_frame(&mut stream, true, 0x1, text.as_bytes());
            }
        });
        (format!("ws://127.0.0.1:{port}/devtools/page/T1"), calls, handle)
    }

    fn connect_mock(url: &str) -> Cdp {
        let parsed = parse_ws_url(url).expect("ws url");
        let ws = WsConn::connect(&parsed, Duration::from_secs(3)).expect("connect");
        Cdp::new(ws)
    }

    fn eval_value(v: Value) -> Value {
        json!({"result": {"type": "object", "value": v}})
    }

    fn page_info_reply(url: &str, title: &str) -> Value {
        eval_value(json!({"url": url, "title": title}))
    }

    fn probe_reply(fields: Value) -> Value {
        eval_value(fields)
    }

    fn base_probe(tag: &str, etype: &str) -> Value {
        json!({
            "found": true, "connected": true, "tag": tag, "type": etype, "role": "",
            "readOnly": false, "disabled": false, "contentEditable": false,
            "x": 50.0, "y": 40.0, "width": 20.0, "height": 20.0, "visible": true,
            "checked": null
        })
    }

    fn method_of(m: &Value) -> &str {
        m["method"].as_str().unwrap_or("")
    }

    fn expr_of(m: &Value) -> &str {
        m["params"]["expression"].as_str().unwrap_or("")
    }

    fn count_method(calls: &MockCalls, method: &str) -> usize {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|m| method_of(m) == method)
            .count()
    }

    #[test]
    fn click_over_mock_cdp_dispatches_mouse_and_returns_contract() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "Example")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("button", ""))
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Go".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = click_cdp(&mut cdp, 0).expect("click");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "clicked");
        assert_eq!(out["driver"], "cdp");
        assert_eq!(out["ref"], 0);
        assert_eq!(out["outcome"], "command_completed_unverified");
        assert_eq!(out["dispatch_state"], "dispatched");
        assert_eq!(out["retry_safe"], false);
        assert_eq!(out["recovery_action"], "snapshot_and_inspect");
        assert_eq!(out["verification"]["command_completed"], true);
        assert_eq!(out["verification"]["reported_ok"], true);
        assert_eq!(out["verification"]["effect_confirmed"], false);
        assert_eq!(out["verification"]["verification_level"], "command_acknowledged");
        assert_eq!(out["verification"]["dispatched"], true);
        assert_eq!(out["verification"]["url_changed"], false);
        assert_eq!(out["verification"]["title_changed"], false);
        assert_eq!(out["verification"]["target_visible"], true);
        assert_eq!(out["verification"]["observable_change"], false);
        assert_eq!(out["url"], "https://example.com/");
        assert_eq!(out["snapshot_consumed"], true);
        assert!(lock_state().snapshot_url.is_none(), "click consumes the snapshot");

        let recorded = calls.lock().unwrap();
        let mouse: Vec<&Value> = recorded
            .iter()
            .filter(|m| method_of(m) == "Input.dispatchMouseEvent")
            .collect();
        assert_eq!(mouse.len(), 3);
        assert_eq!(mouse[0]["params"]["type"], "mouseMoved");
        assert_eq!(mouse[0]["params"]["x"], 50.0);
        assert_eq!(mouse[0]["params"]["y"], 40.0);
        assert_eq!(mouse[1]["params"]["type"], "mousePressed");
        assert_eq!(mouse[1]["params"]["button"], "left");
        assert_eq!(mouse[1]["params"]["buttons"], 1);
        assert_eq!(mouse[1]["params"]["clickCount"], 1);
        assert_eq!(mouse[1]["params"]["x"], 50.0);
        assert_eq!(mouse[2]["params"]["type"], "mouseReleased");
        assert_eq!(mouse[2]["params"]["buttons"], 0);
    }

    #[test]
    fn click_rejects_stale_snapshot_and_unknown_ref_without_dispatch() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "Example")
                } else if expr.contains("/*hark:probe:") {
                    probe_reply(base_probe("button", ""))
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        let mut cdp = connect_mock(&url);

        // no snapshot at all -> stale rejection
        let out = click_cdp(&mut cdp, 0).expect("rejected");
        assert_eq!(out["code"], "browser_action_rejected_before_dispatch");
        assert_eq!(out["outcome"], "rejected_before_dispatch");
        assert_eq!(out["dispatch_state"], "not_dispatched");
        assert_eq!(out["action_dispatched"], false);
        assert_eq!(out["verification"]["verification_level"], "validation_rejected");
        assert_eq!(out["ref"], 0);
        assert_eq!(
            out["error"],
            "browser click failed: BrowserActionRejected: Snapshot is stale; take a new snapshot before acting."
        );

        // snapshot exists but the ref index is unknown
        set_snapshot("https://example.com/".to_string(), vec!["Go".to_string()]);
        let out = click_cdp(&mut cdp, 5).expect("rejected");
        assert_eq!(
            out["error"],
            "browser click failed: BrowserActionRejected: Unknown or stale ref; take a new snapshot and use one of its refs."
        );
        assert!(lock_state().snapshot_url.is_some(), "unknown ref keeps the snapshot");

        // snapshot url differs from the page url -> stale, snapshot cleared
        set_snapshot("https://other.test/".to_string(), vec!["Go".to_string()]);
        let out = click_cdp(&mut cdp, 0).expect("rejected");
        assert_eq!(
            out["error"],
            "browser click failed: BrowserActionRejected: Snapshot is stale; take a new snapshot before acting."
        );
        assert!(lock_state().snapshot_url.is_none());
        drop(cdp);
        handle.join().unwrap();
        assert_eq!(count_method(&calls, "Input.dispatchMouseEvent"), 0);

        // element missing from the page -> stale ref, that ref is dropped
        let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "Example")
                } else if expr.contains("/*hark:probe:") {
                    eval_value(json!({"found": false}))
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Go".to_string(), "Next".to_string()]);
        let mut cdp2 = connect_mock(&url2);
        let out = click_cdp(&mut cdp2, 0).expect("rejected");
        assert_eq!(
            out["error"],
            "browser click failed: BrowserActionRejected: Ref is stale: its element was replaced in the page; take a new snapshot."
        );
        assert_eq!(lock_state().snapshot_live, vec![false, true]);
        drop(cdp2);
        handle2.join().unwrap();
        assert_eq!(count_method(&calls2, "Input.dispatchMouseEvent"), 0);
    }

    #[test]
    fn click_reports_outcome_unknown_when_dispatch_fails() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "Example")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("button", ""))
                } else {
                    eval_value(Value::Null)
                }
            }
            "Input.dispatchMouseEvent" => {
                if msg["params"]["type"] == "mousePressed" {
                    json!({"__cdp_error": "cannot dispatch"})
                } else {
                    json!({})
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Go".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = click_cdp(&mut cdp, 0).expect("unknown");
        drop(cdp);
        handle.join().unwrap();
        assert_eq!(out["code"], "browser_action_outcome_unknown");
        assert_eq!(out["outcome"], "unknown");
        assert_eq!(out["ref"], 0);
        assert_eq!(
            out["error"],
            "browser click failed: BrowserActionOutcomeUnknown: click outcome unknown: CDP Input.dispatchMouseEvent failed: cannot dispatch"
        );
        assert!(lock_state().snapshot_url.is_none());
        assert!(count_method(&calls, "Input.dispatchMouseEvent") >= 1);
    }

    #[test]
    fn fill_over_mock_cdp_inserts_text_and_confirms_value() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/form", "Form")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("input", "text"))
                } else if expr.contains("/*hark:focus-select:0*/") {
                    eval_value(json!(true))
                } else if expr.contains("/*hark:value:0*/") {
                    json!({"result": {"type": "string", "value": "hello world"}})
                } else {
                    eval_value(Value::Null)
                }
            }
            "Input.insertText" => json!({}),
            _ => json!({}),
        });
        set_snapshot("https://example.com/form".to_string(), vec!["Name".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = fill_cdp(&mut cdp, 0, "hello world").expect("fill");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "filled");
        assert_eq!(out["driver"], "cdp");
        assert_eq!(out["ref"], 0);
        assert_eq!(out["outcome"], "effect_confirmed");
        assert_eq!(out["recovery_action"], "none");
        assert!(out.get("recovery_hint").is_none());
        assert_eq!(out["verification"]["ok"], true);
        assert_eq!(out["verification"]["value"], "hello world");
        assert_eq!(out["verification"]["value_observed"], true);
        assert_eq!(out["verification"]["effect_confirmed"], true);
        assert_eq!(out["verification"]["verification_level"], "effect_confirmed");
        assert!(out.get("snapshot_consumed").is_none(), "no navigation happened");
        assert_eq!(lock_state().snapshot_url.as_deref(), Some("https://example.com/form"));
        assert_eq!(lock_state().snapshot_live, vec![false], "fill drops only its own ref");

        let recorded = calls.lock().unwrap();
        let insert: Vec<&Value> = recorded
            .iter()
            .filter(|m| method_of(m) == "Input.insertText")
            .collect();
        assert_eq!(insert.len(), 1);
        assert_eq!(insert[0]["params"]["text"], "hello world");
        assert!(recorded
            .iter()
            .any(|m| method_of(m) == "Runtime.evaluate" && expr_of(m).contains("/*hark:focus-select:0*/")));
        assert!(recorded
            .iter()
            .any(|m| method_of(m) == "Runtime.evaluate" && expr_of(m).contains("/*hark:value:0*/")));
    }

    #[test]
    fn fill_empty_text_clears_with_backspace_and_rejects_before_dispatch() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("input", "text"))
                } else if expr.contains("/*hark:focus-select:0*/") {
                    eval_value(json!(true))
                } else if expr.contains("/*hark:value:0*/") {
                    json!({"result": {"type": "string", "value": ""}})
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Name".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = fill_cdp(&mut cdp, 0, "").expect("fill");
        assert_eq!(out["outcome"], "effect_confirmed");
        assert_eq!(out["verification"]["value"], "");
        assert_eq!(count_method(&calls, "Input.insertText"), 0);
        let recorded = calls.lock().unwrap();
        let keys: Vec<&Value> = recorded
            .iter()
            .filter(|m| method_of(m) == "Input.dispatchKeyEvent")
            .collect();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0]["params"]["key"], "Backspace");
        assert_eq!(keys[0]["params"]["type"], "keyDown");
        assert_eq!(keys[1]["params"]["type"], "keyUp");
        drop(recorded);
        drop(cdp);
        handle.join().unwrap();

        // a <select> ref is rejected before any focus/insert
        let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("select", "select-one"))
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Country".to_string()]);
        let mut cdp2 = connect_mock(&url2);
        let out = fill_cdp(&mut cdp2, 0, "x").expect("rejected");
        assert_eq!(out["code"], "browser_action_rejected_before_dispatch");
        assert_eq!(
            out["error"],
            "browser fill failed: BrowserActionRejected: ref points to a <select>; fill cannot set dropdowns — use browser action='select' with ref and text=<option label or value>."
        );
        assert_eq!(lock_state().snapshot_live, vec![true], "rejection keeps the ref live");
        drop(cdp2);
        handle2.join().unwrap();
        assert_eq!(count_method(&calls2, "Input.insertText"), 0);
        assert_eq!(count_method(&calls2, "Input.dispatchKeyEvent"), 0);
    }

    #[test]
    fn type_over_mock_cdp_fires_key_events_and_confirms() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("textarea", "textarea"))
                } else if expr.contains("/*hark:focus:0*/") {
                    eval_value(json!(true))
                } else if expr.contains("/*hark:value:0*/") {
                    json!({"result": {"type": "string", "value": "ab"}})
                } else {
                    eval_value(Value::Null)
                }
            }
            "Input.dispatchKeyEvent" => json!({}),
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Notes".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = type_cdp(&mut cdp, 0, "ab").expect("type");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "filled");
        assert_eq!(out["outcome"], "effect_confirmed");
        assert_eq!(out["verification"]["ok"], true);
        assert_eq!(out["verification"]["typed"], "ab");
        assert_eq!(out["verification"]["value"], "ab");
        assert_eq!(out["verification"]["value_observed"], true);
        assert!(out.get("snapshot_consumed").is_none());
        assert_eq!(lock_state().snapshot_live, vec![false]);
        let recorded = calls.lock().unwrap();
        let keys: Vec<&Value> = recorded
            .iter()
            .filter(|m| method_of(m) == "Input.dispatchKeyEvent")
            .collect();
        assert_eq!(keys.len(), 4, "keyDown+keyUp per character");
        assert_eq!(keys[0]["params"]["type"], "keyDown");
        assert_eq!(keys[0]["params"]["key"], "a");
        assert_eq!(keys[0]["params"]["text"], "a");
        assert_eq!(keys[0]["params"]["code"], "KeyA");
        assert_eq!(keys[1]["params"]["type"], "keyUp");
        assert!(keys[1]["params"].get("text").is_none());
        assert_eq!(keys[2]["params"]["key"], "b");
        assert_eq!(keys[2]["params"]["text"], "b");
        assert_eq!(keys[3]["params"]["type"], "keyUp");
    }

    #[test]
    fn type_rejects_non_text_targets_before_dispatch() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("input", "checkbox"))
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Agree".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = type_cdp(&mut cdp, 0, "hi").expect("rejected");
        drop(cdp);
        handle.join().unwrap();
        assert_eq!(out["code"], "browser_action_rejected_before_dispatch");
        assert_eq!(
            out["error"],
            "browser type failed: BrowserActionRejected: ref points to a checkbox; type cannot set it — use browser action='check' with ref and text='true' or 'false'."
        );
        assert_eq!(count_method(&calls, "Input.dispatchKeyEvent"), 0);
        assert_eq!(lock_state().snapshot_live, vec![true]);
    }

    #[test]
    fn press_sequence_sends_key_events_and_marks_snapshot_consumed() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                if expr_of(msg).contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["x".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = press_cdp(&mut cdp, "Control+a, Enter", None).expect("press");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "pressed");
        assert_eq!(out["key"], "Control+a, Enter");
        assert_eq!(out["keys"], json!(["Control+a", "Enter"]));
        assert_eq!(out["url"], "https://example.com/");
        assert_eq!(out["snapshot_consumed"], true);
        assert!(lock_state().snapshot_url.is_none());
        let recorded = calls.lock().unwrap();
        let keys: Vec<&Value> = recorded
            .iter()
            .filter(|m| method_of(m) == "Input.dispatchKeyEvent")
            .collect();
        assert_eq!(keys.len(), 4);
        assert_eq!(keys[0]["params"]["type"], "keyDown");
        assert_eq!(keys[0]["params"]["key"], "a");
        assert_eq!(keys[0]["params"]["code"], "KeyA");
        assert_eq!(keys[0]["params"]["modifiers"], 2);
        assert!(keys[0]["params"].get("text").is_none(), "ctrl suppresses text");
        assert_eq!(keys[1]["params"]["type"], "keyUp");
        assert_eq!(keys[1]["params"]["modifiers"], 2);
        assert_eq!(keys[2]["params"]["key"], "Enter");
        assert_eq!(keys[2]["params"]["text"], "\r");
        assert_eq!(keys[2]["params"]["windowsVirtualKeyCode"], 13);
        assert_eq!(keys[3]["params"]["type"], "keyUp");
    }

    #[test]
    fn press_with_ref_focuses_then_returns_completed_result() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("input", "text"))
                } else if expr.contains("/*hark:focus:0*/") {
                    eval_value(json!(true))
                } else {
                    eval_value(Value::Null)
                }
            }
            "Input.dispatchKeyEvent" => json!({}),
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Search".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = press_cdp(&mut cdp, "Enter", Some(0)).expect("press");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "filled", "Python contract: non-click completed status");
        assert_eq!(out["outcome"], "command_completed_unverified");
        assert_eq!(out["ref"], 0);
        assert_eq!(out["verification"]["dispatched"], true);
        assert_eq!(out["verification"]["key"], "Enter");
        assert_eq!(out["verification"]["keys"], json!(["Enter"]));
        assert_eq!(out["verification"]["url_changed"], false);
        assert_eq!(out["url"], "https://example.com/");
        assert_eq!(out["snapshot_consumed"], true);
        assert!(lock_state().snapshot_url.is_none());
        let recorded = calls.lock().unwrap();
        let focus_pos = recorded
            .iter()
            .position(|m| method_of(m) == "Runtime.evaluate" && expr_of(m).contains("/*hark:focus:0*/"))
            .expect("focus eval");
        let key_pos = recorded
            .iter()
            .position(|m| method_of(m) == "Input.dispatchKeyEvent")
            .expect("key event");
        assert!(focus_pos < key_pos, "focus happens before the key events");
        drop(recorded);
        assert_eq!(count_method(&calls, "Input.dispatchKeyEvent"), 2);
    }

    #[test]
    fn select_over_mock_cdp_sets_option_value_and_confirms() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("select", "select-one"))
                } else if expr.contains("/*hark:options:0*/") {
                    eval_value(json!([
                        {"value": "th", "label": "Thailand", "disabled": false},
                        {"value": "jp", "label": "Japan", "disabled": false}
                    ]))
                } else if expr.contains("/*hark:set-value:0*/") {
                    eval_value(json!(true))
                } else if expr.contains("/*hark:value:0*/") {
                    json!({"result": {"type": "string", "value": "jp"}})
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Country".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = select_cdp(&mut cdp, 0, " japan ").expect("select");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "filled");
        assert_eq!(out["outcome"], "effect_confirmed");
        assert_eq!(out["verification"]["ok"], true);
        assert_eq!(out["verification"]["value"], "jp");
        assert_eq!(out["verification"]["label"], "Japan");
        assert_eq!(out["verification"]["requested"], "japan");
        assert_eq!(out["verification"]["value_observed"], true);
        assert!(out.get("snapshot_consumed").is_none());
        assert_eq!(lock_state().snapshot_live, vec![false]);
        let recorded = calls.lock().unwrap();
        let setv = recorded
            .iter()
            .find(|m| method_of(m) == "Runtime.evaluate" && expr_of(m).contains("/*hark:set-value:0*/"))
            .expect("set-value eval");
        assert!(expr_of(setv).contains("\"jp\""), "{}", expr_of(setv));
    }

    #[test]
    fn select_rejects_empty_text_unknown_option_and_non_select() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("select", "select-one"))
                } else if expr.contains("/*hark:options:0*/") {
                    eval_value(json!([
                        {"value": "th", "label": "Thailand", "disabled": false},
                        {"value": "jp", "label": "Japan", "disabled": false}
                    ]))
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Country".to_string()]);
        let mut cdp = connect_mock(&url);

        let out = select_cdp(&mut cdp, 0, "   ").expect("rejected");
        assert_eq!(
            out["error"],
            "browser select failed: BrowserActionRejected: text is required: the option label or value shown in the snapshot."
        );
        let out = select_cdp(&mut cdp, 0, "Narnia").expect("rejected");
        assert_eq!(
            out["error"],
            "browser select failed: BrowserActionRejected: no option matching 'Narnia'. Available: Thailand=th, Japan=jp."
        );
        assert_eq!(lock_state().snapshot_live, vec![true]);
        drop(cdp);
        handle.join().unwrap();
        assert_eq!(
            count_method(&calls, "Runtime.evaluate"),
            3,
            "empty text made no CDP call; the unknown-option probe made three evals"
        );

        // options list empty -> not a native select
        let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("div", ""))
                } else if expr.contains("/*hark:options:0*/") {
                    eval_value(json!([]))
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Custom".to_string()]);
        let mut cdp2 = connect_mock(&url2);
        let out = select_cdp(&mut cdp2, 0, "x").expect("rejected");
        assert_eq!(
            out["error"],
            "browser select failed: BrowserActionRejected: ref does not point to a native <select> with options. Use fill for text inputs or click for checkboxes, radios, and custom dropdowns."
        );
        drop(cdp2);
        handle2.join().unwrap();
        assert_eq!(count_method(&calls2, "Input.dispatchMouseEvent"), 0);
    }

    #[test]
    fn check_over_mock_cdp_clicks_only_when_state_differs() {
        let _guard = test_state_lock();
        clear_snapshot();
        let checked_state = Arc::new(AtomicUsize::new(0));
        let checked_handler = checked_state.clone();
        let (url, calls, handle) = spawn_mock_cdp(move |msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    let mut probe = base_probe("input", "checkbox");
                    probe["checked"] = json!(checked_handler.load(Ordering::SeqCst) > 0);
                    probe_reply(probe)
                } else {
                    eval_value(Value::Null)
                }
            }
            "Input.dispatchMouseEvent" => {
                if msg["params"]["type"] == "mouseReleased" {
                    checked_handler.store(1, Ordering::SeqCst);
                }
                json!({})
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Agree".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = check_cdp(&mut cdp, 0, "true").expect("check");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "filled");
        assert_eq!(out["outcome"], "effect_confirmed");
        assert_eq!(out["verification"]["ok"], true);
        assert_eq!(out["verification"]["checked"], true);
        assert_eq!(out["verification"]["type"], "checkbox");
        assert_eq!(out["verification"]["requested"], true);
        assert_eq!(out["verification"]["value_observed"], true);
        assert!(out.get("snapshot_consumed").is_none());
        assert_eq!(lock_state().snapshot_live, vec![false]);
        assert_eq!(count_method(&calls, "Input.dispatchMouseEvent"), 3);

        // already checked + wanted true -> no click dispatched
        clear_snapshot();
        let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    let mut probe = base_probe("input", "checkbox");
                    probe["checked"] = json!(true);
                    probe_reply(probe)
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Agree".to_string()]);
        let mut cdp2 = connect_mock(&url2);
        let out = check_cdp(&mut cdp2, 0, "checked").expect("check");
        drop(cdp2);
        handle2.join().unwrap();
        assert_eq!(out["outcome"], "effect_confirmed");
        assert_eq!(out["verification"]["checked"], true);
        assert_eq!(count_method(&calls2, "Input.dispatchMouseEvent"), 0);

        // invalid text / radio uncheck / disabled are rejected
        let (url3, calls3, handle3) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("input", "radio"))
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["One".to_string()]);
        let mut cdp3 = connect_mock(&url3);
        let out = check_cdp(&mut cdp3, 0, "maybe").expect("rejected");
        assert_eq!(
            out["error"],
            "browser check failed: BrowserActionRejected: text must be 'true' or 'false' (the desired checked state)."
        );
        let out = check_cdp(&mut cdp3, 0, "false").expect("rejected");
        assert_eq!(
            out["error"],
            "browser check failed: BrowserActionRejected: a radio cannot be unchecked directly; check another radio in the same group instead."
        );
        drop(cdp3);
        handle3.join().unwrap();
        assert_eq!(count_method(&calls3, "Input.dispatchMouseEvent"), 0);
    }

    #[test]
    fn hover_over_mock_cdp_moves_mouse_and_keeps_snapshot() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("button", ""))
                } else {
                    eval_value(Value::Null)
                }
            }
            "Input.dispatchMouseEvent" => json!({}),
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Menu".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = hover_cdp(&mut cdp, 0).expect("hover");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "filled");
        assert_eq!(out["outcome"], "command_completed_unverified");
        assert_eq!(out["ref"], 0);
        assert_eq!(out["verification"]["dispatched"], true);
        assert_eq!(out["verification"]["target_visible"], true);
        assert_eq!(out["verification"]["observable_change"], false);
        assert_eq!(out["url"], "https://example.com/");
        assert!(out.get("snapshot_consumed").is_none(), "hover is a reveal, not a mutation");
        assert_eq!(lock_state().snapshot_url.as_deref(), Some("https://example.com/"));
        assert_eq!(lock_state().snapshot_live, vec![true]);
        let recorded = calls.lock().unwrap();
        let mouse: Vec<&Value> = recorded
            .iter()
            .filter(|m| method_of(m) == "Input.dispatchMouseEvent")
            .collect();
        assert_eq!(mouse.len(), 1);
        assert_eq!(mouse[0]["params"]["type"], "mouseMoved");
        assert_eq!(mouse[0]["params"]["x"], 50.0);
        assert_eq!(mouse[0]["params"]["y"], 40.0);
    }

    #[test]
    fn drag_over_mock_cdp_presses_moves_and_releases() {
        let _guard = test_state_lock();
        clear_snapshot();
        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    let mut p = base_probe("div", "");
                    p["x"] = json!(10.0);
                    p["y"] = json!(20.0);
                    probe_reply(p)
                } else if expr.contains("/*hark:probe:1*/") {
                    let mut p = base_probe("div", "");
                    p["x"] = json!(110.0);
                    p["y"] = json!(20.0);
                    probe_reply(p)
                } else {
                    eval_value(Value::Null)
                }
            }
            "Input.dispatchMouseEvent" => json!({}),
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Card".to_string(), "Drop".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = drag_cdp(&mut cdp, 0, 1).expect("drag");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "filled");
        assert_eq!(out["outcome"], "command_completed_unverified");
        assert_eq!(out["ref"], 0);
        assert_eq!(out["verification"]["dispatched"], true);
        assert_eq!(out["verification"]["target_ref"], 1);
        assert_eq!(out["verification"]["url_changed"], false);
        assert_eq!(out["verification"]["observable_change"], false);
        assert_eq!(out["url"], "https://example.com/");
        assert_eq!(out["snapshot_consumed"], true);
        assert!(lock_state().snapshot_url.is_none());
        let recorded = calls.lock().unwrap();
        let mouse: Vec<&Value> = recorded
            .iter()
            .filter(|m| method_of(m) == "Input.dispatchMouseEvent")
            .collect();
        // move to src, press, 12 move steps, release
        assert_eq!(mouse.len(), 15);
        assert_eq!(mouse[0]["params"]["type"], "mouseMoved");
        assert_eq!(mouse[0]["params"]["buttons"], 0);
        assert_eq!(mouse[1]["params"]["type"], "mousePressed");
        assert_eq!(mouse[1]["params"]["x"], 10.0);
        assert_eq!(mouse[1]["params"]["y"], 20.0);
        for step in &mouse[2..14] {
            assert_eq!(step["params"]["type"], "mouseMoved");
            assert_eq!(step["params"]["buttons"], 1);
        }
        assert_eq!(mouse[13]["params"]["x"], 110.0);
        assert_eq!(mouse[14]["params"]["type"], "mouseReleased");
        assert_eq!(mouse[14]["params"]["x"], 110.0);
        assert_eq!(mouse[14]["params"]["y"], 20.0);
        drop(recorded);

        // same ref for source and target -> rejected before any dispatch
        let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("div", ""))
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Card".to_string()]);
        let mut cdp2 = connect_mock(&url2);
        let out = drag_cdp(&mut cdp2, 0, 0).expect("rejected");
        assert_eq!(out["code"], "browser_action_rejected_before_dispatch");
        assert_eq!(
            out["error"],
            "browser drag failed: BrowserActionRejected: source and target refs are the same element."
        );
        assert_eq!(lock_state().snapshot_live, vec![true]);
        drop(cdp2);
        handle2.join().unwrap();
        assert_eq!(count_method(&calls2, "Input.dispatchMouseEvent"), 0);
    }

    #[test]
    fn upload_over_mock_cdp_sets_files_and_confirms() {
        let _guard = test_state_lock();
        clear_snapshot();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(unique_scratch_name());
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let file = dir.join("report.txt");
        std::fs::write(&file, b"hi").expect("write file");
        let file_str = file.to_string_lossy().to_string();

        let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    let mut p = base_probe("input", "file");
                    p["visible"] = json!(false);
                    p["width"] = json!(0.0);
                    p["height"] = json!(0.0);
                    probe_reply(p)
                } else if expr.contains("/*hark:upload-kind:0*/") {
                    json!({"result": {"type": "string", "value": "input|file||multi|image/*"}})
                } else if expr.contains("/*hark:files:0*/") {
                    eval_value(json!(["report.txt"]))
                } else {
                    eval_value(Value::Null)
                }
            }
            "DOM.getDocument" => json!({"root": {"nodeId": 1}}),
            "DOM.querySelector" => json!({"nodeId": 7}),
            "DOM.setFileInputFiles" => json!({}),
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Attach".to_string()]);
        let mut cdp = connect_mock(&url);
        let out = upload_cdp(&mut cdp, 0, Some(&json!(file_str))).expect("upload");
        drop(cdp);
        handle.join().unwrap();

        assert_eq!(out["status"], "filled");
        assert_eq!(out["outcome"], "effect_confirmed");
        assert_eq!(out["verification"]["ok"], true);
        assert_eq!(out["verification"]["files"], json!(["report.txt"]));
        assert_eq!(out["verification"]["requested"], json!(["report.txt"]));
        assert_eq!(out["verification"]["accept"], "image/*");
        assert_eq!(out["verification"]["multiple"], true);
        assert_eq!(out["verification"]["value_observed"], true);
        assert!(out.get("snapshot_consumed").is_none());
        assert_eq!(lock_state().snapshot_live, vec![false]);
        let recorded = calls.lock().unwrap();
        let setf = recorded
            .iter()
            .find(|m| method_of(m) == "DOM.setFileInputFiles")
            .expect("setFileInputFiles");
        assert_eq!(setf["params"]["files"], json!([file_str]));
        assert_eq!(setf["params"]["nodeId"], 7);
        let q = recorded
            .iter()
            .find(|m| method_of(m) == "DOM.querySelector")
            .expect("querySelector");
        assert_eq!(q["params"]["selector"], "[data-hark-ref=\"0\"]");
        assert_eq!(q["params"]["nodeId"], 1);
        drop(recorded);
        let _ = std::fs::remove_dir_all(&dir);

        // non-absolute path, missing file and a non-file ref are rejected before dispatch
        let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
            "Runtime.evaluate" => {
                let expr = expr_of(msg);
                if expr.contains("location.href") {
                    page_info_reply("https://example.com/", "T")
                } else if expr.contains("/*hark:probe:0*/") {
                    probe_reply(base_probe("input", "file"))
                } else if expr.contains("/*hark:upload-kind:0*/") {
                    json!({"result": {"type": "string", "value": "input|file||"}})
                } else {
                    eval_value(Value::Null)
                }
            }
            _ => json!({}),
        });
        set_snapshot("https://example.com/".to_string(), vec!["Attach".to_string()]);
        let mut cdp2 = connect_mock(&url2);
        let out = upload_cdp(&mut cdp2, 0, Some(&json!("relative/a.txt"))).expect("rejected");
        assert_eq!(
            out["error"],
            "browser upload failed: BrowserActionRejected: file path must be absolute: 'relative/a.txt'. Resolve it first (for example with files action='list')."
        );
        let missing = dir.join("missing.txt").to_string_lossy().to_string();
        let out = upload_cdp(&mut cdp2, 0, Some(&json!(missing))).expect("rejected");
        assert_eq!(
            out["error"],
            format!(
                "browser upload failed: BrowserActionRejected: file path does not exist or is not a file: {missing}."
            )
        );
        let out = upload_cdp(&mut cdp2, 0, Some(&json!(""))).expect("rejected");
        assert_eq!(
            out["error"],
            "browser upload failed: BrowserActionRejected: text is required: a local file path (comma-separate paths, or pass a list, for multiple files)."
        );
        let out = upload_cdp(&mut cdp2, 0, Some(&json!("C:/a.txt, C:/b.txt"))).expect("rejected");
        assert_eq!(
            out["error"],
            "browser upload failed: BrowserActionRejected: this file input accepts a single file, but 2 paths were given. Pass one path or use a multiple file input."
        );
        assert_eq!(lock_state().snapshot_live, vec![true]);
        drop(cdp2);
        handle2.join().unwrap();
        assert_eq!(count_method(&calls2, "DOM.setFileInputFiles"), 0);
    }

    #[test]
    fn close_detaches_local_session_without_touching_the_browser() {
        let _guard = test_state_lock();
        set_snapshot("https://example.com/".to_string(), vec!["Go".to_string()]);
        set_active(Some("A".to_string()));
        let out = Browser.call(&json!({"action": "close"})).unwrap();
        assert_eq!(out["status"], "closed");
        assert_eq!(out["driver"], "cdp");
        assert!(lock_state().snapshot_url.is_none());
        assert!(lock_state().snapshot_live.is_empty());
        assert!(current_active().is_none());
    }

    // --- PowerShell HTTP bridge against a local mock /json/list ---

    #[cfg(windows)]
    #[test]
    fn http_bridge_lists_page_targets_from_local_server() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("GET /json/list HTTP/1.1"), "{req}");
            let body = r#"[{"id":"A","type":"page","url":"https://example.com","title":"Example","webSocketDebuggerUrl":"ws://127.0.0.1:1/devtools/page/A"},{"id":"S","type":"service_worker","url":"https://example.com/sw.js","title":"sw"}]"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
            let _ = stream.flush();
            std::thread::sleep(Duration::from_millis(100));
        });
        let base = format!("http://127.0.0.1:{port}");
        let targets = list_targets(&base).expect("list targets");
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0]["id"], "A");
        let rows = tab_rows(&targets);
        assert_eq!(rows[0]["url"], "https://example.com");
        assert_eq!(rows[0]["title"], "Example");
        assert_eq!(resolve_active_id(&rows, None), "A");
        handle.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn http_bridge_put_new_tab_and_error_path() {
        // PUT /json/new?<url> (Chrome requires PUT for /json/new)
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let req = read_http_request(&mut stream);
            assert!(
                req.starts_with("PUT /json/new?https://example.com/a%20b HTTP/1.1"),
                "{req}"
            );
            let body = r#"{"id":"NEW1","type":"page","url":"https://example.com/a%20b","title":"New","webSocketDebuggerUrl":"ws://127.0.0.1:1/devtools/page/NEW1"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
            let _ = stream.flush();
            std::thread::sleep(Duration::from_millis(100));
        });
        let base = format!("http://127.0.0.1:{port}");
        let body = http_request("PUT", &new_tab_endpoint(&base, "https://example.com/a b")).expect("put");
        let v: Value = serde_json::from_str(body.trim()).unwrap();
        assert_eq!(v["id"], "NEW1");
        handle.join().unwrap();

        // a non-2xx answer becomes an Err with PowerShell's message, never a fake success
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = read_http_request(&mut stream);
            let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found";
            stream.write_all(resp.as_bytes()).unwrap();
            let _ = stream.flush();
            std::thread::sleep(Duration::from_millis(100));
        });
        let base = format!("http://127.0.0.1:{port}");
        let err = list_targets(&base).expect_err("404 must be an error");
        assert!(!err.trim().is_empty(), "{err}");
        handle.join().unwrap();
    }

    // --- live (ignored): needs the user's browser with remote debugging on 9222 ---

    #[test]
    #[ignore = "needs a Chromium-family browser listening on HARK_BROWSER_CDP_URL"]
    fn tabs_live_lists_pages() {
        let out = Browser.call(&json!({"action": "tabs"})).unwrap();
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["status"], "ok");
        assert_eq!(out["driver"], "cdp");
        let tabs = out["tabs"].as_array().expect("tabs");
        assert_eq!(out["count"].as_u64().unwrap() as usize, tabs.len());
    }
}
