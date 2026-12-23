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
pub struct OcrWord {
    pub text: String,
    pub rect: [i32; 4],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrLine {
    pub text: String,
    pub rect: [i32; 4],
    pub words: Vec<OcrWord>,
}

/// Proportionally slices `rect` horizontally to the matched character span `[byte_start..byte_end]` in `haystack`.
fn interpolate_char_span_rect(haystack: &str, byte_start: usize, byte_end: usize, rect: [i32; 4]) -> [i32; 4] {
    let total_chars = haystack.chars().count().max(1);
    let start_chars = haystack[..byte_start.min(haystack.len())].chars().count();
    let end_chars = haystack[..byte_end.min(haystack.len())].chars().count().max(start_chars + 1);
    let w = (rect[2] - rect[0]).max(1) as f64;
    let x1 = rect[0] + ((start_chars as f64 / total_chars as f64) * w).floor() as i32;
    let x2 = rect[0] + ((end_chars as f64 / total_chars as f64) * w).ceil() as i32;
    [x1.clamp(rect[0], rect[2]), rect[1], x2.clamp(x1 + 1, rect[2].max(x1 + 1)), rect[3]]
}

/// Resolves the tightest word- or span-level `UiHit` for `query` across WinRT OCR lines.
pub fn find_best_ocr_hit(lines: &[OcrLine], query: &str) -> Option<UiHit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let q_compact: String = q.split_whitespace().collect();
    // (tier, negative_width_tiebreak, rect, matched_text)
    let mut best: Option<(i32, i32, [i32; 4], String)> = None;
    let mut consider = |tier: i32, rect: [i32; 4], name: String| {
        let neg_w = -(rect[2] - rect[0]).max(1);
        let better = best
            .as_ref()
            .map(|(bt, bw, _, _)| (tier, neg_w) > (*bt, *bw))
            .unwrap_or(true);
        if better {
            best = Some((tier, neg_w, rect, name));
        }
    };

    for line in lines {
        if !line.words.is_empty() {
            let w_lowers: Vec<String> = line.words.iter().map(|w| w.text.trim().to_lowercase()).collect();
            for (i, w) in line.words.iter().enumerate() {
                let wl = &w_lowers[i];
                if wl == &q || (!q_compact.is_empty() && wl == &q_compact) {
                    consider(5, w.rect, w.text.clone());
                } else if let Some(pos) = wl.find(&q) {
                    let sub_rect = interpolate_char_span_rect(wl, pos, pos + q.len(), w.rect);
                    consider(3, sub_rect, w.text.clone());
                }
                // Contiguous multi-word spans up to 6 words for phrases like "Sign In" or spaced Thai.
                let max_end = (i + 6).min(line.words.len());
                let mut joined_space = wl.clone();
                let mut joined_compact = wl.clone();
                let mut urect = w.rect;
                for j in (i + 1)..max_end {
                    joined_space.push(' ');
                    joined_space.push_str(&w_lowers[j]);
                    joined_compact.push_str(&w_lowers[j]);
                    let r = line.words[j].rect;
                    urect = [
                        urect[0].min(r[0]),
                        urect[1].min(r[1]),
                        urect[2].max(r[2]),
                        urect[3].max(r[3]),
                    ];
                    if joined_space == q || (!q_compact.is_empty() && joined_compact == q_compact) {
                        let span_text = line.words[i..=j]
                            .iter()
                            .map(|x| x.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ");
                        consider(4, urect, span_text);
                    } else if joined_space.contains(&q) {
                        let span_text = line.words[i..=j]
                            .iter()
                            .map(|x| x.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ");
                        consider(2, urect, span_text);
                        break;
                    }
                }
            }
        } else {
            let lo = line.text.to_lowercase();
            if lo == q {
                consider(4, line.rect, line.text.clone());
            } else if let Some(pos) = lo.find(&q) {
                let sub_rect = interpolate_char_span_rect(&lo, pos, pos + q.len(), line.rect);
                consider(2, sub_rect, line.text.clone());
            } else if q.split_whitespace().all(|tok| !tok.is_empty() && lo.contains(tok)) {
                consider(1, line.rect, line.text.clone());
            }
        }
    }

    let (_, _, rect, name) = best?;
    Some(UiHit {
        cx: (rect[0] + rect[2]) / 2,
        cy: (rect[1] + rect[3]) / 2,
        name,
        role: "ocr_text".to_string(),
        id: String::new(),
    })
}

#[cfg(windows)]
mod imp {
    use super::{find_best_ocr_hit, BrowserTabInfo, BrowserUiNode, OcrLine, OcrWord, SmtcStatus, UiElement, UiHit};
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
        AutomationElementMode_Full, AutomationElementMode_None, CUIAutomation,
        ExpandCollapseState_Expanded, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
        IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
        IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern,
        TreeScope_Descendants, TreeScope_Element, UIA_AutomationIdPropertyId,
        UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId,
        UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId,
        UIA_EditControlTypeId, UIA_ExpandCollapsePatternId, UIA_GroupControlTypeId,
        UIA_HyperlinkControlTypeId, UIA_InvokePatternId, UIA_IsOffscreenPropertyId,
        UIA_IsPasswordPropertyId, UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId,
        UIA_NamePropertyId, UIA_RadioButtonControlTypeId, UIA_SelectionItemIsSelectedPropertyId,
        UIA_SelectionItemPatternId, UIA_SliderControlTypeId, UIA_TabItemControlTypeId,
        UIA_TextControlTypeId, UIA_TogglePatternId, UIA_ToggleToggleStatePropertyId,
        UIA_TreeItemControlTypeId, UIA_ValuePatternId, UIA_ValueValuePropertyId,
        UIA_CONTROLTYPE_ID, UIA_PROPERTY_ID,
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

    /// Maps a normalized role query to its exact UIA control type for server-side `FindAllBuildCache` filtering.
    pub(super) fn role_to_control_type(want_role: &str) -> Option<UIA_CONTROLTYPE_ID> {
        match want_role.trim().to_ascii_lowercase().as_str() {
            "button" => Some(UIA_ButtonControlTypeId),
            "link" | "hyperlink" => Some(UIA_HyperlinkControlTypeId),
            "input" | "edit" => Some(UIA_EditControlTypeId),
            "select" | "combobox" => Some(UIA_ComboBoxControlTypeId),
            "checkbox" => Some(UIA_CheckBoxControlTypeId),
            "radio" | "radiobutton" => Some(UIA_RadioButtonControlTypeId),
            "menuitem" => Some(UIA_MenuItemControlTypeId),
            "listitem" => Some(UIA_ListItemControlTypeId),
            "treeitem" => Some(UIA_TreeItemControlTypeId),
            "tab" | "tabitem" => Some(UIA_TabItemControlTypeId),
            "slider" => Some(UIA_SliderControlTypeId),
            "region" | "group" => Some(UIA_GroupControlTypeId),
            "text" => Some(UIA_TextControlTypeId),
            _ => None,
        }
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
            let cond = if let Some(ct_id) = role_to_control_type(&want_role) {
                uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(ct_id.0))
                    .map_err(|e| format!("CreatePropertyCondition failed: {e}"))?
            } else {
                uia.CreateTrueCondition()
                    .map_err(|e| format!("CreateTrueCondition failed: {e}"))?
            };
            // Pre-fetch all matching properties in one cross-process COM IPC roundtrip while keeping live elements for patterns.
            let cache_res = uia.CreateCacheRequest().and_then(|cache| {
                for &prop in &[
                    UIA_IsPasswordPropertyId,
                    UIA_IsOffscreenPropertyId,
                    UIA_ControlTypePropertyId,
                    UIA_AutomationIdPropertyId,
                    UIA_NamePropertyId,
                    UIA_BoundingRectanglePropertyId,
                ] {
                    let _ = cache.AddProperty(prop);
                }
                let _ = cache.SetTreeScope(TreeScope_Element);
                let _ = cache.SetAutomationElementMode(AutomationElementMode_Full);
                root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache)
            });
            let (all, use_cached) = match cache_res {
                Ok(arr) => (arr, true),
                Err(_) => (
                    root.FindAll(TreeScope_Descendants, &cond)
                        .map_err(|e| format!("UIA FindAll failed: {e}"))?,
                    false,
                ),
            };
            let len = all.Length().unwrap_or(0);

            type BestUiCandidate = ((u8, u8, u8, u8), UiHit, IUIAutomationElement);
            let mut best: Option<BestUiCandidate> = None;
            let wants_address_bar = want_name.contains("address")
                || want_name.contains("url")
                || want_name.contains("ที่อยู่")
                || want_id.contains("omnibox")
                || want_id.contains("address");
            for i in 0..len {
                let Ok(el) = all.GetElement(i) else { continue };
                let is_pw = if use_cached { el.CachedIsPassword() } else { el.CurrentIsPassword() }
                    .map(|b| b.as_bool())
                    .unwrap_or(false);
                if is_pw {
                    continue;
                }
                // Only reject offscreen controls when targeting the foreground window.
                let is_offscreen = if use_cached { el.CachedIsOffscreen() } else { el.CurrentIsOffscreen() }
                    .map(|b| b.as_bool())
                    .unwrap_or(true);
                if hwnd_raw == 0 && is_offscreen {
                    continue;
                }
                let ct = (if use_cached { el.CachedControlType() } else { el.CurrentControlType() })
                    .ok()
                    .and_then(control_type_name)
                    .unwrap_or("Control");
                if !role_matches(&want_role, ct) {
                    continue;
                }
                let el_id = (if use_cached { el.CachedAutomationId() } else { el.CurrentAutomationId() })
                    .map(|b| collapse_ws_cap(&b.to_string(), 80))
                    .unwrap_or_default();
                let el_name = (if use_cached { el.CachedName() } else { el.CurrentName() })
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
                let Ok(rc) = (if use_cached {
                    el.CachedBoundingRectangle()
                } else {
                    el.CurrentBoundingRectangle()
                }) else {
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
                // Avoid letting the browser chrome address bar ("Address and search bar") hijack in-page "search" queries.
                let el_name_lo = el_name.to_lowercase();
                let is_address_bar = el_name_lo.contains("address and search")
                    || el_name_lo.contains("address bar")
                    || el_name_lo.contains("แถบที่อยู่");
                let not_address_bar: u8 = if is_address_bar && !wants_address_bar && target_rect.is_none() {
                    0
                } else {
                    1
                };
                let score = (rect_score, not_address_bar, name_score, role_prio);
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
                if let Ok(ec) = el.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId) {
                    let expanded = ec
                        .CurrentExpandCollapseState()
                        .map(|s| s == ExpandCollapseState_Expanded)
                        .unwrap_or(false);
                    if expanded {
                        if ec.Collapse().is_ok() {
                            return Ok((hit, "background_uia_collapse"));
                        }
                    } else if ec.Expand().is_ok() {
                        return Ok((hit, "background_uia_expand"));
                    }
                }
            }
            Ok((hit, "uia_rect_only"))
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
            for px in out.as_chunks_mut::<4>().0 {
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

    #[path = "../browser_uia.rs"]
    mod browser_uia;
    #[path = "../msaa.rs"]
    mod msaa;
    #[path = "../ocr.rs"]
    mod ocr;
    pub use browser_uia::{browser_list_tabs, browser_read_hwnd, browser_select_tab, browser_snapshot_hwnd};
    use msaa::{msaa_list_tabs, msaa_read_hwnd, msaa_select_tab, msaa_snapshot_hwnd};
    pub use ocr::{ocr_find_text_in_hwnd, ocr_profile_language, ocr_window_hwnd};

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

/// Returns true when `via` indicates a completed background UIA pattern invocation (no mouse movement).
pub fn is_background_uia_via(via: &str) -> bool {
    matches!(
        via,
        "background_uia_invoke"
            | "background_uia_select"
            | "background_uia_toggle"
            | "background_uia_expand"
            | "background_uia_collapse"
    )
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


pub mod apps;
pub use apps::{enumerate_apps_folder, enumerate_registry_app_paths, NativeApp};

#[cfg(all(test, windows))]
mod tests;
