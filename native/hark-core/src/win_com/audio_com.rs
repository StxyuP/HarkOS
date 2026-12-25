use super::*;

// -----------------------------------------------------------------------
// 1. COM Core Audio (WASAPI): Master & Per-App Volume / Mute
// -----------------------------------------------------------------------

fn default_render_device() -> Result<IMMDevice, String> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator failed: {e}"))?;
        enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .map_err(|e| format!("GetDefaultAudioEndpoint failed: {e}"))
    }
}

pub fn audio_master_op(pct: i64, mute_mode: i64) -> Result<(i64, bool), String> {
    let _com = ComGuard::init();
    let dev = default_render_device()?;
    unsafe {
        let vol: IAudioEndpointVolume = dev
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("IAudioEndpointVolume activate failed: {e}"))?;
        let ctx = GUID::zeroed();
        if pct >= 0 {
            let scalar = (pct.clamp(0, 100) as f32) / 100.0;
            vol.SetMasterVolumeLevelScalar(scalar, &ctx)
                .map_err(|e| format!("SetMasterVolumeLevelScalar failed: {e}"))?;
        }
        let mut muted = vol
            .GetMute()
            .map_err(|e| format!("GetMute failed: {e}"))?
            .as_bool();
        match mute_mode {
            1 => {
                vol.SetMute(true, &ctx)
                    .map_err(|e| format!("SetMute(true) failed: {e}"))?;
                muted = true;
            }
            0 => {
                vol.SetMute(false, &ctx)
                    .map_err(|e| format!("SetMute(false) failed: {e}"))?;
                muted = false;
            }
            2 => {
                muted = !muted;
                vol.SetMute(muted, &ctx)
                    .map_err(|e| format!("SetMute(toggle) failed: {e}"))?;
            }
            _ => {}
        }
        let level = vol
            .GetMasterVolumeLevelScalar()
            .map_err(|e| format!("GetMasterVolumeLevelScalar failed: {e}"))?;
        Ok(((level * 100.0).round() as i64, muted))
    }
}

pub fn audio_app_op(app: &str, pct: i64, mute_mode: i64) -> Result<(i64, i64, bool), String> {
    let _com = ComGuard::init();
    let dev = default_render_device()?;
    let needle = app.trim().to_ascii_lowercase().replace(".exe", "");
    if needle.is_empty() {
        return Err("Empty app name".to_string());
    }
    unsafe {
        let mgr: IAudioSessionManager2 = dev
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("IAudioSessionManager2 activate failed: {e}"))?;
        let en = mgr
            .GetSessionEnumerator()
            .map_err(|e| format!("GetSessionEnumerator failed: {e}"))?;
        let count = en
            .GetCount()
            .map_err(|e| format!("GetCount failed: {e}"))?;
        let ctx = GUID::zeroed();
        let mut matched: i64 = 0;
        let mut last_pct: i64 = -1;
        let mut last_mute = false;

        for i in 0..count {
            let Ok(ctl) = en.GetSession(i) else { continue };
            let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(pid) = ctl2.GetProcessId() else {
                continue;
            };
            if pid == 0 {
                continue;
            }
            let pname = crate::win32_native::process_name_for_pid(pid)
                .to_ascii_lowercase();
            if pname.is_empty() || !pname.contains(&needle) {
                continue;
            }
            let Ok(sav) = ctl.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            matched += 1;
            if pct >= 0 {
                let scalar = (pct.clamp(0, 100) as f32) / 100.0;
                let _ = sav.SetMasterVolume(scalar, &ctx);
            }
            let mut m = sav.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            match mute_mode {
                1 => {
                    let _ = sav.SetMute(true, &ctx);
                    m = true;
                }
                0 => {
                    let _ = sav.SetMute(false, &ctx);
                    m = false;
                }
                2 => {
                    m = !m;
                    let _ = sav.SetMute(m, &ctx);
                }
                _ => {}
            }
            let lv = sav.GetMasterVolume().unwrap_or(0.0);
            last_pct = (lv * 100.0).round() as i64;
            last_mute = m;
        }
        Ok((matched, last_pct, last_mute))
    }
}

// -----------------------------------------------------------------------
// 6. COM Core Audio Auto-Ducking (ducks other apps while HarkOS speaks)
// -----------------------------------------------------------------------

pub fn duck_sessions_collect(exclude_pid: u32, scale: f32) -> Vec<(u32, f32)> {
    let _com = ComGuard::init();
    let Ok(dev) = default_render_device() else {
        return Vec::new();
    };
    let scale = scale.clamp(0.05, 0.95);
    let mut by_pid: std::collections::HashMap<u32, f32> = std::collections::HashMap::new();
    unsafe {
        let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
            return Vec::new();
        };
        let Ok(en) = mgr.GetSessionEnumerator() else {
            return Vec::new();
        };
        let count = en.GetCount().unwrap_or(0);
        let ctx = GUID::zeroed();
        for i in 0..count {
            let Ok(ctl) = en.GetSession(i) else { continue };
            let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(pid) = ctl2.GetProcessId() else {
                continue;
            };
            if pid == 0 || pid == exclude_pid {
                continue;
            }
            let Ok(sav) = ctl.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            if sav.GetMute().map(|b| b.as_bool()).unwrap_or(false) {
                continue;
            }
            let Ok(orig) = sav.GetMasterVolume() else {
                continue;
            };
            if orig <= 0.05 {
                continue;
            }
            let target = (orig * scale).clamp(0.05, orig);
            if sav.SetMasterVolume(target, &ctx).is_ok() {
                // Preserve the highest pre-duck volume if a browser owns multiple sessions under one PID.
                by_pid
                    .entry(pid)
                    .and_modify(|v| { if orig > *v { *v = orig; } })
                    .or_insert(orig);
            }
        }
    }
    by_pid.into_iter().collect()
}

pub fn restore_ducked_sessions(saved: &[(u32, f32)]) {
    if saved.is_empty() {
        return;
    }
    let _com = ComGuard::init();
    let Ok(dev) = default_render_device() else {
        return;
    };
    unsafe {
        let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
            return;
        };
        let Ok(en) = mgr.GetSessionEnumerator() else {
            return;
        };
        let count = en.GetCount().unwrap_or(0);
        let ctx = GUID::zeroed();
        for i in 0..count {
            let Ok(ctl) = en.GetSession(i) else { continue };
            let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(pid) = ctl2.GetProcessId() else {
                continue;
            };
            if let Some(&(_, orig)) = saved.iter().find(|&&(p, _)| p == pid) {
                if let Ok(sav) = ctl.cast::<ISimpleAudioVolume>() {
                    let _ = sav.SetMasterVolume(orig.clamp(0.0, 1.0), &ctx);
                }
            }
        }
    }
}

pub fn capture_system_audio_wasapi_wav(
    duration_secs: f64,
    out_path: &std::path::Path,
) -> Result<u64, String> {
    let dur = duration_secs.clamp(0.5, 60.0);
    let _hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("WASAPI MMDeviceEnumerator failed: {e}"))?;
        let device: IMMDevice = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| format!("No default audio render device: {e}"))?;
        let audio_client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("IAudioClient activate failed: {e}"))?;
        let fmt_ptr: *mut WAVEFORMATEX = audio_client
            .GetMixFormat()
            .map_err(|e| format!("GetMixFormat failed: {e}"))?;
        if fmt_ptr.is_null() {
            return Err("GetMixFormat returned null.".to_string());
        }
        let fmt = *fmt_ptr;
        let channels = fmt.nChannels.max(1) as usize;
        let src_rate = fmt.nSamplesPerSec.max(8_000);
        let bits = fmt.wBitsPerSample;
        let block_align = (fmt.nBlockAlign as usize).max(channels * (bits as usize / 8).max(1));
        // WAVE_FORMAT_IEEE_FLOAT = 3, WAVE_FORMAT_PCM = 1, WAVE_FORMAT_EXTENSIBLE = 0xFFFE
        let is_float = if fmt.wFormatTag == 3 {
            true
        } else if fmt.wFormatTag == 0xFFFE && fmt.cbSize >= 22 {
            let raw = fmt_ptr as *const u8;
            // SubFormat GUID starts at offset 24 (sizeof(WAVEFORMATEX)=18 + samples(2) + channelMask(4))
            let sub_tag = u32::from_le_bytes([
                *raw.add(24),
                *raw.add(25),
                *raw.add(26),
                *raw.add(27),
            ]);
            sub_tag == 3
        } else {
            false
        };

        let init_res = audio_client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            10_000_000,
            0,
            fmt_ptr,
            None,
        );
        CoTaskMemFree(Some(fmt_ptr as *const c_void));
        init_res.map_err(|e| format!("WASAPI loopback Initialize failed: {e}"))?;

        let capture: IAudioCaptureClient = audio_client
            .GetService()
            .map_err(|e| format!("IAudioCaptureClient GetService failed: {e}"))?;
        audio_client
            .Start()
            .map_err(|e| format!("WASAPI loopback Start failed: {e}"))?;

        let target_src_frames = ((src_rate as f64) * dur).ceil() as usize;
        let mut mono_f32: Vec<f32> = Vec::with_capacity(target_src_frames);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(dur + 0.25);

        while std::time::Instant::now() < deadline && mono_f32.len() < target_src_frames {
            let mut pkt_len = capture.GetNextPacketSize().unwrap_or(0);
            if pkt_len == 0 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
            while pkt_len > 0 && mono_f32.len() < target_src_frames {
                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut frames_read: u32 = 0;
                let mut flags: u32 = 0;
                if capture
                    .GetBuffer(&mut data_ptr, &mut frames_read, &mut flags, None, None)
                    .is_err()
                {
                    break;
                }
                let silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null();
                let take = (frames_read as usize).min(target_src_frames - mono_f32.len());
                if silent {
                    mono_f32.resize(mono_f32.len() + take, 0.0);
                } else {
                    for f in 0..take {
                        let base = data_ptr.add(f * block_align);
                        let mut sum = 0.0f32;
                        for c in 0..channels {
                            let sample = if is_float && bits == 32 {
                                let b = std::slice::from_raw_parts(base.add(c * 4), 4);
                                f32::from_le_bytes([b[0], b[1], b[2], b[3]])
                            } else if bits == 16 {
                                let b = std::slice::from_raw_parts(base.add(c * 2), 2);
                                i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0
                            } else {
                                0.0
                            };
                            sum += sample;
                        }
                        mono_f32.push((sum / channels as f32).clamp(-1.0, 1.0));
                    }
                }
                let _ = capture.ReleaseBuffer(frames_read);
                pkt_len = capture.GetNextPacketSize().unwrap_or(0);
            }
        }
        let _ = audio_client.Stop();

        if mono_f32.is_empty() {
            // Shared WASAPI loopback emits no packets when the render endpoint is completely idle.
            mono_f32.resize(((src_rate as f64) * dur.min(1.0)).ceil() as usize, 0.0);
        }

        // Linear resample to 16 kHz mono PCM16.
        let out_rate: u32 = 16_000;
        let out_len = ((mono_f32.len() as f64) * (out_rate as f64) / (src_rate as f64)).round() as usize;
        let mut pcm16 = Vec::with_capacity(out_len.max(1));
        for i in 0..out_len.max(1) {
            let pos = (i as f64) * (src_rate as f64) / (out_rate as f64);
            let idx = (pos.floor() as usize).min(mono_f32.len() - 1);
            let next = (idx + 1).min(mono_f32.len() - 1);
            let frac = (pos - idx as f64) as f32;
            let s = mono_f32[idx] * (1.0 - frac) + mono_f32[next] * frac;
            pcm16.push((s.clamp(-1.0, 1.0) * 32767.0).round() as i16);
        }
        let wav = encode_wav_pcm16(&pcm16, out_rate, 1);
        if let Some(parent) = out_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(out_path, &wav).map_err(|e| format!("Failed to write WAV: {e}"))?;
        Ok(wav.len() as u64)
    }
}

/// Encodes interleaved PCM16 samples into a standard RIFF/WAVE byte buffer.
fn encode_wav_pcm16(samples: &[i16], sample_rate: u32, channels: u16) -> Vec<u8> {
    let ch = channels.max(1);
    let sr = sample_rate.max(1);
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let block_align = ch.saturating_mul(2);
    let byte_rate = sr.saturating_mul(u32::from(block_align));

    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&ch.to_le_bytes());
    out.extend_from_slice(&sr.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}


// -----------------------------------------------------------------------
// 9. Native WinRT SMTC (System Media Transport Controls โ€” zero CDP)
// -----------------------------------------------------------------------

pub fn smtc_media_action(media_action: &str, seek_secs: Option<i64>) -> Result<SmtcStatus, String> {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };
    let _com = ComGuard::init();
    let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .map_err(|e| format!("SMTC RequestAsync failed: {e}"))?
        .join()
        .map_err(|e| format!("SMTC manager unavailable: {e}"))?;
    let session = mgr
        .GetCurrentSession()
        .map_err(|_| "No active Windows media session (YouTube/Spotify/etc.) found.".to_string())?;
    let act = media_action.trim().to_lowercase();
    match act.as_str() {
        "" | "status" => {}
        "play" => {
            let _ = session.TryPlayAsync().map_err(|e| e.to_string())?.join();
        }
        "pause" => {
            let _ = session.TryPauseAsync().map_err(|e| e.to_string())?.join();
        }
        "toggle" => {
            let _ = session.TryTogglePlayPauseAsync().map_err(|e| e.to_string())?.join();
        }
        "next" => {
            let _ = session.TrySkipNextAsync().map_err(|e| e.to_string())?.join();
        }
        "previous" => {
            let _ = session.TrySkipPreviousAsync().map_err(|e| e.to_string())?.join();
        }
        "seek" => {
            let secs = seek_secs.ok_or_else(|| "seek requires seconds.".to_string())?;
            // WinRT TimeSpan uses 100-nanosecond ticks.
            let ticks = secs.saturating_mul(10_000_000);
            let _ = session
                .TryChangePlaybackPositionAsync(ticks)
                .map_err(|e| e.to_string())?
                .join();
        }
        other => return Err(format!("Unsupported SMTC media_action '{other}'.")),
    }
    let app_id = session
        .SourceAppUserModelId()
        .map(|s| s.to_string())
        .unwrap_or_default();
    let props = session
        .TryGetMediaPropertiesAsync()
        .ok()
        .and_then(|op| op.join().ok());
    let title = props
        .as_ref()
        .and_then(|p| p.Title().ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let artist = props
        .as_ref()
        .and_then(|p| p.Artist().ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let album = props
        .as_ref()
        .and_then(|p| p.AlbumTitle().ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let playback_status = session
        .GetPlaybackInfo()
        .ok()
        .and_then(|info| info.PlaybackStatus().ok())
        .map(|st| match st {
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing => "playing",
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused => "paused",
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped => "stopped",
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Opened => "opened",
            GlobalSystemMediaTransportControlsSessionPlaybackStatus::Changing => "changing",
            _ => "closed",
        })
        .unwrap_or("unknown")
        .to_string();
    let (position_secs, duration_secs) = session
        .GetTimelineProperties()
        .ok()
        .map(|tl| {
            let pos = tl.Position().map(|t| t.Duration / 10_000_000).unwrap_or(0);
            let dur = tl.EndTime().map(|t| t.Duration / 10_000_000).unwrap_or(0);
            (pos, dur)
        })
        .unwrap_or((0, 0));
    Ok(SmtcStatus {
        app_id,
        title,
        artist,
        album,
        playback_status,
        position_secs,
        duration_secs,
    })
}
