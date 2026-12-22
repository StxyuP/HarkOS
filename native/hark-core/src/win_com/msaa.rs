//! Win32 MSAA (`oleacc.dll` / `IAccessible`) fallback walker for Chromium/Brave.

use super::browser_uia::resolve_tab_query;
use super::*;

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

    pub(super) fn msaa_list_tabs(hwnd_raw: i64) -> Result<Vec<BrowserTabInfo>, String> {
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

    pub(super) fn msaa_select_tab(hwnd_raw: i64, query: &str) -> Result<String, String> {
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

    pub(super) fn msaa_snapshot_hwnd(hwnd_raw: i64, limit: usize) -> Result<(String, Vec<BrowserUiNode>), String> {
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

    pub(super) fn msaa_read_hwnd(hwnd_raw: i64, max_chars: usize) -> Result<(String, String), String> {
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

