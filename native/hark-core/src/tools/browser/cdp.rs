use super::*;

pub(super) const PS_UTF8_PREAMBLE: &str = "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n";

pub(super) fn with_utf8_preamble(script_body: &str) -> String {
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

pub(super) fn parse_last_json_line(raw: &str) -> Result<Value, String> {
    let raw = raw.trim();
    let last = raw.lines().last().unwrap_or("").trim();
    match serde_json::from_str::<Value>(last) {
        Ok(v) => Ok(v),
        Err(_) => Err(cap_chars(raw, 400)),
    }
}

pub(super) fn unique_scratch_name() -> String {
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
pub(super) fn scratch_candidates() -> Vec<PathBuf> {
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

pub(super) fn make_scratch_dir() -> Result<PathBuf, String> {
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

pub(super) struct PsRun {
    pub(super) stdout: String,
    pub(super) stderr: String,
}

pub(super) fn run_ps_process(argv: &[String], timeout_s: f64, temp_dir: Option<&Path>) -> Result<PsRun, String> {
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

pub(super) fn ps_json(script_body: &str, payload: &Value, timeout_s: f64) -> Result<Value, String> {
    let dir = make_scratch_dir()?;
    let res = ps_json_in(&dir, script_body, payload, timeout_s);
    let _ = std::fs::remove_dir_all(&dir);
    res
}

pub(super) fn ps_json_in(dir: &Path, script_body: &str, payload: &Value, timeout_s: f64) -> Result<Value, String> {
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
pub(super) const HTTP_PS: &str = r#"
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

pub(super) fn http_request(method: &str, url: &str) -> Result<String, String> {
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

pub(super) fn cdp_base() -> Result<String, String> {
    match std::env::var("HARK_BROWSER_CDP_URL") {
        Ok(v) if !v.trim().is_empty() => Ok(v.trim().trim_end_matches('/').to_string()),
        Ok(_) => Err("browser CDP endpoint is not configured (HARK_BROWSER_CDP_URL is empty)".to_string()),
        Err(_) => Ok("http://127.0.0.1:9222".to_string()),
    }
}

pub(super) fn page_targets(arr: &[Value]) -> Vec<Value> {
    arr.iter()
        .filter(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
        .cloned()
        .collect()
}

/// Fast TCP reachability probe matching Python `browser.py`'s 0.15s socket check,
/// so we never block in PowerShell `Invoke-WebRequest` when no CDP browser is listening.
fn probe_cdp_tcp(base: &str) -> Result<(), String> {
    let stripped = base
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let host_port = stripped.split('/').next().unwrap_or("127.0.0.1:9222");
    let default_port = if base.starts_with("https://") { 443 } else { 9222 };
    let target = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:{default_port}")
    };
    let addrs = target
        .to_socket_addrs()
        .map_err(|e| format!("invalid CDP endpoint {target}: {e}"))?;
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(180)).is_ok() {
            return Ok(());
        }
    }
    Err(format!(
        "No CDP browser is listening on {target}. Do not retry browser; use act(open/click/visual_click/scroll) or look() on the user's open browser window instead."
    ))
}

pub(super) fn list_targets(base: &str) -> Result<Vec<Value>, String> {
    probe_cdp_tcp(base)?;
    let body = http_request("GET", &format!("{base}/json/list"))?;
    let v: Value = serde_json::from_str(body.trim())
        .map_err(|e| format!("unexpected /json/list response: {e}"))?;
    let arr = v.as_array().cloned().unwrap_or_default();
    Ok(page_targets(&arr))
}

pub(super) fn active_or_first(targets: &[Value]) -> Result<Value, String> {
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

pub(super) fn tab_rows(targets: &[Value]) -> Vec<Value> {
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
pub(super) fn resolve_active_id(rows: &[Value], preferred: Option<&str>) -> String {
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

pub(super) enum TabMatch {
    One(Value),
    Ambiguous(Vec<Value>),
    None,
}

/// Resolve a tab target: exact id first, then a case-insensitive title/url keyword.
pub(super) fn resolve_tab(rows: &[Value], target: &str, url_only: bool) -> TabMatch {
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

pub(super) fn tabs_impl() -> Result<Value, String> {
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

pub(super) fn switch_tab_impl(target: &str) -> Result<Value, String> {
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

pub(super) fn close_tab_impl(target: &str) -> Result<Value, String> {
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

pub(super) fn new_tab_impl(url: &str) -> Result<Value, String> {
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

pub(super) struct WsUrl {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) path: String,
}

pub(super) fn parse_ws_url(raw: &str) -> Result<WsUrl, String> {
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

pub(super) fn base64_encode(bytes: &[u8]) -> String {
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

pub(super) fn pseudo_random_bytes(n: usize) -> Vec<u8> {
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

pub(super) struct WsConn {
    pub(super) stream: TcpStream,
}

impl WsConn {
    pub(super) fn connect(url: &WsUrl, timeout: Duration) -> Result<WsConn, String> {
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

    pub(super) fn set_read_timeout(&self, d: Duration) {
        let _ = self.stream.set_read_timeout(Some(d));
    }

    pub(super) fn read_exact_n(&mut self, n: usize) -> Result<Vec<u8>, String> {
        let mut buf = vec![0u8; n];
        self.stream
            .read_exact(&mut buf)
            .map_err(|e| format!("websocket read: {e}"))?;
        Ok(buf)
    }

    pub(super) fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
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
    pub(super) fn read_message(&mut self) -> Result<String, String> {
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

pub(super) fn ws_from_http(base: &str) -> Option<String> {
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

pub(super) const CDP_READ_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Cdp {
    pub(super) ws: WsConn,
    pub(super) next_id: i64,
    pub(super) events: Vec<Value>,
}

impl Cdp {
    pub(super) fn new(ws: WsConn) -> Cdp {
        Cdp {
            ws,
            next_id: 0,
            events: Vec::new(),
        }
    }

    pub(super) fn connect(target: &Value, base: &str, timeout: Duration) -> Result<Cdp, String> {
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

    pub(super) fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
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

    pub(super) fn wait_any_event(&mut self, methods: &[&str], deadline: Instant) -> Result<String, String> {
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
    pub(super) fn eval(&mut self, expr: &str) -> Result<Value, String> {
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

