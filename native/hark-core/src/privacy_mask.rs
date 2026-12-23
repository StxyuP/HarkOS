//! Private Window Redaction (`--exclude-app` blackout mask) for screen captures.
//!
//! Before any captured screenshot is JPEG-encoded and sent to Gemini Vision, this module
//! finds visible top-level windows matching built-in sensitive title patterns (password managers,
//! private browser tabs, API/recovery files, banking apps) plus user-configured exclusions
//! (`HARK_EXCLUDE_APPS` env var or `<data_dir>/privacy_exclude.txt`) and computes destination
//! bitmap rectangles to paint solid black.

use crate::win32_native::WindowInfo;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Destination bitmap rectangle (in pixels, `[0..dst_w] x [0..dst_h]`) to paint solid black.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedactRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Built-in case-insensitive window-title substrings that should never leak to cloud Vision.
pub const DEFAULT_EXCLUDE_PATTERNS: &[&str] = &[
    // Password managers & OS credential prompts
    "bitwarden",
    "keepass",
    "1password",
    "lastpass",
    "dashlane",
    "proton pass",
    "nordpass",
    "enpass",
    "windows security",
    // Private / Incognito browser windows
    "inprivate",
    "incognito",
    "private browsing",
    // 2FA / TOTP authenticators
    "authenticator",
    "authy",
    "one-time password",
    // API keys, secrets & recovery codes
    ".env",
    "keys.json",
    "id_rsa",
    "id_ed25519",
    "api.txt",
    "api - สำเนา",
    "github-recovery",
    "recovery-codes",
    "secret",
    "password",
    "credential",
    // Banking & crypto wallets (incl. Thai banks & wallets)
    "k-plus",
    "kasikorn",
    "kbank",
    "scb easy",
    "krungthai",
    "bangkok bank",
    "ttb touch",
    "krungsri",
    "truemoney",
    "metamask",
    "phantom wallet",
];

struct CachedUserPatterns {
    checked_at: Instant,
    patterns: Vec<String>,
}

static USER_PATTERNS_CACHE: OnceLock<Mutex<Option<CachedUserPatterns>>> = OnceLock::new();

/// Returns `true` unless `HARK_PRIVACY_MASK` is explicitly set to `0`/`false`/`off`.
pub fn is_enabled() -> bool {
    match std::env::var("HARK_PRIVACY_MASK") {
        Ok(val) => !matches!(
            val.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no"
        ),
        Err(_) => true,
    }
}

/// Parses comma/newline-separated exclusion patterns (ignoring blank lines and `#` comments).
pub fn parse_patterns(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .flat_map(|l| l.split(','))
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Loads user-configured patterns from `HARK_EXCLUDE_APPS` and `<data_dir>/privacy_exclude.txt`
/// (cached for 2 seconds so edits apply hot without restarting HarkOS).
pub(crate) fn load_user_patterns() -> Vec<String> {
    let cache = USER_PATTERNS_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some(ref entry) = *guard {
            if entry.checked_at.elapsed() < Duration::from_secs(2) {
                return entry.patterns.clone();
            }
        }
    }

    let mut out = Vec::new();
    if let Ok(env_raw) = std::env::var("HARK_EXCLUDE_APPS") {
        out.extend(parse_patterns(&env_raw));
    }
    let cfg_path = crate::data_dir().join("privacy_exclude.txt");
    if let Ok(file_raw) = std::fs::read_to_string(&cfg_path) {
        out.extend(parse_patterns(&file_raw));
    }

    if let Ok(mut guard) = cache.lock() {
        *guard = Some(CachedUserPatterns {
            checked_at: Instant::now(),
            patterns: out.clone(),
        });
    }
    out
}

/// Returns `true` if `title` matches any built-in or user-supplied exclusion substring.
pub fn is_title_excluded(title: &str, extra_patterns: &[String]) -> bool {
    let t = title.trim().to_lowercase();
    if t.is_empty() {
        return false;
    }
    if DEFAULT_EXCLUDE_PATTERNS.iter().any(|p| t.contains(p)) {
        return true;
    }
    extra_patterns.iter().any(|p| !p.is_empty() && t.contains(p.as_str()))
}

/// Loads optional Freefall-style Private Mode allowlist from `HARK_PRIVATE_ALLOW_APPS`.
/// When non-empty, ONLY window titles matching at least one pattern are accessible (denylist still wins).
pub fn load_allow_patterns() -> Vec<String> {
    std::env::var("HARK_PRIVATE_ALLOW_APPS")
        .map(|raw| parse_patterns(&raw))
        .unwrap_or_default()
}

/// Returns `true` when `HARK_PRIVATE_ALLOW_APPS` restricts agent access to an explicit allowlist.
pub fn is_private_allowlist_active() -> bool {
    !load_allow_patterns().is_empty()
}

/// Returns `true` if `title` should be blocked given both `deny_patterns` and optional `allow_patterns`.
pub fn is_title_blocked(title: &str, deny_patterns: &[String], allow_patterns: &[String]) -> bool {
    if is_title_excluded(title, deny_patterns) {
        return true;
    }
    if allow_patterns.is_empty() {
        return false;
    }
    let t = title.trim().to_lowercase();
    if t.is_empty() {
        return true;
    }
    !allow_patterns.iter().any(|p| !p.is_empty() && t.contains(p.as_str()))
}

/// Returns `true` if privacy masking is enabled and `title` matches either built-in/user
/// exclusion patterns (`HARK_EXCLUDE_APPS` / `privacy_exclude.txt`) OR misses the active
/// Private Mode allowlist (`HARK_PRIVATE_ALLOW_APPS`).
pub fn is_window_title_excluded(title: &str) -> bool {
    if !is_enabled() {
        return false;
    }
    let extra = load_user_patterns();
    let allow = load_allow_patterns();
    is_title_blocked(title, &extra, &allow)
}

/// Pure geometry mapper: converts blocked window bounds (denylist + optional Private Mode allowlist)
/// into scaled destination bitmap rectangles.
#[allow(clippy::too_many_arguments)]
pub fn compute_redaction_rects(
    windows: &[WindowInfo],
    extra_patterns: &[String],
    allow_patterns: &[String],
    cap_left: i32,
    cap_top: i32,
    src_w: i32,
    src_h: i32,
    dst_w: i32,
    dst_h: i32,
) -> Vec<RedactRect> {
    if src_w <= 0 || src_h <= 0 || dst_w <= 0 || dst_h <= 0 {
        return Vec::new();
    }
    let cap_l = cap_left as i64;
    let cap_t = cap_top as i64;
    let cap_r = cap_l + src_w as i64;
    let cap_b = cap_t + src_h as i64;
    let sx = dst_w as f64 / src_w as f64;
    let sy = dst_h as f64 / src_h as f64;

    let mut rects = Vec::new();
    for w in windows {
        if !is_title_blocked(&w.title, extra_patterns, allow_patterns) {
            continue;
        }
        let [wl, wt, wr, wb] = w.rect;
        // Skip minimized / zero-area windows.
        if wr <= wl || wb <= wt || wl <= -30_000 || wt <= -30_000 {
            continue;
        }
        let il = wl.max(cap_l);
        let it = wt.max(cap_t);
        let ir = wr.min(cap_r);
        let ib = wb.min(cap_b);
        if ir <= il || ib <= it {
            continue;
        }
        let x0 = (((il - cap_l) as f64) * sx).floor() as i32;
        let y0 = (((it - cap_t) as f64) * sy).floor() as i32;
        let x1 = (((ir - cap_l) as f64) * sx).ceil() as i32;
        let y1 = (((ib - cap_t) as f64) * sy).ceil() as i32;
        let cx0 = x0.clamp(0, dst_w);
        let cy0 = y0.clamp(0, dst_h);
        let cx1 = x1.clamp(0, dst_w);
        let cy1 = y1.clamp(0, dst_h);
        if cx1 > cx0 && cy1 > cy0 {
            rects.push(RedactRect {
                x: cx0,
                y: cy0,
                w: cx1 - cx0,
                h: cy1 - cy0,
            });
        }
    }
    rects
}

/// Queries currently visible Windows top-level windows and returns redaction rects for a capture.
pub fn active_redaction_rects(
    cap_left: i32,
    cap_top: i32,
    src_w: i32,
    src_h: i32,
    dst_w: i32,
    dst_h: i32,
) -> Vec<RedactRect> {
    if !is_enabled() {
        return Vec::new();
    }
    let Ok(windows) = crate::win32_native::list_windows(false) else {
        return Vec::new();
    };
    let user_patterns = load_user_patterns();
    let allow_patterns = load_allow_patterns();
    compute_redaction_rects(
        &windows,
        &user_patterns,
        &allow_patterns,
        cap_left,
        cap_top,
        src_w,
        src_h,
        dst_w,
        dst_h,
    )
}

/// Paints solid obsidian-black (`#0C0C10`) rectangles directly into a 32-bpp BGRA pixel buffer (DXGI path).
pub fn redact_bgra_buffer(bgra: &mut [u8], width: usize, height: usize, rects: &[RedactRect]) {
    if rects.is_empty() || width == 0 || height == 0 {
        return;
    }
    let stride = width.saturating_mul(4);
    if bgra.len() < stride.saturating_mul(height) {
        return;
    }
    let mut max_span_px = 0usize;
    for r in rects {
        let x0 = (r.x.max(0) as usize).min(width);
        let x1 = (r.x.saturating_add(r.w).max(0) as usize).min(width);
        if x1 > x0 {
            max_span_px = max_span_px.max(x1 - x0);
        }
    }
    if max_span_px == 0 {
        return;
    }
    // Pre-build one obsidian scanline and memcpy per row instead of per-pixel scalar stores.
    let mut row_fill = vec![0u8; max_span_px * 4];
    for px in row_fill.as_chunks_mut::<4>().0 {
        *px = [16, 12, 12, 255];
    }
    for r in rects {
        let x0 = (r.x.max(0) as usize).min(width);
        let y0 = (r.y.max(0) as usize).min(height);
        let x1 = (r.x.saturating_add(r.w).max(0) as usize).min(width);
        let y1 = (r.y.saturating_add(r.h).max(0) as usize).min(height);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let span_bytes = (x1 - x0) * 4;
        let src = &row_fill[..span_bytes];
        for y in y0..y1 {
            let start = y * stride + x0 * 4;
            bgra[start..start + span_bytes].copy_from_slice(src);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(title: &str, rect: [i64; 4]) -> WindowInfo {
        WindowInfo {
            hwnd: 1,
            title: title.to_string(),
            pid: 100,
            rect,
        }
    }

    #[test]
    fn default_and_user_title_matching() {
        let extra = parse_patterns("# comment\nLINE, Telegram\nObsidian");
        assert!(is_title_excluded("Bitwarden Vault - Brave", &extra));
        assert!(is_title_excluded("Api.txt - Notepad", &extra));
        assert!(is_title_excluded("github-recovery-codes.txt", &extra));
        assert!(is_title_excluded("YouTube - InPrivate", &extra));
        assert!(is_title_excluded("LINE", &extra));
        assert!(!is_title_excluded("YouTube - Brave", &extra));
    }

    #[test]
    fn redaction_rects_clip_and_scale_accurately() {
        let wins = vec![
            win("Bitwarden", [100, 200, 500, 600]),
            win("YouTube - Brave", [0, 0, 1920, 1080]),
            // Minimized window should be skipped
            win("KeePass", [-32000, -32000, -31840, -31972]),
        ];
        // Capture full 1920x1080 downscaled 2x to 960x540
        let rects = compute_redaction_rects(&wins, &[], &[], 0, 0, 1920, 1080, 960, 540);
        assert_eq!(
            rects,
            vec![RedactRect {
                x: 50,
                y: 100,
                w: 200,
                h: 200
            }]
        );
    }

    #[test]
    fn redaction_rects_enforce_private_allowlist() {
        let wins = vec![
            win("Code - main.rs", [0, 0, 960, 1080]),
            win("YouTube - Brave", [960, 0, 1920, 1080]),
            win("Bitwarden - Code", [100, 100, 300, 300]),
        ];
        let allow = parse_patterns("Code");
        let rects = compute_redaction_rects(&wins, &[], &allow, 0, 0, 1920, 1080, 1920, 1080);
        // Both non-allowlisted Brave and denylisted Bitwarden-in-Code must be redacted.
        assert_eq!(
            rects,
            vec![
                RedactRect { x: 960, y: 0, w: 960, h: 1080 },
                RedactRect { x: 100, y: 100, w: 200, h: 200 },
            ]
        );
    }

    #[test]
    fn bgra_redaction_blacks_out_exact_region() {
        let mut buf = vec![255u8; 4 * 4 * 4]; // 4x4 white image
        redact_bgra_buffer(
            &mut buf,
            4,
            4,
            &[RedactRect {
                x: 1,
                y: 1,
                w: 2,
                h: 2,
            }],
        );
        // (0,0) untouched white
        assert_eq!(&buf[0..4], &[255, 255, 255, 255]);
        // (1,1) masked obsidian black
        let idx = (1 * 4 + 1) * 4;
        assert_eq!(&buf[idx..idx + 4], &[16, 12, 12, 255]);
        // (3,3) untouched white
        let last = (3 * 4 + 3) * 4;
        assert_eq!(&buf[last..last + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn allowlist_restricts_access_and_denylist_always_wins() {
        let allow = parse_patterns("Notepad, Code");
        let deny = parse_patterns("secret");
        assert!(!is_title_blocked("notes.txt - Notepad", &deny, &allow));
        assert!(is_title_blocked("YouTube - Brave", &deny, &allow));
        // Denylist must still block even if window matches allowlist.
        assert!(is_title_blocked("Bitwarden - Code", &deny, &allow));
        assert!(is_title_blocked("secret.txt - Notepad", &deny, &allow));
        // Empty allowlist keeps normal denylist-only behavior.
        assert!(!is_title_blocked("YouTube - Brave", &deny, &[]));
    }

    #[test]
    fn thai_finance_2fa_and_key_files_are_excluded_without_dev_false_positives() {
        for blocked in [
            "KBank Online - Brave",
            "TrueMoney Wallet",
            "Google Authenticator",
            "keys.json - Visual Studio Code",
            "id_ed25519 - Notepad",
        ] {
            assert!(is_title_excluded(blocked, &[]), "expected masked: {blocked}");
        }
        for allowed in [
            "main.rs - Visual Studio Code",
            "YouTube - Brave",
            "Windows PowerShell",
        ] {
            assert!(!is_title_excluded(allowed, &[]), "unexpected false positive: {allowed}");
        }
    }

    #[test]
    fn redact_bgra_buffer_1080p_benchmark() {
        let mut buf = vec![255u8; 1920 * 1080 * 4];
        let rects = [RedactRect { x: 100, y: 100, w: 1200, h: 800 }];
        let t0 = std::time::Instant::now();
        for _ in 0..10 {
            redact_bgra_buffer(&mut buf, 1920, 1080, &rects);
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!("[bench] redact_bgra_buffer 10x(1200x800): {elapsed_ms:.2}ms");
        let idx = (100 * 1920 + 100) * 4;
        assert_eq!(&buf[idx..idx + 4], &[16, 12, 12, 255]);
    }
}
