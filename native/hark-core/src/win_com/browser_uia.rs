//! Native Win32/UIA browser tab, snapshot, and spatial reader helpers.

use super::*;

    // -----------------------------------------------------------------------
    // 8. Native Win32/UIA Browser Control (tabs, snapshot, read, zero CDP)
    // -----------------------------------------------------------------------

    pub(super) fn uia_root_for_hwnd(hwnd_raw: i64) -> Result<(IUIAutomation, IUIAutomationElement), String> {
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

    /// Builds an `OrCondition` matching any of the given UIA control types.
    fn uia_control_type_condition(
        uia: &IUIAutomation,
        types: &[UIA_CONTROLTYPE_ID],
    ) -> Result<IUIAutomationCondition, String> {
        unsafe {
            let mut conds: Vec<IUIAutomationCondition> = Vec::with_capacity(types.len());
            for &ct in types {
                let c = uia
                    .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(ct.0))
                    .map_err(|e| format!("CreatePropertyCondition failed: {e}"))?;
                conds.push(c);
            }
            match conds.len() {
                0 => Err("Empty control type list.".to_string()),
                1 => Ok(conds.remove(0)),
                _ => {
                    let mut acc = conds.remove(0);
                    for next in conds {
                        acc = uia
                            .CreateOrCondition(&acc, &next)
                            .map_err(|e| format!("CreateOrCondition failed: {e}"))?;
                    }
                    Ok(acc)
                }
            }
        }
    }

    /// Queries descendants in one cross-process IPC roundtrip using `CacheRequest` + `AutomationElementMode_None`.
    fn uia_find_cached(
        uia: &IUIAutomation,
        root: &IUIAutomationElement,
        types: &[UIA_CONTROLTYPE_ID],
        props: &[UIA_PROPERTY_ID],
    ) -> Result<Vec<IUIAutomationElement>, String> {
        unsafe {
            let combined = uia_control_type_condition(uia, types)?;
            let cache = uia
                .CreateCacheRequest()
                .map_err(|e| format!("CreateCacheRequest failed: {e}"))?;
            for &prop in props {
                let _ = cache.AddProperty(prop);
            }
            let _ = cache.SetTreeScope(TreeScope_Element);
            let _ = cache.SetAutomationElementMode(AutomationElementMode_None);
            let arr = root
                .FindAllBuildCache(TreeScope_Descendants, &combined, &cache)
                .map_err(|e| format!("UIA FindAllBuildCache failed: {e}"))?;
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

    fn uia_cached_string(el: &IUIAutomationElement, prop: UIA_PROPERTY_ID) -> String {
        unsafe {
            el.GetCachedPropertyValue(prop)
                .ok()
                .map(|v| v.to_string())
                .unwrap_or_default()
        }
    }

    fn uia_cached_i32(el: &IUIAutomationElement, prop: UIA_PROPERTY_ID) -> Option<i32> {
        unsafe {
            el.GetCachedPropertyValue(prop)
                .ok()
                .and_then(|v| i32::try_from(&v).ok())
        }
    }

    /// Reads the browser address-bar URL and prefers the webpage `Document` subtree for scanning.
    fn find_url_and_scan_root(
        uia: &IUIAutomation,
        root: IUIAutomationElement,
    ) -> (String, IUIAutomationElement) {
        let mut url = String::new();
        let edits = uia_find_cached(
            uia,
            &root,
            &[UIA_EditControlTypeId],
            &[UIA_NamePropertyId, UIA_ValueValuePropertyId],
        )
        .or_else(|_| uia_find_by_control_types(uia, &root, &[UIA_EditControlTypeId]));
        if let Ok(edits) = edits {
            for el in edits {
                let name = collapse_ws_cap(
                    &unsafe { el.CachedName().or_else(|_| el.CurrentName()) }
                        .map(|b| b.to_string())
                        .unwrap_or_default(),
                    120,
                );
                let val = collapse_ws_cap(&uia_cached_string(&el, UIA_ValueValuePropertyId), 240);
                let val = if val.is_empty() {
                    unsafe {
                        el.GetCurrentPattern(UIA_ValuePatternId)
                            .ok()
                            .and_then(|p| p.cast::<IUIAutomationValuePattern>().ok())
                            .and_then(|vp| vp.CurrentValue().ok())
                            .map(|b| collapse_ws_cap(&b.to_string(), 240))
                            .unwrap_or_default()
                    }
                } else {
                    val
                };
                let nl = name.to_lowercase();
                if nl.contains("address") || nl.contains("search bar") || nl.contains("ที่อยู่") || val.starts_with("http") {
                    url = val;
                    break;
                }
            }
        }
        let scan_root = uia_find_by_control_types(uia, &root, &[UIA_DocumentControlTypeId])
            .ok()
            .and_then(|docs| {
                docs.into_iter().find(|d| unsafe {
                    d.CurrentBoundingRectangle()
                        .map(|r| (r.right - r.left) >= 200 && (r.bottom - r.top) >= 150)
                        .unwrap_or(false)
                })
            })
            .unwrap_or(root);
        (url, scan_root)
    }

    fn uia_cached_bool(el: &IUIAutomationElement, prop: UIA_PROPERTY_ID) -> bool {
        unsafe {
            el.GetCachedPropertyValue(prop)
                .ok()
                .and_then(|v| bool::try_from(&v).ok())
                .unwrap_or(false)
        }
    }

    fn uia_find_by_control_types(
        uia: &IUIAutomation,
        root: &IUIAutomationElement,
        types: &[UIA_CONTROLTYPE_ID],
    ) -> Result<Vec<IUIAutomationElement>, String> {
        if types.is_empty() {
            return Ok(Vec::new());
        }
        unsafe {
            let combined = uia_control_type_condition(uia, types)?;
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
            if let Ok(elems) = uia_find_cached(
                &uia,
                &root,
                &[UIA_TabItemControlTypeId],
                &[UIA_NamePropertyId, UIA_SelectionItemIsSelectedPropertyId],
            ) {
                let mut tabs = Vec::new();
                for el in elems {
                    let raw_name = unsafe { el.CachedName() }
                        .map(|b| b.to_string())
                        .unwrap_or_default();
                    let title = collapse_ws_cap(&raw_name, 160);
                    if title.is_empty() {
                        continue;
                    }
                    let selected = uia_cached_bool(&el, UIA_SelectionItemIsSelectedPropertyId);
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

    pub(super) fn resolve_tab_query<T, F>(items: &[T], query: &str, f: F) -> Result<usize, String>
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

    /// Rejects tiny `<6x6` ghost rects and controls whose center lies outside the visible `viewport`.
    pub(crate) fn rect_in_viewport(rect: [i32; 4], viewport: Option<[i32; 4]>) -> bool {
        let [l, t, r, b] = rect;
        if r - l < 6 || b - t < 6 {
            return false;
        }
        if let Some([vl, vt, vr, vb]) = viewport {
            if vr > vl && vb > vt {
                let cx = l + (r - l) / 2;
                let cy = t + (b - t) / 2;
                if cx < vl || cx > vr || cy < vt || cy > vb {
                    return false;
                }
            }
        }
        true
    }

    /// Ranks interactive roles so spatial deduplication keeps the richest clickable control.
    fn snap_role_priority(role: &str) -> u8 {
        match role {
            "button" | "link" | "input" | "select" | "tab" | "menuitem" => 3,
            "checkbox" | "radio" | "slider" => 2,
            _ => 1,
        }
    }

    pub fn browser_snapshot_hwnd(
        hwnd_raw: i64,
        limit: usize,
    ) -> Result<(String, Vec<BrowserUiNode>), String> {
        let _com = ComGuard::init();
        if let Ok((uia, root)) = uia_root_for_hwnd(hwnd_raw) {
            let (mut url, scan_root) = find_url_and_scan_root(&uia, root);
            const SNAP_TYPES: &[UIA_CONTROLTYPE_ID] = &[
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
            ];
            const SNAP_PROPS: &[UIA_PROPERTY_ID] = &[
                UIA_NamePropertyId,
                UIA_ControlTypePropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsPasswordPropertyId,
                UIA_ValueValuePropertyId,
            ];
            let skip_offscreen = hwnd_raw == 0 || !crate::win32_native::is_window_minimized(hwnd_raw);
            let viewport_rect: Option<[i32; 4]> = if skip_offscreen {
                unsafe { scan_root.CurrentBoundingRectangle().ok() }
                    .filter(|r| r.right > r.left && r.bottom > r.top)
                    .map(|r| [r.left, r.top, r.right, r.bottom])
            } else {
                None
            };
            let cached_res = uia_find_cached(&uia, &scan_root, SNAP_TYPES, SNAP_PROPS);
            let use_cached = cached_res.is_ok();
            let elems_res = cached_res.or_else(|_| uia_find_by_control_types(&uia, &scan_root, SNAP_TYPES));
            if let Ok(elems) = elems_res {
                unsafe {
                    let mut nodes = Vec::with_capacity(limit.min(300));
                    for el in elems {
                        let is_pw = if use_cached {
                            el.CachedIsPassword()
                        } else {
                            el.CurrentIsPassword()
                        }
                        .map(|b| b.as_bool())
                        .unwrap_or(false);
                        if is_pw {
                            continue;
                        }
                        let Ok(ct) = (if use_cached {
                            el.CachedControlType()
                        } else {
                            el.CurrentControlType()
                        }) else {
                            continue;
                        };
                        let name = collapse_ws_cap(
                            &(if use_cached { el.CachedName() } else { el.CurrentName() })
                                .map(|b| b.to_string())
                                .unwrap_or_default(),
                            120,
                        );
                        let val = if use_cached {
                            collapse_ws_cap(&uia_cached_string(&el, UIA_ValueValuePropertyId), 240)
                        } else {
                            el.GetCurrentPattern(UIA_ValuePatternId)
                                .ok()
                                .and_then(|p| p.cast::<IUIAutomationValuePattern>().ok())
                                .and_then(|vp| vp.CurrentValue().ok())
                                .map(|b| collapse_ws_cap(&b.to_string(), 240))
                                .unwrap_or_default()
                        };
                        if url.is_empty() && ct == UIA_EditControlTypeId {
                            let nl = name.to_lowercase();
                            if nl.contains("address") || nl.contains("search bar") || nl.contains("ที่อยู่") || val.starts_with("http") {
                                url = val.clone();
                            }
                        }
                        if nodes.len() >= limit {
                            if !url.is_empty() {
                                break;
                            }
                            continue;
                        }
                        let is_offscreen = if use_cached {
                            el.CachedIsOffscreen()
                        } else {
                            el.CurrentIsOffscreen()
                        }
                        .map(|b| b.as_bool())
                        .unwrap_or(false);
                        if skip_offscreen && is_offscreen {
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
                        } else {
                            continue;
                        };
                        if name.is_empty() && val.is_empty() {
                            continue;
                        }
                        let Ok(r) = (if use_cached {
                            el.CachedBoundingRectangle()
                        } else {
                            el.CurrentBoundingRectangle()
                        }) else {
                            continue;
                        };
                        let rect = [r.left, r.top, r.right, r.bottom];
                        if !rect_in_viewport(rect, viewport_rect) {
                            continue;
                        }
                        // Deduplicate nested identical controls (e.g. YouTube sidebar double-wrapped <a> tags),
                        // keeping whichever node has higher interactive role priority or a non-empty value/URL.
                        let cx = rect[0] + (rect[2] - rect[0]) / 2;
                        let cy = rect[1] + (rect[3] - rect[1]) / 2;
                        if let Some(prev) = nodes.iter_mut().find(|prev: &&mut BrowserUiNode| {
                            let pcx = prev.rect[0] + (prev.rect[2] - prev.rect[0]) / 2;
                            let pcy = prev.rect[1] + (prev.rect[3] - prev.rect[1]) / 2;
                            prev.name == name && (pcx - cx).abs() <= 8 && (pcy - cy).abs() <= 8
                        }) {
                            if snap_role_priority(role) > snap_role_priority(&prev.role) {
                                prev.role = role.to_string();
                                prev.rect = rect;
                            }
                            if prev.value.is_empty() && !val.is_empty() {
                                prev.value = val;
                            }
                            continue;
                        }
                        nodes.push(BrowserUiNode {
                            role: role.to_string(),
                            name,
                            value: val,
                            rect,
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
            let (url, scan_root) = find_url_and_scan_root(&uia, root);
            best_url = url;
            let skip_offscreen = hwnd_raw == 0 || !crate::win32_native::is_window_minimized(hwnd_raw);
            const READ_TYPES: &[UIA_CONTROLTYPE_ID] = &[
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
            ];
            const READ_PROPS: &[UIA_PROPERTY_ID] = &[
                UIA_NamePropertyId,
                UIA_ControlTypePropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsPasswordPropertyId,
                UIA_ValueValuePropertyId,
                UIA_SelectionItemIsSelectedPropertyId,
                UIA_ToggleToggleStatePropertyId,
            ];
            let cached_res = uia_find_cached(&uia, &scan_root, READ_TYPES, READ_PROPS);
            let use_cached = cached_res.is_ok();
            let elems_res = cached_res.or_else(|_| uia_find_by_control_types(&uia, &scan_root, READ_TYPES));
            if let Ok(elems) = elems_res {
                unsafe {
                    use std::collections::HashMap;
                    let mut items: Vec<(i32, i32, u8, String)> = Vec::with_capacity(128);
                    // Spatial+name dedup: collapses double-wrapped <a> tags and plain Text duplicating sibling links/buttons,
                    // always keeping the richer interactive role (tab/btn/link/input > plain text).
                    let mut seen: HashMap<(String, i32, i32), usize> = HashMap::new();
                    for el in elems.into_iter().take(1200) {
                        let is_pw = if use_cached { el.CachedIsPassword() } else { el.CurrentIsPassword() }
                            .map(|b| b.as_bool())
                            .unwrap_or(false);
                        if is_pw {
                            continue;
                        }
                        let is_offscreen = if use_cached { el.CachedIsOffscreen() } else { el.CurrentIsOffscreen() }
                            .map(|b| b.as_bool())
                            .unwrap_or(false);
                        if skip_offscreen && is_offscreen {
                            continue;
                        }
                        let Ok(r) = (if use_cached { el.CachedBoundingRectangle() } else { el.CurrentBoundingRectangle() }) else {
                            continue;
                        };
                        if r.right <= r.left || r.bottom <= r.top {
                            continue;
                        }
                        let Ok(ct) = (if use_cached { el.CachedControlType() } else { el.CurrentControlType() }) else {
                            continue;
                        };
                        let name = collapse_ws_cap(
                            &(if use_cached { el.CachedName() } else { el.CurrentName() })
                                .map(|b| b.to_string())
                                .unwrap_or_default(),
                            260,
                        );
                        let val = if use_cached {
                            collapse_ws_cap(&uia_cached_string(&el, UIA_ValueValuePropertyId), 140)
                        } else {
                            el.GetCurrentPattern(UIA_ValuePatternId)
                                .ok()
                                .and_then(|p| p.cast::<IUIAutomationValuePattern>().ok())
                                .and_then(|vp| vp.CurrentValue().ok())
                                .map(|b| collapse_ws_cap(&b.to_string(), 140))
                                .unwrap_or_default()
                        };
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
                        let selected = if use_cached {
                            uia_cached_bool(&el, UIA_SelectionItemIsSelectedPropertyId)
                        } else {
                            el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                                .ok()
                                .and_then(|s| s.CurrentIsSelected().ok())
                                .map(|b| b.as_bool())
                                .unwrap_or(false)
                        };
                        let toggle = if use_cached {
                            uia_cached_i32(&el, UIA_ToggleToggleStatePropertyId)
                        } else {
                            el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                                .ok()
                                .and_then(|t| t.CurrentToggleState().ok())
                                .map(|st| st.0)
                        };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_in_viewport_culls_ghost_and_off_viewport_controls() {
        let vp = Some([0, 80, 1920, 1040]);
        // Visible button inside viewport passes.
        assert!(rect_in_viewport([100, 120, 220, 156], vp));
        // Tiny <6px ghost/spacer rect is rejected.
        assert!(!rect_in_viewport([100, 120, 104, 140], vp));
        assert!(!rect_in_viewport([100, 120, 140, 124], vp));
        // Virtualized YouTube card scrolled below viewport (center y = 1350 > 1040) is culled.
        assert!(!rect_in_viewport([200, 1200, 520, 1500], vp));
        // Card scrolled above viewport (center y = 30 < 80) is culled.
        assert!(!rect_in_viewport([200, 10, 520, 50], vp));
        // Minimized window (viewport = None) still checks minimum dimensions.
        assert!(rect_in_viewport([10, 10, 40, 30], None));
        assert!(!rect_in_viewport([0, 0, 0, 0], None));
    }

    #[test]
    fn snap_role_priority_prefers_direct_interactive_controls() {
        assert!(snap_role_priority("button") > snap_role_priority("listitem"));
        assert!(snap_role_priority("link") > snap_role_priority("treeitem"));
        assert!(snap_role_priority("input") > snap_role_priority("checkbox"));
    }
}

