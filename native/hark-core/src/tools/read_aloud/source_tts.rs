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

/// Fetch a public http(s) URL via pure-Rust `ureq` (zero PowerShell spawn / zero console flash).
pub(super) fn fetch_url_text(url: &str) -> Result<(String, String), String> {
    use std::io::Read;
    let url = crate::tools::ask_web::url_guard::validate_public_fetch_url(url)?;
    let url = url.as_str();
    let tls = native_tls::TlsConnector::new()
        .map_err(|e| format!("Could not initialize TLS: {e}"))?;
    let agent = ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls))
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) HarkOS/1.0")
        .build();
    let resp = agent.get(url).call().map_err(|err| match err {
        ureq::Error::Status(code, _) => format!("Could not fetch URL: HTTP {code}"),
        ureq::Error::Transport(t) => format!("Could not fetch URL: {t}"),
    })?;
    let ctype = resp
        .header("content-type")
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let mut buf = Vec::new();
    resp.into_reader()
        .take(2 * 1024 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Could not read URL body: {e}"))?;
    let body = String::from_utf8_lossy(&buf).into_owned();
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

/// Read the Windows clipboard as text via in-process Win32 FFI (no PowerShell spawn).
pub(super) fn read_clipboard_text() -> Result<String, String> {
    let text = crate::win32_native::clipboard_read_text()
        .map_err(|e| format!("Could not read the clipboard: {e}"))?;
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return Err("Clipboard is empty.".to_string());
    }
    if crate::policy::contains_secret_value(&trimmed) {
        return Err("Blocked reading secret or credential from clipboard.".to_string());
    }
    Ok(trimmed)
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
    if crate::policy::is_secret_path(&target) {
        return Err("Blocked reading secret or credential file.".to_string());
    }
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
// speaking (pure in-process Windows SAPI COM `ISpVoice` — zero PowerShell / zero taskkill)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod native_sapi {
    use std::ffi::c_void;
    use std::sync::{mpsc, OnceLock};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const fn guid_from_u128(v: u128) -> Guid {
        Guid {
            data1: (v >> 96) as u32,
            data2: ((v >> 80) & 0xFFFF) as u16,
            data3: ((v >> 64) & 0xFFFF) as u16,
            data4: (v as u64).to_be_bytes(),
        }
    }

    const CLSID_SP_VOICE: Guid = guid_from_u128(0x96749377_3391_11D2_9EE3_00C04F797396);
    const IID_I_SP_VOICE: Guid = guid_from_u128(0x6C44DF74_72B9_4992_A1EC_EF996E0422D4);
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const CLSCTX_ALL: u32 = 23;
    const SPF_ASYNC: u32 = 1;
    const SPF_PURGEBEFORESPEAK: u32 = 2;

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    enum Cmd {
        Speak(String, mpsc::SyncSender<Result<(), String>>),
        Stop,
    }

    type SpeakFn = unsafe extern "system" fn(*mut c_void, *const u16, u32, *mut u32) -> i32;

    unsafe fn vtable_speak(voice: *mut c_void, text: *const u16, flags: u32) -> i32 {
        // Verified SAPI 5 vtable layout:
        // IUnknown (0..=2) + ISpNotifySource (3..=9, incl. GetNotifyEventHandle=9)
        // + ISpEventSource (10..=12) + ISpVoice (SetOutput=13..GetVoice=19, Speak=20).
        let vt = *(voice as *const *const *const c_void);
        let speak_ptr = *vt.add(20);
        let speak: SpeakFn = std::mem::transmute(speak_ptr);
        speak(voice, text, flags, std::ptr::null_mut())
    }

    fn worker() -> &'static mpsc::Sender<Cmd> {
        static TX: OnceLock<mpsc::Sender<Cmd>> = OnceLock::new();
        TX.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Cmd>();
            std::thread::Builder::new()
                .name("hark-sapi-tts".to_string())
                .spawn(move || unsafe {
                    let _ = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED);
                    let mut voice: *mut c_void = std::ptr::null_mut();
                    let create_voice = || -> Result<*mut c_void, String> {
                        let mut ptr: *mut c_void = std::ptr::null_mut();
                        let hr = CoCreateInstance(
                            &CLSID_SP_VOICE,
                            std::ptr::null_mut(),
                            CLSCTX_ALL,
                            &IID_I_SP_VOICE,
                            &mut ptr,
                        );
                        if hr < 0 || ptr.is_null() {
                            Err(format!("SAPI COM CoCreateInstance failed (hr=0x{:08x})", hr as u32))
                        } else {
                            Ok(ptr)
                        }
                    };
                    while let Ok(cmd) = rx.recv() {
                        match cmd {
                            Cmd::Speak(text, reply) => {
                                if voice.is_null() {
                                    match create_voice() {
                                        Ok(p) => voice = p,
                                        Err(e) => {
                                            let _ = reply.send(Err(e));
                                            continue;
                                        }
                                    }
                                }
                                let mut wide: Vec<u16> = text.encode_utf16().collect();
                                wide.push(0);
                                let hr = vtable_speak(
                                    voice,
                                    wide.as_ptr(),
                                    SPF_ASYNC | SPF_PURGEBEFORESPEAK,
                                );
                                if hr < 0 {
                                    let _ = reply.send(Err(format!(
                                        "SAPI ISpVoice::Speak failed (hr=0x{:08x})",
                                        hr as u32
                                    )));
                                } else {
                                    let _ = reply.send(Ok(()));
                                }
                            }
                            Cmd::Stop => {
                                if !voice.is_null() {
                                    let _ = vtable_speak(voice, std::ptr::null(), SPF_ASYNC | SPF_PURGEBEFORESPEAK);
                                }
                            }
                        }
                    }
                })
                .expect("spawn sapi worker");
            tx
        })
    }

    pub fn speak(text: &str) -> Result<(), String> {
        let (rtx, rrx) = mpsc::sync_channel(1);
        STARTED.store(true, std::sync::atomic::Ordering::Release);
        worker()
            .send(Cmd::Speak(text.to_string(), rtx))
            .map_err(|_| "SAPI worker thread is unavailable.".to_string())?;
        rrx.recv_timeout(std::time::Duration::from_secs(3))
            .map_err(|_| "SAPI COM speak timed out.".to_string())?
    }

    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub fn stop() {
        if STARTED.load(std::sync::atomic::Ordering::Acquire) {
            let _ = worker().send(Cmd::Stop);
        }
    }
}

#[cfg(all(test, windows))]
mod sapi_tests {
    #[test]
    fn native_sapi_com_speak_empty_and_stop_succeed() {
        super::native_sapi::speak("").expect("ISpVoice Speak empty must return S_OK");
        super::native_sapi::stop();
    }
}

/// Speak one passage with pure in-process Windows SAPI COM (`ISpVoice`, zero PowerShell).
pub(super) fn speak_local(text: &str, _state_path: &Path) -> Result<(String, Option<u32>), String> {
    #[cfg(windows)]
    {
        native_sapi::speak(text)?;
        return Ok(("sapi_com".to_string(), Some(std::process::id())));
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err("Local SAPI TTS is only available on Windows.".to_string())
    }
}

/// Stop active in-process SAPI speech cleanly (zero `taskkill`).
pub(super) fn stop_speaking_pid(_pid: Option<u32>) {
    #[cfg(windows)]
    {
        native_sapi::stop();
    }
}

