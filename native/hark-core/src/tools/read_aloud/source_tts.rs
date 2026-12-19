use super::*;

// ---------------------------------------------------------------------------
// text chunking (Python `_split_chunks`, char-indexed for Thai/CJK safety)
// ---------------------------------------------------------------------------

pub(super) fn last_char_index(haystack: &[char], needle: char) -> Option<usize> {
    haystack.iter().rposition(|c| *c == needle)
}

pub(super) fn last_seq_index(haystack: &[char], needle: &[char]) -> Option<usize> {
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

pub(super) fn split_chunks(text: &str, chunk_chars: usize) -> Vec<String> {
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

pub(super) fn html_unescape(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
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

/// Reject loopback, unspecified, and link-local metadata hosts before fetching a URL.
pub(super) fn validate_public_url(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| "Only http:// and https:// web URLs are allowed (invalid url).".to_string())?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(h) = host_port.strip_prefix('[') {
        h.split(']').next().unwrap_or("").to_ascii_lowercase()
    } else {
        host_port.split(':').next().unwrap_or("").to_ascii_lowercase()
    };
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host == "0.0.0.0"
        || host == "::1"
        || host == "::"
        || host.starts_with("127.")
        || host.starts_with("169.254.")
    {
        return Err("Blocked non-public or loopback URL host.".to_string());
    }
    Ok(())
}

/// Fetch a public http(s) URL through PowerShell (no HTTP crate in this core).
pub(super) fn fetch_url_text(url: &str) -> Result<(String, String), String> {
    validate_public_url(url)?;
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
pub(super) fn read_clipboard_text() -> Result<String, String> {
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
pub(super) fn load_source(source: &str) -> Result<(String, String), String> {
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
pub(super) fn speak_local(text: &str, state_path: &Path) -> Result<(String, Option<u32>), String> {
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
pub(super) fn stop_speaking_pid(pid: Option<u32>) {
    if let Some(pid) = pid {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

