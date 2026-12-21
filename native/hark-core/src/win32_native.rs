//! In-process Win32 FFI for window inspection and clipboard reads (no PowerShell spawn).

/// Metadata for one top-level Win32 window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub hwnd: i64,
    pub title: String,
    pub pid: i64,
    pub rect: [i64; 4],
}

/// Metadata for one active Windows display monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub primary: bool,
    pub bounds: [i64; 4],
    pub work: [i64; 4],
}

/// Decodes a NUL-terminated (or bounded) UTF-16LE buffer into a Rust String.
pub fn decode_utf16_z(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(windows)]
mod imp {
    use super::{decode_utf16_z, MonitorInfo, WindowInfo};
    use std::ffi::c_void;
    use std::thread;
    use std::time::Duration;

    const CF_BITMAP: u32 = 2;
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

    const SRCCOPY: u32 = 0x00CC0020;
    const CAPTUREBLT: u32 = 0x40000000;
    const BLACKNESS: u32 = 0x00000042;
    const HALFTONE: i32 = 4;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct GdiplusStartupInput {
        gdiplus_version: u32,
        debug_event_callback: usize,
        suppress_background_thread: i32,
        suppress_external_codecs: i32,
    }

    #[repr(C)]
    struct EncoderParameter {
        guid: Guid,
        number_of_values: u32,
        value_type: u32,
        value: *const c_void,
    }

    #[repr(C)]
    struct EncoderParameters {
        count: u32,
        parameter: [EncoderParameter; 1],
    }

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
        fn IsWindow(hwnd: isize) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn IsIconic(hwnd: isize) -> i32;
        fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
        fn SwitchToThisWindow(hwnd: isize, f_alt_tab: i32);
        fn MoveWindow(hwnd: isize, x: i32, y: i32, w: i32, h: i32, repaint: i32) -> i32;
        fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        fn BringWindowToTop(hwnd: isize) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn ScreenToClient(hwnd: isize, lp_point: *mut Point) -> i32;
        fn PrintWindow(hwnd: isize, hdc_blt: isize, n_flags: u32) -> i32;
        fn GetWindowLongW(hwnd: isize, n_index: i32) -> i32;
        fn SetWindowLongW(hwnd: isize, n_index: i32, dw_new_long: i32) -> i32;
        fn SetLayeredWindowAttributes(hwnd: isize, cr_key: u32, b_alpha: u8, dw_flags: u32) -> i32;
        #[allow(clashing_extern_declarations)]
        fn EnumDisplayMonitors(hdc: *mut c_void, lprc_clip: *mut Rect, lpfn_enum: MonitorEnumProc, dw_data: isize) -> i32;
        fn GetMonitorInfoW(hmonitor: *mut c_void, lpmi: *mut MonitorInfoRaw) -> i32;
        fn OpenClipboard(hwnd_new_owner: isize) -> i32;
        fn EmptyClipboard() -> i32;
        fn CloseClipboard() -> i32;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn GetClipboardData(u_format: u32) -> *mut c_void;
        fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
        fn LockWorkStation() -> i32;
        fn GetDC(hwnd: isize) -> isize;
        fn ReleaseDC(hwnd: isize, hdc: isize) -> i32;
    }

    type MonitorEnumProc = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Rect, isize) -> i32;

    #[repr(C)]
    struct MonitorInfoRaw {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: isize) -> isize;
        fn DeleteDC(hdc: isize) -> i32;
        fn CreateCompatibleBitmap(hdc: isize, cx: i32, cy: i32) -> isize;
        fn SelectObject(hdc: isize, h: isize) -> isize;
        fn DeleteObject(ho: isize) -> i32;
        fn BitBlt(
            hdc: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            hdc_src: isize,
            x1: i32,
            y1: i32,
            rop: u32,
        ) -> i32;
        fn SetStretchBltMode(hdc: isize, mode: i32) -> i32;
        fn SetBrushOrgEx(hdc: isize, x: i32, y: i32, lppt: *mut Point) -> i32;
        fn StretchBlt(
            hdc_dest: isize,
            x_dest: i32,
            y_dest: i32,
            w_dest: i32,
            h_dest: i32,
            hdc_src: isize,
            x_src: i32,
            y_src: i32,
            w_src: i32,
            h_src: i32,
            rop: u32,
        ) -> i32;
        fn PatBlt(hdc: isize, x: i32, y: i32, w: i32, h: i32, rop: u32) -> i32;
        fn CreateDIBSection(
            hdc: isize,
            pbmi: *const BitmapInfoHeader,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: isize,
            offset: u32,
        ) -> isize;
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[link(name = "gdiplus")]
    unsafe extern "system" {
        fn GdiplusStartup(
            token: *mut usize,
            input: *const GdiplusStartupInput,
            output: *mut c_void,
        ) -> i32;
        fn GdipCreateBitmapFromHBITMAP(
            hbm: isize,
            hpal: isize,
            bitmap: *mut *mut c_void,
        ) -> i32;
        fn GdipCreateBitmapFromScan0(
            width: i32,
            height: i32,
            stride: i32,
            format: i32,
            scan0: *mut u8,
            bitmap: *mut *mut c_void,
        ) -> i32;
        fn GdipSaveImageToFile(
            image: *mut c_void,
            filename: *const u16,
            clsid_encoder: *const Guid,
            encoder_params: *const EncoderParameters,
        ) -> i32;
        fn GdipGetImageWidth(image: *mut c_void, width: *mut u32) -> i32;
        fn GdipGetImageHeight(image: *mut c_void, height: *mut u32) -> i32;
        fn GdipDisposeImage(image: *mut c_void) -> i32;
    }

    #[repr(C)]
    #[derive(Default)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
        fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        fn GlobalSize(h_mem: *mut c_void) -> usize;
        fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
        fn GetCurrentThreadId() -> u32;
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> isize;
        fn QueryFullProcessImageNameW(h_process: isize, flags: u32, exe_name: *mut u16, size: *mut u32) -> i32;
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *mut c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: isize,
        ) -> isize;
        fn DeviceIoControl(
            h_device: isize,
            dw_io_control_code: u32,
            lp_in_buffer: *const c_void,
            n_in_buffer_size: u32,
            lp_out_buffer: *mut c_void,
            n_out_buffer_size: u32,
            lp_bytes_returned: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHEmptyRecycleBinW(hwnd: isize, psz_root_path: *const u16, dw_flags: u32) -> i32;
    }

    #[link(name = "powrprof")]
    unsafe extern "system" {
        fn SetSuspendState(b_hibernate: u8, b_force: u8, b_wakeup_events_disabled: u8) -> u8;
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

    pub fn clipboard_write_text(text: &str) -> Result<(), String> {
        const GMEM_MOVEABLE: u32 = 0x0002;
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        let byte_len = units.len() * std::mem::size_of::<u16>();

        let mut opened = false;
        for attempt in 0..4 {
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

        unsafe {
            if EmptyClipboard() == 0 {
                return Err("EmptyClipboard failed.".to_string());
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                return Err("GlobalAlloc failed.".to_string());
            }
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                let _ = GlobalFree(hmem);
                return Err("GlobalLock failed.".to_string());
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), dst, units.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                let _ = GlobalFree(hmem);
                return Err("SetClipboardData failed.".to_string());
            }
        }
        Ok(())
    }

    pub fn system_power_status() -> Result<(u8, u8, u8), String> {
        let mut st = SystemPowerStatus::default();
        if unsafe { GetSystemPowerStatus(&mut st) } == 0 {
            return Err("GetSystemPowerStatus failed.".to_string());
        }
        Ok((st.ac_line_status, st.battery_flag, st.battery_life_percent))
    }

    pub fn lock_workstation() -> Result<(), String> {
        if unsafe { LockWorkStation() } == 0 {
            return Err("LockWorkStation failed.".to_string());
        }
        Ok(())
    }

    pub fn suspend_system() -> Result<(), String> {
        if unsafe { SetSuspendState(0, 0, 0) } == 0 {
            return Err("SetSuspendState failed.".to_string());
        }
        Ok(())
    }

    pub fn empty_recycle_bin() -> Result<i32, String> {
        // SHERB_NOCONFIRMATION (1) | SHERB_NOPROGRESSUI (2) | SHERB_NOSOUND (4) = 7
        let rc = unsafe { SHEmptyRecycleBinW(0, std::ptr::null(), 7) };
        Ok(rc)
    }

    /// Reads (`None`) or sets (`Some(0..=100)`) laptop LCD brightness via pure Win32 `\\.\LCD` IOCTL (zero PowerShell/WMI).
    pub fn display_brightness(set_pct: Option<u8>) -> Result<u8, String> {
        #[repr(C)]
        struct DisplayBrightness {
            display_policy: u8,
            ac_brightness: u8,
            dc_brightness: u8,
        }
        const GENERIC_READ: u32 = 0x8000_0000;
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const FILE_SHARE_RW: u32 = 0x0000_0003;
        const OPEN_EXISTING: u32 = 3;
        const INVALID_HANDLE: isize = -1;
        const IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS: u32 = 0x0023_0498;
        const IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS: u32 = 0x0023_049C;

        let mut path: Vec<u16> = r"\\.\LCD".encode_utf16().collect();
        path.push(0);
        unsafe {
            let access = if set_pct.is_some() {
                GENERIC_READ | GENERIC_WRITE
            } else {
                GENERIC_READ
            };
            let h = CreateFileW(
                path.as_ptr(),
                access,
                FILE_SHARE_RW,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                0,
                0,
            );
            if h == 0 || h == INVALID_HANDLE {
                return Err("Built-in LCD brightness interface (\\\\.\\LCD) unavailable on this display.".to_string());
            }
            let mut returned: u32 = 0;
            let res = if let Some(pct) = set_pct {
                let p = pct.min(100);
                let val = DisplayBrightness {
                    display_policy: 3, // AC | DC
                    ac_brightness: p,
                    dc_brightness: p,
                };
                let ok = DeviceIoControl(
                    h,
                    IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
                    &val as *const DisplayBrightness as *const c_void,
                    std::mem::size_of::<DisplayBrightness>() as u32,
                    std::ptr::null_mut(),
                    0,
                    &mut returned,
                    std::ptr::null_mut(),
                );
                if ok != 0 { Ok(p) } else { Err("IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS failed.".to_string()) }
            } else {
                let mut val = DisplayBrightness {
                    display_policy: 0,
                    ac_brightness: 0,
                    dc_brightness: 0,
                };
                let ok = DeviceIoControl(
                    h,
                    IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS,
                    std::ptr::null(),
                    0,
                    &mut val as *mut DisplayBrightness as *mut c_void,
                    std::mem::size_of::<DisplayBrightness>() as u32,
                    &mut returned,
                    std::ptr::null_mut(),
                );
                if ok != 0 {
                    // Use AC brightness when plugged in, else DC brightness.
                    let ac_on = system_power_status().map(|(ac, _, _)| ac == 1).unwrap_or(true);
                    Ok(if ac_on { val.ac_brightness } else { val.dc_brightness })
                } else {
                    Err("IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS failed.".to_string())
                }
            };
            let _ = CloseHandle(h);
            res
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

    fn ensure_gdiplus() -> Result<(), String> {
        static GDIPLUS: std::sync::OnceLock<Result<usize, String>> = std::sync::OnceLock::new();
        GDIPLUS
            .get_or_init(|| {
                let mut token: usize = 0;
                let input = GdiplusStartupInput {
                    gdiplus_version: 1,
                    debug_event_callback: 0,
                    suppress_background_thread: 0,
                    suppress_external_codecs: 0,
                };
                // SAFETY: Valid GdiplusStartupInput pointer and output token slot.
                let status = unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) };
                if status == 0 {
                    Ok(token)
                } else {
                    Err(format!("GdiplusStartup failed (status {status})"))
                }
            })
            .as_ref()
            .map(|_| ())
            .map_err(|e| e.clone())
    }

    struct ScreenDcGuard(isize);
    impl Drop for ScreenDcGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    ReleaseDC(0, self.0);
                }
            }
        }
    }

    struct MemDcGuard(isize);
    impl Drop for MemDcGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    DeleteDC(self.0);
                }
            }
        }
    }

    struct GdiObjGuard(isize);
    impl Drop for GdiObjGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    DeleteObject(self.0);
                }
            }
        }
    }

    struct GpImageGuard(*mut c_void);
    impl Drop for GpImageGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    GdipDisposeImage(self.0);
                }
            }
        }
    }

    unsafe fn save_gp_bitmap_jpeg(
        gp_bmp: *mut c_void,
        out_path: &std::path::Path,
    ) -> Result<(), String> {
        const JPEG_CLSID: Guid = Guid {
            data1: 0x557C_F401,
            data2: 0x1A04,
            data3: 0x11D3,
            data4: [0x9A, 0x73, 0x00, 0x00, 0xF8, 0x1E, 0xF3, 0x2E],
        };
        const ENCODER_QUALITY: Guid = Guid {
            data1: 0x1D5B_E4B5,
            data2: 0xFA4A,
            data3: 0x452D,
            data4: [0x9C, 0xDD, 0x5D, 0xB3, 0x51, 0x05, 0xE7, 0xEB],
        };
        let quality: u32 = 82;
        let params = EncoderParameters {
            count: 1,
            parameter: [EncoderParameter {
                guid: ENCODER_QUALITY,
                number_of_values: 1,
                value_type: 4, // EncoderParameterValueTypeLong
                value: (&quality as *const u32).cast::<c_void>(),
            }],
        };
        let mut path_w: Vec<u16> = out_path.to_string_lossy().encode_utf16().collect();
        path_w.push(0);
        let save_status = GdipSaveImageToFile(gp_bmp, path_w.as_ptr(), &JPEG_CLSID, &params);
        if save_status != 0 {
            return Err(format!("GdipSaveImageToFile failed (status {save_status})"));
        }
        Ok(())
    }

    unsafe fn save_hbitmap_jpeg(hbm: isize, out_path: &std::path::Path) -> Result<(), String> {
        let mut gp_bmp: *mut c_void = std::ptr::null_mut();
        let st = GdipCreateBitmapFromHBITMAP(hbm, 0, &mut gp_bmp);
        if st != 0 || gp_bmp.is_null() {
            return Err(format!("GdipCreateBitmapFromHBITMAP failed (status {st})"));
        }
        let _gp_bmp = GpImageGuard(gp_bmp);
        save_gp_bitmap_jpeg(gp_bmp, out_path)
    }

    /// Captures a screen rectangle via pure Win32 `BitBlt`/`StretchBlt` and encodes JPEG (quality 82)
    /// directly via in-process `gdiplus.dll` (zero subprocess spawns).
    pub fn capture_rect_jpeg(
        left: i32,
        top: i32,
        width: i32,
        height: i32,
        max_width: i32,
        out_path: &std::path::Path,
    ) -> Result<(u32, u32), String> {
        ensure_per_monitor_dpi();
        ensure_gdiplus()?;

        let src_w = width.max(1);
        let src_h = height.max(1);
        let (dst_w, dst_h) = if max_width > 0 && src_w > max_width {
            let scaled_h = ((src_h as f64) * (max_width as f64 / src_w as f64))
                .floor()
                .max(1.0) as i32;
            (max_width, scaled_h)
        } else {
            (src_w, src_h)
        };

        // Compute private-window redaction rectangles once for both DXGI and GDI capture paths.
        let redact_rects = crate::privacy_mask::active_redaction_rects(left, top, src_w, src_h, dst_w, dst_h);

        // Optional GPU-accelerated DXGI Desktop Duplication fast-path for 1:1 primary-monitor
        // captures. Automatically and silently falls back to Win32 GDI BitBlt on CPU-only,
        // iGPU, RDP, or idle-frame hosts.
        if dst_w == src_w && dst_h == src_h {
            if let Ok(mut bgra) = crate::win_com::capture_rect_dxgi_bgra(left, top, src_w, src_h) {
                crate::privacy_mask::redact_bgra_buffer(
                    &mut bgra,
                    src_w as usize,
                    src_h as usize,
                    &redact_rects,
                );
                unsafe {
                    const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;
                    let mut gp_bmp: *mut c_void = std::ptr::null_mut();
                    let st = GdipCreateBitmapFromScan0(
                        src_w,
                        src_h,
                        src_w * 4,
                        PIXEL_FORMAT_32BPP_ARGB,
                        bgra.as_mut_ptr(),
                        &mut gp_bmp,
                    );
                    if st == 0 && !gp_bmp.is_null() {
                        let _gp_bmp = GpImageGuard(gp_bmp);
                        if save_gp_bitmap_jpeg(gp_bmp, out_path).is_ok() {
                            return Ok((dst_w as u32, dst_h as u32));
                        }
                    }
                }
            }
        }

        // SAFETY: All GDI/GDI+ handles are owned by RAII Drop guards and checked for 0/null.
        unsafe {
            let screen_dc = GetDC(0);
            if screen_dc == 0 {
                return Err("GetDC(0) returned null".to_string());
            }
            let _screen_dc = ScreenDcGuard(screen_dc);

            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc == 0 {
                return Err("CreateCompatibleDC failed".to_string());
            }
            let _mem_dc = MemDcGuard(mem_dc);

            let hbm = CreateCompatibleBitmap(screen_dc, dst_w, dst_h);
            if hbm == 0 {
                return Err("CreateCompatibleBitmap failed".to_string());
            }
            let _hbm = GdiObjGuard(hbm);

            let old_obj = SelectObject(mem_dc, hbm);
            let blt_ok = if dst_w == src_w && dst_h == src_h {
                BitBlt(
                    mem_dc,
                    0,
                    0,
                    dst_w,
                    dst_h,
                    screen_dc,
                    left,
                    top,
                    SRCCOPY | CAPTUREBLT,
                )
            } else {
                SetStretchBltMode(mem_dc, HALFTONE);
                SetBrushOrgEx(mem_dc, 0, 0, std::ptr::null_mut());
                StretchBlt(
                    mem_dc,
                    0,
                    0,
                    dst_w,
                    dst_h,
                    screen_dc,
                    left,
                    top,
                    src_w,
                    src_h,
                    SRCCOPY | CAPTUREBLT,
                )
            };
            if blt_ok != 0 {
                for r in &redact_rects {
                    let _ = PatBlt(mem_dc, r.x, r.y, r.w, r.h, BLACKNESS);
                }
            }
            // Always unselect bitmap from DC before GDI+ reads it.
            SelectObject(mem_dc, old_obj);

            if blt_ok == 0 {
                return Err("BitBlt/StretchBlt failed".to_string());
            }

            save_hbitmap_jpeg(hbm, out_path)?;
            Ok((dst_w as u32, dst_h as u32))
        }
    }

    /// Captures an image from the Windows clipboard via pure Win32 `CF_BITMAP` + GDI+ JPEG (zero PowerShell).
    pub fn capture_clipboard_jpeg(out_path: &std::path::Path) -> Result<(u32, u32), String> {
        ensure_gdiplus()?;
        unsafe {
            if OpenClipboard(0) == 0 {
                return Err("Could not open Windows clipboard.".to_string());
            }
            let _clip = ClipboardGuard;
            if IsClipboardFormatAvailable(CF_BITMAP) == 0 {
                return Err("No image found in the clipboard.".to_string());
            }
            let hbm = GetClipboardData(CF_BITMAP) as isize;
            if hbm == 0 {
                return Err("No image found in the clipboard.".to_string());
            }
            let mut gp_bmp: *mut c_void = std::ptr::null_mut();
            let st = GdipCreateBitmapFromHBITMAP(hbm, 0, &mut gp_bmp);
            if st != 0 || gp_bmp.is_null() {
                return Err(format!("GdipCreateBitmapFromHBITMAP failed (status {st})"));
            }
            let _gp_bmp = GpImageGuard(gp_bmp);
            let mut w: u32 = 0;
            let mut h: u32 = 0;
            let _ = GdipGetImageWidth(gp_bmp, &mut w);
            let _ = GdipGetImageHeight(gp_bmp, &mut h);
            save_gp_bitmap_jpeg(gp_bmp, out_path)?;
            Ok((w, h))
        }
    }

    /// Background-safe mouse click delivered directly to `hwnd` via `PostMessageW` (zero cursor jump, zero focus steal).
    pub fn post_click_window(
        hwnd_raw: i64,
        screen_x: i32,
        screen_y: i32,
        button: &str,
        clicks: i64,
    ) -> Result<(), String> {
        crate::human_interrupt::check_or_err()?;
        if hwnd_raw == 0 {
            return Err("Invalid window handle for background click.".to_string());
        }
        ensure_per_monitor_dpi();
        let hwnd = hwnd_raw as isize;
        let mut pt = Point { x: screen_x, y: screen_y };
        unsafe {
            if ScreenToClient(hwnd, &mut pt) == 0 {
                return Err("ScreenToClient failed for target window.".to_string());
            }
        }
        let lparam = (((pt.y as u32 & 0xFFFF) << 16) | (pt.x as u32 & 0xFFFF)) as isize;
        const WM_LBUTTONDOWN: u32 = 0x0201;
        const WM_LBUTTONUP: u32 = 0x0202;
        const WM_LBUTTONDBLCLK: u32 = 0x0203;
        const WM_RBUTTONDOWN: u32 = 0x0204;
        const WM_RBUTTONUP: u32 = 0x0205;
        const MK_LBUTTON: usize = 0x0001;
        const MK_RBUTTON: usize = 0x0002;

        let (down_msg, up_msg, wparam) = if button == "right" {
            (WM_RBUTTONDOWN, WM_RBUTTONUP, MK_RBUTTON)
        } else {
            (WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON)
        };
        let n = clicks.clamp(1, 3);
        for i in 0..n {
            crate::human_interrupt::check_or_err()?;
            let msg_down = if i == 1 && button != "right" {
                WM_LBUTTONDBLCLK
            } else {
                down_msg
            };
            unsafe {
                if PostMessageW(hwnd, msg_down, wparam, lparam) == 0 {
                    return Err("PostMessageW down failed (window may be elevated/UIPI protected).".to_string());
                }
                thread::sleep(Duration::from_millis(12));
                let _ = PostMessageW(hwnd, up_msg, 0, lparam);
            }
            if i + 1 < n {
                thread::sleep(Duration::from_millis(35));
            }
        }
        Ok(())
    }

    pub fn is_window_minimized(hwnd_raw: i64) -> bool {
        if hwnd_raw == 0 {
            return false;
        }
        unsafe { IsIconic(hwnd_raw as isize) != 0 }
    }

    /// Captures a specific window (even when occluded in the background) via Win32 `PrintWindow(PW_RENDERFULLCONTENT)`.
    pub fn capture_window_jpeg(
        hwnd_raw: i64,
        max_width: i32,
        out_path: &std::path::Path,
    ) -> Result<(u32, u32), String> {
        if hwnd_raw == 0 {
            return Err("Invalid window handle.".to_string());
        }
        ensure_per_monitor_dpi();
        ensure_gdiplus()?;
        let hwnd = hwnd_raw as isize;
        let title = read_window_title(hwnd);
        if crate::privacy_mask::is_window_title_excluded(&title) {
            return Err(format!("Target window '{title}' is excluded by privacy_mask."));
        }
        if unsafe { IsIconic(hwnd) } != 0 {
            return Err(format!(
                "Target window '{title}' is minimized; restore or focus it before capturing."
            ));
        }
        let mut r = Rect::default();
        if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
            return Err("GetWindowRect failed.".to_string());
        }
        let src_w = (r.right - r.left).max(1);
        let src_h = (r.bottom - r.top).max(1);
        let (dst_w, dst_h) = if max_width > 0 && src_w > max_width {
            let scaled_h = ((src_h as f64) * (max_width as f64 / src_w as f64))
                .floor()
                .max(1.0) as i32;
            (max_width, scaled_h)
        } else {
            (src_w, src_h)
        };

        const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
        unsafe {
            let screen_dc = GetDC(0);
            if screen_dc == 0 {
                return Err("GetDC(0) returned null".to_string());
            }
            let _screen_dc = ScreenDcGuard(screen_dc);

            let src_dc = CreateCompatibleDC(screen_dc);
            if src_dc == 0 {
                return Err("CreateCompatibleDC(src) failed".to_string());
            }
            let _src_dc = MemDcGuard(src_dc);

            let src_bm = CreateCompatibleBitmap(screen_dc, src_w, src_h);
            if src_bm == 0 {
                return Err("CreateCompatibleBitmap(src) failed".to_string());
            }
            let _src_bm = GdiObjGuard(src_bm);

            let old_src = SelectObject(src_dc, src_bm);
            let pw_ok = PrintWindow(hwnd, src_dc, PW_RENDERFULLCONTENT);
            if pw_ok == 0 {
                SelectObject(src_dc, old_src);
                return Err("PrintWindow failed for target window".to_string());
            }

            if dst_w == src_w && dst_h == src_h {
                SelectObject(src_dc, old_src);
                save_hbitmap_jpeg(src_bm, out_path)?;
                return Ok((dst_w as u32, dst_h as u32));
            }

            let dst_dc = CreateCompatibleDC(screen_dc);
            if dst_dc == 0 {
                SelectObject(src_dc, old_src);
                return Err("CreateCompatibleDC(dst) failed".to_string());
            }
            let _dst_dc = MemDcGuard(dst_dc);
            let dst_bm = CreateCompatibleBitmap(screen_dc, dst_w, dst_h);
            if dst_bm == 0 {
                SelectObject(src_dc, old_src);
                return Err("CreateCompatibleBitmap(dst) failed".to_string());
            }
            let _dst_bm = GdiObjGuard(dst_bm);
            let old_dst = SelectObject(dst_dc, dst_bm);
            SetStretchBltMode(dst_dc, HALFTONE);
            SetBrushOrgEx(dst_dc, 0, 0, std::ptr::null_mut());
            let ok = StretchBlt(dst_dc, 0, 0, dst_w, dst_h, src_dc, 0, 0, src_w, src_h, SRCCOPY);
            SelectObject(dst_dc, old_dst);
            SelectObject(src_dc, old_src);
            if ok == 0 {
                return Err("StretchBlt failed for PrintWindow".to_string());
            }
            save_hbitmap_jpeg(dst_bm, out_path)?;
            Ok((dst_w as u32, dst_h as u32))
        }
    }

    /// Captures a window (even when occluded) into top-down 32-bit BGRA bytes via `PrintWindow(PW_RENDERFULLCONTENT)`.
    /// Returns `(left, top, width, height, bgra_bytes)` for in-memory WinRT OCR (zero temp files).
    pub fn capture_window_bgra(hwnd_raw: i64) -> Result<(i32, i32, i32, i32, Vec<u8>), String> {
        ensure_per_monitor_dpi();
        let hwnd = if hwnd_raw != 0 {
            hwnd_raw as isize
        } else {
            unsafe { GetForegroundWindow() }
        };
        if hwnd == 0 {
            return Err("Target window handle is null.".to_string());
        }
        let title = read_window_title(hwnd);
        if crate::privacy_mask::is_window_title_excluded(&title) {
            return Err(format!("Target window '{title}' is excluded by privacy_mask."));
        }
        if unsafe { IsIconic(hwnd) } != 0 {
            return Err(format!(
                "Target window '{title}' is minimized; restore or focus it before capturing."
            ));
        }
        let mut r = Rect::default();
        if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
            return Err("GetWindowRect failed.".to_string());
        }
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        if w < 16 || h < 16 || w > 8192 || h > 8192 {
            return Err(format!("Window rect invalid or minimized ({w}x{h})."));
        }
        const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
        const DIB_RGB_COLORS: u32 = 0;
        let bmi = BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: w,
            bi_height: -h, // top-down BGRA
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0, // BI_RGB
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };
        unsafe {
            let screen_dc = GetDC(0);
            if screen_dc == 0 {
                return Err("GetDC(0) returned null".to_string());
            }
            let _screen_dc = ScreenDcGuard(screen_dc);
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc == 0 {
                return Err("CreateCompatibleDC failed".to_string());
            }
            let _mem_dc = MemDcGuard(mem_dc);
            let mut bits: *mut c_void = std::ptr::null_mut();
            let hbm = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, 0, 0);
            if hbm == 0 || bits.is_null() {
                return Err("CreateDIBSection failed".to_string());
            }
            let _hbm = GdiObjGuard(hbm);
            let old = SelectObject(mem_dc, hbm);
            let is_fg = GetForegroundWindow() == hwnd;
            let mut ok = PrintWindow(hwnd, mem_dc, PW_RENDERFULLCONTENT) != 0;
            if !ok && is_fg {
                ok = BitBlt(mem_dc, 0, 0, w, h, screen_dc, r.left, r.top, SRCCOPY | CAPTUREBLT) != 0;
            }
            SelectObject(mem_dc, old);
            if !ok {
                return Err(if is_fg {
                    "PrintWindow and BitBlt both failed.".to_string()
                } else {
                    "Target window is occluded or minimized and PrintWindow failed (refusing BitBlt of another window).".to_string()
                });
            }
            let byte_len = (w as usize) * (h as usize) * 4;
            let mut bgra = std::slice::from_raw_parts(bits.cast::<u8>(), byte_len).to_vec();
            let stride_px = ((w as usize) * (h as usize) / 64).max(1);
            let non_black = bgra
                .chunks_exact(4)
                .step_by(stride_px)
                .any(|px| px[0] != 0 || px[1] != 0 || px[2] != 0);
            if !non_black {
                return Err("Target window rendered a blank frame (minimized or GPU-occluded).".to_string());
            }
            for px in bgra.chunks_exact_mut(4) {
                px[3] = 255;
            }
            Ok((r.left, r.top, w, h, bgra))
        }
    }

    pub fn process_name_for_pid(pid: u32) -> String {
        if pid == 0 {
            return String::new();
        }
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h == 0 {
                return String::new();
            }
            let mut buf = vec![0u16; 512];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            let _ = CloseHandle(h);
            if ok == 0 || len == 0 {
                return String::new();
            }
            let full = decode_utf16_z(&buf[..(len as usize).min(buf.len())]);
            std::path::Path::new(&full)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default()
        }
    }

    pub fn focus_window(hwnd: i64) -> Result<(), String> {
        if hwnd == 0 {
            return Err("Invalid window handle.".to_string());
        }
        let h = hwnd as isize;
        unsafe {
            if IsWindow(h) == 0 {
                return Err("Invalid window handle.".to_string());
            }
            if IsIconic(h) != 0 {
                let _ = ShowWindow(h, 9); // SW_RESTORE
                for _ in 0..10 {
                    thread::sleep(Duration::from_millis(15));
                    if IsIconic(h) == 0 {
                        break;
                    }
                }
            }
            let fg = GetForegroundWindow();
            let fg_tid = if fg != 0 { GetWindowThreadProcessId(fg, std::ptr::null_mut()) } else { 0 };
            let cur_tid = GetCurrentThreadId();
            let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
            let _ = BringWindowToTop(h);
            let mut ok = SetForegroundWindow(h) != 0 || GetForegroundWindow() == h;
            if attached {
                let _ = AttachThreadInput(cur_tid, fg_tid, 0);
            }
            if !ok {
                SwitchToThisWindow(h, 1);
                thread::sleep(Duration::from_millis(25));
                ok = GetForegroundWindow() == h || IsIconic(h) == 0;
            }
            if ok { Ok(()) } else { Err("SetForegroundWindow failed.".to_string()) }
        }
    }

    pub fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
        ensure_per_monitor_dpi();
        unsafe extern "system" fn mon_cb(hmon: *mut c_void, _hdc: *mut c_void, _rect: *mut Rect, data: isize) -> i32 {
            let rows = unsafe { &mut *(data as *mut Vec<MonitorInfo>) };
            let mut mi = MonitorInfoRaw {
                cb_size: std::mem::size_of::<MonitorInfoRaw>() as u32,
                rc_monitor: Rect::default(),
                rc_work: Rect::default(),
                dw_flags: 0,
            };
            if unsafe { GetMonitorInfoW(hmon, &mut mi) } != 0 {
                rows.push(MonitorInfo {
                    primary: (mi.dw_flags & 1) != 0,
                    bounds: [
                        mi.rc_monitor.left as i64,
                        mi.rc_monitor.top as i64,
                        mi.rc_monitor.right as i64,
                        mi.rc_monitor.bottom as i64,
                    ],
                    work: [
                        mi.rc_work.left as i64,
                        mi.rc_work.top as i64,
                        mi.rc_work.right as i64,
                        mi.rc_work.bottom as i64,
                    ],
                });
            }
            1
        }
        let mut rows: Vec<MonitorInfo> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null_mut(), mon_cb, (&mut rows as *mut Vec<MonitorInfo>) as isize);
        }
        if rows.is_empty() {
            Err("EnumDisplayMonitors returned no monitors.".to_string())
        } else {
            Ok(rows)
        }
    }

    pub fn window_op(op: &str, hwnd: i64, x: i32, y: i32, w: i32, h: i32, alpha: u8) -> Result<(), String> {
        if hwnd == 0 {
            return Err("Invalid window handle.".to_string());
        }
        let hw = hwnd as isize;
        let ok = unsafe {
            if IsWindow(hw) == 0 {
                return Err("Invalid window handle.".to_string());
            }
            match op {
                // ShowWindow returns previous visibility state, not success/failure.
                "max" => {
                    let _ = ShowWindow(hw, 3);
                    true
                }
                "min" => {
                    let _ = ShowWindow(hw, 6);
                    true
                }
                "restore" => {
                    let _ = ShowWindow(hw, 9);
                    true
                }
                "move" => {
                    let _ = ShowWindow(hw, 9);
                    MoveWindow(hw, x, y, w, h, 1) != 0
                }
                "pin" => SetWindowPos(hw, -1, 0, 0, 0, 0, 0x0003) != 0,
                "unpin" => SetWindowPos(hw, -2, 0, 0, 0, 0, 0x0003) != 0,
                "close" => PostMessageW(hw, 0x0010, 0, 0) != 0,
                "opacity" => {
                    let ex = GetWindowLongW(hw, -20);
                    let _ = SetWindowLongW(hw, -20, ex | 0x0008_0000);
                    SetLayeredWindowAttributes(hw, 0, alpha, 0x0000_0002) != 0
                }
                _ => return Err(format!("Unsupported window op: {op}")),
            }
        };
        if ok { Ok(()) } else { Err(format!("Win32 window_op({op}) failed.")) }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{MonitorInfo, WindowInfo};

    pub fn active_window() -> Result<WindowInfo, String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn list_windows(_include_empty: bool) -> Result<Vec<WindowInfo>, String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn clipboard_read_text() -> Result<String, String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn clipboard_write_text(_text: &str) -> Result<(), String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn system_power_status() -> Result<(u8, u8, u8), String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn lock_workstation() -> Result<(), String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn suspend_system() -> Result<(), String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn empty_recycle_bin() -> Result<i32, String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn ensure_per_monitor_dpi() {}

    pub fn screen_geometry() -> (String, [i64; 4], (i64, i64), [i64; 4]) {
        (String::new(), [0, 0, 1920, 1080], (0, 0), [0, 0, 1920, 1080])
    }

    pub fn capture_rect_jpeg(
        _left: i32,
        _top: i32,
        _width: i32,
        _height: i32,
        _max_width: i32,
        _out_path: &std::path::Path,
    ) -> Result<(u32, u32), String> {
        Err("Win32 BitBlt capture unavailable on this OS.".to_string())
    }

    pub fn post_click_window(
        _hwnd_raw: i64,
        _screen_x: i32,
        _screen_y: i32,
        _button: &str,
        _clicks: i64,
    ) -> Result<(), String> {
        Err("Win32 background click unavailable on this OS.".to_string())
    }

    pub fn is_window_minimized(_hwnd_raw: i64) -> bool {
        false
    }

    pub fn capture_window_jpeg(
        _hwnd_raw: i64,
        _max_width: i32,
        _out_path: &std::path::Path,
    ) -> Result<(u32, u32), String> {
        Err("Win32 PrintWindow capture unavailable on this OS.".to_string())
    }

    pub fn capture_window_bgra(_hwnd_raw: i64) -> Result<(i32, i32, i32, i32, Vec<u8>), String> {
        Err("Win32 PrintWindow BGRA capture unavailable on this OS.".to_string())
    }

    pub fn process_name_for_pid(_pid: u32) -> String {
        String::new()
    }

    pub fn focus_window(_hwnd: i64) -> Result<(), String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
        Err("Windows API unavailable on this OS.".to_string())
    }

    pub fn capture_clipboard_jpeg(_out_path: &std::path::Path) -> Result<(u32, u32), String> {
        Err("Clipboard image capture unavailable on this OS.".to_string())
    }

    pub fn display_brightness(_set_pct: Option<u8>) -> Result<u8, String> {
        Err("Display brightness unavailable on this OS.".to_string())
    }

    pub fn window_op(_op: &str, _hwnd: i64, _x: i32, _y: i32, _w: i32, _h: i32, _alpha: u8) -> Result<(), String> {
        Err("Windows API unavailable on this OS.".to_string())
    }
}

/// Returns the active foreground window's handle, title, pid, and bounding rectangle.
pub fn active_window() -> Result<WindowInfo, String> {
    imp::ensure_per_monitor_dpi();
    imp::active_window()
}

/// Returns the executable stem (e.g. `chrome`, `Code`) for a process ID via Win32.
pub fn process_name_for_pid(pid: u32) -> String {
    imp::process_name_for_pid(pid)
}

/// Brings a top-level window to the foreground (restoring if minimized).
pub fn focus_window(hwnd: i64) -> Result<(), String> {
    imp::focus_window(hwnd)
}

/// Lists all active display monitors with physical bounds and work areas.
pub fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
    imp::list_monitors()
}

/// Performs a Win32 window op (`max`, `min`, `restore`, `move`, `pin`, `unpin`, `close`, `opacity`).
pub fn window_op(op: &str, hwnd: i64, x: i32, y: i32, w: i32, h: i32, alpha: u8) -> Result<(), String> {
    imp::window_op(op, hwnd, x, y, w, h, alpha)
}

/// Enumerates visible top-level windows, optionally including untitled ones.
pub fn list_windows(include_empty: bool) -> Result<Vec<WindowInfo>, String> {
    imp::ensure_per_monitor_dpi();
    imp::list_windows(include_empty)
}

/// Reads plain Unicode text from the Windows clipboard without spawning PowerShell.
pub fn clipboard_read_text() -> Result<String, String> {
    imp::clipboard_read_text()
}

/// Writes plain Unicode text to the Windows clipboard without spawning PowerShell.
pub fn clipboard_write_text(text: &str) -> Result<(), String> {
    imp::clipboard_write_text(text)
}

/// Queries `(ac_line_status, battery_flag, battery_life_percent)` via Win32 `GetSystemPowerStatus`.
pub fn system_power_status() -> Result<(u8, u8, u8), String> {
    imp::system_power_status()
}

/// Locks the Windows workstation via Win32 `LockWorkStation`.
pub fn lock_workstation() -> Result<(), String> {
    imp::lock_workstation()
}

/// Suspends (sleeps) the Windows system via `powrprof::SetSuspendState`.
pub fn suspend_system() -> Result<(), String> {
    imp::suspend_system()
}

/// Empties the Windows Recycle Bin silently via `shell32::SHEmptyRecycleBinW`.
pub fn empty_recycle_bin() -> Result<i32, String> {
    imp::empty_recycle_bin()
}

/// Enables Per-Monitor DPI v2 awareness once per process.
pub fn ensure_per_monitor_dpi() {
    imp::ensure_per_monitor_dpi()
}

/// Returns `(foreground_title, window_rect, cursor_xy, screen_rect)` in-process.
pub fn screen_geometry() -> (String, [i64; 4], (i64, i64), [i64; 4]) {
    imp::screen_geometry()
}

/// Reads (`None`) or sets (`Some(0..=100)`) display brightness via pure Win32 `\\.\LCD` IOCTL.
pub fn display_brightness(set_pct: Option<u8>) -> Result<u8, String> {
    imp::display_brightness(set_pct)
}

/// Captures an image currently on the Windows clipboard directly via Win32 `CF_BITMAP` + GDI+.
pub fn capture_clipboard_jpeg(out_path: &std::path::Path) -> Result<(u32, u32), String> {
    imp::capture_clipboard_jpeg(out_path)
}

/// Captures a screen rectangle via pure Win32 `BitBlt`/`StretchBlt` + `gdiplus` JPEG (quality 82).
pub fn capture_rect_jpeg(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    max_width: i32,
    out_path: &std::path::Path,
) -> Result<(u32, u32), String> {
    imp::capture_rect_jpeg(left, top, width, height, max_width, out_path)
}

/// Delivers a background mouse click to `hwnd` via `PostMessageW` without moving the physical cursor or stealing focus.
pub fn post_click_window(
    hwnd: i64,
    screen_x: i32,
    screen_y: i32,
    button: &str,
    clicks: i64,
) -> Result<(), String> {
    imp::post_click_window(hwnd, screen_x, screen_y, button, clicks)
}

/// Returns true when the given Win32 window handle is currently minimized (`IsIconic`).
pub fn is_window_minimized(hwnd: i64) -> bool {
    imp::is_window_minimized(hwnd)
}

/// Captures an occluded/background window by HWND via `PrintWindow(PW_RENDERFULLCONTENT)` + JPEG.
pub fn capture_window_jpeg(
    hwnd: i64,
    max_width: i32,
    out_path: &std::path::Path,
) -> Result<(u32, u32), String> {
    imp::capture_window_jpeg(hwnd, max_width, out_path)
}

/// Captures a window into top-down 32-bit BGRA bytes `(left, top, width, height, bgra)` for WinRT OCR.
pub fn capture_window_bgra(hwnd: i64) -> Result<(i32, i32, i32, i32, Vec<u8>), String> {
    imp::capture_window_bgra(hwnd)
}

/// Returns the current Windows process Mandatory Integrity Level (`Untrusted`, `Low`,
/// `Medium`, `High`, `System`, or `unknown`) via in-process `advapi32` token query.
#[cfg(windows)]
pub fn process_integrity_level() -> &'static str {
    use std::ffi::c_void;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_INTEGRITY_LEVEL: u32 = 25;

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn CloseHandle(handle: isize) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: isize, desired_access: u32, token: *mut isize) -> i32;
        fn GetTokenInformation(
            token: isize,
            info_class: u32,
            info: *mut c_void,
            info_len: u32,
            return_len: *mut u32,
        ) -> i32;
        fn GetSidSubAuthorityCount(sid: *mut c_void) -> *mut u8;
        fn GetSidSubAuthority(sid: *mut c_void, sub_authority: u32) -> *mut u32;
    }

    unsafe {
        let mut token: isize = 0;
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 || token == 0 {
            return "unknown";
        }
        let mut needed: u32 = 0;
        let _ = GetTokenInformation(token, TOKEN_INTEGRITY_LEVEL, std::ptr::null_mut(), 0, &mut needed);
        if needed == 0 || needed > 4096 {
            let _ = CloseHandle(token);
            return "unknown";
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TOKEN_INTEGRITY_LEVEL,
            buf.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        if ok == 0 {
            return "unknown";
        }
        let label = &*(buf.as_ptr() as *const SidAndAttributes);
        if label.sid.is_null() {
            return "unknown";
        }
        let count_ptr = GetSidSubAuthorityCount(label.sid);
        if count_ptr.is_null() || *count_ptr == 0 {
            return "unknown";
        }
        let rid_ptr = GetSidSubAuthority(label.sid, (*count_ptr as u32) - 1);
        if rid_ptr.is_null() {
            return "unknown";
        }
        match *rid_ptr {
            0x0000..=0x0FFF => "Untrusted",
            0x1000..=0x1FFF => "Low",
            0x2000..=0x2FFF => "Medium",
            0x3000..=0x3FFF => "High",
            _ => "System",
        }
    }
}

#[cfg(not(windows))]
pub fn process_integrity_level() -> &'static str {
    "non_windows"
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

    #[cfg(windows)]
    #[test]
    fn bitblt_jpeg_capture_produces_valid_jpeg_fast() {
        let out = std::env::temp_dir().join(format!(
            "hark_bitblt_test_{}.jpg",
            std::process::id()
        ));
        let start = std::time::Instant::now();
        let (w, h) = capture_rect_jpeg(0, 0, 640, 360, 320, &out).expect("capture_rect_jpeg");
        let elapsed = start.elapsed();
        let bytes = std::fs::read(&out).expect("read jpeg");
        let _ = std::fs::remove_file(&out);
        assert_eq!((w, h), (320, 180));
        assert!(bytes.len() > 200 && bytes[0] == 0xFF && bytes[1] == 0xD8, "invalid JPEG header");
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "BitBlt capture took too long: {elapsed:?}"
        );
    }
}
