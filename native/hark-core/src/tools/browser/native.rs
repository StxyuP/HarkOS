//! Native Win32/UIA/MSAA browser control: focus, tabs, snapshot, ref actions, media, and read delta.

use super::args::or_empty;
use super::lock_state;
use crate::tools::{act, dispatch};
use serde_json::{json, Value};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Native Win32 UIA / WinRT SMTC / WinRT OCR implementations
// ---------------------------------------------------------------------------

fn ensure_browser_focused_for_os_input(action: &str) -> Result<(), Value> {
    if action == "media_tab" {
        return Ok(());
    }
    let active_ok = crate::win32_native::active_window()
        .map(|w| is_browser_window(w.pid, &w.title))
        .unwrap_or(false);
    if active_ok {
        return Ok(());
    }
    if let Some((hwnd, _)) = find_browser_hwnd() {
        let _ = crate::win32_native::focus_window(hwnd);
        std::thread::sleep(Duration::from_millis(80));
        if let Ok(after) = crate::win32_native::active_window() {
            if is_browser_window(after.pid, &after.title) {
                return Ok(());
            }
        }
    }
    let cur_title = crate::win32_native::active_window()
        .map(|w| w.title)
        .unwrap_or_default();
    Err(json!({
        "error": format!(
            "Refused to send browser '{action}' shortcut because the browser window is not focused (active window: '{cur_title}')."
        ),
        "driver": "desktop_os",
        "browser_action": action,
        "active_window": cur_title,
        "verified": false,
    }))
}

pub(super) fn browser_os_action(action: &str, act_args: Value) -> Value {
    if let Err(guard_err) = ensure_browser_focused_for_os_input(action) {
        return guard_err;
    }
    match dispatch("act", &act_args) {
        Ok(mut res) => {
            if let Some(obj) = res.as_object_mut() {
                obj.entry("driver".to_string()).or_insert_with(|| json!("desktop_os"));
                obj.insert("browser_action".to_string(), json!(action));
            }
            res
        }
        Err(e) => json!({"error": format!("browser {action} failed: {e}")}),
    }
}

/// Runs in-tab search (`/` for YouTube search box, `ctrl+f` for generic pages) without touching the address bar.
fn native_search_in_tab(args: &Value) -> Value {
    let query = ["query", "text", "target"]
        .iter()
        .map(|k| or_empty(args, k).trim().to_string())
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    if query.is_empty() {
        return json!({
            "error": "search_in_tab requires query='...'.",
            "driver": "win32_uia",
        });
    }
    let Some((hwnd, win_title)) = find_browser_hwnd() else {
        return json!({
            "error": "No open browser window found for search_in_tab.",
            "driver": "win32_uia",
        });
    };
    let site = or_empty(args, "site").trim().to_lowercase();
    let is_youtube = site == "youtube" || win_title.to_lowercase().contains("youtube");
    let _ = crate::win32_native::focus_window(hwnd);
    if is_youtube {
        let mut out = browser_os_action(
            "search_in_tab",
            json!({"action": "chain", "actions": [
                {"action": "hotkey", "keys": "Escape"},
                {"action": "hotkey", "keys": "/"},
                {"action": "hotkey", "keys": "ctrl+a"},
                {"action": "type", "text": query},
                {"action": "hotkey", "keys": "Enter"}
            ]}),
        );
        if let Some(obj) = out.as_object_mut() {
            obj.insert("via".to_string(), json!("youtube_slash_shortcut"));
            obj.insert("query".to_string(), json!(query));
        }
        return out;
    }
    let mut out = browser_os_action(
        "search_in_tab",
        json!({"action": "chain", "actions": [
            {"action": "hotkey", "keys": "ctrl+f"},
            {"action": "hotkey", "keys": "ctrl+a"},
            {"action": "type", "text": query},
            {"action": "hotkey", "keys": "Enter"}
        ]}),
    );
    if let Some(obj) = out.as_object_mut() {
        obj.insert("via".to_string(), json!("browser_ctrl_f"));
        obj.insert("query".to_string(), json!(query));
    }
    out
}

pub(super) fn native_media_tab(args: &Value) -> Value {
    let ma = or_empty(args, "media_action").trim().to_lowercase();
    if ma == "search_in_tab" {
        return native_search_in_tab(args);
    }
    let seek_secs = args
        .get("seek")
        .and_then(|v| v.as_str())
        .and_then(parse_seek_seconds);
    if matches!(
        ma.as_str(),
        "" | "status" | "play" | "pause" | "toggle" | "next" | "previous" | "seek"
    ) {
        if let Ok(st) = crate::win_com::smtc_media_action(&ma, seek_secs) {
            return json!({
                "status": "ok",
                "driver": "winrt_smtc",
                "media_action": if ma.is_empty() { "status" } else { ma.as_str() },
                "app_id": st.app_id,
                "title": st.title,
                "artist": st.artist,
                "album": st.album,
                "playback_status": st.playback_status,
                "position_secs": st.position_secs,
                "duration_secs": st.duration_secs,
            });
        }
        if ma.is_empty() || ma == "status" {
            return json!({
                "status": "idle",
                "playing": false,
                "driver": "winrt_smtc",
                "media_action": "status",
                "note": "No active media session is currently playing."
            });
        }
    }
    let act_args = match ma.as_str() {
        "play" | "pause" | "toggle" | "" => json!({"action": "media", "media_action": "play_pause"}),
        "mute" | "unmute" => json!({"action": "hotkey", "keys": "m"}),
        "next" => json!({"action": "media", "media_action": "next"}),
        "previous" => json!({"action": "media", "media_action": "previous"}),
        "volume_up" => json!({"action": "media", "media_action": "volume_up"}),
        "volume_down" => json!({"action": "media", "media_action": "volume_down"}),
        _ => {
            return json!({
                "error": format!("media_action '{ma}' is not supported by native WinRT SMTC."),
                "driver": "winrt_smtc",
            })
        }
    };
    browser_os_action("media_tab", act_args)
}

pub(super) fn native_list_tabs() -> Value {
    let wins = crate::win32_native::list_windows(false).unwrap_or_default();
    let browser_wins: Vec<_> = wins
        .iter()
        .filter(|w| is_browser_window(w.pid, &w.title))
        .collect();
    let mut uia_tabs: Vec<Value> = Vec::new();
    for w in &browser_wins {
        if let Ok(items) = crate::win_com::browser_list_tabs(w.hwnd) {
            for t in items {
                uia_tabs.push(json!({
                    "index": uia_tabs.len(),
                    "title": t.title,
                    "selected": t.selected,
                    "hwnd": w.hwnd,
                    "window": w.title,
                }));
            }
        }
    }
    if !uia_tabs.is_empty() {
        return json!({
            "status": "tabs",
            "driver": "win32_uia",
            "count": uia_tabs.len(),
            "tabs": uia_tabs,
        });
    }
    let tabs: Vec<Value> = if !browser_wins.is_empty() {
        browser_wins
            .iter()
            .enumerate()
            .map(|(i, w)| json!({"index": i, "title": w.title, "hwnd": w.hwnd}))
            .collect()
    } else {
        wins.iter()
            .take(12)
            .enumerate()
            .map(|(i, w)| json!({"index": i, "title": w.title, "hwnd": w.hwnd}))
            .collect()
    };
    json!({
        "status": "tabs",
        "driver": "win32_windows",
        "count": tabs.len(),
        "tabs": tabs,
        "note": "Browser window is minimized or exposes no UIA TabItems; listed Win32 windows instead."
    })
}

/// Extracts lowercase host (without `www.`) and primary stem (e.g. `youtube` from `youtube.com`).
fn url_host_tokens(url: &str) -> (String, String) {
    let after_scheme = url
        .trim()
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url.trim());
    let host_port = after_scheme
        .split(&['/', '?', '#'][..])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_string();
    let stem = host.split('.').next().unwrap_or("").to_string();
    (host, stem)
}

/// Deterministic post-condition check for `browser.open`: compares requested URL host/stem
/// against the observed active browser URL or window title (zero VLM tokens).
pub(super) fn verify_browser_open_postcondition(
    requested_url: &str,
    active_title: &str,
    active_url: &str,
) -> (bool, String, Value) {
    let (host, stem) = url_host_tokens(requested_url);
    let url_lo = active_url.trim().to_ascii_lowercase();
    let title_lo = active_title.trim().to_ascii_lowercase();
    let matched = (!host.is_empty() && !url_lo.is_empty() && url_lo.contains(&host))
        || (!host.is_empty() && !title_lo.is_empty() && title_lo.contains(&host))
        || (stem.len() >= 3 && !title_lo.is_empty() && title_lo.contains(&stem));
    let expected = if !host.is_empty() {
        format!("active browser url or title matching '{host}'")
    } else {
        format!("browser opened '{requested_url}'")
    };
    let actual = json!({
        "title": active_title,
        "url": active_url,
    });
    (matched, expected, actual)
}

/// Attaches deterministic post-condition fields (`verified`, `expected`, `actual`) to `browser.open`.
pub(super) fn attach_browser_open_verification(out: &mut Value, requested_url: &str) {
    std::thread::sleep(Duration::from_millis(180));
    let active_title = crate::win32_native::active_window()
        .map(|w| w.title)
        .unwrap_or_default();
    let active_url = find_browser_hwnd()
        .and_then(|(hwnd, _)| crate::win_com::browser_snapshot_hwnd(hwnd, 1).ok())
        .map(|(u, _)| u)
        .unwrap_or_default();
    let (verified, expected, actual) =
        verify_browser_open_postcondition(requested_url, &active_title, &active_url);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("verified".to_string(), json!(verified));
        obj.insert("expected".to_string(), json!(expected));
        obj.insert("actual".to_string(), actual);
        if !verified {
            obj.insert("do_not_claim_done".to_string(), json!(true));
        }
    }
}

/// Deterministic post-condition check for `browser.switch_tab`: validates active tab title
/// matches the requested target (or changed from `before_title` for `next`/`prev`).
pub(super) fn verify_switch_tab_postcondition(
    requested_target: &str,
    before_title: &str,
    after_title: &str,
) -> (bool, String, Value) {
    let trimmed = requested_target.trim();
    let lo = trimmed.to_ascii_lowercase();
    let is_relative = trimmed.is_empty() || matches!(lo.as_str(), "next" | "prev" | "previous");
    let (verified, expected) = if is_relative {
        let changed = !after_title.trim().is_empty() && after_title.trim() != before_title.trim();
        (changed, "active browser tab title changed".to_string())
    } else {
        let matched = !after_title.trim().is_empty()
            && after_title.to_ascii_lowercase().contains(&lo);
        (matched, format!("active browser tab matching '{trimmed}'"))
    };
    let actual = json!({
        "before_title": before_title,
        "after_title": after_title,
    });
    (verified, expected, actual)
}

pub(super) fn native_switch_tab(target: &str) -> Value {
    let before_title = crate::win32_native::active_window().map(|w| w.title).unwrap_or_default();
    if let Ok(idx) = target.trim().parse::<usize>() {
        let listed = native_list_tabs();
        if let Some(tab) = listed
            .get("tabs")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.get(idx))
        {
            let hwnd = tab.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
            let title = tab
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if hwnd != 0 {
                if let Ok(sel_title) = crate::win_com::browser_select_tab(hwnd, &title) {
                    let after_title = crate::win32_native::active_window()
                        .map(|w| w.title)
                        .unwrap_or_else(|_| sel_title.clone());
                    let expected_target = if !sel_title.is_empty() { sel_title.as_str() } else { title.as_str() };
                    let (verified, expected, actual) =
                        verify_switch_tab_postcondition(expected_target, &before_title, &after_title);
                    let mut out = json!({
                        "status": "switched",
                        "driver": "win32_uia",
                        "index": idx,
                        "title": sel_title,
                        "hwnd": hwnd,
                        "verified": verified,
                        "expected": expected,
                        "actual": actual,
                    });
                    if !verified {
                        out["do_not_claim_done"] = json!(true);
                    }
                    return out;
                }
                if crate::win32_native::focus_window(hwnd).is_ok() {
                    let after_title = crate::win32_native::active_window()
                        .map(|w| w.title)
                        .unwrap_or_else(|_| title.clone());
                    let (verified, expected, actual) =
                        verify_switch_tab_postcondition(&title, &before_title, &after_title);
                    let mut out = json!({
                        "status": "switched",
                        "driver": "win32_windows",
                        "index": idx,
                        "title": title,
                        "hwnd": hwnd,
                        "verified": verified,
                        "expected": expected,
                        "actual": actual,
                    });
                    if !verified {
                        out["do_not_claim_done"] = json!(true);
                    }
                    return out;
                }
            }
        }
    }
    if !target.trim().is_empty() {
        if let Some((hwnd, _)) = find_browser_hwnd() {
            if let Ok(title) = crate::win_com::browser_select_tab(hwnd, target) {
                let after_title = crate::win32_native::active_window()
                    .map(|w| w.title)
                    .unwrap_or_else(|_| title.clone());
                let (verified, expected, actual) =
                    verify_switch_tab_postcondition(target, &before_title, &after_title);
                let mut out = json!({
                    "status": "switched",
                    "driver": "win32_uia",
                    "title": title,
                    "hwnd": hwnd,
                    "verified": verified,
                    "expected": expected,
                    "actual": actual,
                });
                if !verified {
                    out["do_not_claim_done"] = json!(true);
                }
                return out;
            }
        }
    }
    let lo = target.trim().to_lowercase();
    let keys = if lo == "prev" || lo == "previous" {
        "ctrl+shift+tab"
    } else {
        "ctrl+tab"
    };
    let mut out = browser_os_action("switch_tab", json!({"action": "hotkey", "keys": keys}));
    if out.get("error").is_none() {
        std::thread::sleep(Duration::from_millis(90));
        let after_title = crate::win32_native::active_window().map(|w| w.title).unwrap_or_default();
        let (verified, expected, actual) =
            verify_switch_tab_postcondition(target, &before_title, &after_title);
        if let Some(obj) = out.as_object_mut() {
            obj.insert("verified".to_string(), json!(verified));
            obj.insert("expected".to_string(), json!(expected));
            obj.insert("actual".to_string(), actual);
            obj.insert("before_title".to_string(), json!(before_title));
            obj.insert("after_title".to_string(), json!(after_title));
            if !verified {
                obj.insert("do_not_claim_done".to_string(), json!(true));
                obj.insert(
                    "warning".to_string(),
                    json!("Active browser tab title did not match expected post-condition after switch."),
                );
            }
        }
    }
    out
}

/// Normalizes snapshot role aliases (`edit` -> `input`, `hyperlink` -> `link`, etc.) for filtering.
fn normalize_snapshot_role(role: &str) -> &str {
    match role.trim() {
        "hyperlink" | "a" => "link",
        "edit" | "textbox" | "searchbox" => "input",
        "combobox" | "dropdown" => "select",
        "tabitem" => "tab",
        "radiobutton" => "radio",
        "btn" => "button",
        other => other,
    }
}

/// Filters snapshot nodes by optional multi-token `query` (name/value) and `role` up to `limit`.
pub(super) fn filter_snapshot_nodes(
    nodes: Vec<crate::win_com::BrowserUiNode>,
    query: &str,
    role: &str,
    limit: usize,
) -> Vec<crate::win_com::BrowserUiNode> {
    let q_lo = query.trim().to_lowercase();
    let q_tokens: Vec<&str> = q_lo.split_whitespace().collect();
    let r_lo = role.trim().to_lowercase();
    let want_role = normalize_snapshot_role(&r_lo);
    nodes
        .into_iter()
        .filter(|n| {
            if !want_role.is_empty() && n.role != want_role {
                return false;
            }
            if !q_tokens.is_empty() {
                let name_lo = n.name.to_lowercase();
                let val_lo = n.value.to_lowercase();
                if !q_tokens.iter().all(|tok| name_lo.contains(tok) || val_lo.contains(tok)) {
                    return false;
                }
            }
            true
        })
        .take(limit)
        .collect()
}

pub(super) fn native_snapshot(limit: i64, query: &str, role: &str) -> Value {
    let lim = limit.clamp(5, 300) as usize;
    let has_filter = !query.trim().is_empty() || !role.trim().is_empty();
    let fetch_lim = if has_filter { (lim * 4).clamp(160, 300) } else { lim };
    let Some((hwnd, win_title)) = find_browser_hwnd() else {
        return json!({
            "error": "No open browser window found for native UIA snapshot.",
            "driver": "win32_uia",
        });
    };
    let (mut url, mut nodes) = crate::win_com::browser_snapshot_hwnd(hwnd, fetch_lim).unwrap_or_default();
    let mut used_ocr = false;
    // Only fall back to WinRT OCR when UIA returned zero controls so browser chrome OCR noise never pollutes DOM snapshots.
    #[cfg(windows)]
    if nodes.is_empty() {
        if let Ok(ocr_lines) = crate::win_com::ocr_window_hwnd(hwnd) {
            for line in ocr_lines {
                if nodes.len() >= fetch_lim {
                    break;
                }
                if nodes.iter().any(|n| n.name.eq_ignore_ascii_case(&line.text)) {
                    continue;
                }
                used_ocr = true;
                nodes.push(crate::win_com::BrowserUiNode {
                    role: "ocr_text".to_string(),
                    name: line.text,
                    value: String::new(),
                    rect: line.rect,
                });
            }
        }
    }
    if has_filter {
        nodes = filter_snapshot_nodes(nodes, query, role, lim);
    }
    if url.is_empty() {
        if let Ok((u, _)) = crate::win_com::browser_read_hwnd(hwnd, 64) {
            url = u;
        }
    }
    if !nodes.is_empty() {
        let gen = {
            let mut st = lock_state();
            let g = st.next_snapshot_gen();
            st.uia_hwnd = Some(hwnd);
            st.uia_nodes = nodes;
            g
        };
        let (count, snapshot_text) = {
            let st = lock_state();
            (st.uia_nodes.len(), format_snapshot_lines(gen, &st.uia_nodes))
        };
        let minimized = crate::win32_native::is_window_minimized(hwnd);
        let mut out = json!({
            "status": "snapshot",
            "snapshot_id": format!("s{gen:08x}"),
            "driver": if used_ocr { "win32_msaa_ocr" } else { "win32_uia" },
            "window": win_title,
            "url": url,
            "window_minimized": minimized,
            "count": count,
            "snapshot": snapshot_text,
        });
        if !query.trim().is_empty() {
            out["query"] = json!(query.trim());
        }
        if !role.trim().is_empty() {
            out["role"] = json!(role.trim());
        }
        if minimized {
            if let Some(obj) = out.as_object_mut() {
                obj.insert(
                    "note".to_string(),
                    json!("Browser window is minimized; off-screen UIA rects (e.g. -32000) are not clickable until restored."),
                );
            }
        }
        return out;
    }
    json!({
        "status": "snapshot",
        "driver": "win32_uia",
        "window": win_title,
        "count": 0,
        "snapshot": "",
        "note": if has_filter {
            "No visible browser controls matched the requested query/role filter. Retry without query/role or scroll first."
        } else {
            "No visible UIA/MSAA/OCR controls found (window may be minimized). Restore/focus the browser or use look() + act(click, target='...')."
        }
    })
}

/// Captures up to `limit` browser controls, updates the snapshot generation, and returns compact text lines.
pub(super) fn compact_browser_refs(hwnd: i64, limit: usize) -> Option<String> {
    let lim = limit.clamp(5, 25);
    let (_, nodes) = crate::win_com::browser_snapshot_hwnd(hwnd, lim).ok()?;
    if nodes.is_empty() {
        return None;
    }
    let gen = {
        let mut st = lock_state();
        let g = st.next_snapshot_gen();
        st.uia_hwnd = Some(hwnd);
        st.uia_nodes = nodes;
        g
    };
    let st = lock_state();
    Some(format_snapshot_lines(gen, &st.uia_nodes))
}

/// Formats one snapshot node as a compact ref line, appending `@(cx,cy)` only when `(role, name)` is duplicated.
fn format_snapshot_node_line(gen: u32, idx: usize, n: &crate::win_com::BrowserUiNode, show_pos: bool) -> String {
    let tok = format_ref_token(gen, idx);
    let mut line = if n.value.is_empty() {
        format!("{tok} {} \"{}\"", n.role, n.name)
    } else {
        format!("{tok} {} \"{}\" val=\"{}\"", n.role, n.name, n.value)
    };
    if show_pos {
        let cx = n.rect[0] + (n.rect[2] - n.rect[0]) / 2;
        let cy = n.rect[1] + (n.rect[3] - n.rect[1]) / 2;
        line.push_str(&format!(" @({cx},{cy})"));
    }
    line
}

/// Formats interactive browser nodes as compact one-line-per-element text (adding `@(cx,cy)` only for duplicate labels).
pub(super) fn format_snapshot_lines(gen: u32, nodes: &[crate::win_com::BrowserUiNode]) -> String {
    let mut counts: std::collections::HashMap<(&str, &str), usize> = std::collections::HashMap::with_capacity(nodes.len());
    for n in nodes {
        *counts.entry((n.role.as_str(), n.name.as_str())).or_insert(0) += 1;
    }
    nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let dup = counts.get(&(n.role.as_str(), n.name.as_str())).copied().unwrap_or(0) > 1;
            format_snapshot_node_line(gen, i + 1, n, dup)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Computes up to `limit` newly revealed ref lines from `after` that did not exist in `before`.
pub(super) fn diff_revealed_lines(
    before: &[crate::win_com::BrowserUiNode],
    after: &[crate::win_com::BrowserUiNode],
    new_gen: u32,
    limit: usize,
) -> Vec<String> {
    use std::collections::HashSet;
    let pre_keys: HashSet<(&str, &str, i32, i32)> = before
        .iter()
        .map(|n| {
            let cx = (n.rect[0] + n.rect[2]) / 32;
            let cy = (n.rect[1] + n.rect[3]) / 32;
            (n.role.as_str(), n.name.as_str(), cx, cy)
        })
        .collect();
    after
        .iter()
        .enumerate()
        .filter(|(_, n)| {
            let cx = (n.rect[0] + n.rect[2]) / 32;
            let cy = (n.rect[1] + n.rect[3]) / 32;
            !pre_keys.contains(&(n.role.as_str(), n.name.as_str(), cx, cy))
        })
        .take(limit)
        .map(|(i, n)| format_snapshot_node_line(new_gen, i + 1, n, false))
        .collect()
}

/// Formats a snapshot-scoped element ref token (`s<8hex>:<1_based_idx>`).
pub(super) fn format_ref_token(gen: u32, idx: usize) -> String {
    format!("s{gen:08x}:{idx}")
}

/// Builds a missing-ref error enriched with fresh compact browser refs when a browser window exists.
pub(super) fn missing_ref_with_elements(action: &str) -> Value {
    let mut err = super::args::missing_ref_error(action);
    if let Some((bhwnd, _)) = find_browser_hwnd() {
        if let Some(snap_lines) = compact_browser_refs(bhwnd, 15) {
            err["snapshot"] = json!(snap_lines);
        }
    }
    err
}

/// Resolves a parsed snapshot ref against the cached snapshot and rejects stale generation tokens.
fn resolve_snapshot_ref(
    action: &str,
    token_gen: Option<u32>,
    ref_index: i64,
) -> Result<(i64, u32, crate::win_com::BrowserUiNode), Value> {
    let (cur_gen, hwnd, node) = {
        let st = lock_state();
        let idx = if ref_index >= 1 {
            (ref_index - 1) as usize
        } else {
            usize::MAX
        };
        (st.snapshot_gen, st.uia_hwnd, st.uia_nodes.get(idx).cloned())
    };
    let stale_mismatch = matches!(token_gen, Some(g) if g != cur_gen);
    if stale_mismatch || hwnd.is_none() || node.is_none() {
        let supplied = match token_gen {
            Some(g) => format_ref_token(g, ref_index.max(0) as usize),
            None => ref_index.to_string(),
        };
        let mut err = json!({
            "error": if stale_mismatch {
                format!("browser {action} failed: stale ref {supplied} (current snapshot is s{cur_gen:08x}). Pick a fresh ref from elements below.")
            } else {
                format!("browser {action} failed: no UIA snapshot ref {supplied}. Pick a ref from elements below.")
            },
            "driver": "win32_uia",
            "stale_ref": true,
        });
        if cur_gen > 0 {
            err["current_snapshot"] = json!(format!("s{cur_gen:08x}"));
        }
        if let Some((bhwnd, _)) = find_browser_hwnd() {
            if let Some(snap_lines) = compact_browser_refs(bhwnd, 15) {
                err["snapshot"] = json!(snap_lines);
            }
        }
        return Err(err);
    }
    Ok((hwnd.expect("checked"), cur_gen, node.expect("checked")))
}

pub(crate) type UiaStateSig = (String, usize, Vec<(String, String, String)>);

/// Builds a deterministic structural signature from snapshot nodes for click verification.
fn uia_sig_from_nodes(nodes: &[crate::win_com::BrowserUiNode]) -> Vec<(String, String, String)> {
    nodes
        .iter()
        .map(|el| (el.role.clone(), el.name.clone(), el.value.clone()))
        .collect()
}

/// Captures a deterministic UIA structural snapshot signature for dual-channel click verification.
/// Shared by both `browser(click)` and `act(visual_click)` so `:focus` rings never spoof `verified=true`.
pub(crate) fn uia_state_sig(hwnd: i64, limit: usize) -> Option<UiaStateSig> {
    let (url, nodes) = crate::win_com::browser_snapshot_hwnd(hwnd, limit).ok()?;
    let count = nodes.len();
    let sig = uia_sig_from_nodes(&nodes);
    Some((url, count, sig))
}

pub(super) fn native_uia_hover(token_gen: Option<u32>, ref_index: i64) -> Value {
    let (hwnd, cur_gen, node) = match resolve_snapshot_ref("hover", token_gen, ref_index) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ref_token = format_ref_token(cur_gen, ref_index.max(0) as usize);
    let _ = crate::win32_native::focus_window(hwnd);
    let cx = (node.rect[0] + node.rect[2]) / 2;
    let cy = (node.rect[1] + node.rect[3]) / 2;
    let pre_keys: std::collections::HashSet<(String, String)> = crate::win_com::browser_snapshot_hwnd(hwnd, 150)
        .map(|(_, ns)| ns.into_iter().map(|n| (n.role, n.name)).collect())
        .unwrap_or_default();
    #[cfg(windows)]
    {
        if let Err(e) = act::input::win32_input::hover_point(cx, cy) {
            return json!({"error": format!("browser hover failed: {e}"), "driver": "win32_uia"});
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (cx, cy);
        return json!({"error": "browser hover is only available on Windows.", "driver": "win32_uia"});
    }
    let post_nodes = crate::win_com::browser_snapshot_hwnd(hwnd, 150).map(|(_, ns)| ns).unwrap_or_default();
    let new_gen = if !post_nodes.is_empty() {
        let mut st = lock_state();
        let g = st.next_snapshot_gen();
        st.uia_hwnd = Some(hwnd);
        st.uia_nodes = post_nodes.clone();
        g
    } else {
        cur_gen
    };
    let revealed: Vec<Value> = post_nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| !pre_keys.contains(&(n.role.clone(), n.name.clone())))
        .map(|(i, n)| json!({"ref": format_ref_token(new_gen, i + 1), "role": n.role, "name": n.name, "rect": n.rect}))
        .collect();
    json!({
        "status": "hovered",
        "driver": "win32_uia",
        "ref": ref_token,
        "name": node.name,
        "x": cx,
        "y": cy,
        "revealed_count": revealed.len(),
        "revealed": revealed,
    })
}

/// Drags between the centers of two cached UIA snapshot refs (`from_ref` -> `to_ref`).
pub(super) fn native_uia_drag(
    from_gen: Option<u32>,
    from_ref: i64,
    to_gen: Option<u32>,
    to_ref: i64,
) -> Value {
    if from_ref == to_ref {
        return json!({
            "error": "browser drag start ref and target_ref must be different.",
            "driver": "win32_uia",
        });
    }
    let (hwnd, cur_gen, from_node) = match resolve_snapshot_ref("drag", from_gen, from_ref) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (_, _, to_node) = match resolve_snapshot_ref("drag", to_gen, to_ref) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let from_token = format_ref_token(cur_gen, from_ref.max(0) as usize);
    let to_token = format_ref_token(cur_gen, to_ref.max(0) as usize);
    if from_node.rect[2] <= from_node.rect[0]
        || from_node.rect[3] <= from_node.rect[1]
        || to_node.rect[2] <= to_node.rect[0]
        || to_node.rect[3] <= to_node.rect[1]
    {
        return json!({
            "error": "browser drag failed: one or both snapshot refs have empty/off-screen bounds. Refresh with browser(snapshot).",
            "driver": "win32_uia",
        });
    }
    let _ = crate::win32_native::focus_window(hwnd);
    let x1 = (from_node.rect[0] + from_node.rect[2]) / 2;
    let y1 = (from_node.rect[1] + from_node.rect[3]) / 2;
    let x2 = (to_node.rect[0] + to_node.rect[2]) / 2;
    let y2 = (to_node.rect[1] + to_node.rect[3]) / 2;
    let mut out = browser_os_action("drag", json!({"action": "drag", "x1": x1, "y1": y1, "x2": x2, "y2": y2}));
    if let Some(obj) = out.as_object_mut() {
        obj.insert("driver".to_string(), json!("win32_uia"));
        obj.insert("ref".to_string(), json!(from_token));
        obj.insert("target_ref".to_string(), json!(to_token));
    }
    out
}

/// Outcome of re-verifying a cached snapshot ref's live coordinates before physical mouse injection.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum TargetDrift {
    Ready(i32, i32),
    Moved { dx: i32, dy: i32 },
    InvalidBounds,
}

/// Checks live element center against a cached snapshot rect so moving/animating controls fail closed.
pub(super) fn check_target_drift(
    cached_rect: [i32; 4],
    live_center: (i32, i32),
    max_drift_px: i32,
) -> TargetDrift {
    if cached_rect[2] <= cached_rect[0] || cached_rect[3] <= cached_rect[1] {
        return TargetDrift::InvalidBounds;
    }
    let cached_cx = (cached_rect[0] + cached_rect[2]) / 2;
    let cached_cy = (cached_rect[1] + cached_rect[3]) / 2;
    let dx = (live_center.0 - cached_cx).abs();
    let dy = (live_center.1 - cached_cy).abs();
    if dx > max_drift_px || dy > max_drift_px {
        TargetDrift::Moved { dx, dy }
    } else {
        TargetDrift::Ready(live_center.0, live_center.1)
    }
}

/// Builds a fail-closed `target_moved` error enriched with fresh compact browser refs.
fn target_moved_error(action: &str, ref_token: &str, name: &str, dx: i32, dy: i32, hwnd: i64) -> Value {
    let mut err = json!({
        "error": format!(
            "browser {action} aborted: target '{name}' ({ref_token}) moved by ({dx}px, {dy}px) since snapshot. Pick a fresh ref below."
        ),
        "driver": "win32_uia",
        "ref": ref_token,
        "target_moved": true,
        "drift_px": [dx, dy],
    });
    if let Some(snap_lines) = compact_browser_refs(hwnd, 15) {
        err["snapshot"] = json!(snap_lines);
    }
    err
}

const MAX_SEND_INPUT_DRIFT_PX: i32 = 48;

pub(super) fn native_uia_ref_action(
    action: &str,
    token_gen: Option<u32>,
    ref_index: i64,
    text: &str,
) -> Value {
    let (hwnd, cur_gen, node) = match resolve_snapshot_ref(action, token_gen, ref_index) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ref_token = format_ref_token(cur_gen, ref_index.max(0) as usize);
    let mut cx = (node.rect[0] + node.rect[2]) / 2;
    let mut cy = (node.rect[1] + node.rect[3]) / 2;
    // Dual-Channel CUA-style verify:
    // A) UIA Structural State Delta (title, url, element count, target name/value)
    // B) Perceptual raw luma pixel delta (>=2.5% of 32x24 patch changed by >=14/255 — ignores 1px focus rings & JPEG noise).
    if matches!(action, "click" | "check" | "select") && !node.name.is_empty() {
        let verify_lim = (ref_index.max(0) as usize).saturating_add(40).clamp(120, 300);
        let pre_title = crate::win32_native::active_window().map(|w| w.title).unwrap_or_default();
        let (pre_url, pre_nodes) = crate::win_com::browser_snapshot_hwnd(hwnd, verify_lim).unwrap_or_default();
        let pre_count = pre_nodes.len();
        let pre_sig = uia_sig_from_nodes(&pre_nodes);
        let pre_interior = crate::win32_native::capture_interior_rgb_samples(node.rect).ok();
        match crate::win_com::ui_invoke_control_in_hwnd_at(
            hwnd,
            &node.name,
            &node.role,
            "",
            Some(node.rect),
            true,
        ) {
            Ok((hit, via)) => {
                if crate::win_com::is_background_uia_via(via) {
                    std::thread::sleep(Duration::from_millis(180));
                    let post_title = crate::win32_native::active_window().map(|w| w.title).unwrap_or_default();
                    let (post_url, post_nodes) = crate::win_com::browser_snapshot_hwnd(hwnd, verify_lim).unwrap_or_default();
                    let post_count = post_nodes.len();
                    let post_sig = uia_sig_from_nodes(&post_nodes);
                    let title_changed = post_title != pre_title;
                    let url_changed = !pre_url.is_empty() && post_url != pre_url;
                    let state_delta = post_count != pre_count || post_sig != pre_sig;
                    let (interior_changed, interior_pct) = pre_interior
                        .as_deref()
                        .zip(crate::win32_native::capture_interior_rgb_samples(node.rect).ok().as_deref())
                        .map(|(a, b)| crate::win32_native::interior_fill_changed(a, b))
                        .unwrap_or((false, 0.0));
                    // Triple-channel verify: UIA/DOM state delta OR inset-interior RGB fill shift (immune to :focus rings).
                    let verified = title_changed || url_changed || state_delta || interior_changed;
                    let via_label = via.strip_prefix("background_").unwrap_or(via);
                    let mut out = json!({
                        "status": if verified { "clicked" } else { "unverified" },
                        "driver": "win32_uia",
                        "ref": ref_token,
                        "name": hit.name,
                        "role": hit.role,
                        "x": hit.cx,
                        "y": hit.cy,
                        "via": via_label,
                        "cursor_moved": false,
                        "verified": verified,
                        "window_changed": title_changed,
                        "state_delta": state_delta,
                        "interior_changed": interior_changed,
                        "interior_diff_pct": (interior_pct * 10.0).round() / 10.0,
                    });
                    if state_delta && !post_nodes.is_empty() {
                        let new_gen = {
                            let mut st = lock_state();
                            let g = st.next_snapshot_gen();
                            st.uia_hwnd = Some(hwnd);
                            st.uia_nodes = post_nodes.clone();
                            g
                        };
                        let revealed = diff_revealed_lines(&pre_nodes, &post_nodes, new_gen, 10);
                        if !revealed.is_empty() {
                            out["snapshot_id"] = json!(format!("s{new_gen:08x}"));
                            out["revealed_count"] = json!(revealed.len());
                            out["revealed"] = json!(revealed.join("\n"));
                        }
                    }
                    if !verified {
                        out["warning"] = json!("No DOM/UIA state delta or interior fill change after click. Do not repeat blindly — report unverified honestly.");
                    }
                    return out;
                }
                // Re-verify live coordinates before falling back to physical SendInput.
                match check_target_drift(node.rect, (hit.cx, hit.cy), MAX_SEND_INPUT_DRIFT_PX) {
                    TargetDrift::Ready(lx, ly) => {
                        cx = lx;
                        cy = ly;
                    }
                    TargetDrift::Moved { dx, dy } => {
                        return target_moved_error(action, &ref_token, &node.name, dx, dy, hwnd);
                    }
                    TargetDrift::InvalidBounds => {}
                }
            }
            Err(err_msg) if err_msg.contains("is disabled") => {
                return json!({
                    "error": err_msg,
                    "status": "disabled",
                    "disabled": true,
                    "driver": "win32_uia",
                    "ref": ref_token,
                    "name": node.name,
                    "role": node.role,
                });
            }
            Err(_) => {}
        }
    } else if matches!(action, "fill" | "type") && !node.name.is_empty() {
        if let Ok((hit, _)) = crate::win_com::ui_invoke_control_in_hwnd_at(
            hwnd,
            &node.name,
            &node.role,
            "",
            Some(node.rect),
            false,
        ) {
            match check_target_drift(node.rect, (hit.cx, hit.cy), MAX_SEND_INPUT_DRIFT_PX) {
                TargetDrift::Ready(lx, ly) => {
                    cx = lx;
                    cy = ly;
                }
                TargetDrift::Moved { dx, dy } => {
                    return target_moved_error(action, &ref_token, &node.name, dx, dy, hwnd);
                }
                TargetDrift::InvalidBounds => {}
            }
        }
    }
    let _ = crate::win32_native::focus_window(hwnd);
    let act_args = match action {
        "click" | "check" | "select" => json!({"action": "click", "x": cx, "y": cy}),
        "fill" => json!({"action": "chain", "actions": [
            {"action": "click", "x": cx, "y": cy},
            {"action": "hotkey", "keys": "ctrl+a"},
            {"action": "type", "text": text}
        ]}),
        "type" => json!({"action": "chain", "actions": [
            {"action": "click", "x": cx, "y": cy},
            {"action": "type", "text": text}
        ]}),
        _ => return json!({"error": format!("unsupported action '{action}'")}),
    };
    let mut out = browser_os_action(action, act_args);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("driver".to_string(), json!("win32_uia"));
        obj.insert("ref".to_string(), json!(ref_token));
        obj.insert("name".to_string(), json!(node.name));
        obj.insert("role".to_string(), json!(node.role));
    }
    out
}

fn extract_read_items(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .flat_map(|line| line.split(" | "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

pub(super) fn compute_read_delta(prev_lines: &[String], cur_lines: &[String]) -> (Vec<String>, usize) {
    use std::collections::HashSet;
    // Diff individual ` | `-separated UI items rather than packed rows so scrolling past a sticky
    // header or sidebar never makes unchanged chrome re-appear as "new".
    let prev_items = extract_read_items(prev_lines);
    let cur_items = extract_read_items(cur_lines);
    let prev_set: HashSet<&str> = prev_items.iter().map(String::as_str).collect();
    let cur_set: HashSet<&str> = cur_items.iter().map(String::as_str).collect();
    let mut emitted: HashSet<&str> = HashSet::new();
    let added: Vec<String> = cur_items
        .iter()
        .filter(|item| !prev_set.contains(item.as_str()) && emitted.insert(item.as_str()))
        .cloned()
        .collect();
    let removed_count = prev_items
        .iter()
        .filter(|item| !cur_set.contains(item.as_str()))
        .count();
    (added, removed_count)
}

pub(super) fn native_read_page(limit: i64, since_last: bool) -> Value {
    let max_chars = limit.clamp(200, 12000) as usize;
    let active_win = crate::win32_native::active_window().ok();
    let active_title = active_win.as_ref().map(|w| w.title.clone()).unwrap_or_default();

    #[cfg(windows)]
    if let Some((hwnd, win_title)) = find_browser_hwnd() {
        let t_uia = std::time::Instant::now();
        let mut uia_res = crate::win_com::browser_read_hwnd(hwnd, max_chars);
        // Retry once on sparse SPA reads before returning or falling back to OCR.
        let needs_retry = match &uia_res {
            Ok((_, md)) => count_non_ws_chars(md) < MIN_RICH_PAGE_CHARS,
            Err(_) => false,
        };
        if needs_retry {
            std::thread::sleep(Duration::from_millis(450));
            if let Ok((retry_url, retry_md)) = crate::win_com::browser_read_hwnd(hwnd, max_chars) {
                let prev_len = uia_res
                    .as_ref()
                    .ok()
                    .map(|(_, m)| count_non_ws_chars(m))
                    .unwrap_or(0);
                if count_non_ws_chars(&retry_md) >= prev_len {
                    uia_res = Ok((retry_url, retry_md));
                }
            }
        }
        crate::metrics::note_uia_ms(t_uia.elapsed().as_millis() as u64);
        let mut best_url = String::new();
        if let Ok((url, md)) = uia_res {
            best_url = url;
            let trimmed_md = md.trim();
            if trimmed_md.chars().count() >= 40 {
                let cur_lines: Vec<String> = trimmed_md
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                let (prev_url, prev_lines) = {
                    let mut st = lock_state();
                    let out = (st.last_read_url.clone(), st.last_read_lines.clone());
                    st.last_read_url = best_url.clone();
                    st.last_read_lines = cur_lines.clone();
                    out
                };
                if since_last && !prev_lines.is_empty() && prev_url == best_url {
                    let (added, removed_count) = compute_read_delta(&prev_lines, &cur_lines);
                    let delta_text = added.join("\n");
                    let mut out = if delta_text.is_empty() {
                        json!({
                            "status": "read",
                            "driver": "win32_uia",
                            "window": win_title,
                            "mode": "delta",
                            "changed": removed_count > 0,
                            "added_lines": 0,
                            "removed_lines": removed_count,
                            "chars": 0,
                            "text": "",
                            "note": if removed_count > 0 { "No new lines appeared; some previous lines scrolled out." } else { "Unchanged since last read." },
                        })
                    } else {
                        let mut o = finalize_read_text(&delta_text, "win32_uia", &win_title, max_chars);
                        if let Some(obj) = o.as_object_mut() {
                            obj.insert("mode".to_string(), json!("delta"));
                            obj.insert("changed".to_string(), json!(true));
                            obj.insert("added_lines".to_string(), json!(added.len()));
                            obj.insert("removed_lines".to_string(), json!(removed_count));
                            obj.insert("full_chars".to_string(), json!(trimmed_md.chars().count()));
                        }
                        o
                    };
                    if !best_url.is_empty() {
                        if let Some(obj) = out.as_object_mut() {
                            obj.insert("url".to_string(), json!(best_url));
                        }
                    }
                    return out;
                }
                let mut out = finalize_read_text(trimmed_md, "win32_uia", &win_title, max_chars);
                annotate_short_page_read(&mut out);
                if let Some(obj) = out.as_object_mut() {
                    obj.insert("mode".to_string(), json!("full"));
                    if since_last {
                        obj.insert("note".to_string(), json!("No previous read for this URL; returned full read."));
                    }
                    if !best_url.is_empty() {
                        obj.insert("url".to_string(), json!(best_url));
                    }
                }
                return out;
            }
        }
        if let Ok(ocr_lines) = crate::win_com::ocr_window_hwnd(hwnd) {
            let joined: String = ocr_lines
                .into_iter()
                .map(|l| l.text)
                .collect::<Vec<_>>()
                .join("\n");
            let trimmed_ocr = joined.trim();
            if trimmed_ocr.chars().count() >= 10 {
                let mut out = finalize_read_text(trimmed_ocr, "winrt_ocr", &win_title, max_chars);
                annotate_short_page_read(&mut out);
                if !best_url.is_empty() {
                    if let Some(obj) = out.as_object_mut() {
                        obj.insert("url".to_string(), json!(best_url));
                    }
                }
                return out;
            }
        }
    }

    let active_is_browser = active_win
        .as_ref()
        .map(|w| is_browser_window(w.pid, &w.title))
        .unwrap_or(false);
    if !active_is_browser {
        return json!({
            "error": format!(
                "Active window '{}' is not a browser and no visible browser UIA document could be read. Focus/restore the browser window first.",
                active_title
            ),
            "driver": "win32_uia",
            "window": active_title,
        });
    }

    let prev_clip = crate::win32_native::clipboard_read_text().ok();
    let _ = crate::win32_native::clipboard_write_text("");
    let _ = dispatch("act", &json!({"action": "hotkey", "keys": "ctrl+a"}));
    std::thread::sleep(Duration::from_millis(60));
    let _ = dispatch("act", &json!({"action": "hotkey", "keys": "ctrl+c"}));
    std::thread::sleep(Duration::from_millis(90));
    let copied = crate::win32_native::clipboard_read_text().unwrap_or_default();
    if let Some(prev) = prev_clip {
        let _ = crate::win32_native::clipboard_write_text(&prev);
    }
    let trimmed = copied.trim();
    if trimmed.is_empty() {
        return json!({
            "status": "empty",
            "driver": "os_fallback",
            "window": active_title,
            "note": "No selectable text copied from the active browser window; call look() to read screen pixels visually."
        });
    }
    let mut out = finalize_read_text(trimmed, "os_fallback", &active_title, max_chars);
    annotate_short_page_read(&mut out);
    out
}

const MIN_RICH_PAGE_CHARS: usize = 240;

fn count_non_ws_chars(s: &str) -> usize {
    s.chars().filter(|c| !c.is_whitespace()).count()
}

/// Flags sparse full-page reads so the model calls `look()` or retries instead of guessing SPA content.
pub(super) fn annotate_short_page_read(out: &mut Value) {
    let Some(text) = out.get("text").and_then(|v| v.as_str()) else {
        return;
    };
    if count_non_ws_chars(text) < MIN_RICH_PAGE_CHARS {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("incomplete_or_loading".to_string(), json!(true));
            obj.insert(
                "warning".to_string(),
                json!("Page returned very little readable text (still loading or dynamic SPA). Do NOT guess page content; call look() or retry read after a moment."),
            );
        }
    }
}

pub(super) fn finalize_read_text(raw: &str, driver: &str, active_title: &str, max_chars: usize) -> Value {
    if crate::policy::contains_secret_value(raw) {
        return json!({
            "refused": true,
            "layer": "secrets",
            "reason": "Page text appears to contain a secret or credential and was not returned."
        });
    }
    let capped: String = raw.chars().take(max_chars).collect();
    json!({
        "status": "read",
        "driver": driver,
        "window": active_title,
        "chars": capped.chars().count(),
        "text": capped,
    })
}

pub(super) fn parse_seek_seconds(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(secs) = s.parse::<i64>() {
        return Some(secs.max(0));
    }
    let parts: Vec<&str> = s.split(':').collect();
    match parts.as_slice() {
        [m, sec] => Some(m.parse::<i64>().ok()?.max(0) * 60 + sec.parse::<i64>().ok()?.max(0)),
        [h, m, sec] => Some(
            h.parse::<i64>().ok()?.max(0) * 3600
                + m.parse::<i64>().ok()?.max(0) * 60
                + sec.parse::<i64>().ok()?.max(0),
        ),
        _ => None,
    }
}

pub(super) fn find_browser_hwnd() -> Option<(i64, String)> {
    if let Ok(active) = crate::win32_native::active_window() {
        if is_browser_window(active.pid, &active.title) {
            return Some((active.hwnd, active.title));
        }
    }
    let wins = crate::win32_native::list_windows(false).unwrap_or_default();
    wins.into_iter()
        .find(|w| is_browser_window(w.pid, &w.title))
        .map(|w| (w.hwnd, w.title))
}

/// Returns true when `proc_name` (stem or `.exe`) belongs to a known desktop web browser.
pub(super) fn is_browser_process(proc_name: &str) -> bool {
    let raw = proc_name.trim().to_ascii_lowercase();
    let stem = raw.strip_suffix(".exe").unwrap_or(&raw);
    matches!(
        stem,
        "chrome"
            | "brave"
            | "msedge"
            | "firefox"
            | "opera"
            | "vivaldi"
            | "waterfox"
            | "zen"
            | "arc"
            | "chromium"
            | "thorium"
            | "floorp"
            | "librewolf"
            | "safari"
    )
}

/// Identifies browser windows by executable name first, falling back to safe title suffixes only when PID lookup fails.
fn is_browser_window(pid: i64, title: &str) -> bool {
    if pid > 0 {
        let proc_name = crate::win32_native::process_name_for_pid(pid as u32);
        if !proc_name.is_empty() {
            return is_browser_process(&proc_name);
        }
    }
    is_browser_window_title(title)
}

/// Safe title-based fallback for browser detection (avoids bare substring matches like `"arc"` inside `"search"`).
pub(super) fn is_browser_window_title(title: &str) -> bool {
    let lo = title.trim().to_lowercase();
    if lo == "arc" {
        return true;
    }
    [
        "google chrome",
        " - chrome",
        "— chrome",
        "brave",
        "microsoft edge",
        " - edge",
        "— edge",
        "firefox",
        "opera",
        "vivaldi",
        "waterfox",
        "zen browser",
        " - arc",
        "— arc",
        "safari",
    ]
    .iter()
    .any(|kw| lo.contains(kw))
}

