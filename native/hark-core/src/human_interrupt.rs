//! Physical Human-Takeover Interrupt (zero-popup hands-free emergency brake).
//!
//! While an agent UI action or stateful tool batch is active (`arm_scope()`), a lightweight
//! 15ms Win32 watcher monitors two physical veto signals:
//! 1. **Double-`Esc` (< 800 ms):** Pressing Escape twice quickly aborts immediately.
//! 2. **Mouse Takeover (> 48 px):** Moving the physical mouse outside agent-driven `SetCursorPos`
//!    calls aborts immediately so the user never fights the AI for cursor control.

#[cfg(all(windows, not(test)))]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicI32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

const REASON_NONE: u8 = 0;
const REASON_DOUBLE_ESC: u8 = 1;
const REASON_MOUSE_TAKEOVER: u8 = 2;

/// Maximum interval between two `Esc` key presses to trigger an emergency stop.
pub const DOUBLE_ESC_WINDOW_MS: u64 = 800;
/// Minimum Euclidean cursor movement (in pixels) to count as intentional human mouse takeover.
pub const MOUSE_TAKEOVER_THRESHOLD_PX: i32 = 48;
/// Grace period (ms) after `record_agent_cursor()` so OS `SetCursorPos` settle latency never false-triggers.
pub const AGENT_MOVE_GRACE_MS: u64 = 100;

static ABORT_REASON: AtomicU8 = AtomicU8::new(REASON_NONE);
static ACTIVE_SCOPES: AtomicUsize = AtomicUsize::new(0);
#[cfg(all(windows, not(test)))]
static WATCHER_RUNNING: AtomicBool = AtomicBool::new(false);
static AGENT_CURSOR_X: AtomicI32 = AtomicI32::new(0);
static AGENT_CURSOR_Y: AtomicI32 = AtomicI32::new(0);
static LAST_AGENT_MOVE_MS: AtomicU64 = AtomicU64::new(0);
static EPOCH: OnceLock<Instant> = OnceLock::new();

fn monotonic_ms() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Returns `Some("double_esc")` or `Some("mouse_takeover")` if the user physically interrupted execution.
pub fn is_interrupted() -> Option<&'static str> {
    match ABORT_REASON.load(Ordering::Acquire) {
        REASON_DOUBLE_ESC => Some("double_esc"),
        REASON_MOUSE_TAKEOVER => Some("mouse_takeover"),
        _ => None,
    }
}

/// Returns `Err(...)` with an actionable message if a physical human-takeover interrupt was triggered.
pub fn check_or_err() -> Result<(), String> {
    if let Some(reason) = is_interrupted() {
        let label = match reason {
            "double_esc" => "Double-Esc emergency stop",
            "mouse_takeover" => "physical mouse takeover",
            other => other,
        };
        return Err(format!(
            "Aborted by user ({label}). Stop immediately and wait for the user's next instruction."
        ));
    }
    Ok(())
}

/// Clears any pending interrupt flag (called at the start of a new user turn or top-level scope).
pub fn clear() {
    ABORT_REASON.store(REASON_NONE, Ordering::Release);
}

/// Triggers an interrupt manually (used by the Win32 watcher and unit tests).
pub fn trip(reason: &str) {
    let code = match reason {
        "double_esc" => REASON_DOUBLE_ESC,
        "mouse_takeover" => REASON_MOUSE_TAKEOVER,
        _ => REASON_DOUBLE_ESC,
    };
    let _ = ABORT_REASON.compare_exchange(REASON_NONE, code, Ordering::AcqRel, Ordering::Acquire);
}

/// Records an agent-driven cursor jump (`SetCursorPos`) so the mouse takeover detector ignores it.
pub fn record_agent_cursor(x: i32, y: i32) {
    AGENT_CURSOR_X.store(x, Ordering::Release);
    AGENT_CURSOR_Y.store(y, Ordering::Release);
    LAST_AGENT_MOVE_MS.store(monotonic_ms(), Ordering::Release);
}

/// Pure edge-detection state machine for Double-`Esc` within `DOUBLE_ESC_WINDOW_MS`.
#[derive(Debug, Default)]
pub(crate) struct EscDetector {
    was_down: bool,
    last_press_ms: Option<u64>,
}

impl EscDetector {
    /// Updates with current key state (`is_down`) and timestamp (`now_ms`). Returns `true` on Double-`Esc`.
    pub(crate) fn update(&mut self, is_down: bool, now_ms: u64) -> bool {
        let rising_edge = is_down && !self.was_down;
        self.was_down = is_down;
        if !rising_edge {
            return false;
        }
        if let Some(prev) = self.last_press_ms {
            if now_ms.saturating_sub(prev) <= DOUBLE_ESC_WINDOW_MS {
                self.last_press_ms = None;
                return true;
            }
        }
        self.last_press_ms = Some(now_ms);
        false
    }
}

/// Pure delta detector for physical human mouse movement outside agent-driven moves.
#[derive(Debug, Default)]
pub(crate) struct MouseTakeoverDetector {
    baseline: Option<(i32, i32)>,
}

impl MouseTakeoverDetector {
    /// Evaluates cursor `(x, y)` at `now_ms` given the last agent move `(agent_x, agent_y, last_agent_ms)`.
    /// Returns `true` when the human physically moved the mouse beyond `MOUSE_TAKEOVER_THRESHOLD_PX`.
    pub(crate) fn update(
        &mut self,
        x: i32,
        y: i32,
        now_ms: u64,
        agent_x: i32,
        agent_y: i32,
        last_agent_ms: u64,
    ) -> bool {
        // Inside the grace window right after an agent SetCursorPos, re-anchor baseline to live pos.
        if last_agent_ms > 0 && now_ms.saturating_sub(last_agent_ms) <= AGENT_MOVE_GRACE_MS {
            self.baseline = Some((x, y));
            return false;
        }
        let Some((bx, by)) = self.baseline else {
            self.baseline = Some((x, y));
            return false;
        };
        // If cursor sits near the last agent-commanded coordinate, re-anchor silently.
        if last_agent_ms > 0 {
            let adx = (x - agent_x) as i64;
            let ady = (y - agent_y) as i64;
            if adx * adx + ady * ady <= 16 * 16 {
                self.baseline = Some((x, y));
                return false;
            }
        }
        let dx = (x - bx) as i64;
        let dy = (y - by) as i64;
        let thresh = MOUSE_TAKEOVER_THRESHOLD_PX as i64;
        dx * dx + dy * dy > thresh * thresh
    }
}

/// RAII scope guard that runs the physical interrupt watcher while an agent action batch is active.
pub struct InterruptGuard {
    _private: (),
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        ACTIVE_SCOPES.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Arms the physical human-takeover watcher for the lifetime of the returned `InterruptGuard`.
pub fn arm_scope() -> InterruptGuard {
    let prev = ACTIVE_SCOPES.fetch_add(1, Ordering::AcqRel);
    if prev == 0 {
        clear();
        #[cfg(all(windows, not(test)))]
        {
            let disabled = std::env::var("HARK_DISABLE_HUMAN_INTERRUPT")
                .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
                .unwrap_or(false);
            if !disabled {
                win32_watcher::spawn();
            }
        }
    }
    InterruptGuard { _private: () }
}

#[cfg(all(windows, not(test)))]
mod win32_watcher {
    use super::*;
    use std::thread;
    use std::time::Duration;

    const VK_ESCAPE: i32 = 0x1B;

    #[repr(C)]
    #[derive(Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(v_key: i32) -> i16;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
    }

    struct WatcherRunningGuard;
    impl Drop for WatcherRunningGuard {
        fn drop(&mut self) {
            WATCHER_RUNNING.store(false, Ordering::Release);
        }
    }

    pub(super) fn spawn() {
        if WATCHER_RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let spawned = thread::Builder::new()
            .name("hark-human-interrupt".to_string())
            .spawn(|| {
                let _running = WatcherRunningGuard;
                let mut esc = EscDetector::default();
                let mut mouse = MouseTakeoverDetector::default();

                // Seed initial cursor position so the very first tick never false-triggers.
                let mut pt = Point::default();
                if unsafe { GetCursorPos(&mut pt) } != 0 {
                    let now = monotonic_ms();
                    let _ = mouse.update(pt.x, pt.y, now, 0, 0, 0);
                }

                while ACTIVE_SCOPES.load(Ordering::Acquire) > 0 {
                    if is_interrupted().is_some() {
                        break;
                    }
                    let now = monotonic_ms();
                    let esc_down = (unsafe { GetAsyncKeyState(VK_ESCAPE) } as u16 & 0x8000) != 0;
                    if esc.update(esc_down, now) {
                        trip("double_esc");
                        break;
                    }

                    let mut cur = Point::default();
                    if unsafe { GetCursorPos(&mut cur) } != 0 {
                        let ax = AGENT_CURSOR_X.load(Ordering::Acquire);
                        let ay = AGENT_CURSOR_Y.load(Ordering::Acquire);
                        let ams = LAST_AGENT_MOVE_MS.load(Ordering::Acquire);
                        if mouse.update(cur.x, cur.y, now, ax, ay, ams) {
                            trip("mouse_takeover");
                            break;
                        }
                    }

                    thread::sleep(Duration::from_millis(15));
                }
            });
        if spawned.is_err() {
            WATCHER_RUNNING.store(false, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_esc_triggers_within_window_and_ignores_hold() {
        let mut d = EscDetector::default();
        assert!(!d.update(true, 100));
        // Holding Esc down must not count as a second tap.
        assert!(!d.update(true, 200));
        assert!(!d.update(false, 250));
        // Second tap within 800ms trips.
        assert!(d.update(true, 600));
    }

    #[test]
    fn double_esc_ignores_slow_taps() {
        let mut d = EscDetector::default();
        assert!(!d.update(true, 100));
        assert!(!d.update(false, 150));
        // 1000ms later is outside the 800ms window.
        assert!(!d.update(true, 1100));
        assert!(!d.update(false, 1150));
        // Rapid follow-up within 800ms of the 1100ms tap trips.
        assert!(d.update(true, 1600));
    }

    #[test]
    fn mouse_takeover_ignores_small_jitter_and_agent_jumps() {
        let mut m = MouseTakeoverDetector::default();
        // Baseline seed at (500, 500)
        assert!(!m.update(500, 500, 1000, 0, 0, 0));
        // Small hand tremor (20px) is ignored
        assert!(!m.update(520, 505, 1020, 0, 0, 0));
        // Agent jumps cursor to (900, 300) at t=1100 -> inside grace window
        assert!(!m.update(900, 300, 1130, 900, 300, 1100));
        // After grace window expires, cursor still at agent pos -> no trigger
        assert!(!m.update(902, 301, 1300, 900, 300, 1100));
        // Human jerks mouse 80px away -> trips!
        assert!(m.update(980, 310, 1350, 900, 300, 1100));
    }

    #[test]
    fn global_trip_and_clear_lifecycle() {
        clear();
        assert!(is_interrupted().is_none());
        assert!(check_or_err().is_ok());

        trip("double_esc");
        assert_eq!(is_interrupted(), Some("double_esc"));
        assert!(check_or_err().unwrap_err().contains("Double-Esc"));

        clear();
        assert!(is_interrupted().is_none());
    }
}
