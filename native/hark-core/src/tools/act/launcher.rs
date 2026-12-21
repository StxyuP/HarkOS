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

/// Compact alphanumeric key (drops spaces, `-`, `_`, `.`) so `"Anti-Gravity"` matches `"Antigravity"`.
pub(super) fn compact_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Character-bigram Dice coefficient (0.0..=1.0) for lightweight offline fuzzy app matching.
pub(super) fn dice_similarity(a: &str, b: &str) -> f64 {
    let ca: Vec<char> = compact_key(a).chars().collect();
    let cb: Vec<char> = compact_key(b).chars().collect();
    if ca.is_empty() || cb.is_empty() {
        return 0.0;
    }
    if ca == cb {
        return 1.0;
    }
    if ca.len() < 2 || cb.len() < 2 {
        return 0.0;
    }
    let ba: Vec<(char, char)> = ca.windows(2).map(|w| (w[0], w[1])).collect();
    let mut bb: Vec<(char, char)> = cb.windows(2).map(|w| (w[0], w[1])).collect();
    let mut hits = 0usize;
    for pair in &ba {
        if let Some(pos) = bb.iter().position(|x| x == pair) {
            hits += 1;
            bb.swap_remove(pos);
        }
    }
    (2.0 * hits as f64) / ((ba.len() + cb.len() - 1) as f64)
}

/// Resolves Windows special folders & shell URIs (`Recycle Bin`, `Downloads`, `Pictures`, etc.).
pub(super) fn resolve_known_shell_target(raw: &str) -> Option<(String, String)> {
    let k = norm_text(raw);
    let ck = compact_key(&k);
    match k.as_str() {
        "recycle bin" | "trash" | "ถังขยะ" | "ถังรีไซเคิล" | "รีไซเคิล" | "recycle" => {
            return Some(("recycle_bin".to_string(), "shell:RecycleBinFolder".to_string()));
        }
        "downloads" | "download" | "ดาวน์โหลด" => {
            let p = crate::win32_native::known_folder_path("downloads")
                .map(|d| d.to_string_lossy().to_string())
                .unwrap_or_else(|| "shell:DownloadsFolder".to_string());
            return Some(("downloads".to_string(), p));
        }
        "desktop" | "เดสก์ท็อป" => {
            if let Some(d) = crate::win32_native::known_folder_path("desktop") {
                return Some(("desktop".to_string(), d.to_string_lossy().to_string()));
            }
        }
        "documents" | "document" | "เอกสาร" => {
            if let Some(d) = crate::win32_native::known_folder_path("documents") {
                return Some(("documents".to_string(), d.to_string_lossy().to_string()));
            }
        }
        "pictures" | "picture" | "gallery" | "photos" | "แกลเลอรี" | "แกลเลอรี่" | "รูปภาพ" => {
            if let Some(d) = crate::win32_native::known_folder_path("pictures") {
                return Some(("pictures".to_string(), d.to_string_lossy().to_string()));
            }
        }
        "settings" | "windows settings" | "ตั้งค่า" => {
            return Some(("settings".to_string(), "ms-settings:".to_string()));
        }
        "this pc" | "my computer" | "คอมพิวเตอร์" => {
            return Some(("this_pc".to_string(), "shell:MyComputerFolder".to_string()));
        }
        _ => {}
    }
    if ck == "recyclebin" {
        return Some(("recycle_bin".to_string(), "shell:RecycleBinFolder".to_string()));
    }
    None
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

/// Scans top-level `.lnk` / `.url` shortcuts on the real Desktop (including OneDrive redirection)
/// and Public Desktop without recursing into user folders.
pub(super) fn default_desktop_shortcut_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for kind in ["desktop", "public_desktop"] {
        if let Some(dir) = crate::win32_native::known_folder_path(kind) {
            if dir.is_dir() && !roots.iter().any(|r| r.eq_ignore_ascii_case_path(&dir)) {
                roots.push(dir);
            }
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let fb = PathBuf::from(home).join("Desktop");
        if fb.is_dir() && !roots.iter().any(|r| r.eq_ignore_ascii_case_path(&fb)) {
            roots.push(fb);
        }
    }
    roots
}

trait PathEqIgnoreCase {
    fn eq_ignore_ascii_case_path(&self, other: &Path) -> bool;
}
impl PathEqIgnoreCase for PathBuf {
    fn eq_ignore_ascii_case_path(&self, other: &Path) -> bool {
        self.to_string_lossy().eq_ignore_ascii_case(&other.to_string_lossy())
    }
}

pub(super) fn scan_shortcut_dir_shallow(roots: &[PathBuf], source: &str) -> Vec<AppEntry> {
    let mut entries = Vec::new();
    for root in roots {
        let Ok(rd) = std::fs::read_dir(root) else { continue };
        for ent in rd.flatten() {
            let path = ent.path();
            if !path.is_file() {
                continue;
            }
            let fname = ent.file_name().to_string_lossy().to_string();
            let low = fname.to_lowercase();
            let kind = if low.ends_with(".lnk") {
                "lnk"
            } else if low.ends_with(".url") {
                "url"
            } else {
                continue;
            };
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
                launch_kind: kind.to_string(),
                target: path.to_string_lossy().to_string(),
                source: source.to_string(),
                aliases: build_aliases(&stem),
            });
        }
    }
    entries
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
    for e in scan_shortcut_dir_shallow(&default_desktop_shortcut_roots(), "desktop") {
        if !entries
            .iter()
            .any(|x| x.id == e.id || compact_key(&x.name) == compact_key(&e.name))
        {
            entries.push(e);
        }
    }
    for e in scan_path_builtins() {
        if !entries
            .iter()
            .any(|x| x.id == e.id || compact_key(&x.name) == compact_key(&e.name))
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

/// AppCatalog.search with compact-key substring + bigram fuzzy fallback.
pub(super) fn search_apps(entries: &[AppEntry], query: &str, limit: i64) -> Vec<Value> {
    let q = norm_text(query);
    let cq = compact_key(&q);
    let lim = if limit == 0 { 40 } else { limit };
    let cap = lim.clamp(1, 200) as usize;
    let chosen: Vec<&AppEntry> = if q.is_empty() {
        entries.iter().take(cap).collect()
    } else {
        let mut exact_sub: Vec<&AppEntry> = entries
            .iter()
            .filter(|e| {
                norm_text(&e.name).contains(&q)
                    || (!cq.is_empty() && compact_key(&e.name).contains(&cq))
                    || e.aliases.iter().any(|a| a.contains(&q) || (!cq.is_empty() && compact_key(a).contains(&cq)))
            })
            .collect();
        if exact_sub.is_empty() && cq.len() >= 3 {
            let mut scored: Vec<(f64, &AppEntry)> = entries
                .iter()
                .map(|e| (dice_similarity(&e.name, &q), e))
                .filter(|(s, _)| *s >= 0.45)
                .collect();
            scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            exact_sub = scored.into_iter().map(|(_, e)| e).collect();
        }
        exact_sub.into_iter().take(cap).collect()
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

/// Suggests top close app names when an exact/compact launch lookup misses.
pub(super) fn suggest_apps(raw: &str, max: usize) -> Vec<String> {
    let q = norm_text(raw);
    if compact_key(&q).len() < 3 {
        return Vec::new();
    }
    let entries = collect_app_entries();
    let mut scored: Vec<(f64, String)> = entries
        .into_iter()
        .map(|e| {
            let best_alias = e
                .aliases
                .iter()
                .map(|a| dice_similarity(a, &q))
                .fold(0.0_f64, f64::max);
            (dice_similarity(&e.name, &q).max(best_alias), e.name)
        })
        .filter(|(s, _)| *s >= 0.45)
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.dedup_by(|a, b| a.1.eq_ignore_ascii_case(&b.1));
    scored.into_iter().take(max).map(|(_, n)| n).collect()
}

/// Resolve an app name or known shell folder to `(id, launch target)`:
/// static allowlist + aliases -> known Windows shell folders -> Start Menu / Desktop / Public Desktop / PATH
/// (exact -> compact key ignoring spaces/hyphens -> unique high-confidence fuzzy match).
pub(super) fn resolve_app_launch(raw: &str) -> Option<(String, String)> {
    if is_blocked_app(raw) {
        return None;
    }
    let key_raw = collapse_ws(raw).to_lowercase();
    let key = key_raw.strip_suffix(".exe").unwrap_or(&key_raw);
    if let Some((id, cmd)) = APP_CATALOG.iter().find(|(id, _)| *id == key) {
        return Some((id.to_string(), cmd.to_string()));
    }
    if let Some(id) = app_alias(key) {
        if let Some((_, cmd)) = APP_CATALOG.iter().find(|(cid, _)| *cid == id) {
            return Some((id.to_string(), cmd.to_string()));
        }
    }
    if let Some(found) = resolve_known_shell_target(key) {
        return Some(found);
    }
    let entries = collect_app_entries();
    let q = norm_text(key);
    let cq = compact_key(&q);
    if let Some(hit) = entries
        .iter()
        .find(|e| norm_text(&e.name) == q || e.aliases.iter().any(|a| *a == q))
    {
        return Some((hit.id.clone(), hit.target.clone()));
    }
    if !cq.is_empty() {
        if let Some(hit) = entries
            .iter()
            .find(|e| compact_key(&e.name) == cq || e.aliases.iter().any(|a| compact_key(a) == cq))
        {
            return Some((hit.id.clone(), hit.target.clone()));
        }
    }
    // Check unique high-confidence fuzzy match (e.g. minor voice dictation typo).
    if cq.len() >= 5 {
        let mut best: Option<(f64, &AppEntry)> = None;
        let mut runner_up = 0.0_f64;
        for e in &entries {
            let s = dice_similarity(&e.name, &q);
            if s > best.as_ref().map(|(b, _)| *b).unwrap_or(0.0) {
                runner_up = best.as_ref().map(|(b, _)| *b).unwrap_or(0.0);
                best = Some((s, e));
            } else if s > runner_up {
                runner_up = s;
            }
        }
        if let Some((score, hit)) = best {
            if score >= 0.80 && (score - runner_up) >= 0.08 {
                return Some((hit.id.clone(), hit.target.clone()));
            }
        }
    }
    None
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
    crate::win_com::shell_execute_open(target)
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
                    let suggestions = suggest_apps(&target, 3);
                    if suggestions.is_empty() {
                        json!({"error": format!(
                            "App '{}' was not found on this machine. Use act(action='apps') to list installed apps.",
                            target
                        )})
                    } else {
                        json!({
                            "error": format!(
                                "App '{}' was not found on this machine. Did you mean: {}? Ask the user to confirm instead of calling act(apps) again.",
                                target,
                                suggestions.join(", ")
                            ),
                            "suggestions": suggestions,
                        })
                    }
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

