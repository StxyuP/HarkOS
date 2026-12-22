//! Pure mode parsing, activity tracking, settle-then-send gating, frame slot, and downscaling.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Default JPEG max width for passive live screen-context frames.
pub const DEFAULT_STREAM_MAX_WIDTH: u32 = 1024;
/// Default JPEG quality for passive live screen-context frames.
pub const DEFAULT_STREAM_JPEG_QUALITY: u32 = 75;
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
    pub(super) cfg: ScreenStreamConfig,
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

