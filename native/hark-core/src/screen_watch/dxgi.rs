//! Windows DXGI Desktop Duplication loop and privacy-masked JPEG staging encoder.

use super::gate::{
    downscale_bgra, frame_hash_fnv1a, LatestFrameSlot, PendingScreenFrame, ScreenActivityTracker,
    ScreenStreamConfig, ScreenStreamGate, ScreenStreamMode, ScreenStreamTelemetry,
    DEFAULT_STREAM_JPEG_QUALITY,
};
use super::{
    store_change, summarize_dirty_rects_with_min, ScreenChange, MIN_CHANGE_PCT,
    MIN_CHANGE_PCT_ACTIVE,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
        let extra = crate::privacy_mask::load_user_patterns();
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
        let dbg = std::env::var("HARK_SCREEN_WATCH_DEBUG").is_ok_and(|v| v == "1");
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
            if dbg { eprintln!("[dxgi] D3D11CreateDevice failed: {:?}", ok.err()); }
            run_gdi_fallback_loop(stop, debounce, stream, on_change, dbg);
            return;
        }
        let Some(dev) = device else {
            run_gdi_fallback_loop(stop, debounce, stream, on_change, dbg);
            return;
        };
        let Some(d3d_ctx) = ctx else {
            run_gdi_fallback_loop(stop, debounce, stream, on_change, dbg);
            return;
        };
        let Ok(dxgi_dev) = dev.cast::<IDXGIDevice>() else {
            run_gdi_fallback_loop(stop, debounce, stream, on_change, dbg);
            return;
        };
        let Ok(adapter) = dxgi_dev.GetAdapter() else {
            run_gdi_fallback_loop(stop, debounce, stream, on_change, dbg);
            return;
        };
        let Ok(output) = adapter.EnumOutputs(0) else {
            run_gdi_fallback_loop(stop, debounce, stream, on_change, dbg);
            return;
        };
        #[link(name = "user32")]
        extern "system" {
            fn GetSystemMetrics(n_index: i32) -> i32;
        }
        crate::win32_native::ensure_per_monitor_dpi();
        let sw = GetSystemMetrics(0).max(1);
        let sh = GetSystemMetrics(1).max(1);
        let Ok(output1) = output.cast::<IDXGIOutput1>() else {
            run_gdi_fallback_loop(stop, debounce, stream, on_change, dbg);
            return;
        };
        let dupl = match output1.DuplicateOutput(&dev) {
            Ok(d) => d,
            Err(e) => {
                if dbg { eprintln!("[dxgi] DuplicateOutput failed ({e:?}); falling back to GDI StretchBlt watcher"); }
                run_gdi_fallback_loop(stop, debounce, stream, on_change, dbg);
                return;
            }
        };
        if dbg { eprintln!("[dxgi] started sw={sw} sh={sh}"); }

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
                    if dbg { eprintln!("[dxgi] AcquireNextFrame exited hr=0x{code:08x}"); }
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
                            let min_pct = match stream.as_ref() {
                                Some(s)
                                    if s.activity.is_user_active(s.cfg.active_user_window)
                                        || s.activity.is_tool_active(s.cfg.active_tool_window) =>
                                {
                                    MIN_CHANGE_PCT_ACTIVE
                                }
                                _ => MIN_CHANGE_PCT,
                            };
                            if let Some(change) =
                                summarize_dirty_rects_with_min(&raw_rects, sw, sh, &win_title, min_pct)
                            {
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
                                                        if dbg { eprintln!("[dxgi] staged dirty={}x{} win='{}' pct={:.2}", fw, fh, change.window, change.pct); }
                                                    }
                                                } else if dbg {
                                                    eprintln!("[dxgi] skipped unsupported format={}", desc.Format.0);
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

/// Computes `(changed_pct, union_rect)` between two equal-sized BGRA frames (sampled every 4px).
#[cfg(windows)]
fn bgra_diff_summary(prev: &[u8], cur: &[u8], w: usize, h: usize) -> (f64, [i32; 4]) {
    let mut changed: u64 = 0;
    let mut total: u64 = 0;
    let (mut ul, mut ut, mut ur, mut ub) = (w as i32, h as i32, 0i32, 0i32);
    let step = 4usize;
    let mut y = 0usize;
    while y < h {
        let mut x = 0usize;
        while x < w {
            let i = (y * w + x) * 4;
            let diff = (prev[i] as i32 - cur[i] as i32).abs()
                + (prev[i + 1] as i32 - cur[i + 1] as i32).abs()
                + (prev[i + 2] as i32 - cur[i + 2] as i32).abs();
            total += 1;
            if diff >= 24 {
                changed += 1;
                let xi = x as i32;
                let yi = y as i32;
                if xi < ul { ul = xi; }
                if yi < ut { ut = yi; }
                if xi > ur { ur = xi; }
                if yi > ub { ub = yi; }
            }
            x += step;
        }
        y += step;
    }
    if total == 0 || changed == 0 {
        return (0.0, [0, 0, 0, 0]);
    }
    ((changed as f64) * 100.0 / (total as f64), [ul, ut, ur.max(ul + 1), ub.max(ut + 1)])
}

/// Lightweight GDI `StretchBlt` fallback watcher used when DXGI `DuplicateOutput` returns `E_ACCESSDENIED` or fails.
#[cfg(windows)]
fn run_gdi_fallback_loop(
    stop: Arc<std::sync::atomic::AtomicBool>,
    debounce: Duration,
    mut stream: Option<WatchStreamContext>,
    mut on_change: impl FnMut(ScreenChange),
    dbg: bool,
) {
    let max_width = stream
        .as_ref()
        .map(|s| s.cfg.max_width as i32)
        .unwrap_or(1024);
    let mut prev_bgra: Option<(usize, usize, Vec<u8>)> = None;
    let mut last_hash: Option<u64> = None;
    let mut last_emit = Instant::now() - debounce;
    let mut gate = stream.as_ref().map(|s| {
        let mut g = ScreenStreamGate::new(s.cfg.clone());
        g.telemetry = Arc::clone(&s.telemetry);
        if !s.initial_window.trim().is_empty() {
            g.mark_window_emitted(&s.initial_window);
        }
        g
    });
    if dbg {
        eprintln!("[gdi-watch] started max_width={max_width}");
    }

    while !stop.load(Ordering::Relaxed) {
        let win_title = crate::win32_native::active_window()
            .map(|w| w.title)
            .unwrap_or_default();
        if !win_title.to_lowercase().contains("harkos")
            && !crate::privacy_mask::is_window_title_excluded(&win_title)
        {
            match crate::win32_native::capture_primary_scaled_bgra(max_width) {
                Ok((dw, dh, mut bgra)) => {
                    let t0 = Instant::now();
                    let active = stream.as_ref().is_some_and(|s| {
                        s.activity.is_user_active(s.cfg.active_user_window)
                            || s.activity.is_tool_active(s.cfg.active_tool_window)
                    });
                    let min_pct = if active { MIN_CHANGE_PCT_ACTIVE } else { MIN_CHANGE_PCT };
                    let (pct, rect) = match prev_bgra.as_ref() {
                        Some((pw, ph, prev)) if *pw == dw && *ph == dh => {
                            bgra_diff_summary(prev, &bgra, dw, dh)
                        }
                        // Initial snapshot counts as a full-frame baseline so the model sees the screen immediately.
                        _ => (100.0, [0, 0, dw as i32, dh as i32]),
                    };
                    if pct >= min_pct {
                        let ch = ScreenChange {
                            pct,
                            union_rect: rect,
                            region: super::classify_region(rect, dw as i32, dh as i32),
                            window: crate::cap_chars(win_title.trim(), 80),
                            rects_count: 1,
                        };
                        let now = Instant::now();
                        if last_emit.elapsed() >= debounce && prev_bgra.is_some() {
                            last_emit = now;
                            store_change(ch.clone());
                            on_change(ch.clone());
                        }
                        if let (Some(ref mut s), Some(ref mut g)) = (&mut stream, &mut gate) {
                            if g.cfg.mode != ScreenStreamMode::Off {
                                if active {
                                    g.note_user_activity(now);
                                }
                                g.record_dirty(now, &ch.window);
                                let hash = frame_hash_fnv1a(&bgra);
                                let window_switched = !ch.window.is_empty()
                                    && prev_bgra.is_some()
                                    && g.should_capture(now, &ch.window);
                                let ready_initial = prev_bgra.is_none();
                                let cooldown_ok = ready_initial || window_switched || last_hash != Some(hash);
                                if cooldown_ok && last_hash != Some(hash) && (ready_initial || g.should_capture(now + g.cfg.settle, &ch.window)) {
                                    if let Ok(jpeg) = crate::win32_native::encode_bgra_jpeg_bytes(
                                        &mut bgra,
                                        dw as i32,
                                        dh as i32,
                                        DEFAULT_STREAM_JPEG_QUALITY,
                                    ) {
                                        let enc_ms = t0.elapsed().as_millis() as u64;
                                        s.telemetry.last_encode_ms.store(enc_ms, Ordering::Relaxed);
                                        let [l, t, r, b] = ch.union_rect;
                                        let ctx_line = format!(
                                            "[Passive screen frame: {:.0}% {} [{l},{t},{r},{b}] in '{}']",
                                            ch.pct.round(),
                                            ch.region,
                                            ch.window
                                        );
                                        let jlen = jpeg.len();
                                        s.slot.publish(PendingScreenFrame {
                                            jpeg,
                                            context_line: ctx_line,
                                            frame_hash: hash,
                                        });
                                        last_hash = Some(hash);
                                        g.mark_frame_emitted(now);
                                        g.mark_window_emitted(&ch.window);
                                        if dbg {
                                            eprintln!("[gdi-watch] published {} bytes ({dw}x{dh}) pct={:.2} enc={enc_ms}ms win='{}'", jlen, ch.pct, ch.window);
                                        }
                                    }
                                } else if last_hash == Some(hash) {
                                    s.telemetry.frames_skipped_hash.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                        prev_bgra = Some((dw, dh, bgra));
                    }
                }
                Err(e) => {
                    if let Some(ref s) = stream {
                        s.telemetry.frames_skipped_privacy.fetch_add(1, Ordering::Relaxed);
                    }
                    if dbg {
                        eprintln!("[gdi-watch] capture skipped: {e}");
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(450));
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

