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
        UIA_HyperlinkControlTypeId, UIA_InvokePatternId, UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId,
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

    #[path = "../audio_com.rs"]
    mod audio_com;
    #[path = "../dxgi_capture.rs"]
    mod dxgi_capture;
    #[path = "../uia_control.rs"]
    mod uia_control;
    pub use audio_com::{
        audio_app_op, audio_master_op, capture_system_audio_wasapi_wav, duck_sessions_collect,
        restore_ducked_sessions, smtc_media_action,
    };
    pub use dxgi_capture::capture_rect_dxgi_bgra;
    #[cfg(test)]
    pub(super) use uia_control::role_to_control_type;
    use uia_control::collapse_ws_cap;
    pub use uia_control::{
        ui_find_control, ui_invoke_control_in_hwnd, ui_invoke_control_in_hwnd_at, ui_tree_active,
    };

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
