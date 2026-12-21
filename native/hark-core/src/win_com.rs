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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserTabInfo {
    pub index: usize,
    pub title: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserUiNode {
    pub role: String,
    pub name: String,
    pub value: String,
    pub rect: [i32; 4],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtcStatus {
    pub app_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playback_status: String,
    pub position_secs: i64,
    pub duration_secs: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrLine {
    pub text: String,
    pub rect: [i32; 4],
}

#[cfg(windows)]
mod imp {
    use super::{BrowserTabInfo, BrowserUiNode, OcrLine, SmtcStatus, UiElement, UiHit};
    use std::ffi::c_void;
    use windows::core::{Interface, GUID, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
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
        eConsole, eMultimedia, eRender, IAudioCaptureClient, IAudioClient, IAudioSessionControl2,
        IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume,
        MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_VALUE_TYPE,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
        IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
        IUIAutomationValuePattern, TreeScope_Descendants, UIA_ButtonControlTypeId,
        UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId,
        UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_GroupControlTypeId,
        UIA_HyperlinkControlTypeId, UIA_InvokePatternId, UIA_ListItemControlTypeId,
        UIA_MenuItemControlTypeId, UIA_RadioButtonControlTypeId, UIA_SelectionItemPatternId,
        UIA_SliderControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId,
        UIA_TogglePatternId, UIA_TreeItemControlTypeId, UIA_ValuePatternId, UIA_CONTROLTYPE_ID,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL,
        WM_SETTINGCHANGE,
    };

    /// One-time per-thread COM MTA initializer + UIA mutex guard.
    /// Avoids repeated `CoUninitialize()` after `CUIAutomation` calls (which causes
    /// `0xc0000005` Access Violations in `UIAutomationCore.dll` on Windows).
    struct ComGuard;

    static COM_UIA_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    impl ComGuard {
        fn init() -> Self {
            thread_local! {
                static THREAD_COM_INIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
            }
            THREAD_COM_INIT.with(|inited| {
                if !inited.get() {
                    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                    inited.set(true);
                }
            });
            Self
        }

        fn lock_uia() -> std::sync::MutexGuard<'static, ()> {
            COM_UIA_LOCK.lock().unwrap_or_else(|e| e.into_inner())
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
            UIA_TreeItemControlTypeId => Some("TreeItem"),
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
        let _uia_guard = ComGuard::lock_uia();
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
            if out.is_empty() {
                if let Ok(lines) = ocr_window_hwnd(0) {
                    for l in lines.into_iter().take(limit) {
                        out.push(UiElement {
                            role: "OcrText".to_string(),
                            name: l.text,
                            id: String::new(),
                        });
                    }
                }
            }
            Ok(out)
        }
    }

    /// Normalizes UIA role names across `browser_snapshot_hwnd` (`tab`/`link`/`input`) and `control_type_name` (`TabItem`/`Hyperlink`/`Edit`).
    fn role_matches(want_role: &str, actual_ct: &str) -> bool {
        let w = want_role.trim().to_lowercase();
        if w.is_empty() {
            return true;
        }
        let a = actual_ct.trim().to_lowercase();
        if w == a {
            return true;
        }
        matches!(
            (w.as_str(), a.as_str()),
            ("tab", "tabitem")
                | ("tabitem", "tab")
                | ("link", "hyperlink")
                | ("hyperlink", "link")
                | ("input", "edit")
                | ("edit", "input")
                | ("select", "combobox")
                | ("combobox", "select")
                | ("region", "group")
                | ("group", "region")
        )
    }

    pub fn ui_find_control(name: &str, role: &str, element_id: &str) -> Result<UiHit, String> {
        ui_invoke_control_in_hwnd(0, name, role, element_id, false).map(|(hit, _)| hit)
    }

    /// Background-safe UIA control lookup + invoke ladder (`InvokePattern` -> `Select` -> `Toggle`)
    /// targeting any HWND (including occluded background windows) without stealing focus or moving the mouse.
    pub fn ui_invoke_control_in_hwnd(
        hwnd_raw: i64,
        name: &str,
        role: &str,
        element_id: &str,
        invoke_pattern: bool,
    ) -> Result<(UiHit, &'static str), String> {
        ui_invoke_control_in_hwnd_at(hwnd_raw, name, role, element_id, None, invoke_pattern)
    }

    /// Same as `ui_invoke_control_in_hwnd`, optionally preferring the exact element matching `target_rect`.
    pub fn ui_invoke_control_in_hwnd_at(
        hwnd_raw: i64,
        name: &str,
        role: &str,
        element_id: &str,
        target_rect: Option<[i32; 4]>,
        invoke_pattern: bool,
    ) -> Result<(UiHit, &'static str), String> {
        let _com = ComGuard::init();
        let _uia_guard = ComGuard::lock_uia();
        let want_name = name.trim().to_lowercase();
        let want_role = role.trim().to_lowercase();
        let want_id = element_id.trim().to_lowercase();
        if want_name.is_empty() && want_id.is_empty() {
            return Err("Control name or id is required.".to_string());
        }
        unsafe {
            let hwnd = if hwnd_raw != 0 {
                HWND(hwnd_raw as *mut c_void)
            } else {
                GetForegroundWindow()
            };
            if hwnd.0.is_null() {
                return Err("Target window handle is null.".to_string());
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

            let mut best: Option<((u8, u8, u8), UiHit, IUIAutomationElement)> = None;
            for i in 0..len {
                let Ok(el) = all.GetElement(i) else { continue };
                if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                    continue;
                }
                // Only reject offscreen controls when targeting the foreground window.
                if hwnd_raw == 0 && el.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(true) {
                    continue;
                }
                let ct = el
                    .CurrentControlType()
                    .ok()
                    .and_then(control_type_name)
                    .unwrap_or("Control");
                if !role_matches(&want_role, ct) {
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

                let name_score: u8 = if !want_id.is_empty() && el_id.to_lowercase() == want_id {
                    3
                } else if !want_name.is_empty() && el_name.to_lowercase() == want_name {
                    2
                } else if !want_name.is_empty() && el_name.to_lowercase().contains(&want_name) {
                    1
                } else {
                    0
                };
                if name_score == 0 {
                    continue;
                }
                let Ok(rc) = el.CurrentBoundingRectangle() else {
                    continue;
                };
                if rc.right <= rc.left || rc.bottom <= rc.top {
                    continue;
                }
                let cx = rc.left + (rc.right - rc.left) / 2;
                let cy = rc.top + (rc.bottom - rc.top) / 2;
                // When snapshot provided an exact target rect, pin tightly to the same control center.
                let rect_score: u8 = if let Some([tl, tt, tr, tb]) = target_rect {
                    let tcx = (tl + tr) / 2;
                    let tcy = (tt + tb) / 2;
                    if (cx - tcx).abs() <= 10 && (cy - tcy).abs() <= 10 {
                        2
                    } else if (cx - tcx).abs() <= 32 && (cy - tcy).abs() <= 24 {
                        1
                    } else {
                        0
                    }
                } else {
                    0
                };
                // Prefer directly interactive roles (TabItem/Button/Hyperlink/MenuItem) over plain Text on ties.
                let role_prio: u8 = match ct {
                    "TabItem" | "Button" | "Hyperlink" | "MenuItem" => 3,
                    "RadioButton" | "CheckBox" | "ListItem" | "Edit" | "ComboBox" => 2,
                    "Text" => 0,
                    _ => 1,
                };
                let score = (rect_score, name_score, role_prio);
                let hit = UiHit {
                    cx,
                    cy,
                    name: el_name,
                    role: ct.to_string(),
                    id: el_id,
                };
                if rect_score == 2 && name_score >= 2 {
                    best = Some((score, hit, el));
                    break;
                }
                if target_rect.is_none() && name_score == 3 {
                    best = Some((score, hit, el));
                    break;
                }
                if best.as_ref().map(|(s, _, _)| score > *s).unwrap_or(true) {
                    best = Some((score, hit, el));
                }
            }

            let Some((_, hit, el)) = best else {
                return Err("Control not found in target window via native UIA.".to_string());
            };
            if invoke_pattern {
                if let Ok(inv) = el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) {
                    if inv.Invoke().is_ok() {
                        return Ok((hit, "background_uia_invoke"));
                    }
                }
                if let Ok(sel) = el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
                    if sel.Select().is_ok() {
                        return Ok((hit, "background_uia_select"));
                    }
                }
                if let Ok(tog) = el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) {
                    if tog.Toggle().is_ok() {
                        return Ok((hit, "background_uia_toggle"));
                    }
                }
            }
            Ok((hit, "uia_rect_only"))
        }
    }

    /// Zero-clipboard semantic screen reader: delegates directly to the unified `browser_read_hwnd`
    /// Spatial Reader on the foreground window (zero duplicate scraping logic).
    pub fn ui_scrape_active_markdown(max_chars: usize) -> Result<String, String> {
        browser_read_hwnd(0, max_chars).map(|(_, md)| md)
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
            if frame_info.LastPresentTime == 0 && frame_info.AccumulatedFrames == 0 {
                let _ = dupl.ReleaseFrame();
                return Err("DXGI initial frame empty — using GDI.".to_string());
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
            let mut has_non_black = false;
            for px in out.chunks_exact_mut(4) {
                if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                    has_non_black = true;
                }
                px[3] = 255;
            }
            if !has_non_black {
                return Err("DXGI returned blank black frame — using GDI.".to_string());
            }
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

    // -----------------------------------------------------------------------
    // 8. Native Win32/UIA Browser Control (tabs, snapshot, read, zero CDP)
    // -----------------------------------------------------------------------

    fn uia_root_for_hwnd(hwnd_raw: i64) -> Result<(IUIAutomation, IUIAutomationElement), String> {
        unsafe {
            let hwnd = if hwnd_raw != 0 {
                HWND(hwnd_raw as *mut c_void)
            } else {
                GetForegroundWindow()
            };
            if hwnd.0.is_null() {
                return Err("Target browser window handle is null.".to_string());
            }
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)
                .map_err(|e| format!("CUIAutomation failed: {e}"))?;
            let root = uia
                .ElementFromHandle(hwnd)
                .map_err(|e| format!("ElementFromHandle failed: {e}"))?;
            Ok((uia, root))
        }
    }

    fn uia_find_by_control_types(
        uia: &IUIAutomation,
        root: &IUIAutomationElement,
        types: &[UIA_CONTROLTYPE_ID],
    ) -> Result<Vec<IUIAutomationElement>, String> {
        unsafe {
            let mut conds: Vec<IUIAutomationCondition> = Vec::with_capacity(types.len());
            for &ct in types {
                let c = uia
                    .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(ct.0 as i32))
                    .map_err(|e| format!("CreatePropertyCondition failed: {e}"))?;
                conds.push(c);
            }
            let combined = match conds.len() {
                0 => return Ok(Vec::new()),
                1 => conds.remove(0),
                _ => {
                    let mut acc = conds.remove(0);
                    for next in conds {
                        acc = uia
                            .CreateOrCondition(&acc, &next)
                            .map_err(|e| format!("CreateOrCondition failed: {e}"))?;
                    }
                    acc
                }
            };
            let arr = root
                .FindAll(TreeScope_Descendants, &combined)
                .map_err(|e| format!("UIA FindAll(ControlType) failed: {e}"))?;
            let len = arr.Length().unwrap_or(0);
            let mut out = Vec::with_capacity(len.max(0) as usize);
            for i in 0..len {
                if let Ok(el) = arr.GetElement(i) {
                    out.push(el);
                }
            }
            Ok(out)
        }
    }

    pub fn browser_list_tabs(hwnd_raw: i64) -> Result<Vec<BrowserTabInfo>, String> {
        let _com = ComGuard::init();
        if let Ok((uia, root)) = uia_root_for_hwnd(hwnd_raw) {
            if let Ok(elems) = uia_find_by_control_types(&uia, &root, &[UIA_TabItemControlTypeId]) {
                unsafe {
                    let mut tabs = Vec::new();
                    for el in elems {
                        let raw_name = el.CurrentName().map(|b| b.to_string()).unwrap_or_default();
                        let title = collapse_ws_cap(&raw_name, 160);
                        if title.is_empty() {
                            continue;
                        }
                        let selected = el
                            .GetCurrentPattern(UIA_SelectionItemPatternId)
                            .ok()
                            .and_then(|p| p.cast::<IUIAutomationSelectionItemPattern>().ok())
                            .and_then(|sel| sel.CurrentIsSelected().ok())
                            .map(|b| b.as_bool())
                            .unwrap_or(false);
                        tabs.push(BrowserTabInfo {
                            index: tabs.len(),
                            title,
                            selected,
                        });
                    }
                    if !tabs.is_empty() {
                        return Ok(tabs);
                    }
                }
            }
        }
        // Fallback to Win32 MSAA (oleacc.dll): Chromium/Brave without --force-renderer-accessibility
        // often exposes only 2 nodes to UIA 3.0 but exposes full TabItems + Address Bar via MSAA.
        msaa_list_tabs(hwnd_raw)
    }

    pub fn browser_select_tab(hwnd_raw: i64, query: &str) -> Result<String, String> {
        let _com = ComGuard::init();
        if let Ok((uia, root)) = uia_root_for_hwnd(hwnd_raw) {
            if let Ok(elems) = uia_find_by_control_types(&uia, &root, &[UIA_TabItemControlTypeId]) {
                unsafe {
                    let mut items: Vec<(String, bool, IUIAutomationElement)> = Vec::new();
                    for el in elems {
                        let title = collapse_ws_cap(&el.CurrentName().map(|b| b.to_string()).unwrap_or_default(), 160);
                        if title.is_empty() {
                            continue;
                        }
                        let selected = el
                            .GetCurrentPattern(UIA_SelectionItemPatternId)
                            .ok()
                            .and_then(|p| p.cast::<IUIAutomationSelectionItemPattern>().ok())
                            .and_then(|sel| sel.CurrentIsSelected().ok())
                            .map(|b| b.as_bool())
                            .unwrap_or(false);
                        items.push((title, selected, el));
                    }
                    if !items.is_empty() {
                        let target_idx = resolve_tab_query(&items, query, |x| (&x.0, x.1))?;
                        let (title, _, el) = &items[target_idx];
                        if let Ok(pat) = el.GetCurrentPattern(UIA_SelectionItemPatternId) {
                            if let Ok(sel) = pat.cast::<IUIAutomationSelectionItemPattern>() {
                                if sel.Select().is_ok() {
                                    return Ok(title.clone());
                                }
                            }
                        }
                        if let Ok(pat) = el.GetCurrentPattern(UIA_InvokePatternId) {
                            if let Ok(inv) = pat.cast::<IUIAutomationInvokePattern>() {
                                if inv.Invoke().is_ok() {
                                    return Ok(title.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
        msaa_select_tab(hwnd_raw, query)
    }

    fn resolve_tab_query<T, F>(items: &[T], query: &str, f: F) -> Result<usize, String>
    where
        F: Fn(&T) -> (&str, bool),
    {
        if items.is_empty() {
            return Err("No browser tab controls found.".to_string());
        }
        let q = query.trim();
        let lo = q.to_lowercase();
        let cur_idx = items.iter().position(|x| f(x).1).unwrap_or(0);
        if lo.is_empty() || lo == "next" {
            Ok((cur_idx + 1) % items.len())
        } else if lo == "prev" || lo == "previous" {
            Ok(if cur_idx == 0 { items.len() - 1 } else { cur_idx - 1 })
        } else if let Ok(n) = q.parse::<usize>() {
            if n < items.len() {
                Ok(n)
            } else if n > 0 && n - 1 < items.len() {
                Ok(n - 1)
            } else {
                Err(format!("Tab index {n} out of range (0..{}).", items.len()))
            }
        } else {
            items
                .iter()
                .position(|x| f(x).0.to_lowercase().contains(&lo))
                .ok_or_else(|| format!("No browser tab matched '{q}'."))
        }
    }

    pub fn browser_snapshot_hwnd(
        hwnd_raw: i64,
        limit: usize,
    ) -> Result<(String, Vec<BrowserUiNode>), String> {
        let _com = ComGuard::init();
        if let Ok((uia, root)) = uia_root_for_hwnd(hwnd_raw) {
            let mut url = String::new();
            // Grab URL from the top-level browser address bar first.
            if let Ok(edits) = uia_find_by_control_types(&uia, &root, &[UIA_EditControlTypeId]) {
                unsafe {
                    for el in edits {
                        let name = collapse_ws_cap(&el.CurrentName().map(|b| b.to_string()).unwrap_or_default(), 120);
                        let val = el
                            .GetCurrentPattern(UIA_ValuePatternId)
                            .ok()
                            .and_then(|p| p.cast::<IUIAutomationValuePattern>().ok())
                            .and_then(|vp| vp.CurrentValue().ok())
                            .map(|b| collapse_ws_cap(&b.to_string(), 240))
                            .unwrap_or_default();
                        let nl = name.to_lowercase();
                        if nl.contains("address") || nl.contains("search bar") || nl.contains("ที่อยู่") || val.starts_with("http") {
                            url = val;
                            break;
                        }
                    }
                }
            }
            // Prefer the webpage Document subtree so toolbar/bookmarks chrome never crowds out real DOM refs.
            let scan_root = uia_find_by_control_types(&uia, &root, &[UIA_DocumentControlTypeId])
                .ok()
                .and_then(|docs| {
                    docs.into_iter().find(|d| unsafe {
                        d.CurrentBoundingRectangle()
                            .map(|r| (r.right - r.left) >= 200 && (r.bottom - r.top) >= 150)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(root);
            if let Ok(elems) = uia_find_by_control_types(
                &uia,
                &scan_root,
                &[
                    UIA_TabItemControlTypeId,
                    UIA_EditControlTypeId,
                    UIA_ButtonControlTypeId,
                    UIA_HyperlinkControlTypeId,
                    UIA_ComboBoxControlTypeId,
                    UIA_CheckBoxControlTypeId,
                    UIA_RadioButtonControlTypeId,
                    UIA_MenuItemControlTypeId,
                    UIA_ListItemControlTypeId,
                    UIA_TreeItemControlTypeId,
                    UIA_SliderControlTypeId,
                    UIA_GroupControlTypeId,
                ],
            ) {
                unsafe {
                    let mut nodes = Vec::with_capacity(limit.min(300));
                    for el in elems {
                        if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                            continue;
                        }
                        let Ok(ct) = el.CurrentControlType() else { continue };
                        let name = collapse_ws_cap(&el.CurrentName().map(|b| b.to_string()).unwrap_or_default(), 120);
                        let val = el
                            .GetCurrentPattern(UIA_ValuePatternId)
                            .ok()
                            .and_then(|p| p.cast::<IUIAutomationValuePattern>().ok())
                            .and_then(|vp| vp.CurrentValue().ok())
                            .map(|b| collapse_ws_cap(&b.to_string(), 240))
                            .unwrap_or_default();
                        if url.is_empty() && ct == UIA_EditControlTypeId {
                            let nl = name.to_lowercase();
                            if nl.contains("address") || nl.contains("search bar") || nl.contains("ที่อยู่") || val.starts_with("http") {
                                url = val.clone();
                            }
                        }
                        if nodes.len() >= limit {
                            continue;
                        }
                        // Cull off-screen controls when the window is visible so scrolled pages show real viewport targets first.
                        let skip_offscreen = hwnd_raw == 0 || !crate::win32_native::is_window_minimized(hwnd_raw);
                        if skip_offscreen && el.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) {
                            continue;
                        }
                        let role = if ct == UIA_ButtonControlTypeId {
                            "button"
                        } else if ct == UIA_HyperlinkControlTypeId {
                            "link"
                        } else if ct == UIA_EditControlTypeId {
                            "input"
                        } else if ct == UIA_ComboBoxControlTypeId {
                            "select"
                        } else if ct == UIA_CheckBoxControlTypeId {
                            "checkbox"
                        } else if ct == UIA_RadioButtonControlTypeId {
                            "radio"
                        } else if ct == UIA_MenuItemControlTypeId {
                            "menuitem"
                        } else if ct == UIA_ListItemControlTypeId {
                            "listitem"
                        } else if ct == UIA_TreeItemControlTypeId {
                            "treeitem"
                        } else if ct == UIA_TabItemControlTypeId {
                            "tab"
                        } else if ct == UIA_SliderControlTypeId {
                            "slider"
                        } else if ct == UIA_GroupControlTypeId {
                            if name.is_empty() {
                                continue;
                            }
                            "region"
                        } else {
                            continue;
                        };
                        if name.is_empty() && val.is_empty() {
                            continue;
                        }
                        let Ok(r) = el.CurrentBoundingRectangle() else { continue };
                        if r.right <= r.left || r.bottom <= r.top {
                            continue;
                        }
                        // Deduplicate nested identical controls (e.g. YouTube sidebar double-wrapped <a> tags),
                        // keeping whichever node carries a non-empty value/URL.
                        if let Some(prev) = nodes.iter_mut().find(|prev: &&mut BrowserUiNode| {
                            prev.role == role
                                && prev.name == name
                                && (prev.rect[0] - r.left).abs() <= 4
                                && (prev.rect[1] - r.top).abs() <= 4
                                && (prev.rect[2] - r.right).abs() <= 4
                                && (prev.rect[3] - r.bottom).abs() <= 4
                        }) {
                            if prev.value.is_empty() && !val.is_empty() {
                                prev.value = val;
                            }
                            continue;
                        }
                        nodes.push(BrowserUiNode {
                            role: role.to_string(),
                            name,
                            value: val,
                            rect: [r.left, r.top, r.right, r.bottom],
                        });
                    }
                    if !nodes.is_empty() {
                        return Ok((url, nodes));
                    }
                }
            }
        }
        msaa_snapshot_hwnd(hwnd_raw, limit)
    }

    /// Unified Semantic Spatial Reader (Windows-Use + Playwright ariaSnapshot + OpenAdapt style):
    /// Document-first scoping, viewport culling, semantic roles & live states (`[tab*]`, `[btn]`,
    /// `[on]/[off]`, `[input=...]`), `HashSet` deduplication, and top-to-bottom/left-to-right row grouping.
    #[allow(non_upper_case_globals)]
    pub fn browser_read_hwnd(hwnd_raw: i64, max_chars: usize) -> Result<(String, String), String> {
        let _com = ComGuard::init();
        let budget = max_chars.clamp(200, 16_000);
        let mut best_url = String::new();
        if let Ok((uia, root)) = uia_root_for_hwnd(hwnd_raw) {
            // Grab URL from the top-level browser address bar first.
            if let Ok(edits) = uia_find_by_control_types(&uia, &root, &[UIA_EditControlTypeId]) {
                unsafe {
                    for el in edits {
                        let name = collapse_ws_cap(&el.CurrentName().map(|b| b.to_string()).unwrap_or_default(), 120);
                        let val = el
                            .GetCurrentPattern(UIA_ValuePatternId)
                            .ok()
                            .and_then(|p| p.cast::<IUIAutomationValuePattern>().ok())
                            .and_then(|vp| vp.CurrentValue().ok())
                            .map(|b| collapse_ws_cap(&b.to_string(), 240))
                            .unwrap_or_default();
                        let nl = name.to_lowercase();
                        if nl.contains("address") || nl.contains("search bar") || nl.contains("ที่อยู่") || val.starts_with("http") {
                            best_url = val;
                            break;
                        }
                    }
                }
            }
            // Prefer the webpage Document subtree so browser chrome never crowds out real content.
            let scan_root = uia_find_by_control_types(&uia, &root, &[UIA_DocumentControlTypeId])
                .ok()
                .and_then(|docs| {
                    docs.into_iter().find(|d| unsafe {
                        d.CurrentBoundingRectangle()
                            .map(|r| (r.right - r.left) >= 200 && (r.bottom - r.top) >= 150)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(root);
            let skip_offscreen = hwnd_raw == 0 || !crate::win32_native::is_window_minimized(hwnd_raw);
            if let Ok(elems) = uia_find_by_control_types(
                &uia,
                &scan_root,
                &[
                    UIA_TextControlTypeId,
                    UIA_HyperlinkControlTypeId,
                    UIA_ButtonControlTypeId,
                    UIA_TabItemControlTypeId,
                    UIA_EditControlTypeId,
                    UIA_ComboBoxControlTypeId,
                    UIA_CheckBoxControlTypeId,
                    UIA_RadioButtonControlTypeId,
                    UIA_MenuItemControlTypeId,
                    UIA_ListItemControlTypeId,
                    UIA_SliderControlTypeId,
                ],
            ) {
                unsafe {
                    use std::collections::HashMap;
                    let mut items: Vec<(i32, i32, u8, String)> = Vec::with_capacity(128);
                    // Spatial+name dedup: collapses double-wrapped <a> tags and plain Text duplicating sibling links/buttons,
                    // always keeping the richer interactive role (tab/btn/link/input > plain text).
                    let mut seen: HashMap<(String, i32, i32), usize> = HashMap::new();
                    for el in elems.into_iter().take(1200) {
                        if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                            continue;
                        }
                        if skip_offscreen && el.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) {
                            continue;
                        }
                        let Ok(r) = el.CurrentBoundingRectangle() else { continue };
                        if r.right <= r.left || r.bottom <= r.top {
                            continue;
                        }
                        let Ok(ct) = el.CurrentControlType() else { continue };
                        let name = collapse_ws_cap(&el.CurrentName().map(|b| b.to_string()).unwrap_or_default(), 260);
                        let val = el
                            .GetCurrentPattern(UIA_ValuePatternId)
                            .ok()
                            .and_then(|p| p.cast::<IUIAutomationValuePattern>().ok())
                            .and_then(|vp| vp.CurrentValue().ok())
                            .map(|b| collapse_ws_cap(&b.to_string(), 140))
                            .unwrap_or_default();
                        if best_url.is_empty() && ct == UIA_EditControlTypeId {
                            let nl = name.to_lowercase();
                            if nl.contains("address") || nl.contains("search bar") || nl.contains("ที่อยู่") || val.starts_with("http") {
                                best_url = val.clone();
                                continue;
                            }
                        }
                        if name.is_empty() && val.is_empty() {
                            continue;
                        }
                        let selected = el
                            .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                            .ok()
                            .and_then(|s| s.CurrentIsSelected().ok())
                            .map(|b| b.as_bool())
                            .unwrap_or(false);
                        let toggle = el
                            .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                            .ok()
                            .and_then(|t| t.CurrentToggleState().ok())
                            .map(|st| st.0);
                        let (prio, formatted): (u8, String) = match ct {
                            UIA_TextControlTypeId => (1, name.clone()),
                            UIA_HyperlinkControlTypeId => (3, format!("[link] {name}")),
                            UIA_ButtonControlTypeId => {
                                let state = match toggle {
                                    Some(1) => ":on",
                                    Some(0) => ":off",
                                    _ => "",
                                };
                                (3, format!("[btn{state}] {name}"))
                            }
                            UIA_TabItemControlTypeId => (
                                4,
                                if selected { format!("[tab*] {name}") } else { format!("[tab] {name}") },
                            ),
                            UIA_EditControlTypeId => (
                                4,
                                if !val.is_empty() { format!("[input={val}] {name}") } else { format!("[input] {name}") },
                            ),
                            UIA_ComboBoxControlTypeId => (
                                4,
                                if !val.is_empty() { format!("[select={val}] {name}") } else { format!("[select] {name}") },
                            ),
                            UIA_CheckBoxControlTypeId => {
                                let state = if toggle == Some(1) { ":on" } else { ":off" };
                                (4, format!("[check{state}] {name}"))
                            }
                            UIA_RadioButtonControlTypeId => (
                                4,
                                if selected { format!("[radio*] {name}") } else { format!("[radio] {name}") },
                            ),
                            UIA_MenuItemControlTypeId => (4, format!("[menu] {name}")),
                            UIA_ListItemControlTypeId => (
                                2,
                                if selected { format!("- [*] {name}") } else { format!("- {name}") },
                            ),
                            UIA_SliderControlTypeId => (
                                4,
                                if !val.is_empty() { format!("[slider={val}] {name}") } else { format!("[slider] {name}") },
                            ),
                            _ => continue,
                        };
                        let label_key = if !name.is_empty() {
                            name.to_lowercase()
                        } else {
                            val.to_lowercase()
                        };
                        let key = (label_key, r.top / 12, r.left / 16);
                        if let Some(&idx) = seen.get(&key) {
                            if prio > items[idx].2 {
                                items[idx] = (r.top, r.left, prio, formatted);
                            }
                            continue;
                        }
                        seen.insert(key, items.len());
                        items.push((r.top, r.left, prio, formatted));
                    }
                    // Sort spatially: top-to-bottom (16px row band), then left-to-right.
                    items.sort_by_key(|(top, left, _, _)| (top / 16, *left));
                    // Compact short items sitting on the same visual row with ` | ` to mirror screen layout.
                    let mut rows: Vec<String> = Vec::new();
                    let mut total_chars = 0usize;
                    let mut cur_y: Option<i32> = None;
                    let mut cur_row: Vec<String> = Vec::new();
                    let flush = |rows: &mut Vec<String>, cur_row: &mut Vec<String>, total_chars: &mut usize| {
                        if !cur_row.is_empty() {
                            let line = cur_row.join(" | ");
                            *total_chars += line.chars().count() + 1;
                            rows.push(line);
                            cur_row.clear();
                        }
                    };
                    for (top, _left, _prio, text) in items {
                        if total_chars >= budget {
                            break;
                        }
                        let row_len: usize = cur_row.iter().map(|s| s.chars().count() + 3).sum();
                        let same_row = cur_y.map(|y| (top - y).abs() <= 14).unwrap_or(false)
                            && text.chars().count() <= 45
                            && row_len + text.chars().count() <= 140;
                        if same_row {
                            cur_row.push(text);
                        } else {
                            flush(&mut rows, &mut cur_row, &mut total_chars);
                            cur_y = Some(top);
                            cur_row.push(text);
                        }
                    }
                    flush(&mut rows, &mut cur_row, &mut total_chars);
                    let joined: String = rows.join("\n").chars().take(budget).collect();
                    if joined.chars().count() >= 20 {
                        return Ok((best_url, joined));
                    }
                }
            }
        }
        let (msaa_url, msaa_text) = msaa_read_hwnd(hwnd_raw, max_chars).unwrap_or_default();
        let url = if !best_url.is_empty() { best_url } else { msaa_url };
        Ok((url, msaa_text))
    }

    // -----------------------------------------------------------------------
    // 8b. Win32 MSAA (`oleacc.dll` / `IAccessible`) Chromium/Brave Walker
    // -----------------------------------------------------------------------

    const ROLE_SYSTEM_MENUITEM: i32 = 12;
    const ROLE_SYSTEM_DOCUMENT: i32 = 15;
    const ROLE_SYSTEM_TOOLBAR: i32 = 22;
    const ROLE_SYSTEM_LINK: i32 = 30;
    const ROLE_SYSTEM_PAGETAB: i32 = 37;
    const ROLE_SYSTEM_STATICTEXT: i32 = 41;
    const ROLE_SYSTEM_TEXT: i32 = 42;
    const ROLE_SYSTEM_PUSHBUTTON: i32 = 43;
    const ROLE_SYSTEM_CHECKBUTTON: i32 = 44;
    const ROLE_SYSTEM_RADIOBUTTON: i32 = 45;
    const ROLE_SYSTEM_COMBOBOX: i32 = 46;
    const STATE_SYSTEM_SELECTED: i32 = 0x0000_0002;
    const STATE_SYSTEM_INVISIBLE: i32 = 0x0000_8000;
    const STATE_SYSTEM_PROTECTED: i32 = 0x2000_0000;

    fn run_on_sta<T: Send + 'static, F: FnOnce() -> Result<T, String> + Send + 'static>(
        f: F,
    ) -> Result<T, String> {
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
        std::thread::spawn(move || {
            let ole_ok = unsafe { OleInitialize(None) }.is_ok();
            let co_ok = if !ole_ok {
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok()
            } else {
                false
            };
            let res = f();
            if ole_ok {
                unsafe { OleUninitialize() };
            } else if co_ok {
                unsafe { CoUninitialize() };
            }
            res
        })
        .join()
        .map_err(|_| "STA worker thread panicked.".to_string())?
    }

    fn msaa_root_for_hwnd(hwnd_raw: i64) -> Result<windows::Win32::UI::Accessibility::IAccessible, String> {
        use windows::Win32::UI::Accessibility::{
            AccessibleObjectFromWindow, IAccessible, ObjectFromLresult,
        };
        use windows::Win32::UI::WindowsAndMessaging::OBJID_CLIENT;
        unsafe {
            let hwnd = if hwnd_raw != 0 {
                HWND(hwnd_raw as *mut c_void)
            } else {
                GetForegroundWindow()
            };
            if hwnd.0.is_null() {
                return Err("Target browser window handle is null.".to_string());
            }
            // Direct WM_GETOBJECT(OBJID_CLIENT) + ObjectFromLresult avoids oleacc falling back
            // to the generic Win32 window proxy on Chromium/Brave Views windows.
            let mut lres: usize = 0;
            let sent = SendMessageTimeoutW(
                hwnd,
                0x003D, // WM_GETOBJECT
                WPARAM(0),
                LPARAM(OBJID_CLIENT.0 as isize),
                SMTO_ABORTIFHUNG,
                500,
                Some(&mut lres),
            );
            if sent.0 != 0 && lres != 0 {
                let mut ptr: *mut c_void = std::ptr::null_mut();
                if ObjectFromLresult(LRESULT(lres as isize), &IAccessible::IID, WPARAM(0), &mut ptr).is_ok()
                    && !ptr.is_null()
                {
                    return Ok(IAccessible::from_raw(ptr));
                }
            }
            let mut ptr: *mut c_void = std::ptr::null_mut();
            AccessibleObjectFromWindow(
                hwnd,
                OBJID_CLIENT.0 as u32,
                &IAccessible::IID,
                &mut ptr,
            )
            .map_err(|e| format!("AccessibleObjectFromWindow failed: {e}"))?;
            if ptr.is_null() {
                return Err("AccessibleObjectFromWindow returned null IAccessible.".to_string());
            }
            Ok(IAccessible::from_raw(ptr))
        }
    }

    struct MsaaEntry {
        acc: windows::Win32::UI::Accessibility::IAccessible,
        child_id: VARIANT,
        role: i32,
        state: i32,
        name: String,
        value: String,
        rect: [i32; 4],
    }

    fn variant_to_iaccessible(v: &VARIANT) -> Option<windows::Win32::UI::Accessibility::IAccessible> {
        use windows::Win32::System::Variant::{VT_DISPATCH, VT_UNKNOWN};
        use windows::Win32::UI::Accessibility::IAccessible;
        unsafe {
            let inner = &v.Anonymous.Anonymous;
            if inner.vt == VT_DISPATCH {
                if let Some(disp) = inner.Anonymous.pdispVal.as_ref() {
                    if let Ok(acc) = disp.cast::<IAccessible>() {
                        return Some(acc);
                    }
                }
            } else if inner.vt == VT_UNKNOWN {
                if let Some(unk) = inner.Anonymous.punkVal.as_ref() {
                    if let Ok(acc) = unk.cast::<IAccessible>() {
                        return Some(acc);
                    }
                }
            }
        }
        None
    }

    fn msaa_walk_hwnd(
        hwnd_raw: i64,
        max_nodes: usize,
        max_depth: usize,
        tabs_only: bool,
    ) -> Result<Vec<MsaaEntry>, String> {
        use std::collections::VecDeque;
        use std::time::{Duration, Instant};
        use windows::Win32::UI::Accessibility::{AccessibleChildren, IAccessible};

        let root = msaa_root_for_hwnd(hwnd_raw)?;
        let deadline = Instant::now() + Duration::from_millis(800);
        let mut queue: VecDeque<(IAccessible, usize)> = VecDeque::new();
        queue.push_back((root, 0));
        let mut out: Vec<MsaaEntry> = Vec::new();
        let mut visited = 0usize;
        let child_self = VARIANT::from(0i32);

        let inspect = |acc: &IAccessible, var_id: &VARIANT, role_opt: Option<i32>| -> Option<MsaaEntry> {
            unsafe {
                let role = role_opt.unwrap_or_else(|| {
                    acc.get_accRole(var_id)
                        .ok()
                        .and_then(|v| i32::try_from(&v).ok())
                        .unwrap_or(0)
                });
                if tabs_only && role != ROLE_SYSTEM_PAGETAB {
                    return None;
                }
                let state = acc
                    .get_accState(var_id)
                    .ok()
                    .and_then(|v| i32::try_from(&v).ok())
                    .unwrap_or(0);
                if (state & STATE_SYSTEM_PROTECTED) != 0 {
                    return None;
                }
                let name = acc
                    .get_accName(var_id)
                    .ok()
                    .map(|b| collapse_ws_cap(&b.to_string(), 240))
                    .unwrap_or_default();
                let value = if tabs_only {
                    String::new()
                } else {
                    acc.get_accValue(var_id)
                        .ok()
                        .map(|b| collapse_ws_cap(&b.to_string(), 240))
                        .unwrap_or_default()
                };
                let (mut lx, mut ly, mut lw, mut lh) = (0i32, 0i32, 0i32, 0i32);
                let _ = acc.accLocation(&mut lx, &mut ly, &mut lw, &mut lh, var_id);
                let rect = if lw > 0 && lh > 0 {
                    [lx, ly, lx + lw, ly + lh]
                } else {
                    [0, 0, 0, 0]
                };
                Some(MsaaEntry {
                    acc: acc.clone(),
                    child_id: var_id.clone(),
                    role,
                    state,
                    name,
                    value,
                    rect,
                })
            }
        };

        while let Some((node, depth)) = queue.pop_front() {
            if visited >= max_nodes || Instant::now() >= deadline {
                break;
            }
            visited += 1;
            let node_role = unsafe {
                node.get_accRole(&child_self)
                    .ok()
                    .and_then(|v| i32::try_from(&v).ok())
                    .unwrap_or(0)
            };
            if tabs_only && matches!(node_role, ROLE_SYSTEM_DOCUMENT | ROLE_SYSTEM_TOOLBAR) {
                continue;
            }
            if let Some(entry) = inspect(&node, &child_self, Some(node_role)) {
                if !entry.name.is_empty() || !entry.value.is_empty() {
                    out.push(entry);
                }
            }
            if depth >= max_depth {
                continue;
            }
            let count = unsafe { node.accChildCount().unwrap_or(0) }.clamp(0, 128) as usize;
            if count == 0 {
                continue;
            }
            let mut raw_children = vec![VARIANT::default(); count];
            let mut obtained = 0i32;
            let ok = unsafe { AccessibleChildren(&node, 0, &mut raw_children, &mut obtained) }.is_ok();
            if !ok || obtained <= 0 {
                continue;
            }
            for ch in raw_children.into_iter().take(obtained as usize) {
                if let Some(child_acc) = variant_to_iaccessible(&ch) {
                    queue.push_back((child_acc, depth + 1));
                    continue;
                }
                if let Ok(cid) = i32::try_from(&ch) {
                    if cid > 0 {
                        if let Ok(disp) = unsafe { node.get_accChild(&ch) } {
                            if let Ok(child_acc) = disp.cast::<IAccessible>() {
                                queue.push_back((child_acc, depth + 1));
                                continue;
                            }
                        }
                    }
                    if let Some(entry) = inspect(&node, &ch, None) {
                        if !entry.name.is_empty() || !entry.value.is_empty() {
                            out.push(entry);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn msaa_list_tabs(hwnd_raw: i64) -> Result<Vec<BrowserTabInfo>, String> {
        run_on_sta(move || {
            let entries = msaa_walk_hwnd(hwnd_raw, 1800, 14, true)?;
            let mut tabs = Vec::new();
            for e in entries {
                if e.role != ROLE_SYSTEM_PAGETAB || e.name.is_empty() {
                    continue;
                }
                tabs.push(BrowserTabInfo {
                    index: tabs.len(),
                    title: collapse_ws_cap(&e.name, 160),
                    selected: (e.state & STATE_SYSTEM_SELECTED) != 0,
                });
            }
            Ok(tabs)
        })
    }

    fn msaa_select_tab(hwnd_raw: i64, query: &str) -> Result<String, String> {
        let q = query.to_string();
        run_on_sta(move || {
            let entries = msaa_walk_hwnd(hwnd_raw, 1800, 14, true)?;
            let tabs: Vec<MsaaEntry> = entries
                .into_iter()
                .filter(|e| e.role == ROLE_SYSTEM_PAGETAB && !e.name.is_empty())
                .collect();
            let target_idx = resolve_tab_query(&tabs, &q, |e| {
                (e.name.as_str(), (e.state & STATE_SYSTEM_SELECTED) != 0)
            })?;
            let target = &tabs[target_idx];
            let title = collapse_ws_cap(&target.name, 160);
            unsafe {
                if target.acc.accDoDefaultAction(&target.child_id).is_ok() {
                    return Ok(title);
                }
                // SELFLAG_TAKEFOCUS (0x1) | SELFLAG_TAKESELECTION (0x2)
                if target.acc.accSelect(0x03, &target.child_id).is_ok() {
                    return Ok(title);
                }
            }
            let r = target.rect;
            if r[2] > r[0] && r[3] > r[1] && hwnd_raw != 0 {
                let cx = (r[0] + r[2]) / 2;
                let cy = (r[1] + r[3]) / 2;
                if crate::win32_native::post_click_window(hwnd_raw, cx, cy, "left", 1).is_ok() {
                    return Ok(title);
                }
            }
            Err(format!("Found MSAA tab '{title}' but could not activate it."))
        })
    }

    fn msaa_snapshot_hwnd(hwnd_raw: i64, limit: usize) -> Result<(String, Vec<BrowserUiNode>), String> {
        run_on_sta(move || {
            let entries = msaa_walk_hwnd(hwnd_raw, 2000, 14, false)?;
            let mut url = String::new();
            let mut nodes = Vec::with_capacity(limit.min(120));
            for e in entries {
                if (e.state & STATE_SYSTEM_INVISIBLE) != 0 {
                    continue;
                }
                if url.is_empty() && e.role == ROLE_SYSTEM_TEXT {
                    let nl = e.name.to_lowercase();
                    if nl.contains("address") || nl.contains("search bar") || nl.contains("ที่อยู่") || e.value.starts_with("http") {
                        url = e.value.clone();
                    }
                }
                if nodes.len() >= limit {
                    continue;
                }
                let role = match e.role {
                    ROLE_SYSTEM_PUSHBUTTON => "button",
                    ROLE_SYSTEM_LINK => "link",
                    ROLE_SYSTEM_TEXT => "input",
                    ROLE_SYSTEM_COMBOBOX => "select",
                    ROLE_SYSTEM_CHECKBUTTON => "checkbox",
                    ROLE_SYSTEM_RADIOBUTTON => "radio",
                    ROLE_SYSTEM_MENUITEM => "menuitem",
                    ROLE_SYSTEM_PAGETAB => "tab",
                    _ => continue,
                };
                if e.rect[2] <= e.rect[0] || e.rect[3] <= e.rect[1] {
                    continue;
                }
                nodes.push(BrowserUiNode {
                    role: role.to_string(),
                    name: collapse_ws_cap(&e.name, 120),
                    value: e.value,
                    rect: e.rect,
                });
            }
            Ok((url, nodes))
        })
    }

    fn msaa_read_hwnd(hwnd_raw: i64, max_chars: usize) -> Result<(String, String), String> {
        run_on_sta(move || {
            let entries = msaa_walk_hwnd(hwnd_raw, 2000, 14, false)?;
            let mut url = String::new();
            let mut lines = Vec::new();
            let mut total_chars = 0usize;
            let mut last = String::new();
            for e in entries {
                if url.is_empty() && e.role == ROLE_SYSTEM_TEXT {
                    let nl = e.name.to_lowercase();
                    if nl.contains("address") || nl.contains("search bar") || nl.contains("ที่อยู่") || e.value.starts_with("http") {
                        url = e.value.clone();
                    }
                    continue;
                }
                if !matches!(e.role, ROLE_SYSTEM_STATICTEXT | ROLE_SYSTEM_LINK | ROLE_SYSTEM_TEXT) {
                    continue;
                }
                if total_chars >= max_chars || e.name.is_empty() || e.name == last {
                    continue;
                }
                let entry = if e.role == ROLE_SYSTEM_LINK {
                    format!("[{}]", e.name)
                } else {
                    e.name.clone()
                };
                total_chars += entry.chars().count() + 1;
                last = e.name;
                lines.push(entry);
            }
            Ok((url, lines.join("\n")))
        })
    }

    // -----------------------------------------------------------------------
    // 8c. Native WinRT OCR (`Windows.Media.Ocr` — offline, Thai + English)
    // -----------------------------------------------------------------------

    /// Returns the active WinRT OCR recognizer language tag (e.g. `"en-US"`), or empty if unavailable.
    pub fn ocr_profile_language() -> String {
        use windows::Media::Ocr::OcrEngine;
        let _com = ComGuard::init();
        OcrEngine::TryCreateFromUserProfileLanguages()
            .and_then(|e| e.RecognizerLanguage())
            .and_then(|l| l.LanguageTag())
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    pub fn ocr_window_hwnd(hwnd_raw: i64) -> Result<Vec<OcrLine>, String> {
        use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
        use windows::Media::Ocr::OcrEngine;
        use windows::Storage::Streams::DataWriter;

        let _com = ComGuard::init();
        let (win_left, win_top, w, h, bgra) = crate::win32_native::capture_window_bgra(hwnd_raw)?;
        let writer = DataWriter::new().map_err(|e| format!("DataWriter::new failed: {e}"))?;
        writer
            .WriteBytes(&bgra)
            .map_err(|e| format!("DataWriter::WriteBytes failed: {e}"))?;
        let ibuf = writer
            .DetachBuffer()
            .map_err(|e| format!("DataWriter::DetachBuffer failed: {e}"))?;
        let bmp = SoftwareBitmap::CreateCopyFromBuffer(
            &ibuf,
            BitmapPixelFormat::Bgra8,
            w,
            h,
        )
        .map_err(|e| format!("SoftwareBitmap::CreateCopyFromBuffer failed: {e}"))?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()
            .map_err(|e| format!("OcrEngine::TryCreateFromUserProfileLanguages failed: {e}"))?;
        let res = engine
            .RecognizeAsync(&bmp)
            .map_err(|e| format!("OcrEngine::RecognizeAsync failed: {e}"))?
            .join()
            .map_err(|e| format!("OcrEngine join failed: {e}"))?;
        let lines = res
            .Lines()
            .map_err(|e| format!("OcrResult::Lines failed: {e}"))?;
        let n = lines.Size().unwrap_or(0);
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n {
            let Ok(line) = lines.GetAt(i) else { continue };
            let text = line
                .Text()
                .map(|s| collapse_ws_cap(&s.to_string(), 300))
                .unwrap_or_default();
            if text.is_empty() {
                continue;
            }
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            if let Ok(words) = line.Words() {
                let wn = words.Size().unwrap_or(0);
                for wi in 0..wn {
                    if let Ok(word) = words.GetAt(wi) {
                        if let Ok(br) = word.BoundingRect() {
                            let x1 = win_left + br.X.floor() as i32;
                            let y1 = win_top + br.Y.floor() as i32;
                            let x2 = win_left + (br.X + br.Width).ceil() as i32;
                            let y2 = win_top + (br.Y + br.Height).ceil() as i32;
                            min_x = min_x.min(x1);
                            min_y = min_y.min(y1);
                            max_x = max_x.max(x2);
                            max_y = max_y.max(y2);
                        }
                    }
                }
            }
            let rect = if min_x < max_x && min_y < max_y {
                [min_x, min_y, max_x, max_y]
            } else {
                [win_left, win_top, win_left + w, win_top + h]
            };
            out.push(OcrLine { text, rect });
        }
        Ok(out)
    }

    /// Captures live system audio output via native WASAPI loopback (`AUDCLNT_STREAMFLAGS_LOOPBACK`),
    /// resamples to 16 kHz mono PCM16, and writes a standard WAV file (zero `ffmpeg` / zero Stereo Mix).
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
            let wav = crate::audio_io::encode_wav_pcm16(&pcm16, out_rate, 1);
            if let Some(parent) = out_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(out_path, &wav).map_err(|e| format!("Failed to write WAV: {e}"))?;
            Ok(wav.len() as u64)
        }
    }

    pub fn ocr_find_text_in_hwnd(hwnd_raw: i64, query: &str) -> Result<UiHit, String> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Err("OCR query is empty.".to_string());
        }
        let lines = ocr_window_hwnd(hwnd_raw)?;
        let mut best: Option<(i32, OcrLine)> = None;
        for line in lines {
            let lo = line.text.to_lowercase();
            let score = if lo == q {
                3
            } else if lo.contains(&q) {
                2
            } else if q.split_whitespace().all(|tok| !tok.is_empty() && lo.contains(tok)) {
                1
            } else {
                0
            };
            if score > 0 && best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best = Some((score, line));
                if score == 3 {
                    break;
                }
            }
        }
        let Some((_, hit)) = best else {
            return Err(format!("WinRT OCR found no match for '{query}'."));
        };
        Ok(UiHit {
            cx: (hit.rect[0] + hit.rect[2]) / 2,
            cy: (hit.rect[1] + hit.rect[3]) / 2,
            name: hit.text,
            role: "ocr_text".to_string(),
            id: String::new(),
        })
    }

    // -----------------------------------------------------------------------
    // 9. Native WinRT SMTC (System Media Transport Controls — zero CDP)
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
}

#[cfg(not(windows))]
mod imp {
    use super::{BrowserTabInfo, BrowserUiNode, OcrLine, SmtcStatus, UiElement, UiHit};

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
    pub fn ui_invoke_control_in_hwnd(
        _hwnd_raw: i64,
        _name: &str,
        _role: &str,
        _element_id: &str,
        _invoke_pattern: bool,
    ) -> Result<(UiHit, &'static str), String> {
        Err("Windows COM unavailable".to_string())
    }
    pub fn ui_invoke_control_in_hwnd_at(
        _hwnd_raw: i64,
        _name: &str,
        _role: &str,
        _element_id: &str,
        _target_rect: Option<[i32; 4]>,
        _invoke_pattern: bool,
    ) -> Result<(UiHit, &'static str), String> {
        Err("Windows COM unavailable".to_string())
    }
    pub fn ui_scrape_active_markdown(_max_chars: usize) -> Result<String, String> {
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
    pub fn browser_list_tabs(_hwnd_raw: i64) -> Result<Vec<BrowserTabInfo>, String> {
        Err("Windows UIA unavailable".to_string())
    }
    pub fn browser_select_tab(_hwnd_raw: i64, _query: &str) -> Result<String, String> {
        Err("Windows UIA unavailable".to_string())
    }
    pub fn browser_snapshot_hwnd(_hwnd_raw: i64, _limit: usize) -> Result<(String, Vec<BrowserUiNode>), String> {
        Err("Windows UIA unavailable".to_string())
    }
    pub fn browser_read_hwnd(_hwnd_raw: i64, _max_chars: usize) -> Result<(String, String), String> {
        Err("Windows UIA unavailable".to_string())
    }
    pub fn smtc_media_action(_media_action: &str, _seek_secs: Option<i64>) -> Result<SmtcStatus, String> {
        Err("Windows SMTC unavailable".to_string())
    }
    pub fn ocr_profile_language() -> String {
        String::new()
    }
    pub fn ocr_window_hwnd(_hwnd_raw: i64) -> Result<Vec<OcrLine>, String> {
        Err("Windows WinRT OCR unavailable".to_string())
    }
    pub fn capture_system_audio_wasapi_wav(
        _duration_secs: f64,
        _out_path: &std::path::Path,
    ) -> Result<u64, String> {
        Err("Windows WASAPI loopback unavailable".to_string())
    }
    pub fn ocr_find_text_in_hwnd(_hwnd_raw: i64, _query: &str) -> Result<UiHit, String> {
        Err("Windows WinRT OCR unavailable".to_string())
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

pub fn ui_invoke_control_in_hwnd(
    hwnd_raw: i64,
    name: &str,
    role: &str,
    element_id: &str,
    invoke_pattern: bool,
) -> Result<(UiHit, &'static str), String> {
    imp::ui_invoke_control_in_hwnd(hwnd_raw, name, role, element_id, invoke_pattern)
}

pub fn ui_invoke_control_in_hwnd_at(
    hwnd_raw: i64,
    name: &str,
    role: &str,
    element_id: &str,
    target_rect: Option<[i32; 4]>,
    invoke_pattern: bool,
) -> Result<(UiHit, &'static str), String> {
    imp::ui_invoke_control_in_hwnd_at(hwnd_raw, name, role, element_id, target_rect, invoke_pattern)
}

pub fn ui_scrape_active_markdown(max_chars: usize) -> Result<String, String> {
    imp::ui_scrape_active_markdown(max_chars)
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

pub fn browser_list_tabs(hwnd_raw: i64) -> Result<Vec<BrowserTabInfo>, String> {
    imp::browser_list_tabs(hwnd_raw)
}

pub fn browser_select_tab(hwnd_raw: i64, query: &str) -> Result<String, String> {
    imp::browser_select_tab(hwnd_raw, query)
}

pub fn browser_snapshot_hwnd(hwnd_raw: i64, limit: usize) -> Result<(String, Vec<BrowserUiNode>), String> {
    imp::browser_snapshot_hwnd(hwnd_raw, limit)
}

pub fn browser_read_hwnd(hwnd_raw: i64, max_chars: usize) -> Result<(String, String), String> {
    imp::browser_read_hwnd(hwnd_raw, max_chars)
}

pub fn smtc_media_action(media_action: &str, seek_secs: Option<i64>) -> Result<SmtcStatus, String> {
    imp::smtc_media_action(media_action, seek_secs)
}

pub fn ocr_profile_language() -> String {
    imp::ocr_profile_language()
}

pub fn capture_system_audio_wasapi_wav(
    duration_secs: f64,
    out_path: &std::path::Path,
) -> Result<u64, String> {
    imp::capture_system_audio_wasapi_wav(duration_secs, out_path)
}

pub fn ocr_window_hwnd(hwnd_raw: i64) -> Result<Vec<OcrLine>, String> {
    imp::ocr_window_hwnd(hwnd_raw)
}

pub fn ocr_find_text_in_hwnd(hwnd_raw: i64, query: &str) -> Result<UiHit, String> {
    imp::ocr_find_text_in_hwnd(hwnd_raw, query)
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

    #[test]
    #[ignore = "needs a live Windows audio render device"]
    fn wasapi_loopback_live_writes_valid_wav() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("wasapi-loopback-live-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let out = dir.join("loop.wav");
        let bytes = capture_system_audio_wasapi_wav(0.6, &out).expect("wasapi loopback wav");
        let data = std::fs::read(&out).expect("read wav");
        assert_eq!(bytes, data.len() as u64);
        assert!(data.len() > 1000, "wav too small: {}", data.len());
        assert_eq!(&data[0..4], b"RIFF");
        assert_eq!(&data[8..12], b"WAVE");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
