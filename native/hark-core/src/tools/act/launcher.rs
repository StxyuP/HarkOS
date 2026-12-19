use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct AppEntry {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) launch_kind: String,
    pub(super) target: String,
    pub(super) source: String,
    pub(super) aliases: Vec<String>,
}

pub(super) fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// app_discovery._norm.
pub(super) fn norm_text(s: &str) -> String {
    collapse_ws(s).to_lowercase()
}

/// app_discovery._slug.
pub(super) fn slug(text: &str) -> String {
    let norm = norm_text(text);
    let mut out = String::new();
    let mut last_us = false;
    for c in norm.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed
    }
}

/// app_discovery._build_aliases.
pub(super) fn build_aliases(name: &str) -> Vec<String> {
    let norm_name = norm_text(name);
    let mut candidates: Vec<String> = vec![
        name.to_string(),
        slug(name),
        norm_name.replace(' ', ""),
    ];
    if !norm_name.is_empty() {
        let parts: Vec<&str> = norm_name
            .split(|c| c == ' ' || c == '-' || c == '_')
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() > 1 {
            candidates.push(parts[0].to_string());
            candidates.push(parts.concat());
            for prefix in ["adobe ", "microsoft ", "mozilla ", "google "] {
                if let Some(rest) = norm_name.strip_prefix(prefix) {
                    candidates.push(rest.trim().to_string());
                }
            }
        }
    }
    let mut seen: Vec<String> = Vec::new();
    for item in candidates {
        let n = norm_text(&item);
        if !n.is_empty() && !seen.contains(&n) {
            seen.push(n);
        }
    }
    seen
}

pub(super) const BLOCKED_APP_TOKENS: &[&str] = &[
    "powershell",
    "pwsh",
    "cmd",
    "command prompt",
    "windows powershell",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "regedit",
    "msiexec",
    "certutil",
    "bitsadmin",
    "schtasks",
    "taskkill",
    "diskpart",
    "format",
    "bcdedit",
    "netsh",
    "sc",
    "wmic",
    "bash",
    "sh",
    "wsl",
    "python",
    "pythonw",
    "node",
    "perl",
    "ruby",
    "control panel",
    "registry editor",
];

pub(super) const BLOCKED_SUBSTRINGS: &[&str] = &["powershell", "command prompt", "registry editor"];

pub(super) const STRICT_BLOCK_TOKENS: &[&str] = &[
    "powershell",
    "pwsh",
    "wscript",
    "cscript",
    "mshta",
    "rundll32",
    "regsvr32",
    "regedit",
    "msiexec",
    "certutil",
    "bitsadmin",
    "schtasks",
    "taskkill",
    "diskpart",
    "bcdedit",
    "netsh",
    "wmic",
    "bash",
    "wsl",
    "python",
    "pythonw",
];

/// app_discovery.is_blocked_app.
pub(super) fn is_blocked_app(text: &str) -> bool {
    is_blocked_app_target(text, "")
}

pub(super) fn is_blocked_app_target(text: &str, target: &str) -> bool {
    for raw in [text, target] {
        let norm = norm_text(raw);
        if norm.is_empty() {
            continue;
        }
        if BLOCKED_SUBSTRINGS.iter().any(|s| norm.contains(s)) {
            return true;
        }
        if BLOCKED_APP_TOKENS.contains(&norm.as_str()) {
            return true;
        }
        let trimmed = norm.trim_matches(|c| c == '"' || c == '\'');
        let stem = Path::new(trimmed)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(trimmed)
            .to_string();
        if BLOCKED_APP_TOKENS.contains(&stem.as_str()) {
            return true;
        }
        let tokens: Vec<&str> = norm
            .split(|c| matches!(c, ' ' | '\\' | '/' | ':' | '.' | '_' | '-'))
            .filter(|t| t.len() >= 3)
            .collect();
        if tokens.iter().any(|t| BLOCKED_APP_TOKENS.contains(t))
            && tokens.iter().any(|t| STRICT_BLOCK_TOKENS.contains(t))
        {
            return true;
        }
    }
    false
}

pub(super) const SKIP_NAME_TOKENS: &[&str] = &[
    "uninstall",
    "readme",
    "help",
    "manual",
    "website",
    "license",
    "release notes",
    "changelog",
    "check for updates",
    "documentation",
    "faqs",
];

/// app_discovery._should_skip_shortcut.
pub(super) fn should_skip_shortcut(stem: &str) -> bool {
    let low = norm_text(stem);
    if low.is_empty() {
        return true;
    }
    if SKIP_NAME_TOKENS.iter().any(|t| low.contains(t)) {
        return true;
    }
    if low
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w == "update")
    {
        return true;
    }
    is_blocked_app(stem)
}

/// app_discovery.default_start_menu_roots.
pub(super) fn default_start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for env_key in ["ProgramData", "APPDATA"] {
        if let Some(base) = std::env::var_os(env_key) {
            let mut cand = PathBuf::from(base);
            if cand.as_os_str().is_empty() {
                continue;
            }
            for part in ["Microsoft", "Windows", "Start Menu", "Programs"] {
                cand.push(part);
            }
            if cand.is_dir() {
                roots.push(cand);
            }
        }
    }
    roots
}

/// app_discovery.scan_start_menu.
pub(super) fn scan_start_menu(roots: &[PathBuf]) -> Vec<AppEntry> {
    let mut entries = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let rd = match std::fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(_) => continue,
            };
            for ent in rd.flatten() {
                let path = ent.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let fname = ent.file_name().to_string_lossy().to_string();
                if !fname.to_lowercase().ends_with(".lnk") {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if should_skip_shortcut(&stem) {
                    continue;
                }
                entries.push(AppEntry {
                    id: slug(&stem),
                    name: stem.clone(),
                    launch_kind: "lnk".to_string(),
                    target: path.to_string_lossy().to_string(),
                    source: "start_menu".to_string(),
                    aliases: build_aliases(&stem),
                });
            }
        }
    }
    entries
}

pub(super) const BUILTIN_PATH_APPS: &[(&str, &str, &[&str])] = &[
    ("notepad", "Notepad", &["notepad"]),
    ("calc", "Calculator", &["calc", "calculator"]),
    ("mspaint", "Paint", &["paint", "mspaint"]),
    ("explorer", "File Explorer", &["explorer", "file explorer"]),
    ("wt", "Windows Terminal", &["wt", "terminal", "windows terminal"]),
    ("msedge", "Microsoft Edge", &["edge", "msedge", "microsoft edge"]),
    ("chrome", "Google Chrome", &["chrome", "google chrome"]),
    ("brave", "Brave", &["brave", "brave browser"]),
    ("code", "Visual Studio Code", &["code", "vscode", "visual studio code"]),
];

pub(super) fn which_exe(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names = [exe.to_string(), format!("{}.exe", exe)];
    for dir in std::env::split_paths(&path) {
        for n in &names {
            let cand = dir.join(n);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// app_discovery.scan_path_builtins.
pub(super) fn scan_path_builtins() -> Vec<AppEntry> {
    let mut entries = Vec::new();
    for (exe_name, display, extra) in BUILTIN_PATH_APPS {
        let found = match which_exe(exe_name) {
            Some(p) => p,
            None => continue,
        };
        let found_s = found.to_string_lossy().to_string();
        if is_blocked_app_target(display, &found_s) {
            continue;
        }
        let mut aliases = build_aliases(display);
        for a in std::iter::once(*exe_name).chain(extra.iter().copied()) {
            let n = norm_text(a);
            if !n.is_empty() && !aliases.contains(&n) {
                aliases.push(n);
            }
        }
        entries.push(AppEntry {
            id: slug(display),
            name: display.to_string(),
            launch_kind: "exe".to_string(),
            target: found_s,
            source: "builtin".to_string(),
            aliases,
        });
    }
    entries
}

fn app_entries_cache() -> &'static std::sync::Mutex<Option<(std::time::Instant, Vec<AppEntry>)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, Vec<AppEntry>)>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

const APP_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

fn collect_app_entries_fresh() -> Vec<AppEntry> {
    let mut entries = scan_start_menu(&default_start_menu_roots());
    for e in scan_path_builtins() {
        if !entries
            .iter()
            .any(|x| x.id == e.id || norm_text(&x.name) == norm_text(&e.name))
        {
            entries.push(e);
        }
    }
    entries
}

pub(super) fn collect_app_entries() -> Vec<AppEntry> {
    if let Ok(guard) = app_entries_cache().lock() {
        if let Some((at, ref cached)) = *guard {
            if at.elapsed() < APP_CACHE_TTL {
                return cached.clone();
            }
        }
    }
    let fresh = collect_app_entries_fresh();
    if let Ok(mut guard) = app_entries_cache().lock() {
        *guard = Some((std::time::Instant::now(), fresh.clone()));
    }
    fresh
}

/// AppCatalog.search without the difflib fuzzy pass (substring over name + aliases).
pub(super) fn search_apps(entries: &[AppEntry], query: &str, limit: i64) -> Vec<Value> {
    let q = norm_text(query);
    let lim = if limit == 0 { 40 } else { limit };
    let cap = lim.clamp(1, 200) as usize;
    let chosen: Vec<&AppEntry> = if q.is_empty() {
        entries.iter().take(cap).collect()
    } else {
        entries
            .iter()
            .filter(|e| {
                norm_text(&e.name).contains(&q) || e.aliases.iter().any(|a| a.contains(&q))
            })
            .take(cap)
            .collect()
    };
    chosen
        .iter()
        .map(|e| json!({"id": e.id, "name": e.name, "source": e.source}))
        .collect()
}

pub(super) fn apps_action(args: &Value) -> Value {
    let query = first_truthy_str(args, &["target", "name"]).trim().to_string();
    let limit = match args.get("amount") {
        Some(v) if truthy(Some(v)) => py_int(v).unwrap_or(40),
        _ => 40,
    };
    let entries = if truthy(args.get("refresh")) {
        let fresh = collect_app_entries_fresh();
        if let Ok(mut guard) = app_entries_cache().lock() {
            *guard = Some((std::time::Instant::now(), fresh.clone()));
        }
        fresh
    } else {
        collect_app_entries()
    };
    let rows = search_apps(&entries, &query, limit);
    json!({"status": "ok", "count": rows.len(), "apps": rows})
}

// ---------------------------------------------------------------------------
// open (desktop_launcher.desktop_open)
// ---------------------------------------------------------------------------

pub(super) const APP_CATALOG: &[(&str, &str)] = &[
    ("spotify", "spotify:"),
    ("chrome", "chrome"),
    ("edge", "msedge"),
    ("firefox", "firefox"),
    ("vscode", "code"),
    ("obsidian", "obsidian://"),
    ("notepad", "notepad"),
    ("calculator", "calc"),
    ("explorer", "explorer"),
    ("terminal", "wt"),
    ("discord", "discord:"),
    ("line", "line:"),
    ("notion", "notion:"),
];

pub(super) const APP_CATALOG_IDS: &str = "calculator, chrome, discord, edge, explorer, firefox, line, notepad, notion, obsidian, spotify, terminal, vscode";

/// desktop_launcher._APP_ALIASES.
pub(super) fn app_alias(key: &str) -> Option<&'static str> {
    Some(match key {
        "สปอติฟาย" | "เพลง" => "spotify",
        "โครม" | "กูเกิลโครม" | "google chrome" => "chrome",
        "เอดจ์" | "msedge" => "edge",
        "ไฟร์ฟอกซ์" => "firefox",
        "วีเอสโค้ด" | "vs code" | "code" => "vscode",
        "ออบซิเดียน" => "obsidian",
        "โน้ตแพด" | "โน๊ตแพด" => "notepad",
        "เครื่องคิดเลข" | "calc" => "calculator",
        "ไฟล์" | "โฟลเดอร์" | "finder" => "explorer",
        "เทอร์มินัล" | "wt" => "terminal",
        "ดิสคอร์ด" => "discord",
        "ไลน์" => "line",
        "โนชั่น" => "notion",
        _ => return None,
    })
}

/// Resolve an app name to (id, launch target): static allowlist + aliases, then the
/// discovered Start Menu / PATH entries.
pub(super) fn resolve_app_launch(raw: &str) -> Option<(String, String)> {
    if is_blocked_app(raw) {
        return None;
    }
    let key = collapse_ws(raw).to_lowercase();
    if let Some((id, cmd)) = APP_CATALOG.iter().find(|(id, _)| *id == key) {
        return Some((id.to_string(), cmd.to_string()));
    }
    if let Some(id) = app_alias(&key) {
        if let Some((_, cmd)) = APP_CATALOG.iter().find(|(cid, _)| *cid == id) {
            return Some((id.to_string(), cmd.to_string()));
        }
    }
    let entries = collect_app_entries();
    let q = norm_text(&key);
    entries
        .iter()
        .find(|e| norm_text(&e.name) == q || e.aliases.iter().any(|a| *a == q))
        .map(|e| (e.id.clone(), e.target.clone()))
}

pub(super) fn validate_http_url(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let lower = s.to_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        &s[s.len() - r.len()..]
    } else if let Some(r) = lower.strip_prefix("http://") {
        &s[s.len() - r.len()..]
    } else {
        return Err("Only http:// and https:// web URLs are allowed (unsupported scheme).".to_string());
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.chars().any(|c| c.is_whitespace()) {
        return Err("Only http:// and https:// web URLs are allowed (invalid url).".to_string());
    }
    Ok(s.to_string())
}

fn percent_decode_utf8(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const BLOCKED_LOCAL_FILE_EXTS: &[&str] = &[
    "exe", "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "msi", "msp", "scr", "com", "hta", "pif",
];

/// Convert a local `file:///` (or `file://localhost/`) URL to a safe local `PathBuf`.
/// Rejects remote UNC shares and executable/script extensions.
pub(super) fn file_url_to_local_path(raw: &str) -> Result<PathBuf, String> {
    let s = raw.trim();
    let lower = s.to_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("file:///") {
        &s[s.len() - r.len()..]
    } else if let Some(r) = lower.strip_prefix("file://localhost/") {
        &s[s.len() - r.len()..]
    } else {
        return Err("Only local file:/// paths or http(s) URLs are allowed.".to_string());
    };
    let decoded = percent_decode_utf8(rest);
    let cleaned = decoded.split(['?', '#']).next().unwrap_or("").trim();
    if cleaned.is_empty() {
        return Err("Local file:/// path is empty.".to_string());
    }
    #[cfg(windows)]
    let normalized = cleaned.replace('/', "\\");
    #[cfg(not(windows))]
    let normalized = format!("/{cleaned}");
    let path = PathBuf::from(&normalized);
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if BLOCKED_LOCAL_FILE_EXTS.contains(&ext.to_lowercase().as_str()) {
            return Err(format!("Opening executable file type '.{ext}' via file:// is blocked."));
        }
    }
    Ok(path)
}

pub(crate) fn open_url_in_default_browser(url: &str) -> Result<(), String> {
    let valid = validate_http_url(url)?;
    launch_detached(&valid)
}

/// urllib.parse.quote_plus (UTF-8 percent-encoding, space -> '+').
pub(super) fn quote_plus(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

/// urllib.parse.quote with the default safe='/'.
pub(super) fn quote_path(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(*b as char)
            }
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

pub(super) fn launch_detached(target: &str) -> Result<(), String> {
    if crate::win_com::shell_execute_open(target).is_ok() {
        return Ok(());
    }
    let v = ps_file_try(LAUNCH_PS, &json!({"target": target}), 20.0)?;
    if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
        return Err(err.to_string());
    }
    Ok(())
}

pub(super) fn open_action(args: &Value) -> Value {
    let target = first_truthy_str(args, &["target", "url", "query", "app"])
        .trim()
        .to_string();
    let mut kind = {
        let s = first_truthy_str(args, &["kind"]);
        if s.trim().is_empty() {
            "auto".to_string()
        } else {
            s.trim().to_lowercase()
        }
    };
    let mut site = {
        let s = first_truthy_str(args, &["site"]);
        if s.trim().is_empty() {
            "youtube".to_string()
        } else {
            s.trim().to_lowercase()
        }
    };
    if target.is_empty() {
        return json!({"error": "target is required (app name, song, URL, or search query)."});
    }
    let mut target = target;
    if target.to_lowercase().starts_with("file://") && (kind == "auto" || kind == "url") {
        return match file_url_to_local_path(&target) {
            Err(e) => json!({"error": e}),
            Ok(path) if !path.exists() => {
                json!({"error": format!("Local file not found: {}", path.display())})
            }
            Ok(path) => {
                let p = path.to_string_lossy().to_string();
                match launch_detached(&p) {
                    Ok(()) => json!({"status": "opened", "kind": "file", "path": p}),
                    Err(e) => json!({"error": format!("Could not open local file: {}", e)}),
                }
            }
        };
    }
    if kind == "auto" {
        let lower = target.to_lowercase();
        let looks_win_path = target.len() >= 3
            && target.as_bytes()[0].is_ascii_alphabetic()
            && target.as_bytes()[1] == b':'
            && matches!(target.as_bytes()[2], b'\\' | b'/');
        if resolve_app_launch(&target).is_some() {
            kind = "app".to_string();
        } else if lower.starts_with("http://") || lower.starts_with("https://") {
            kind = "url".to_string();
        } else if !looks_win_path
            && target.contains('.')
            && !target.contains("://")
            && !target.chars().any(|c| c.is_whitespace())
        {
            target = format!("https://{target}");
            kind = "url".to_string();
        } else {
            kind = "search".to_string();
            if args.get("site").is_none() {
                site = "google".to_string();
            }
        }
    }
    match kind.as_str() {
        "app" => match resolve_app_launch(&target) {
            None => {
                if is_blocked_app(&target) {
                    json!({"error": format!(
                        "App '{}' is not in the safe desktop app list. Available: {}.",
                        target, APP_CATALOG_IDS
                    )})
                } else {
                    json!({"error": format!(
                        "App '{}' was not found on this machine. Use act(action='apps') to list installed apps.",
                        target
                    )})
                }
            }
            Some((app_id, cmd)) => match launch_detached(&cmd) {
                Ok(()) => json!({"status": "opened", "kind": "app", "app": app_id, "target": cmd}),
                Err(e) => json!({"error": format!("Could not open {}: {}", app_id, e)}),
            },
        },
        "music" => {
            if site == "spotify" {
                let url = format!("https://open.spotify.com/search/{}", quote_path(&target));
                match launch_detached(&url) {
                    Ok(()) => json!({"status": "opened", "kind": "music", "site": site, "query": target, "url": url}),
                    Err(e) => json!({"error": format!("Could not open music player: {}", e)}),
                }
            } else {
                // YouTube InnerTube hit resolution is not ported: fall back to the results page.
                let url = format!(
                    "https://www.youtube.com/results?search_query={}",
                    quote_plus(&target)
                );
                match launch_detached(&url) {
                    Ok(()) => json!({"status": "search", "kind": "music", "site": site, "query": target, "url": url}),
                    Err(e) => json!({"error": format!("Could not open music player: {}", e)}),
                }
            }
        }
        "url" => match validate_http_url(&target) {
            Err(e) => json!({"error": e}),
            Ok(url) => match launch_detached(&url) {
                Ok(()) => json!({"status": "opened", "kind": "url", "url": url}),
                Err(e) => json!({"error": format!("Could not open browser: {}", e)}),
            },
        },
        "search" => {
            let template = match site.as_str() {
                "youtube" => "https://www.youtube.com/results?search_query={q}",
                "spotify" => "https://open.spotify.com/search/{q}",
                _ => "https://www.google.com/search?q={q}",
            };
            let url = template.replace("{q}", &quote_plus(&target));
            match launch_detached(&url) {
                Ok(()) => json!({"status": "opened", "kind": "search", "site": site, "url": url}),
                Err(e) => json!({"error": format!("Could not open browser: {}", e)}),
            }
        }
        _ => json!({"error": "kind must be auto, app, music, url, or search."}),
    }
}

// ---------------------------------------------------------------------------
// system (win_system.os_control)
// ---------------------------------------------------------------------------

