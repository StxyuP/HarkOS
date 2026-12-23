//! In-memory grayscale luma grid capture and diff percentage helpers.

use super::ensure_per_monitor_dpi;

/// Computes the percentage (0..=100) of pixels in two equal-length luma grids
/// whose intensity differs by at least `threshold` (ignores 1px focus rings & JPEG noise).
pub fn luma_diff_pct(a: &[u8], b: &[u8], threshold: u8) -> f64 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let changed = a
        .iter()
        .zip(b.iter())
        .filter(|(&x, &y)| x.abs_diff(y) >= threshold)
        .count();
    (changed as f64) * 100.0 / (n as f64)
}

/// Captures a tiny in-memory grayscale grid (`grid_w × grid_h`) straight from GDI BitBlt/StretchBlt
/// (zero temp files, zero JPEG encode/noise) for perceptual post-action verification.
#[cfg(windows)]
pub fn capture_rect_luma_grid(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    grid_w: i32,
    grid_h: i32,
) -> Result<Vec<u8>, String> {
    use std::ffi::c_void;
    const SRCCOPY: u32 = 0x00CC_0020;
    const CAPTUREBLT: u32 = 0x4000_0000;
    const HALFTONE: i32 = 4;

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
    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDC(hwnd: isize) -> isize;
        fn ReleaseDC(hwnd: isize, hdc: isize) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: isize) -> isize;
        fn DeleteDC(hdc: isize) -> i32;
        fn CreateCompatibleBitmap(hdc: isize, cx: i32, cy: i32) -> isize;
        fn DeleteObject(ho: isize) -> i32;
        fn SelectObject(hdc: isize, h: isize) -> isize;
        fn SetStretchBltMode(hdc: isize, mode: i32) -> i32;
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
        fn GetDIBits(
            hdc: isize,
            hbm: isize,
            start: u32,
            lines: u32,
            bits: *mut c_void,
            bmi: *mut BitmapInfo,
            usage: u32,
        ) -> i32;
    }
    struct DcGuard(isize);
    impl Drop for DcGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe { let _ = ReleaseDC(0, self.0); }
            }
        }
    }
    struct MemGuard(isize);
    impl Drop for MemGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe { let _ = DeleteDC(self.0); }
            }
        }
    }
    struct ObjGuard(isize);
    impl Drop for ObjGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe { let _ = DeleteObject(self.0); }
            }
        }
    }
    let gw = grid_w.clamp(8, 128);
    let gh = grid_h.clamp(8, 128);
    let src_w = width.max(1);
    let src_h = height.max(1);
    ensure_per_monitor_dpi();
    unsafe {
        let screen_dc = GetDC(0);
        if screen_dc == 0 {
            return Err("GetDC(0) returned null".to_string());
        }
        let _screen_dc = DcGuard(screen_dc);
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc == 0 {
            return Err("CreateCompatibleDC failed".to_string());
        }
        let _mem_dc = MemGuard(mem_dc);
        let hbm = CreateCompatibleBitmap(screen_dc, gw, gh);
        if hbm == 0 {
            return Err("CreateCompatibleBitmap failed".to_string());
        }
        let _hbm = ObjGuard(hbm);
        let old_obj = SelectObject(mem_dc, hbm);
        SetStretchBltMode(mem_dc, HALFTONE);
        let ok = StretchBlt(
            mem_dc,
            0,
            0,
            gw,
            gh,
            screen_dc,
            left,
            top,
            src_w,
            src_h,
            SRCCOPY | CAPTUREBLT,
        );
        SelectObject(mem_dc, old_obj);
        if ok == 0 {
            return Err("StretchBlt failed for luma grid".to_string());
        }
        let mut bi = BitmapInfo {
            bmi_header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: gw,
                bi_height: -gh, // top-down
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0, // BI_RGB
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            bmi_colors: [0],
        };
        let mut bgra = vec![0u8; (gw * gh * 4) as usize];
        let lines = GetDIBits(
            mem_dc,
            hbm,
            0,
            gh as u32,
            bgra.as_mut_ptr() as *mut c_void,
            &mut bi,
            0, // DIB_RGB_COLORS
        );
        if lines == 0 {
            return Err("GetDIBits failed".to_string());
        }
        let mut luma = Vec::with_capacity((gw * gh) as usize);
        for px in bgra.as_chunks::<4>().0 {
            // Fast integer Rec.601 luma from BGRA
            let y = ((px[2] as u32 * 77 + px[1] as u32 * 150 + px[0] as u32 * 29) >> 8) as u8;
            luma.push(y);
        }
        Ok(luma)
    }
}

#[cfg(not(windows))]
pub fn capture_rect_luma_grid(
    _left: i32,
    _top: i32,
    _width: i32,
    _height: i32,
    _grid_w: i32,
    _grid_h: i32,
) -> Result<Vec<u8>, String> {
    Err("GDI luma grid unavailable on this OS.".to_string())
}

