use super::*;

// -----------------------------------------------------------------------
// 5. DXGI Desktop Duplication (GPU-accelerated capture with GDI fallback)
//    Automatically returns Err on CPU-only/iGPU/RDP/negative-origin rects
//    so callers transparently fall back to Win32 GDI BitBlt.
// -----------------------------------------------------------------------

/// Session-wide circuit-breaker: if DXGI hardware duplication is unsupported on this host
/// (e.g. CPU-only / iGPU / RDP), skip immediately in 0ns on subsequent captures.
static DXGI_DISABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn capture_rect_dxgi_bgra(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>, String> {
    if DXGI_DISABLED.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("DXGI disabled on this host (using GDI fast-path).".to_string());
    }
    if w <= 0 || h <= 0 || x < 0 || y < 0 {
        return Err("DXGI fast-path applies to primary monitor non-negative rects.".to_string());
    }
    unsafe {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        if let Err(e) = D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            windows::Win32::Foundation::HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        ) {
            DXGI_DISABLED.store(true, std::sync::atomic::Ordering::Relaxed);
            return Err(format!("D3D11CreateDevice unavailable: {e}"));
        }
        let device = device.ok_or_else(|| "D3D11 device missing".to_string())?;
        let context = context.ok_or_else(|| "D3D11 context missing".to_string())?;

        let dxgi_dev: IDXGIDevice = device
            .cast()
            .map_err(|e| format!("IDXGIDevice cast failed: {e}"))?;
        let adapter = match dxgi_dev.GetAdapter() {
            Ok(a) => a,
            Err(e) => {
                DXGI_DISABLED.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(format!("DXGI GetAdapter failed: {e}"));
            }
        };
        let output = match adapter.EnumOutputs(0) {
            Ok(o) => o,
            Err(e) => {
                DXGI_DISABLED.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(format!("DXGI EnumOutputs(0) failed: {e}"));
            }
        };
        let output1: IDXGIOutput1 = output
            .cast()
            .map_err(|e| format!("IDXGIOutput1 cast failed: {e}"))?;
        let dupl = match output1.DuplicateOutput(&device) {
            Ok(d) => d,
            Err(e) => {
                DXGI_DISABLED.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(format!("DuplicateOutput unavailable: {e}"));
            }
        };

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // 16ms (~1 frame at 60Hz) so idle desktops fall back to GDI without noticeable delay.
        dupl.AcquireNextFrame(16, &mut frame_info, &mut resource)
            .map_err(|e| format!("AcquireNextFrame skipped: {e}"))?;
        if frame_info.LastPresentTime == 0 && frame_info.AccumulatedFrames == 0 {
            let _ = dupl.ReleaseFrame();
            return Err("DXGI initial frame empty โ€” using GDI.".to_string());
        }
        let res = resource.ok_or_else(|| {
            let _ = dupl.ReleaseFrame();
            "DXGI frame resource empty".to_string()
        })?;
        let tex: ID3D11Texture2D = res.cast().map_err(|e| {
            let _ = dupl.ReleaseFrame();
            format!("DXGI texture cast failed: {e}")
        })?;

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut desc);
        // Only copy 32bpp BGRA (`DXGI_FORMAT_B8G8R8A8_UNORM = 87`); fall back to GDI on HDR/10-bit surfaces.
        if desc.Format.0 != 87 {
            let _ = dupl.ReleaseFrame();
            return Err(format!("Unsupported DXGI surface format ({}) โ€” using GDI.", desc.Format.0));
        }
        let ux = x as u32;
        let uy = y as u32;
        let uw = w as u32;
        let uh = h as u32;
        if ux.saturating_add(uw) > desc.Width || uy.saturating_add(uh) > desc.Height {
            let _ = dupl.ReleaseFrame();
            return Err("Rect extends outside DXGI primary output.".to_string());
        }

        let mut staging_desc = desc;
        staging_desc.Usage = D3D11_USAGE_STAGING;
        staging_desc.BindFlags = 0;
        staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        staging_desc.MiscFlags = 0;

        let mut staging: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&staging_desc, None, Some(&mut staging))
            .map_err(|e| {
                let _ = dupl.ReleaseFrame();
                format!("CreateTexture2D staging failed: {e}")
            })?;
        let staging = staging.ok_or_else(|| {
            let _ = dupl.ReleaseFrame();
            "Staging texture missing".to_string()
        })?;

        context.CopyResource(&staging, &tex);
        let _ = dupl.ReleaseFrame();

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| format!("Staging Map failed: {e}"))?;

        let row_pitch = mapped.RowPitch as usize;
        let min_row_bytes = (ux as usize).saturating_add(uw as usize).saturating_mul(4);
        if row_pitch < min_row_bytes {
            context.Unmap(&staging, 0);
            return Err("DXGI row pitch smaller than requested rect.".to_string());
        }
        let src_ptr = mapped.pData as *const u8;
        let mut out = vec![0u8; (uw as usize) * (uh as usize) * 4];
        if !src_ptr.is_null() {
            for row in 0..(uh as usize) {
                let src_off = (uy as usize + row) * row_pitch + (ux as usize) * 4;
                let dst_off = row * (uw as usize) * 4;
                let src_slice =
                    std::slice::from_raw_parts(src_ptr.add(src_off), (uw as usize) * 4);
                out[dst_off..dst_off + (uw as usize) * 4].copy_from_slice(src_slice);
            }
        }
        context.Unmap(&staging, 0);
        let mut has_non_black = false;
        for px in out.as_chunks_mut::<4>().0 {
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                has_non_black = true;
            }
            px[3] = 255;
        }
        if !has_non_black {
            return Err("DXGI returned blank black frame โ€” using GDI.".to_string());
        }
        let _ = std::ptr::null::<c_void>();
        Ok(out)
    }
}
