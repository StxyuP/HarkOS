use super::*;
use std::io::Read;
use std::time::Duration;

// ---------------------------------------------------------------------------
// HTML -> text (port of reader._TextExtractor / _strip_html)
// ---------------------------------------------------------------------------

pub(super) fn html_unescape(s: &str) -> String {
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
pub(super) fn decode_entity(rest: &str) -> Option<(String, usize)> {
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

pub(super) fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn collapse_spaces_tabs(line: &str) -> String {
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
pub(super) fn strip_html(raw: &str) -> (String, String) {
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
pub(super) fn extract_page(final_url: &str, content_type: &str, body: &str) -> (String, String) {
    let ctype = content_type.to_lowercase();
    let head400: String = body.chars().take(400).collect::<String>().to_lowercase();
    let head1000: String = body.chars().take(1000).collect::<String>().to_lowercase();
    if ctype.contains("html") || head400.contains("<html") || head1000.contains("<body") {
        return strip_html(body);
    }
    (path_file_name(final_url), body.to_string())
}

/// `urlsplit(url).path.rsplit("/", 1)[-1] or url`
pub(super) fn path_file_name(url: &str) -> String {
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

pub(super) struct Page {
    pub(super) title: String,
    pub(super) text: String,
}

/// Pure-Rust in-process HTTP fetch via `ureq` (replaces PowerShell `Invoke-WebRequest`).
/// Returns `(final_url, content_type, body_bytes)` capped at `max_bytes`.
pub(super) fn http_fetch_native(
    method: &str,
    url: &str,
    user_agent: &str,
    timeout_secs: i64,
    max_bytes: usize,
) -> Result<(String, String, Vec<u8>), String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(timeout_secs.max(1) as u64))
        .build();
    let req = agent.request(method, url).set("User-Agent", user_agent);
    let resp = req.call().map_err(|e| match e {
        ureq::Error::Status(code, r) => {
            format!("HTTP {code} {}", r.status_text()).trim().to_string()
        }
        ureq::Error::Transport(t) => t.to_string(),
    })?;
    let final_url = resp.get_url().to_string();
    let content_type = resp
        .header("content-type")
        .unwrap_or("")
        .to_string();
    let mut buf = Vec::new();
    resp.into_reader()
        .take(max_bytes as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("response body read failed: {e}"))?;
    Ok((final_url, content_type, buf))
}

pub(super) fn fetch_page(url: &str) -> Result<Page, String> {
    let (final_url, content_type, body) = http_fetch_native(
        "GET",
        url,
        FETCH_USER_AGENT,
        FETCH_TIMEOUT_SECS,
        READER_MAX_BYTES,
    )?;
    let text = String::from_utf8_lossy(&body).into_owned();
    let (title, clean) = extract_page(&final_url, &content_type, &text);
    Ok(Page {
        title,
        text: clean,
    })
}

#[allow(dead_code)]
pub(super) fn fetch_page_in(dir: &Path, url: &str) -> Result<Page, String> {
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

pub(super) fn read_capped(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| format!("response body unavailable: {e}"))?;
    let mut buf = Vec::new();
    file.take(max as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("response body unavailable: {e}"))?;
    Ok(buf)
}

pub(super) fn make_scratch_dir() -> Result<PathBuf, String> {
    ps_bridge::make_scratch_dir("hark-askweb")
}

pub(super) fn ps_file_in(
    dir: &Path,
    script_body: &str,
    payload: &Value,
    timeout: f64,
) -> Result<Value, String> {
    ps_bridge::run_ps_in(dir, script_body, payload, Duration::from_secs_f64(timeout))
}

/// One HTTP GET with `Invoke-WebRequest`; the raw body goes to `$cfg.body_file`
/// (so binary/non-UTF-8 pages survive), metadata comes back as one JSON line.
/// The URL is passed through the JSON arg file, never interpolated into the script.
pub(super) const FETCH_PS: &str = r#"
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

