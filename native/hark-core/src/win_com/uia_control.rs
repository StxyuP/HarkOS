use super::*;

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

pub(super) fn collapse_ws_cap(s: &str, max: usize) -> String {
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
pub(crate) fn role_to_control_type(want_role: &str) -> Option<UIA_CONTROLTYPE_ID> {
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
                UIA_IsEnabledPropertyId,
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
            || want_name.contains("เธ—เธตเนเธญเธขเธนเน")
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
                || el_name_lo.contains("เนเธ–เธเธ—เธตเนเธญเธขเธนเน");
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
        let is_enabled = (if use_cached { el.CachedIsEnabled() } else { el.CurrentIsEnabled() })
            .map(|b| b.as_bool())
            .unwrap_or(true);
        if !is_enabled {
            return Err(format!("Control '{}' ({}) is disabled and cannot be invoked.", hit.name, hit.role));
        }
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
