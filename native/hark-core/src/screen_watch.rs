//! Lightweight real-time screen-change watcher using Windows DXGI Desktop Duplication
//! (`GetFrameDirtyRects`) — zero full-frame CPU polling and zero Vision API calls when idle.
//!
//! Only runs while a Live voice session is active; stops cleanly when the session ends or
//! when DXGI duplication is unavailable (lock screen, RDP, UAC, or headless hosts).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Minimum fraction of the primary screen that must change to emit a context note.
pub const MIN_CHANGE_PCT: f64 = 1.5;
/// Minimum cooldown between emitted screen-change context notes.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(2000);
/// Minimum width or height (px) for a single dirty rect to count as meaningful UI movement.
pub const MIN_RECT_SIDE_PX: i32 = 32;
/// Default JPEG max width for passive live screen-context frames.
pub const DEFAULT_STREAM_MAX_WIDTH: u32 = 768;
/// Default JPEG quality for passive live screen-context frames.
pub const DEFAULT_STREAM_JPEG_QUALITY: u32 = 68;
/// Default minimum cooldown between passive live screen frames (1 FPS ceiling).
pub const DEFAULT_STREAM_COOLDOWN: Duration = Duration::from_millis(1000);

/// Controls when dirty-rect screen changes also push JPEG context frames to Gemini Live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreenStreamMode {
    Off,
    #[default]
    Smart,
    Live1fps,
}

impl ScreenStreamMode {
    /// Parses `"off" | "smart" | "live_1fps"` (case-insensitive) or returns a field-named error.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" => Ok(Self::Off),
            "smart" => Ok(Self::Smart),
            "live_1fps" => Ok(Self::Live1fps),
            other => Err(format!(
                "invalid screen_stream_mode '{other}': expected one of \"off\", \"smart\", \"live_1fps\""
            )),
        }
    }

    /// Returns the canonical lowercase string stored in `settings.json` and status payloads.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Smart => "smart",
            Self::Live1fps => "live_1fps",
        }
    }
}

/// Tuning knobs for passive dirty-rect-gated live screen frame streaming.
#[derive(Debug, Clone)]
pub struct ScreenStreamConfig {
    pub mode: ScreenStreamMode,
    pub max_width: u32,
    pub cooldown: Duration,
    pub settle: Duration,
    pub max_wait: Duration,
    pub active_user_window: Duration,
    pub active_tool_window: Duration,
}

impl Default for ScreenStreamConfig {
    fn default() -> Self {
        Self {
            mode: ScreenStreamMode::Smart,
            max_width: DEFAULT_STREAM_MAX_WIDTH,
            cooldown: DEFAULT_STREAM_COOLDOWN,
            settle: Duration::from_millis(350),
            max_wait: Duration::from_millis(1500),
            active_user_window: Duration::from_secs(15),
            active_tool_window: Duration::from_secs(5),
        }
    }
}

impl ScreenStreamConfig {
    /// Builds a config from persisted settings values, clamping numeric ranges safely.
    pub fn from_settings(mode: ScreenStreamMode, max_width: u32, cooldown_ms: u64) -> Self {
        Self {
            mode,
            max_width: max_width.clamp(320, 1920),
            cooldown: Duration::from_millis(cooldown_ms.clamp(500, 10_000)),
            ..Self::default()
        }
    }
}

/// Lock-free telemetry counters describing passive live screen frame activity.
#[derive(Debug, Default)]
pub struct ScreenStreamTelemetry {
    pub frames_sent: AtomicU64,
    pub frames_skipped_hash: AtomicU64,
    pub frames_skipped_idle: AtomicU64,
    pub frames_skipped_privacy: AtomicU64,
    pub last_encode_ms: AtomicU64,
}

/// Point-in-time snapshot of `ScreenStreamTelemetry` for logs and status JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenStreamTelemetrySnapshot {
    pub frames_sent: u64,
    pub frames_skipped_hash: u64,
    pub frames_skipped_idle: u64,
    pub frames_skipped_privacy: u64,
    pub last_encode_ms: u64,
}

impl ScreenStreamTelemetry {
    /// Returns a relaxed point-in-time copy of all counters.
    pub fn snapshot(&self) -> ScreenStreamTelemetrySnapshot {
        ScreenStreamTelemetrySnapshot {
            frames_sent: self.frames_sent.load(Ordering::Relaxed),
            frames_skipped_hash: self.frames_skipped_hash.load(Ordering::Relaxed),
            frames_skipped_idle: self.frames_skipped_idle.load(Ordering::Relaxed),
            frames_skipped_privacy: self.frames_skipped_privacy.load(Ordering::Relaxed),
            last_encode_ms: self.last_encode_ms.load(Ordering::Relaxed),
        }
    }
}

/// Lock-free timestamps marking recent user speech and UI tool activity for `Smart` gating.
#[derive(Debug)]
pub struct ScreenActivityTracker {
    epoch: Instant,
    last_user_ms: AtomicU64,
    last_tool_ms: AtomicU64,
}

impl Default for ScreenActivityTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenActivityTracker {
    /// Creates an empty tracker anchored at the current monotonic instant.
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            last_user_ms: AtomicU64::new(0),
            last_tool_ms: AtomicU64::new(0),
        }
    }

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis().saturating_add(1) as u64
    }

    /// Marks that the user spoke or produced live input transcript activity right now.
    pub fn note_user_activity(&self) {
        self.last_user_ms.store(self.now_ms(), Ordering::Release);
    }

    /// Marks that an interactive UI/browser tool completed right now.
    pub fn note_tool_activity(&self) {
        self.last_tool_ms.store(self.now_ms(), Ordering::Release);
    }

    /// Returns true if user activity occurred within `window`.
    pub fn is_user_active(&self, window: Duration) -> bool {
        let last = self.last_user_ms.load(Ordering::Acquire);
        last > 0 && self.now_ms().saturating_sub(last) <= window.as_millis() as u64
    }

    /// Returns true if UI tool activity occurred within `window`.
    pub fn is_tool_active(&self, window: Duration) -> bool {
        let last = self.last_tool_ms.load(Ordering::Acquire);
        last > 0 && self.now_ms().saturating_sub(last) <= window.as_millis() as u64
    }
}

/// Encoded passive screen frame waiting in the single-slot buffer for the WS transport.
#[derive(Debug, Clone)]
pub struct PendingScreenFrame {
    pub jpeg: Vec<u8>,
    pub context_line: String,
    pub frame_hash: u64,
}

/// Single-slot overwrite buffer so stale video frames never back up or stall live audio.
#[derive(Debug, Default)]
pub struct LatestFrameSlot {
    inner: Mutex<Option<PendingScreenFrame>>,
}

impl LatestFrameSlot {
    /// Creates an empty single-slot buffer.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    /// Stores `frame`, replacing any older unread frame.
    pub fn publish(&self, frame: PendingScreenFrame) {
        if let Ok(mut g) = self.inner.lock() {
            *g = Some(frame);
        }
    }

    /// Takes the most recent pending frame if present.
    pub fn take(&self) -> Option<PendingScreenFrame> {
        self.inner.lock().ok().and_then(|mut g| g.take())
    }
}

/// Trailing-edge settle-then-send, cooldown, and activity gate for passive screen frames.
#[derive(Debug)]
pub struct ScreenStreamGate {
    cfg: ScreenStreamConfig,
    dirty_since: Option<Instant>,
    last_dirty_at: Option<Instant>,
    last_emit_at: Option<Instant>,
    last_user_at: Option<Instant>,
    last_tool_at: Option<Instant>,
    last_emitted_window: String,
    pub telemetry: Arc<ScreenStreamTelemetry>,
}

impl ScreenStreamGate {
    /// Creates a new gate using `cfg` and fresh telemetry counters.
    pub fn new(cfg: ScreenStreamConfig) -> Self {
        Self {
            cfg,
            dirty_since: None,
            last_dirty_at: None,
            last_emit_at: None,
            last_user_at: None,
            last_tool_at: None,
            last_emitted_window: String::new(),
            telemetry: Arc::new(ScreenStreamTelemetry::default()),
        }
    }

    /// Records a meaningful dirty-rect burst at `now` for `window`.
    pub fn record_dirty(&mut self, now: Instant, _window: &str) {
        if self.dirty_since.is_none() {
            self.dirty_since = Some(now);
        }
        self.last_dirty_at = Some(now);
    }

    /// Records recent user speech activity at `now`.
    pub fn note_user_activity(&mut self, now: Instant) {
        self.last_user_at = Some(now);
    }

    /// Records recent interactive tool completion at `now`.
    pub fn note_tool_activity(&mut self, now: Instant) {
        self.last_tool_at = Some(now);
    }

    /// Returns true when a pending dirty burst has settled, cleared cooldown, and passed mode gating.
    pub fn should_capture(&mut self, now: Instant, active_window: &str) -> bool {
        if self.cfg.mode == ScreenStreamMode::Off {
            return false;
        }
        let (Some(first_dirty), Some(last_dirty)) = (self.dirty_since, self.last_dirty_at) else {
            return false;
        };
        let settled = now.saturating_duration_since(last_dirty) >= self.cfg.settle;
        let max_waited = now.saturating_duration_since(first_dirty) >= self.cfg.max_wait;
        if !settled && !max_waited {
            return false;
        }
        if let Some(last_emit) = self.last_emit_at {
            if now.saturating_duration_since(last_emit) < self.cfg.cooldown {
                return false;
            }
        }
        if self.cfg.mode == ScreenStreamMode::Smart {
            let win_trimmed = active_window.trim();
            let window_switched = !win_trimmed.is_empty() && win_trimmed != self.last_emitted_window;
            let user_active = self
                .last_user_at
                .is_some_and(|t| now.saturating_duration_since(t) <= self.cfg.active_user_window);
            let tool_active = self
                .last_tool_at
                .is_some_and(|t| now.saturating_duration_since(t) <= self.cfg.active_tool_window);
            if !(window_switched || user_active || tool_active) {
                self.dirty_since = None;
                self.last_dirty_at = None;
                self.telemetry
                    .frames_skipped_idle
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            }
        }
        true
    }

    /// Clears pending dirty state and remembers the emitted timestamp.
    pub fn mark_frame_emitted(&mut self, now: Instant) {
        self.dirty_since = None;
        self.last_dirty_at = None;
        self.last_emit_at = Some(now);
    }

    /// Updates the last active window label captured for window-switch bypass checks.
    pub fn mark_window_emitted(&mut self, window: &str) {
        self.last_emitted_window = window.trim().to_string();
    }

    /// Clears pending dirty state without advancing the cooldown timer.
    pub fn clear_pending(&mut self) {
        self.dirty_since = None;
        self.last_dirty_at = None;
    }

    /// Returns a snapshot of the gate's telemetry counters.
    pub fn telemetry_snapshot(&self) -> ScreenStreamTelemetrySnapshot {
        self.telemetry.snapshot()
    }
}

/// Computes a 64-bit FNV-1a digest for fast duplicate-frame detection.
pub fn frame_hash_fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Box-downscales a tightly packed 32-bpp BGRA buffer to fit `max_width` with opaque alpha.
pub fn downscale_bgra(src: &[u8], src_w: usize, src_h: usize, max_width: usize) -> (usize, usize, Vec<u8>) {
    if src_w == 0 || src_h == 0 || src.len() < src_w.saturating_mul(src_h).saturating_mul(4) {
        return (0, 0, Vec::new());
    }
    let (dst_w, dst_h) = if max_width > 0 && src_w > max_width {
        let h = ((src_h as f64) * (max_width as f64 / src_w as f64))
            .floor()
            .max(1.0) as usize;
        (max_width, h)
    } else {
        (src_w, src_h)
    };
    let mut out = vec![0u8; dst_w.saturating_mul(dst_h).saturating_mul(4)];
    for dy in 0..dst_h {
        let sy0 = (dy * src_h) / dst_h;
        let sy1 = (((dy + 1) * src_h) / dst_h).max(sy0 + 1).min(src_h);
        for dx in 0..dst_w {
            let sx0 = (dx * src_w) / dst_w;
            let sx1 = (((dx + 1) * src_w) / dst_w).max(sx0 + 1).min(src_w);
            let mut sb: u32 = 0;
            let mut sg: u32 = 0;
            let mut sr: u32 = 0;
            let mut count: u32 = 0;
            for sy in sy0..sy1 {
                let row = sy * src_w * 4;
                for sx in sx0..sx1 {
                    let i = row + sx * 4;
                    sb += src[i] as u32;
                    sg += src[i + 1] as u32;
                    sr += src[i + 2] as u32;
                    count += 1;
                }
            }
            let di = (dy * dst_w + dx) * 4;
            if count > 0 {
                out[di] = (sb / count) as u8;
                out[di + 1] = (sg / count) as u8;
                out[di + 2] = (sr / count) as u8;
            }
            out[di + 3] = 255;
        }
    }
    (dst_w, dst_h, out)
}

/// Summary of the most recent meaningful screen change.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenChange {
    pub pct: f64,
    pub union_rect: [i32; 4],
    pub region: &'static str,
    pub window: String,
    pub rects_count: usize,
}

impl ScreenChange {
    /// Compact silent context note sent to Gemini Live when screen pixels change meaningfully.
    pub fn to_context_line(&self) -> String {
        let [l, t, r, b] = self.union_rect;
        if self.window.is_empty() {
            format!(
                "[Screen changed: {:.0}% {} [{l},{t},{r},{b}]]",
                self.pct.round(),
                self.region
            )
        } else {
            format!(
                "[Screen changed: {:.0}% {} [{l},{t},{r},{b}] in '{}']",
                self.pct.round(),
                self.region,
                self.window
            )
        }
    }
}

fn latest_slot() -> &'static Mutex<Option<(Instant, ScreenChange)>> {
    static SLOT: OnceLock<Mutex<Option<(Instant, ScreenChange)>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Returns the most recent meaningful screen change observed during this session.
pub fn latest_change() -> Option<ScreenChange> {
    latest_slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(_, c)| c.clone()))
}

fn store_change(change: ScreenChange) {
    if let Ok(mut g) = latest_slot().lock() {
        *g = Some((Instant::now(), change));
    }
}

/// Classifies a union rectangle inside `(screen_w, screen_h)` into a coarse screen region label.
pub fn classify_region(rect: [i32; 4], screen_w: i32, screen_h: i32) -> &'static str {
    let sw = screen_w.max(1) as f64;
    let sh = screen_h.max(1) as f64;
    let [l, t, r, b] = rect;
    let rw = (r - l).max(0) as f64;
    let rh = (b - t).max(0) as f64;
    if (rw * rh) / (sw * sh) >= 0.65 {
        return "full-screen";
    }
    let cx = ((l + r) as f64 * 0.5) / sw;
    let cy = ((t + b) as f64 * 0.5) / sh;
    match (cy < 0.36, cy > 0.64, cx < 0.36, cx > 0.64) {
        (true, _, true, _) => "top-left",
        (true, _, _, true) => "top-right",
        (true, _, _, _) => "top",
        (_, true, true, _) => "bottom-left",
        (_, true, _, true) => "bottom-right",
        (_, true, _, _) => "bottom",
        (_, _, true, _) => "left",
        (_, _, _, true) => "right",
        _ => "center",
    }
}

/// Filters tiny caret/clock jitter and summarizes GPU dirty rects into one `ScreenChange`.
pub fn summarize_dirty_rects(
    rects: &[[i32; 4]],
    screen_w: i32,
    screen_h: i32,
    window: &str,
) -> Option<ScreenChange> {
    if rects.is_empty() || screen_w <= 0 || screen_h <= 0 {
        return None;
    }
    let screen_area = (screen_w as i64) * (screen_h as i64);
    let mut area_sum: i64 = 0;
    let mut kept = 0usize;
    let mut u_l = i32::MAX;
    let mut u_t = i32::MAX;
    let mut u_r = i32::MIN;
    let mut u_b = i32::MIN;

    for &[rl, rt, rr, rb] in rects {
        let l = rl.clamp(0, screen_w);
        let t = rt.clamp(0, screen_h);
        let r = rr.clamp(0, screen_w);
        let b = rb.clamp(0, screen_h);
        let w = r - l;
        let h = b - t;
        if w < MIN_RECT_SIDE_PX || h < MIN_RECT_SIDE_PX {
            continue;
        }
        area_sum = area_sum.saturating_add((w as i64) * (h as i64));
        kept += 1;
        u_l = u_l.min(l);
        u_t = u_t.min(t);
        u_r = u_r.max(r);
        u_b = u_b.max(b);
    }
    if kept == 0 {
        return None;
    }
    let pct = ((area_sum as f64) * 100.0 / (screen_area as f64)).min(100.0);
    if pct < MIN_CHANGE_PCT {
        return None;
    }
    let union_rect = [u_l, u_t, u_r, u_b];
    Some(ScreenChange {
        pct,
        union_rect,
        region: classify_region(union_rect, screen_w, screen_h),
        window: crate::cap_chars(window.trim(), 80),
        rects_count: kept,
    })
}

/// Optional streaming handles attached to the DXGI watcher loop for passive live frames.
pub struct WatchStreamContext {
    pub cfg: ScreenStreamConfig,
    pub initial_window: String,
    pub slot: Arc<LatestFrameSlot>,
    pub activity: Arc<ScreenActivityTracker>,
    pub telemetry: Arc<ScreenStreamTelemetry>,
}

/// Maps a cached DXGI staging texture, downscales, applies fail-closed privacy redaction, and encodes JPEG.
#[cfg(windows)]
unsafe fn encode_staged_frame(
    ctx: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    staging: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    src_w: usize,
    src_h: usize,
    max_width: usize,
    last_hash: &mut Option<u64>,
    telemetry: &ScreenStreamTelemetry,
) -> Option<(Vec<u8>, u64)> {
    use windows::Win32::Graphics::Direct3D11::{D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ};

    let privacy_on = crate::privacy_mask::is_enabled();
    let windows_list = if privacy_on {
        match crate::win32_native::list_windows(false) {
            Ok(w) => w,
            // Fail closed: never send pixels if we cannot verify which private windows are visible.
            Err(_) => {
                telemetry
                    .frames_skipped_privacy
                    .fetch_add(1, Ordering::Relaxed);
                return None;
            }
        }
    } else {
        Vec::new()
    };

    let t0 = Instant::now();
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    if ctx
        .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        .is_err()
        || mapped.pData.is_null()
    {
        return None;
    }
    let pitch = mapped.RowPitch as usize;
    let row_bytes = src_w.saturating_mul(4);
    if pitch < row_bytes {
        ctx.Unmap(staging, 0);
        return None;
    }
    let src_ptr = mapped.pData as *const u8;
    let mut full_bgra = vec![0u8; row_bytes.saturating_mul(src_h)];
    for row in 0..src_h {
        let src_slice = std::slice::from_raw_parts(src_ptr.add(row * pitch), row_bytes);
        let dst_off = row * row_bytes;
        full_bgra[dst_off..dst_off + row_bytes].copy_from_slice(src_slice);
    }
    ctx.Unmap(staging, 0);

    let (dst_w, dst_h, mut scaled) = downscale_bgra(&full_bgra, src_w, src_h, max_width);
    if dst_w == 0 || dst_h == 0 {
        return None;
    }
    if privacy_on {
        let mut extra = Vec::new();
        if let Ok(env_raw) = std::env::var("HARK_EXCLUDE_APPS") {
            extra.extend(crate::privacy_mask::parse_patterns(&env_raw));
        }
        if let Ok(file_raw) = std::fs::read_to_string(crate::data_dir().join("privacy_exclude.txt")) {
            extra.extend(crate::privacy_mask::parse_patterns(&file_raw));
        }
        let allow = crate::privacy_mask::load_allow_patterns();
        let rects = crate::privacy_mask::compute_redaction_rects(
            &windows_list,
            &extra,
            &allow,
            0,
            0,
            src_w as i32,
            src_h as i32,
            dst_w as i32,
            dst_h as i32,
        );
        crate::privacy_mask::redact_bgra_buffer(&mut scaled, dst_w, dst_h, &rects);
    }

    let hash = frame_hash_fnv1a(&scaled);
    if *last_hash == Some(hash) {
        telemetry
            .frames_skipped_hash
            .fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let jpeg = crate::win32_native::encode_bgra_jpeg_bytes(
        &mut scaled,
        dst_w as i32,
        dst_h as i32,
        DEFAULT_STREAM_JPEG_QUALITY,
    )
    .ok()?;
    *last_hash = Some(hash);
    telemetry
        .last_encode_ms
        .store(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
    Some((jpeg, hash))
}

/// Runs the DXGI dirty-rect watcher loop, optionally pushing privacy-masked settled JPEG frames.
#[cfg(windows)]
pub fn run_watch_loop(
    stop: Arc<std::sync::atomic::AtomicBool>,
    debounce: Duration,
    mut stream: Option<WatchStreamContext>,
    mut on_change: impl FnMut(ScreenChange),
) {
    use windows::core::Interface;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIOutput1, DXGI_OUTDUPL_FRAME_INFO};

    unsafe {
        let mut device = None;
        let mut ctx = None;
        let ok = D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            windows::Win32::Foundation::HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        );
        if ok.is_err() {
            return;
        }
        let Some(dev) = device else { return };
        let Some(d3d_ctx) = ctx else { return };
        let Ok(dxgi_dev) = dev.cast::<IDXGIDevice>() else { return };
        let Ok(adapter) = dxgi_dev.GetAdapter() else { return };
        let Ok(output) = adapter.EnumOutputs(0) else { return };
        #[link(name = "user32")]
        extern "system" {
            fn GetSystemMetrics(n_index: i32) -> i32;
        }
        crate::win32_native::ensure_per_monitor_dpi();
        let sw = GetSystemMetrics(0).max(1);
        let sh = GetSystemMetrics(1).max(1);
        let Ok(output1) = output.cast::<IDXGIOutput1>() else { return };
        let Ok(dupl) = output1.DuplicateOutput(&dev) else { return };

        let mut last_emit = Instant::now() - debounce;
        let mut dirty_buf: Vec<RECT> = vec![RECT::default(); 64];
        let mut staging: Option<(ID3D11Texture2D, usize, usize)> = None;
        let mut staging_ready = false;
        let mut last_hash: Option<u64> = None;
        let mut pending_change: Option<ScreenChange> = None;
        let mut gate = stream.as_ref().map(|s| {
            let mut g = ScreenStreamGate::new(s.cfg.clone());
            g.telemetry = Arc::clone(&s.telemetry);
            if !s.initial_window.trim().is_empty() {
                g.mark_window_emitted(&s.initial_window);
            }
            g
        });

        while !stop.load(Ordering::Relaxed) {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            let hr = dupl.AcquireNextFrame(250, &mut info, &mut res);
            let mut acquired = false;
            if hr.is_err() {
                let code = hr.unwrap_err().code().0 as u32;
                if code != 0x887A_0027 {
                    break;
                }
            } else {
                acquired = true;
            }

            if acquired && info.TotalMetadataBufferSize > 0 {
                let mut needed_bytes: u32 = 0;
                let byte_cap = (dirty_buf.len() * std::mem::size_of::<RECT>()) as u32;
                if dupl
                    .GetFrameDirtyRects(byte_cap, dirty_buf.as_mut_ptr(), &mut needed_bytes)
                    .is_ok()
                {
                    let n = (needed_bytes as usize / std::mem::size_of::<RECT>()).min(dirty_buf.len());
                    if n > 0 {
                        let win_title = crate::win32_native::active_window()
                            .map(|w| w.title)
                            .unwrap_or_default();
                        if !win_title.to_lowercase().contains("harkos")
                            && !crate::privacy_mask::is_window_title_excluded(&win_title)
                        {
                            let raw_rects: Vec<[i32; 4]> = dirty_buf[..n]
                                .iter()
                                .map(|r| [r.left, r.top, r.right, r.bottom])
                                .collect();
                            if let Some(change) = summarize_dirty_rects(&raw_rects, sw, sh, &win_title) {
                                let now = Instant::now();
                                if let Some(ref mut g) = gate {
                                    if g.cfg.mode != ScreenStreamMode::Off {
                                        g.record_dirty(now, &change.window);
                                        pending_change = Some(change.clone());
                                        // Copy GPU texture now while acquired so trailing-edge settle encodes the final frame.
                                        if let Some(ref frame_res) = res {
                                            if let Ok(tex) = frame_res.cast::<ID3D11Texture2D>() {
                                                let mut desc = D3D11_TEXTURE2D_DESC::default();
                                                tex.GetDesc(&mut desc);
                                                if desc.Format.0 == 87 {
                                                    let fw = desc.Width as usize;
                                                    let fh = desc.Height as usize;
                                                    let need_new = staging
                                                        .as_ref()
                                                        .is_none_or(|(_, pw, ph)| *pw != fw || *ph != fh);
                                                    if need_new {
                                                        let mut sdesc = desc;
                                                        sdesc.Usage = D3D11_USAGE_STAGING;
                                                        sdesc.BindFlags = 0;
                                                        sdesc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                                                        sdesc.MiscFlags = 0;
                                                        let mut st_tex: Option<ID3D11Texture2D> = None;
                                                        if dev
                                                            .CreateTexture2D(&sdesc, None, Some(&mut st_tex))
                                                            .is_ok()
                                                        {
                                                            if let Some(t) = st_tex {
                                                                staging = Some((t, fw, fh));
                                                            }
                                                        }
                                                    }
                                                    if let Some((ref st_tex, _, _)) = staging {
                                                        d3d_ctx.CopyResource(st_tex, &tex);
                                                        staging_ready = true;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if last_emit.elapsed() >= debounce {
                                    last_emit = now;
                                    store_change(change.clone());
                                    on_change(change);
                                }
                            }
                        }
                    }
                }
            }
            if acquired {
                let _ = dupl.ReleaseFrame();
            }

            if let (Some(ref mut s), Some(ref mut g)) = (&mut stream, &mut gate) {
                if staging_ready {
                    let now = Instant::now();
                    if s.activity.is_user_active(g.cfg.active_user_window) {
                        g.note_user_activity(now);
                    }
                    if s.activity.is_tool_active(g.cfg.active_tool_window) {
                        g.note_tool_activity(now);
                    }
                    let win_label = pending_change
                        .as_ref()
                        .map(|c| c.window.as_str())
                        .unwrap_or("");
                    if g.should_capture(now, win_label) {
                        staging_ready = false;
                        if let Some((ref st_tex, fw, fh)) = staging {
                            if let Some((jpeg, hash)) = encode_staged_frame(
                                &d3d_ctx,
                                st_tex,
                                fw,
                                fh,
                                s.cfg.max_width as usize,
                                &mut last_hash,
                                &s.telemetry,
                            ) {
                                let ctx_line = pending_change
                                    .as_ref()
                                    .map(|c| {
                                        let [l, t, r, b] = c.union_rect;
                                        format!(
                                            "[Passive screen frame: {:.0}% {} [{l},{t},{r},{b}] in '{}']",
                                            c.pct.round(),
                                            c.region,
                                            c.window
                                        )
                                    })
                                    .unwrap_or_default();
                                s.slot.publish(PendingScreenFrame {
                                    jpeg,
                                    context_line: ctx_line,
                                    frame_hash: hash,
                                });
                                g.mark_frame_emitted(now);
                                g.mark_window_emitted(win_label);
                            } else {
                                g.clear_pending();
                            }
                        }
                    }
                }
            }

            if acquired {
                std::thread::sleep(Duration::from_millis(120));
            }
        }
    }
}

#[cfg(not(windows))]
pub fn run_watch_loop(
    _stop: Arc<std::sync::atomic::AtomicBool>,
    _debounce: Duration,
    _stream: Option<WatchStreamContext>,
    _on_change: impl FnMut(ScreenChange),
) {
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_filters_tiny_cursor_and_clock_jitter() {
        // 16x16 caret blink + 24x24 tray icon hover on 1920x1080
        let jitter = [[100, 100, 116, 116], [1800, 1040, 1824, 1064]];
        assert!(summarize_dirty_rects(&jitter, 1920, 1080, "Notepad").is_none());
        // Single small 80x40 tooltip (< 1.5% of 1920x1080)
        let tiny = [[500, 500, 580, 540]];
        assert!(summarize_dirty_rects(&tiny, 1920, 1080, "Notepad").is_none());
    }

    #[test]
    fn summarize_reports_region_union_and_context_line() {
        let rects = [[1200, 680, 1880, 1020], [1300, 720, 1600, 900]];
        let ch = summarize_dirty_rects(&rects, 1920, 1080, "YouTube - Brave").expect("change");
        assert_eq!(ch.region, "bottom-right");
        assert_eq!(ch.union_rect, [1200, 680, 1880, 1020]);
        assert!(ch.pct > 10.0);
        let line = ch.to_context_line();
        assert!(line.contains("bottom-right") && line.contains("YouTube - Brave"), "{line}");
    }

    #[test]
    fn classify_full_screen_and_empty_rects() {
        assert_eq!(classify_region([0, 0, 1900, 1000], 1920, 1080), "full-screen");
        assert_eq!(classify_region([10, 10, 400, 250], 1920, 1080), "top-left");
        assert!(summarize_dirty_rects(&[], 1920, 1080, "App").is_none());
    }

    #[test]
    fn screen_stream_mode_parse_validates_strictly() {
        assert_eq!(ScreenStreamMode::parse("off").unwrap(), ScreenStreamMode::Off);
        assert_eq!(ScreenStreamMode::parse("smart").unwrap(), ScreenStreamMode::Smart);
        assert_eq!(ScreenStreamMode::parse("LIVE_1FPS").unwrap(), ScreenStreamMode::Live1fps);
        let err = ScreenStreamMode::parse("turbo").unwrap_err();
        assert!(err.contains("screen_stream_mode"), "{err}");
        assert!(err.contains("off"), "{err}");
    }

    #[test]
    fn smart_gate_skips_idle_and_settles_active_changes() {
        let cfg = ScreenStreamConfig {
            mode: ScreenStreamMode::Smart,
            max_width: 768,
            cooldown: Duration::from_millis(1000),
            settle: Duration::from_millis(350),
            max_wait: Duration::from_millis(1500),
            active_user_window: Duration::from_secs(15),
            active_tool_window: Duration::from_secs(5),
        };
        let mut gate = ScreenStreamGate::new(cfg);
        gate.mark_window_emitted("Brave");
        let t0 = Instant::now();

        // Idle user, same window -> no pixel capture requested.
        gate.record_dirty(t0, "Brave");
        assert!(!gate.should_capture(t0 + Duration::from_millis(400), "Brave"));
        assert_eq!(gate.telemetry_snapshot().frames_skipped_idle, 1);

        // User spoke recently -> dirty waits for settle window before capturing.
        gate.note_user_activity(t0 + Duration::from_millis(500));
        gate.record_dirty(t0 + Duration::from_millis(600), "Brave");
        assert!(!gate.should_capture(t0 + Duration::from_millis(800), "Brave"));
        assert!(gate.should_capture(t0 + Duration::from_millis(1000), "Brave"));

        // After emitting, cooldown suppresses rapid back-to-back captures.
        gate.mark_frame_emitted(t0 + Duration::from_millis(1000));
        gate.record_dirty(t0 + Duration::from_millis(1100), "Brave");
        assert!(!gate.should_capture(t0 + Duration::from_millis(1600), "Brave"));
        assert!(gate.should_capture(t0 + Duration::from_millis(2050), "Brave"));
    }

    #[test]
    fn smart_gate_captures_window_switch_even_when_idle_and_flushes_on_max_wait() {
        let cfg = ScreenStreamConfig {
            mode: ScreenStreamMode::Smart,
            ..ScreenStreamConfig::default()
        };
        let mut gate = ScreenStreamGate::new(cfg);
        let t0 = Instant::now();

        // Window switch bypasses idle suppression once settled.
        gate.mark_window_emitted("Brave");
        gate.record_dirty(t0, "VS Code");
        assert!(gate.should_capture(t0 + Duration::from_millis(400), "VS Code"));
        gate.mark_frame_emitted(t0 + Duration::from_millis(400));
        gate.mark_window_emitted("VS Code");

        // Continuous animation keeps resetting dirty_at; max_wait forces a snapshot.
        gate.note_tool_activity(t0 + Duration::from_millis(1500));
        gate.record_dirty(t0 + Duration::from_millis(1500), "VS Code");
        gate.record_dirty(t0 + Duration::from_millis(2000), "VS Code");
        gate.record_dirty(t0 + Duration::from_millis(2500), "VS Code");
        assert!(!gate.should_capture(t0 + Duration::from_millis(2700), "VS Code"));
        assert!(gate.should_capture(t0 + Duration::from_millis(3050), "VS Code"));
    }

    #[test]
    fn live_1fps_ignores_idle_and_off_never_captures() {
        let t0 = Instant::now();
        let mut off_gate = ScreenStreamGate::new(ScreenStreamConfig {
            mode: ScreenStreamMode::Off,
            ..ScreenStreamConfig::default()
        });
        off_gate.note_user_activity(t0);
        off_gate.record_dirty(t0, "New App");
        assert!(!off_gate.should_capture(t0 + Duration::from_secs(5), "New App"));

        let mut always_gate = ScreenStreamGate::new(ScreenStreamConfig {
            mode: ScreenStreamMode::Live1fps,
            ..ScreenStreamConfig::default()
        });
        always_gate.record_dirty(t0, "Brave");
        assert!(always_gate.should_capture(t0 + Duration::from_millis(400), "Brave"));
    }

    #[test]
    fn latest_frame_slot_overwrites_stale_frame_and_downscale_preserves_opaque_alpha() {
        let slot = LatestFrameSlot::new();
        assert!(slot.take().is_none());
        slot.publish(PendingScreenFrame {
            jpeg: vec![1, 2, 3],
            context_line: "old".to_string(),
            frame_hash: 10,
        });
        slot.publish(PendingScreenFrame {
            jpeg: vec![4, 5, 6],
            context_line: "new".to_string(),
            frame_hash: 20,
        });
        let got = slot.take().expect("latest frame");
        assert_eq!(got.jpeg, vec![4, 5, 6]);
        assert_eq!(got.context_line, "new");
        assert!(slot.take().is_none());

        // 4x2 BGRA -> max_width 2 => 2x1 opaque BGRA.
        let src = vec![
            10, 20, 30, 0,  40, 50, 60, 0,  70, 80, 90, 0,  100, 110, 120, 0,
            11, 21, 31, 0,  41, 51, 61, 0,  71, 81, 91, 0,  101, 111, 121, 0,
        ];
        let (dw, dh, out) = downscale_bgra(&src, 4, 2, 2);
        assert_eq!((dw, dh), (2, 1));
        assert_eq!(out.len(), 2 * 1 * 4);
        assert_eq!(out[3], 255);
        assert_eq!(out[7], 255);
        assert_ne!(frame_hash_fnv1a(&out), frame_hash_fnv1a(&src));
    }
}
