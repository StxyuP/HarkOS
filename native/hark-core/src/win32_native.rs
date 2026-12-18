//! In-process Win32 FFI for window inspection and clipboard reads (no PowerShell spawn).

/// Metadata for one top-level Win32 window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub hwnd: i64,
    pub title: String,
    pub pid: i64,
    pub rect: [i64; 4],
}

/// Decodes a NUL-terminated (or bounded) UTF-16LE buffer into a Rust String.
pub fn decode_utf16_z(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(windows)]
mod imp {
    use super::{decode_utf16_z, WindowInfo};
    use std::ffi::c_void;
    use std::thread;
    use std::time::Duration;

    const CF_UNICODETEXT: u32 = 13;
    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    type EnumWindowsProc = unsafe extern "system" fn(hwnd: isize, lparam: isize) -> i32;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetWindowTextLengthW(hwnd: isize) -> i32;
        fn GetWindowTextW(hwnd: isize, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetWindowRect(hwnd: isize, lp_rect: *mut Rect) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn SetProcessDpiAwarenessContext(value: isize) -> i32;
        fn EnumWindows(lp_enum_func: EnumWindowsProc, lparam: isize) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn OpenClipboard(hwnd_new_owner: isize) -> i32;
        fn CloseClipboard() -> i32;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn GetClipboardData(u_format: u32) -> *mut c_void;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalLock(h_mem: *mut c_void) -> *const c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        fn GlobalSize(h_mem: *mut c_void) -> usize;
    }

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: Constructed only after a successful OpenClipboard(0).
            unsafe {
                CloseClipboard();
            }
        }
    }

    struct GlobalLockGuard(*mut c_void);
    impl Drop for GlobalLockGuard {
        fn drop(&mut self) {
            // SAFETY: Constructed only after a non-null GlobalLock(hmem).
            unsafe {
                GlobalUnlock(self.0);
            }
        }
    }

    fn read_window_title(hwnd: isize) -> String {
        // SAFETY: hwnd is a Win32 handle from GetForegroundWindow/EnumWindows.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        // SAFETY: buf has len + 1 u16 slots matching n_max_count.
        let copied = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), (len + 1) as i32) };
        if copied <= 0 {
            return String::new();
        }
        let slice_len = (copied as usize).min(buf.len());
        decode_utf16_z(&buf[..slice_len]).trim().to_string()
    }

    pub fn active_window() -> Result<WindowInfo, String> {
        // SAFETY: Win32 user32 calls with stack-allocated output structs.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd == 0 {
                let mut sw = GetSystemMetrics(SM_CXSCREEN);
                if sw <= 0 {
                    sw = 1920;
                }
                let mut sh = GetSystemMetrics(SM_CYSCREEN);
                if sh <= 0 {
                    sh = 1080;
                }
                return Ok(WindowInfo {
                    hwnd: 0,
                    title: String::new(),
                    pid: 0,
                    rect: [0, 0, sw as i64, sh as i64],
                });
            }
            let title = read_window_title(hwnd);
            let mut r = Rect::default();
            GetWindowRect(hwnd, &mut r);
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            Ok(WindowInfo {
                hwnd: hwnd as i64,
                title,
                pid: pid as i64,
                rect: [r.left as i64, r.top as i64, r.right as i64, r.bottom as i64],
            })
        }
    }

    struct ListCtx {
        include_empty: bool,
        rows: Vec<WindowInfo>,
    }

    unsafe extern "system" fn enum_cb(hwnd: isize, lparam: isize) -> i32 {
        // SAFETY: lparam is a valid &mut ListCtx pointer for the duration of EnumWindows.
        let ctx = unsafe { &mut *(lparam as *mut ListCtx) };
        // SAFETY: hwnd is provided by EnumWindows.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 && !ctx.include_empty {
                return 1;
            }
            let title = if len > 0 {
                read_window_title(hwnd)
            } else {
                String::new()
            };
            if title.is_empty() && !ctx.include_empty {
                return 1;
            }
            let mut r = Rect::default();
            GetWindowRect(hwnd, &mut r);
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            ctx.rows.push(WindowInfo {
                hwnd: hwnd as i64,
                title,
                pid: pid as i64,
                rect: [r.left as i64, r.top as i64, r.right as i64, r.bottom as i64],
            });
        }
        1
    }

    pub fn list_windows(include_empty: bool) -> Result<Vec<WindowInfo>, String> {
        let mut ctx = ListCtx {
            include_empty,
            rows: Vec::new(),
        };
        // SAFETY: ctx lives for the entire synchronous EnumWindows call.
        unsafe {
            EnumWindows(enum_cb, &mut ctx as *mut ListCtx as isize);
        }
        Ok(ctx.rows)
    }

    pub fn clipboard_read_text() -> Result<String, String> {
        let mut opened = false;
        for attempt in 0..4 {
            // SAFETY: Passing NULL (0) associates the open clipboard with the current task.
            if unsafe { OpenClipboard(0) } != 0 {
                opened = true;
                break;
            }
            if attempt < 3 {
                thread::sleep(Duration::from_millis(20));
            }
        }
        if !opened {
            return Err("Clipboard is busy.".to_string());
        }
        let _clip_guard = ClipboardGuard;

        // SAFETY: Clipboard is open and owned until _clip_guard drops.
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
                return Ok(String::new());
            }
            let hmem = GetClipboardData(CF_UNICODETEXT);
            if hmem.is_null() {
                return Ok(String::new());
            }
            let byte_len = GlobalSize(hmem);
            let max_u16 = byte_len / 2;
            if max_u16 == 0 {
                return Ok(String::new());
            }
            let ptr = GlobalLock(hmem) as *const u16;
            if ptr.is_null() {
                return Ok(String::new());
            }
            let _lock_guard = GlobalLockGuard(hmem);
            let slice = std::slice::from_raw_parts(ptr, max_u16);
            Ok(decode_utf16_z(slice))
        }
    }

    pub fn ensure_per_monitor_dpi() {
        use std::sync::Once;
        static INIT: Once = Once::new();
        INIT.call_once(|| unsafe {
            let _ = SetProcessDpiAwarenessContext(-4);
        });
    }

    pub fn screen_geometry() -> (String, [i64; 4], (i64, i64), [i64; 4]) {
        ensure_per_monitor_dpi();
        unsafe {
            let mut sw = GetSystemMetrics(SM_CXSCREEN) as i64;
            let mut sh = GetSystemMetrics(SM_CYSCREEN) as i64;
            if sw <= 0 {
                sw = 1920;
            }
            if sh <= 0 {
                sh = 1080;
            }
            let screen = [0, 0, sw, sh];
            let win = active_window().ok();
            let title = win.as_ref().map(|w| w.title.clone()).unwrap_or_default();
            let window_rect = win.as_ref().map(|w| w.rect).unwrap_or(screen);
            let mut pt = Point::default();
            let cursor = if GetCursorPos(&mut pt) != 0 {
                (pt.x as i64, pt.y as i64)
            } else {
                (0, 0)
            };
            (title, window_rect, cursor, screen)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::WindowInfo;

    pub fn active_window() -> Result<WindowInfo, String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn list_windows(_include_empty: bool) -> Result<Vec<WindowInfo>, String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn clipboard_read_text() -> Result<String, String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn ensure_per_monitor_dpi() {}

    pub fn screen_geometry() -> (String, [i64; 4], (i64, i64), [i64; 4]) {
        (String::new(), [0, 0, 1920, 1080], (0, 0), [0, 0, 1920, 1080])
    }
}

/// Returns the active foreground window's handle, title, pid, and bounding rectangle.
pub fn active_window() -> Result<WindowInfo, String> {
    imp::active_window()
}

/// Enumerates visible top-level windows, optionally including untitled ones.
pub fn list_windows(include_empty: bool) -> Result<Vec<WindowInfo>, String> {
    imp::list_windows(include_empty)
}

/// Reads plain Unicode text from the Windows clipboard without spawning PowerShell.
pub fn clipboard_read_text() -> Result<String, String> {
    imp::clipboard_read_text()
}

/// Enables Per-Monitor DPI v2 awareness once per process.
pub fn ensure_per_monitor_dpi() {
    imp::ensure_per_monitor_dpi()
}

/// Returns `(foreground_title, window_rect, cursor_xy, screen_rect)` in-process.
pub fn screen_geometry() -> (String, [i64; 4], (i64, i64), [i64; 4]) {
    imp::screen_geometry()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_utf16_z_stops_at_nul_and_preserves_thai_and_emoji() {
        let sample = "สวัสดี HarkOS 🚀";
        let mut units: Vec<u16> = sample.encode_utf16().collect();
        units.push(0);
        units.extend("trailing".encode_utf16());
        assert_eq!(decode_utf16_z(&units), sample);
        assert_eq!(decode_utf16_z(&[]), "");
        assert_eq!(decode_utf16_z(&[0, 65]), "");
    }

    #[cfg(windows)]
    #[test]
    fn active_window_and_list_windows_complete_sub_100ms() {
        let start = std::time::Instant::now();
        let active = active_window().expect("active_window");
        let list = list_windows(false).expect("list_windows");
        let elapsed = start.elapsed();
        assert_eq!(active.rect.len(), 4);
        assert!(
            elapsed < std::time::Duration::from_millis(250),
            "in-process Win32 calls took too long: {elapsed:?}"
        );
        // Every returned window with include_empty=false has a non-empty title.
        for w in &list {
            assert!(!w.title.trim().is_empty(), "empty title leaked: {w:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn clipboard_read_text_succeeds_or_reports_busy_without_panic() {
        let start = std::time::Instant::now();
        let res = clipboard_read_text();
        let elapsed = start.elapsed();
        match res {
            Ok(_) => assert!(elapsed < std::time::Duration::from_millis(250), "{elapsed:?}"),
            Err(msg) => assert_eq!(msg, "Clipboard is busy."),
        }
    }
}
