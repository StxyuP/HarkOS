//! Hybrid Native Windows COM / DXGI / Registry / Shell layer powered by the official
//! Microsoft `windows` crate (`0.62`), eliminating PowerShell spawns for:
//!   - Core Audio (WASAPI) master & per-app volume/mute
//!   - UI Automation (`IUIAutomation`) active-window tree & control lookup
//!   - Win32 Registry toggles (Dark Mode / DND) + `WM_SETTINGCHANGE` broadcast
//!   - Win32 `ShellExecuteW` detached app/URL launching
//!   - DXGI Desktop Duplication screen capture (with automatic GDI fallback on CPU-only/iGPU)

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiElement {
    pub role: String,
    pub name: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiHit {
    pub cx: i32,
    pub cy: i32,
    pub name: String,
    pub role: String,
    pub id: String,
}

#[cfg(windows)]
mod imp {
    use super::{UiElement, UiHit};
    use std::ffi::c_void;
    use windows::core::{Interface, GUID, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
        D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::{
        IDXGIDevice, IDXGIOutput1, DXGI_OUTDUPL_FRAME_INFO,
    };
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        eMultimedia, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
        IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_VALUE_TYPE,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ButtonControlTypeId,
        UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_HyperlinkControlTypeId,
        UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId, UIA_TabItemControlTypeId,
        UIA_TextControlTypeId, UIA_CONTROLTYPE_ID,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL,
        WM_SETTINGCHANGE,
    };

    /// RAII COM apartment guard; only calls `CoUninitialize` if this scope initialized COM.
    struct ComGuard(bool);

    impl ComGuard {
        fn init() -> Self {
            // S_OK (0) or S_FALSE (1) means we own a CoUninitialize pair; RPC_E_CHANGED_MODE means
            // the thread is already initialized in another apartment (e.g. STA) and we can still
            // make COM calls without calling CoUninitialize.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self(hr.is_ok())
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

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
    // 2. COM UI Automation (`IUIAutomation`): Active Tree & Control Lookup
    // -----------------------------------------------------------------------

    #[allow(non_upper_case_globals)]
    fn control_type_name(ct: UIA_CONTROLTYPE_ID) -> Option<&'static str> {
        match ct {
            UIA_ButtonControlTypeId => Some("Button"),
            UIA_TextControlTypeId => Some("Text"),
            UIA_EditControlTypeId => Some("Edit"),
            UIA_TabItemControlTypeId => Some("TabItem"),
            UIA_MenuItemControlTypeId => Some("MenuItem"),
            UIA_HyperlinkControlTypeId => Some("Hyperlink"),
            UIA_ListItemControlTypeId => Some("ListItem"),
            UIA_DocumentControlTypeId => Some("Document"),
            _ => None,
        }
    }

    fn collapse_ws_cap(s: &str, max: usize) -> String {
        let mut out = String::with_capacity(s.len().min(max));
        let mut prev_space = true;
        for ch in s.chars() {
            if ch.is_whitespace() {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            } else {
                out.push(ch);
                prev_space = false;
            }
            if out.chars().count() >= max {
                break;
            }
        }
        out.trim().to_string()
    }

    pub fn ui_tree_active(limit: usize) -> Result<Vec<UiElement>, String> {
        let _com = ComGuard::init();
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return Ok(Vec::new());
            }
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)
                .map_err(|e| format!("CUIAutomation failed: {e}"))?;
            let root = uia
                .ElementFromHandle(hwnd)
                .map_err(|e| format!("ElementFromHandle failed: {e}"))?;
            let cond = uia
                .CreateTrueCondition()
                .map_err(|e| format!("CreateTrueCondition failed: {e}"))?;
            let all = root
                .FindAll(TreeScope_Descendants, &cond)
                .map_err(|e| format!("UIA FindAll failed: {e}"))?;
            let len = all.Length().unwrap_or(0);
            let mut out = Vec::with_capacity(limit.min(len.max(0) as usize));

            for i in 0..len {
                if out.len() >= limit {
                    break;
                }
                let Ok(el) = all.GetElement(i) else { continue };
                if el.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(true) {
                    continue;
                }
                if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                    continue;
                }
                let Ok(ct) = el.CurrentControlType() else {
                    continue;
                };
                let Some(role) = control_type_name(ct) else {
                    continue;
                };
                let raw_name = el
                    .CurrentName()
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let name = collapse_ws_cap(&raw_name, 120);
                if name.is_empty() {
                    continue;
                }
                let id = el
                    .CurrentAutomationId()
                    .map(|b| collapse_ws_cap(&b.to_string(), 80))
                    .unwrap_or_default();
                out.push(UiElement {
                    role: role.to_string(),
                    name,
                    id,
                });
            }
            Ok(out)
        }
    }

    pub fn ui_find_control(name: &str, role: &str, element_id: &str) -> Result<UiHit, String> {
        let _com = ComGuard::init();
        let want_name = name.trim().to_lowercase();
        let want_role = role.trim().to_lowercase();
        let want_id = element_id.trim().to_lowercase();
        if want_name.is_empty() && want_id.is_empty() {
            return Err("Control name or id is required.".to_string());
        }
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return Err("No active window.".to_string());
            }
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)
                .map_err(|e| format!("CUIAutomation failed: {e}"))?;
            let root = uia
                .ElementFromHandle(hwnd)
                .map_err(|e| format!("ElementFromHandle failed: {e}"))?;
            let cond = uia
                .CreateTrueCondition()
                .map_err(|e| format!("CreateTrueCondition failed: {e}"))?;
            let all = root
                .FindAll(TreeScope_Descendants, &cond)
                .map_err(|e| format!("UIA FindAll failed: {e}"))?;
            let len = all.Length().unwrap_or(0);

            let mut best: Option<(u8, UiHit)> = None;
            for i in 0..len {
                let Ok(el) = all.GetElement(i) else { continue };
                if el.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(true) {
                    continue;
                }
                if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                    continue;
                }
                let ct = el
                    .CurrentControlType()
                    .ok()
                    .and_then(control_type_name)
                    .unwrap_or("Control");
                if !want_role.is_empty() && ct.to_lowercase() != want_role {
                    continue;
                }
                let el_id = el
                    .CurrentAutomationId()
                    .map(|b| collapse_ws_cap(&b.to_string(), 80))
                    .unwrap_or_default();
                let el_name = el
                    .CurrentName()
                    .map(|b| collapse_ws_cap(&b.to_string(), 120))
                    .unwrap_or_default();

                let score: u8 = if !want_id.is_empty() && el_id.to_lowercase() == want_id {
                    3
                } else if !want_name.is_empty() && el_name.to_lowercase() == want_name {
                    2
                } else if !want_name.is_empty() && el_name.to_lowercase().contains(&want_name) {
                    1
                } else {
                    0
                };
                if score == 0 {
                    continue;
                }
                let Ok(rc) = el.CurrentBoundingRectangle() else {
                    continue;
                };
                if rc.right <= rc.left || rc.bottom <= rc.top {
                    continue;
                }
                let hit = UiHit {
                    cx: rc.left + (rc.right - rc.left) / 2,
                    cy: rc.top + (rc.bottom - rc.top) / 2,
                    name: el_name,
                    role: ct.to_string(),
                    id: el_id,
                };
                if score == 3 {
                    return Ok(hit);
                }
                if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                    best = Some((score, hit));
                }
            }
            best.map(|(_, h)| h)
                .ok_or_else(|| "Control not found via native UIA.".to_string())
        }
    }

    // -----------------------------------------------------------------------
    // 3. Win32 Registry Toggle (Dark Mode / DND) + WM_SETTINGCHANGE
    // -----------------------------------------------------------------------

    pub fn registry_toggle(
        subkey: &str,
        names: &[&str],
        want: &str,
        active_is_zero: bool,
    ) -> Result<bool, String> {
        if names.is_empty() {
            return Err("No registry value names provided.".to_string());
        }
        let subkey_w = HSTRING::from(subkey);
        let mut hkey = HKEY::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &subkey_w,
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut hkey,
                None,
            )
            .ok()
            .map_err(|e| format!("RegCreateKeyExW failed: {e}"))?;

            // Read first value to determine current state.
            let first_w = HSTRING::from(names[0]);
            let mut cur_raw: u32 = if active_is_zero { 1 } else { 0 };
            let mut val_type = REG_VALUE_TYPE::default();
            let mut data_len = std::mem::size_of::<u32>() as u32;
            let _ = RegQueryValueExW(
                hkey,
                &first_w,
                None,
                Some(&mut val_type),
                Some((&mut cur_raw as *mut u32).cast::<u8>()),
                Some(&mut data_len),
            );
            let cur_on = if active_is_zero {
                cur_raw == 0
            } else {
                cur_raw != 0
            };
            let next_on = match want {
                "on" => true,
                "off" => false,
                _ => !cur_on,
            };
            let next_raw: u32 = if active_is_zero {
                u32::from(!next_on)
            } else {
                u32::from(next_on)
            };
            let bytes = next_raw.to_le_bytes();
            for &name in names {
                let name_w = HSTRING::from(name);
                if let Err(e) = RegSetValueExW(hkey, &name_w, None, REG_DWORD, Some(&bytes)).ok() {
                    let _ = RegCloseKey(hkey);
                    return Err(format!("RegSetValueExW({name}) failed: {e}"));
                }
            }
            let _ = RegCloseKey(hkey);

            // Notify Windows shell (Explorer / apps) that theme/settings changed.
            let area = HSTRING::from("ImmersiveColorSet");
            let mut _res: usize = 0;
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(area.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                250,
                Some(&mut _res),
            );
            Ok(next_on)
        }
    }

    // -----------------------------------------------------------------------
    // 4. Win32 ShellExecuteW (Detached App / URL / File Launch)
    // -----------------------------------------------------------------------

    pub fn shell_execute_open(target: &str) -> Result<(), String> {
        let target_w = HSTRING::from(target);
        let verb_w = HSTRING::from("open");
        unsafe {
            let hinst = ShellExecuteW(
                Some(HWND(std::ptr::null_mut())),
                PCWSTR(verb_w.as_ptr()),
                PCWSTR(target_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            // Per MSDN, return value > 32 indicates success.
            if (hinst.0 as isize) > 32 {
                Ok(())
            } else {
                Err(format!("ShellExecuteW failed with code {}", hinst.0 as isize))
            }
        }
    }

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
                return Err(format!("Unsupported DXGI surface format ({}) — using GDI.", desc.Format.0));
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
            let _ = std::ptr::null::<c_void>();
            Ok(out)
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

    // -----------------------------------------------------------------------
    // 7. WinRT Toast Notifications (`ToastNotificationManager`)
    // -----------------------------------------------------------------------

    fn escape_xml(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
                _ => out.push(ch),
            }
        }
        out
    }

    pub fn show_toast_notification(title: &str, message: &str) -> Result<(), String> {
        use windows::Data::Xml::Dom::XmlDocument;
        use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

        let _com = ComGuard::init();
        let xml = format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
            escape_xml(title),
            escape_xml(message),
        );
        let doc = XmlDocument::new().map_err(|e| format!("XmlDocument::new failed: {e}"))?;
        doc.LoadXml(&HSTRING::from(xml))
            .map_err(|e| format!("XmlDocument::LoadXml failed: {e}"))?;
        let toast = ToastNotification::CreateToastNotification(&doc)
            .map_err(|e| format!("CreateToastNotification failed: {e}"))?;
        // Built-in Windows PowerShell AUMID is pre-registered on every Windows 10/11 host
        // without requiring MSIX packaging, matching the legacy NOTIFY_PS behavior.
        let aumid = HSTRING::from(
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe",
        );
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&aumid)
            .map_err(|e| format!("CreateToastNotifierWithId failed: {e}"))?;
        notifier
            .Show(&toast)
            .map_err(|e| format!("ToastNotifier::Show failed: {e}"))?;
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{UiElement, UiHit};

    pub fn audio_master_op(_pct: i64, _mute_mode: i64) -> Result<(i64, bool), String> {
        Err("Windows COM unavailable".to_string())
    }
    pub fn audio_app_op(_app: &str, _pct: i64, _mute_mode: i64) -> Result<(i64, i64, bool), String> {
        Err("Windows COM unavailable".to_string())
    }
    pub fn ui_tree_active(_limit: usize) -> Result<Vec<UiElement>, String> {
        Err("Windows COM unavailable".to_string())
    }
    pub fn ui_find_control(_name: &str, _role: &str, _element_id: &str) -> Result<UiHit, String> {
        Err("Windows COM unavailable".to_string())
    }
    pub fn registry_toggle(
        _subkey: &str,
        _names: &[&str],
        _want: &str,
        _active_is_zero: bool,
    ) -> Result<bool, String> {
        Err("Windows Registry unavailable".to_string())
    }
    pub fn shell_execute_open(_target: &str) -> Result<(), String> {
        Err("Windows ShellExecute unavailable".to_string())
    }
    pub fn capture_rect_dxgi_bgra(_x: i32, _y: i32, _w: i32, _h: i32) -> Result<Vec<u8>, String> {
        Err("DXGI unavailable".to_string())
    }
    pub fn duck_sessions_collect(_exclude_pid: u32, _scale: f32) -> Vec<(u32, f32)> {
        Vec::new()
    }
    pub fn restore_ducked_sessions(_saved: &[(u32, f32)]) {}
    pub fn show_toast_notification(_title: &str, _message: &str) -> Result<(), String> {
        Err("WinRT Toast unavailable".to_string())
    }
}

/// RAII guard that smoothly ducks other Windows audio sessions while HarkOS speaks
/// and guarantees restoring their original volume on `restore()` or `Drop`.
pub struct AudioDuckGuard {
    ducked: bool,
    saved: Vec<(u32, f32)>,
}

impl AudioDuckGuard {
    pub fn new() -> Self {
        Self {
            ducked: false,
            saved: Vec::new(),
        }
    }

    pub fn duck_other_apps(&mut self, scale: f32) {
        if self.ducked {
            return;
        }
        self.saved = imp::duck_sessions_collect(std::process::id(), scale);
        self.ducked = true;
    }

    pub fn restore(&mut self) {
        if !self.ducked {
            return;
        }
        imp::restore_ducked_sessions(&self.saved);
        self.saved.clear();
        self.ducked = false;
    }
}

impl Default for AudioDuckGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AudioDuckGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

pub fn show_toast_notification(title: &str, message: &str) -> Result<(), String> {
    imp::show_toast_notification(title, message)
}

pub fn audio_master_op(pct: i64, mute_mode: i64) -> Result<(i64, bool), String> {
    imp::audio_master_op(pct, mute_mode)
}

pub fn audio_app_op(app: &str, pct: i64, mute_mode: i64) -> Result<(i64, i64, bool), String> {
    imp::audio_app_op(app, pct, mute_mode)
}

pub fn ui_tree_active(limit: usize) -> Result<Vec<UiElement>, String> {
    imp::ui_tree_active(limit)
}

pub fn ui_find_control(name: &str, role: &str, element_id: &str) -> Result<UiHit, String> {
    imp::ui_find_control(name, role, element_id)
}

pub fn registry_toggle(
    subkey: &str,
    names: &[&str],
    want: &str,
    active_is_zero: bool,
) -> Result<bool, String> {
    imp::registry_toggle(subkey, names, want, active_is_zero)
}

pub fn shell_execute_open(target: &str) -> Result<(), String> {
    imp::shell_execute_open(target)
}

pub fn capture_rect_dxgi_bgra(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>, String> {
    imp::capture_rect_dxgi_bgra(x, y, w, h)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn com_core_audio_reads_master_volume_without_error() {
        let res = audio_master_op(-1, -1);
        // On a Windows desktop with an audio device, returns 0..=100; on headless CI without audio
        // endpoint, returns a structured Err without panicking.
        if let Ok((pct, _muted)) = res {
            assert!((0..=100).contains(&pct), "pct out of range: {pct}");
        }
    }

    #[test]
    fn com_ui_automation_lists_active_window_without_panic() {
        let res = ui_tree_active(10);
        if let Ok(items) = res {
            assert!(items.len() <= 10);
        }
    }

    #[test]
    fn dxgi_rejects_invalid_rect_gracefully_for_gdi_fallback() {
        assert!(capture_rect_dxgi_bgra(-10, 0, 100, 100).is_err());
        assert!(capture_rect_dxgi_bgra(0, 0, 0, 100).is_err());
    }
}
