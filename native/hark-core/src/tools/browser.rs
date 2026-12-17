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
//! Not ported (explicit `browser <action>: handler not ported yet`): ref-based input `click`,
//! `fill`, `type`, `press`, `select`, `check`, `hover`, `drag`, `upload` (they need trusted
//! input dispatch through the CDP Input/DOM domains and the action contract in
//! browser_contract.py), and `close` (over CDP it would close the user's real browser; Python
//! closes its own Playwright context).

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
        serde_json::from_str(r#"{"name": "browser", "description": "Browser page: tabs/switch_tab/close_tab/new_tab, open, read, snapshot, then ref-based click/fill/type/press/select. ref comes from the snapshot.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["back", "check", "click", "close", "close_tab", "drag", "fill", "forward", "hover", "media_tab", "new_tab", "open", "press", "read", "reload", "scroll", "select", "snapshot", "switch_tab", "tabs", "type", "upload"]}, "url": {"type": "STRING"}, "tab": {"type": "STRING"}, "browser": {"type": "STRING"}, "ref": {"type": "INTEGER"}, "target_ref": {"type": "INTEGER"}, "key": {"type": "STRING"}, "text": {"type": "STRING"}, "direction": {"type": "STRING", "enum": ["up", "down", "top", "bottom"]}, "amount": {"type": "INTEGER"}, "media_action": {"type": "STRING", "enum": ["list_tracks", "mute", "next", "pause", "pick_track", "play", "previous", "search_in_tab", "seek", "status", "toggle", "unmute", "volume_down", "volume_up"]}, "seek": {"type": "STRING"}, "query": {"type": "STRING"}, "index": {"type": "INTEGER"}, "site": {"type": "STRING", "enum": ["youtube", "spotify", "auto"]}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "The browser page and its tabs: tabs (list), switch_tab, close_tab, new_tab, open, read, snapshot; then click/fill/type/press/select need the ref from the snapshot — a ref number always belongs to browser, never act. NOT for launching apps (act open)."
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
            // Ref-based input: Python dispatch validates the ref arguments first, then the
            // session performs the (here unported) trusted input dispatch.
            "click" | "fill" | "select" | "check" | "upload" | "hover" | "type" => {
                let ref_raw = args.get("ref");
                if ref_raw.map(|v| v.is_null()).unwrap_or(true) {
                    return Ok(json!({"error": "ref is required: the number the last snapshot returned."}));
                }
                if int_arg(ref_raw).is_none() {
                    return Ok(int_arg_error("ref"));
                }
                Err(format!("browser {action}: handler not ported yet"))
            }
            "drag" => {
                let ref_raw = args.get("ref");
                if ref_raw.map(|v| v.is_null()).unwrap_or(true) {
                    return Ok(json!({"error": "ref is required: the number the last snapshot returned."}));
                }
                let target_raw = args.get("target_ref");
                if target_raw.map(|v| v.is_null()).unwrap_or(true) {
                    return Ok(json!({"error": "target_ref is required: the drop-target ref number from the last snapshot."}));
                }
                if int_arg(ref_raw).is_none() {
                    return Ok(int_arg_error("ref"));
                }
                if int_arg(target_raw).is_none() {
                    return Ok(json!({"error": "target_ref must be the integer ref number from the latest snapshot.", "code": "invalid_arg"}));
                }
                Err("browser drag: handler not ported yet".to_string())
            }
            "press" => {
                let key = or_empty(args, "key").trim().to_string();
                if key.is_empty() {
                    return Ok(json!({"error": "key is required for press, for example 'Enter' or 'Escape'."}));
                }
                if let Some(v) = args.get("ref") {
                    if !v.is_null() && v.as_str() != Some("") && int_arg(Some(v)).is_none() {
                        return Ok(int_arg_error("ref"));
                    }
                }
                Err("browser press: handler not ported yet".to_string())
            }
            "close" => Err("browser close: handler not ported yet".to_string()),
            _ => unreachable!("validated above"),
        }
    }
}

// ---------------------------------------------------------------------------
// argument helpers (port of browser_dispatch.py)
// ---------------------------------------------------------------------------

/// Python `str(value or "")` for the scalar shapes the browser args carry.
fn or_empty(args: &Value, key: &str) -> String {
    match args.get(key) {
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
}

fn set_snapshot(url: String, labels: Vec<String>) {
    let mut st = lock_state();
    st.snapshot_url = Some(url);
    st.snapshot_labels = labels;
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
// tests (pure helpers + local mock servers; no live browser in the default run)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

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

        let out = Browser.call(&json!({"action": "click"})).unwrap();
        assert_eq!(
            out["error"],
            "ref is required: the number the last snapshot returned."
        );
        let out = Browser.call(&json!({"action": "click", "ref": "abc"})).unwrap();
        assert_eq!(out["code"], "invalid_arg");
        assert_eq!(
            out["error"],
            "ref must be the integer ref number from the latest snapshot."
        );
        assert_eq!(
            Browser.call(&json!({"action": "click", "ref": 3})).unwrap_err(),
            "browser click: handler not ported yet"
        );
        assert_eq!(
            Browser.call(&json!({"action": "fill", "ref": 1, "text": "x"})).unwrap_err(),
            "browser fill: handler not ported yet"
        );
        assert_eq!(
            Browser.call(&json!({"action": "type", "ref": 1, "text": "x"})).unwrap_err(),
            "browser type: handler not ported yet"
        );
        assert_eq!(
            Browser.call(&json!({"action": "drag", "ref": 1})).unwrap()["error"],
            "target_ref is required: the drop-target ref number from the last snapshot."
        );
        let out = Browser.call(&json!({"action": "drag", "ref": 1, "target_ref": "z"})).unwrap();
        assert_eq!(out["code"], "invalid_arg");
        assert_eq!(
            Browser.call(&json!({"action": "drag", "ref": 1, "target_ref": 2})).unwrap_err(),
            "browser drag: handler not ported yet"
        );
        assert_eq!(
            Browser.call(&json!({"action": "press"})).unwrap()["error"],
            "key is required for press, for example 'Enter' or 'Escape'."
        );
        let out = Browser.call(&json!({"action": "press", "key": "Enter", "ref": "x"})).unwrap();
        assert_eq!(out["code"], "invalid_arg");
        assert_eq!(
            Browser.call(&json!({"action": "press", "key": "Enter"})).unwrap_err(),
            "browser press: handler not ported yet"
        );
        assert_eq!(
            Browser.call(&json!({"action": "close"})).unwrap_err(),
            "browser close: handler not ported yet"
        );
        assert_eq!(
            Browser.call(&json!({"action": "upload", "ref": 2})).unwrap_err(),
            "browser upload: handler not ported yet"
        );
        assert_eq!(
            Browser.call(&json!({"action": "select", "ref": 2, "text": "a"})).unwrap_err(),
            "browser select: handler not ported yet"
        );
        assert_eq!(
            Browser.call(&json!({"action": "check", "ref": 2})).unwrap_err(),
            "browser check: handler not ported yet"
        );
        assert_eq!(
            Browser.call(&json!({"action": "hover", "ref": 2})).unwrap_err(),
            "browser hover: handler not ported yet"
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
