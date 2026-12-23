use super::*;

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

unsafe fn save_gp_bitmap_jpeg(
    gp_bmp: *mut c_void,
    out_path: &std::path::Path,
) -> Result<(), String> {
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

pub fn encode_bgra_jpeg_bytes(
    bgra: &mut [u8],
    width: i32,
    height: i32,
    quality: u32,
) -> Result<Vec<u8>, String> {
    if width <= 0 || height <= 0 {
        return Err("invalid image dimensions for JPEG encode".to_string());
    }
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if bgra.len() < expected {
        return Err("BGRA buffer shorter than width * height * 4".to_string());
    }
    ensure_gdiplus()?;
    let q = quality.clamp(10, 100);
    unsafe {
        use windows::core::Interface;
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::Com::StructuredStorage::{
            CreateStreamOnHGlobal, GetHGlobalFromStream,
        };
        use windows::Win32::System::Com::{STATFLAG_NONAME, STATSTG};

        const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;
        let mut gp_bmp: *mut c_void = std::ptr::null_mut();
        let st = GdipCreateBitmapFromScan0(
            width,
            height,
            width * 4,
            PIXEL_FORMAT_32BPP_ARGB,
            bgra.as_mut_ptr(),
            &mut gp_bmp,
        );
        if st != 0 || gp_bmp.is_null() {
            return Err(format!("GdipCreateBitmapFromScan0 failed (status {st})"));
        }
        let _gp_bmp = GpImageGuard(gp_bmp);

        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)
            .map_err(|e| format!("CreateStreamOnHGlobal failed: {e}"))?;
        let params = EncoderParameters {
            count: 1,
            parameter: [EncoderParameter {
                guid: ENCODER_QUALITY,
                number_of_values: 1,
                value_type: 4, // EncoderParameterValueTypeLong
                value: (&q as *const u32).cast::<c_void>(),
            }],
        };
        let save_status = GdipSaveImageToStream(
            gp_bmp,
            stream.as_raw(),
            &JPEG_CLSID,
            &params,
        );
        if save_status != 0 {
            return Err(format!("GdipSaveImageToStream failed (status {save_status})"));
        }

        let mut stat = STATSTG::default();
        stream
            .Stat(&mut stat, STATFLAG_NONAME)
            .map_err(|e| format!("IStream::Stat failed: {e}"))?;
        let len = stat.cbSize as usize;
        let hglobal = GetHGlobalFromStream(&stream)
            .map_err(|e| format!("GetHGlobalFromStream failed: {e}"))?;
        let ptr = GlobalLock(hglobal.0) as *const u8;
        if ptr.is_null() {
            return Err("GlobalLock failed on JPEG stream".to_string());
        }
        let bytes = std::slice::from_raw_parts(ptr, len).to_vec();
        let _ = GlobalUnlock(hglobal.0);
        Ok(bytes)
    }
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

/// Captures a clean 5ร—5 inset-interior RGB sample grid inside `rect` (skipping edge `:focus` rings).
/// Uses a single `BitBlt` + `GetDIBits` call (zero temp files, <0.2ms, catches chromatic hue shifts).
pub fn capture_interior_rgb_samples(rect: [i32; 4]) -> Result<Vec<[u8; 3]>, String> {
    let [l, t, r, b] = rect;
    let rw = r - l;
    let rh = b - t;
    if rw < 6 || rh < 6 {
        return Err("Control rect too small for interior sampling".to_string());
    }
    let ix = if rw > 12 { 4 } else { 2 };
    let iy = if rh > 12 { 4 } else { 2 };
    let il = l + ix;
    let it = t + iy;
    let w = (rw - ix * 2).max(1);
    let h = (rh - iy * 2).max(1);
    // SAFETY: All GDI handles are owned by RAII Drop guards and checked for 0.
    unsafe {
        ensure_per_monitor_dpi();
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
        let bmi = BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: w,
            bi_height: -h, // top-down DIB
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };
        let hbm = CreateDIBSection(mem_dc, &bmi, 0, &mut bits, 0, 0);
        if hbm == 0 || bits.is_null() {
            return Err("CreateDIBSection failed for interior sample".to_string());
        }
        let _hbm = GdiObjGuard(hbm);
        let old_obj = SelectObject(mem_dc, hbm);
        let ok = BitBlt(mem_dc, 0, 0, w, h, screen_dc, il, it, SRCCOPY);
        SelectObject(mem_dc, old_obj);
        if ok == 0 {
            return Err("BitBlt failed for interior sample".to_string());
        }
        let buf = std::slice::from_raw_parts(bits as *const u8, (w as usize) * (h as usize) * 4);
        let mut out = Vec::with_capacity(25);
        for yi in 0..5 {
            let y = ((((yi as f64) + 0.5) * h as f64) / 5.0).floor() as usize;
            let y = y.min((h - 1) as usize);
            for xi in 0..5 {
                let x = ((((xi as f64) + 0.5) * w as f64) / 5.0).floor() as usize;
                let x = x.min((w - 1) as usize);
                let idx = (y * (w as usize) + x) * 4;
                // BGRA -> RGB
                out.push([buf[idx + 2], buf[idx + 1], buf[idx]]);
            }
        }
        Ok(out)
    }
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
    capture_rect_jpeg_annotated(left, top, width, height, max_width, &[], out_path)
}

/// Captures a screen rectangle directly to in-memory JPEG bytes (quality 82) with zero temp-file I/O.
pub fn capture_rect_jpeg_bytes(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    max_width: i32,
) -> Result<(u32, u32, Vec<u8>), String> {
    ensure_per_monitor_dpi();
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
    let redact_rects = crate::privacy_mask::active_redaction_rects(left, top, src_w, src_h, dst_w, dst_h);
    if dst_w == src_w && dst_h == src_h {
        if let Ok(mut bgra) = crate::win_com::capture_rect_dxgi_bgra(left, top, src_w, src_h) {
            crate::privacy_mask::redact_bgra_buffer(&mut bgra, src_w as usize, src_h as usize, &redact_rects);
            if let Ok(jpg) = encode_bgra_jpeg_bytes(&mut bgra, src_w, src_h, 82) {
                return Ok((dst_w as u32, dst_h as u32, jpg));
            }
        }
    }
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
        let bmi = BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: dst_w,
            bi_height: -dst_h,
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(mem_dc, &bmi, 0, &mut bits, 0, 0);
        if hbm == 0 || bits.is_null() {
            return Err("CreateDIBSection failed".to_string());
        }
        let _hbm = GdiObjGuard(hbm);
        let old_obj = SelectObject(mem_dc, hbm);
        let blt_ok = if dst_w == src_w && dst_h == src_h {
            BitBlt(mem_dc, 0, 0, dst_w, dst_h, screen_dc, left, top, SRCCOPY | CAPTUREBLT)
        } else {
            SetStretchBltMode(mem_dc, HALFTONE);
            SetBrushOrgEx(mem_dc, 0, 0, std::ptr::null_mut());
            StretchBlt(mem_dc, 0, 0, dst_w, dst_h, screen_dc, left, top, src_w, src_h, SRCCOPY | CAPTUREBLT)
        };
        if blt_ok != 0 {
            for r in &redact_rects {
                let _ = PatBlt(mem_dc, r.x, r.y, r.w, r.h, BLACKNESS);
            }
        }
        SelectObject(mem_dc, old_obj);
        if blt_ok == 0 {
            return Err("BitBlt/StretchBlt failed".to_string());
        }
        let byte_len = (dst_w as usize).saturating_mul(dst_h as usize).saturating_mul(4);
        let mut bgra = std::slice::from_raw_parts(bits.cast::<u8>(), byte_len).to_vec();
        for px in bgra.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        let jpg = encode_bgra_jpeg_bytes(&mut bgra, dst_w, dst_h, 82)?;
        Ok((dst_w as u32, dst_h as u32, jpg))
    }
}

/// Captures the primary monitor downscaled to `max_width` as top-down privacy-redacted BGRA.
pub fn capture_primary_scaled_bgra(max_width: i32) -> Result<(usize, usize, Vec<u8>), String> {
    ensure_per_monitor_dpi();
    let privacy_on = crate::privacy_mask::is_enabled();
    let windows_list = if privacy_on {
        Some(crate::win32_native::list_windows(false)?)
    } else {
        None
    };
    unsafe {
        let screen_dc = GetDC(0);
        if screen_dc == 0 {
            return Err("GetDC(0) returned null".to_string());
        }
        let _screen_dc = ScreenDcGuard(screen_dc);
        let src_w = GetSystemMetrics(0).max(1);
        let src_h = GetSystemMetrics(1).max(1);
        let (dst_w, dst_h) = if max_width > 0 && src_w > max_width {
            let sh = ((src_h as f64) * (max_width as f64 / src_w as f64))
                .floor()
                .max(1.0) as i32;
            (max_width, sh)
        } else {
            (src_w, src_h)
        };
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc == 0 {
            return Err("CreateCompatibleDC failed".to_string());
        }
        let _mem_dc = MemDcGuard(mem_dc);
        let bmi = BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: dst_w,
            bi_height: -dst_h, // top-down BGRA
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(mem_dc, &bmi, 0, &mut bits, 0, 0);
        if hbm == 0 || bits.is_null() {
            return Err("CreateDIBSection failed".to_string());
        }
        let _hbm = GdiObjGuard(hbm);
        let old = SelectObject(mem_dc, hbm);
        let blt_ok = if dst_w == src_w && dst_h == src_h {
            BitBlt(mem_dc, 0, 0, dst_w, dst_h, screen_dc, 0, 0, SRCCOPY | CAPTUREBLT)
        } else {
            SetStretchBltMode(mem_dc, HALFTONE);
            SetBrushOrgEx(mem_dc, 0, 0, std::ptr::null_mut());
            StretchBlt(
                mem_dc, 0, 0, dst_w, dst_h, screen_dc, 0, 0, src_w, src_h, SRCCOPY | CAPTUREBLT,
            )
        };
        if blt_ok != 0 {
            if let Some(ref wins) = windows_list {
                let extra = crate::privacy_mask::load_user_patterns();
                let allow = crate::privacy_mask::load_allow_patterns();
                let rects = crate::privacy_mask::compute_redaction_rects(
                    wins, &extra, &allow, 0, 0, src_w, src_h, dst_w, dst_h,
                );
                for r in &rects {
                    let _ = PatBlt(mem_dc, r.x, r.y, r.w, r.h, BLACKNESS);
                }
            }
        }
        SelectObject(mem_dc, old);
        if blt_ok == 0 {
            return Err("BitBlt/StretchBlt failed".to_string());
        }
        let byte_len = (dst_w as usize).saturating_mul(dst_h as usize).saturating_mul(4);
        let mut out = std::slice::from_raw_parts(bits as *const u8, byte_len).to_vec();
        for px in out.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        Ok((dst_w as usize, dst_h as usize, out))
    }
}

/// Captures a screen rectangle and optionally overlays Set-of-Mark (`SoM`) numbered badges
/// directly on the memory DC after privacy redaction (zero external crates, zero re-encode loss).
pub fn capture_rect_jpeg_annotated(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    max_width: i32,
    marks: &[super::super::SomBox],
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

    // Optional GPU-accelerated DXGI Desktop Duplication fast-path for 1:1 unannotated captures.
    if marks.is_empty() && dst_w == src_w && dst_h == src_h {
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
            if !marks.is_empty() {
                draw_som_marks(mem_dc, left, top, src_w, src_h, dst_w, dst_h, marks, &redact_rects);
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

/// Draws high-contrast Set-of-Mark (`SoM`) boxes and numbered pill tags directly onto `mem_dc`.
/// Skips any mark whose center lies inside a `privacy_mask` redaction rectangle.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_som_marks(
    mem_dc: isize,
    left: i32,
    top: i32,
    src_w: i32,
    src_h: i32,
    dst_w: i32,
    dst_h: i32,
    marks: &[super::super::SomBox],
    redact_rects: &[crate::privacy_mask::RedactRect],
) {
    const PS_SOLID: i32 = 0;
    const HOLLOW_BRUSH: i32 = 5;
    const TRANSPARENT: i32 = 1;
    const FW_BOLD: i32 = 700;
    // COLORREF = 0x00BBGGRR (crimson, royal blue, teal, amber)
    const PALETTE: [u32; 4] = [0x0035_39E5, 0x00E5_881E, 0x007B_8900, 0x0000_8CFB];
    let sx = dst_w as f64 / src_w.max(1) as f64;
    let sy = dst_h as f64 / src_h.max(1) as f64;
    let mut face: Vec<u16> = "Segoe UI".encode_utf16().collect();
    face.push(0);
    let font = CreateFontW(-13, 0, 0, 0, FW_BOLD, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
    let _font_guard = (font != 0).then(|| GdiObjGuard(font));
    let prev_font = if font != 0 { SelectObject(mem_dc, font) } else { 0 };
    let prev_bk = SetBkMode(mem_dc, TRANSPARENT);
    let prev_tc = SetTextColor(mem_dc, 0x00FF_FFFF);
    let hollow = GetStockObject(HOLLOW_BRUSH);

    for m in marks {
        let x1 = (((m.rect[0] - left) as f64) * sx).round() as i32;
        let y1 = (((m.rect[1] - top) as f64) * sy).round() as i32;
        let x2 = (((m.rect[2] - left) as f64) * sx).round() as i32;
        let y2 = (((m.rect[3] - top) as f64) * sy).round() as i32;
        let l = x1.clamp(0, (dst_w - 2).max(0));
        let t = y1.clamp(0, (dst_h - 2).max(0));
        let r = x2.clamp(l + 2, dst_w.max(l + 2));
        let b = y2.clamp(t + 2, dst_h.max(t + 2));
        let cx = (l + r) / 2;
        let cy = (t + b) / 2;
        if redact_rects
            .iter()
            .any(|rr| cx >= rr.x && cx <= rr.x + rr.w && cy >= rr.y && cy <= rr.y + rr.h)
        {
            continue;
        }
        let color = PALETTE[(m.id as usize) % PALETTE.len()];
        let pen = CreatePen(PS_SOLID, 2, color);
        let brush = CreateSolidBrush(color);
        if pen != 0 {
            let _pg = GdiObjGuard(pen);
            let old_p = SelectObject(mem_dc, pen);
            let old_b = SelectObject(mem_dc, hollow);
            let _ = Rectangle(mem_dc, l, t, r, b);
            SelectObject(mem_dc, old_b);
            SelectObject(mem_dc, old_p);
        }
        if brush != 0 {
            let _bg = GdiObjGuard(brush);
            let label = m.id.to_string();
            let tag_w = (label.len() as i32 * 8 + 8).max(18);
            let tag_h = 16;
            let tl = l.clamp(0, (dst_w - tag_w).max(0));
            // Place badge just above the box border when headroom allows so button text stays readable.
            let tt = if t >= tag_h { t - tag_h } else { (t + 1).clamp(0, (dst_h - tag_h).max(0)) };
            let old_p = SelectObject(mem_dc, pen);
            let old_b = SelectObject(mem_dc, brush);
            let _ = Rectangle(mem_dc, tl, tt, (tl + tag_w).min(dst_w), (tt + tag_h).min(dst_h));
            SelectObject(mem_dc, old_b);
            SelectObject(mem_dc, old_p);
            let wide: Vec<u16> = label.encode_utf16().collect();
            let tx = tl + ((tag_w - label.len() as i32 * 7).max(2) / 2);
            let _ = TextOutW(mem_dc, tx, tt + 1, wide.as_ptr(), wide.len() as i32);
        }
    }
    SetTextColor(mem_dc, prev_tc);
    SetBkMode(mem_dc, prev_bk);
    if prev_font != 0 {
        SelectObject(mem_dc, prev_font);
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
            .as_chunks::<4>()
            .0
            .iter()
            .step_by(stride_px)
            .any(|px| px[0] != 0 || px[1] != 0 || px[2] != 0);
        if !non_black {
            return Err("Target window rendered a blank frame (minimized or GPU-occluded).".to_string());
        }
        for px in bgra.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        Ok((r.left, r.top, w, h, bgra))
    }
}
