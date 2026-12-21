//! `browser` — Pure native Windows browser control (Win32 UIA + WinRT SMTC + WinRT OCR + OS shortcuts).
//! Zero CDP / zero port 9222 dependency. Works on real user Chrome/Brave/Edge/Firefox tabs out of the box.

use super::Tool;
use fancy_regex::Regex;
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub struct Browser;

impl Tool for Browser {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "browser", "description": "Browser tabs, pages & web forms: open, read (since_last=true for delta), snapshot (interactive refs), click/fill/type/press/select/hover, scroll, tabs/switch_tab/close_tab/new_tab, media_tab, close.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["back", "check", "click", "close", "close_tab", "drag", "fill", "forward", "hover", "media_tab", "new_tab", "open", "press", "read", "reload", "scroll", "select", "snapshot", "switch_tab", "tabs", "type", "upload"]}, "url": {"type": "STRING"}, "tab": {"type": "STRING"}, "browser": {"type": "STRING"}, "ref": {"type": "INTEGER"}, "target_ref": {"type": "INTEGER"}, "key": {"type": "STRING"}, "text": {"type": "STRING"}, "direction": {"type": "STRING", "enum": ["up", "down", "top", "bottom"]}, "amount": {"type": "INTEGER"}, "since_last": {"type": "BOOLEAN"}, "media_action": {"type": "STRING", "enum": ["list_tracks", "mute", "next", "pause", "pick_track", "play", "previous", "search_in_tab", "seek", "status", "toggle", "unmute", "volume_down", "volume_up"]}, "seek": {"type": "STRING"}, "query": {"type": "STRING"}, "index": {"type": "INTEGER"}, "site": {"type": "STRING", "enum": ["youtube", "spotify", "auto"]}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Browser tabs, web pages, media_tab, and web forms (read, snapshot, click/fill/type/select, switch_tab/close_tab)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let mut action = or_empty(args, "action").trim().to_lowercase();
        if action.is_empty() {
            action = "snapshot".to_string();
        }
        if action == "media_action" {
            action = "media_tab".to_string();
        }
        const VALID: [&str; 22] = [
            "open", "read", "scroll", "tabs", "switch_tab", "snapshot", "click", "fill", "press",
            "select", "check", "upload", "hover", "drag", "type", "back", "forward", "reload",
            "new_tab", "close_tab", "media_tab", "close",
        ];
        if !VALID.contains(&action.as_str()) {
            return Ok(json!({"error": "browser action must be open, read, scroll, tabs, switch_tab, snapshot, click, fill, press, select, check, upload, hover, drag, type, back, forward, reload, new_tab, close_tab, media_tab, or close."}));
        }
        match action.as_str() {
            "open" => {
                let raw = ["url", "target", "query"]
                    .iter()
                    .map(|k| or_empty(args, k).trim().to_string())
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let raw_lo = raw.to_lowercase();
                if matches!(
                    raw_lo.as_str(),
                    "chrome" | "google chrome" | "โครม" | "brave" | "edge" | "msedge" | "firefox"
                ) {
                    return super::act::Act.call(&json!({
                        "action": "open",
                        "kind": "app",
                        "target": raw.as_str(),
                    }));
                }
                let (url, uerr) = normalize_http_url(&raw);
                let Some(url) = url else {
                    let msg = uerr.unwrap_or_else(|| "open needs an http(s) url.".to_string());
                    return Ok(json!({"error": format!("{msg} {}", open_instead(&raw))}));
                };
                match super::act::open_url_in_default_browser(&url) {
                    Ok(()) => Ok(json!({
                        "status": "opened",
                        "driver": "default_browser",
                        "url": url,
                    })),
                    Err(e) => Ok(json!({"error": format!("browser open failed: {e}")})),
                }
            }
            "tabs" => Ok(native_list_tabs()),
            "switch_tab" => Ok(native_switch_tab(&tab_target_arg(args))),
            "close_tab" => Ok(browser_os_action("close_tab", json!({"action": "hotkey", "keys": "ctrl+w"}))),
            "new_tab" => {
                let raw = ["url", "target", "query"]
                    .iter()
                    .map(|k| or_empty(args, k).trim().to_string())
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                if !raw.is_empty() {
                    let (url, uerr) = normalize_http_url(&raw);
                    let Some(url) = url else {
                        let msg = uerr.unwrap_or_else(|| "new_tab url must be http(s).".to_string());
                        return Ok(json!({"error": format!("{msg} {}", open_instead(&raw))}));
                    };
                    return match super::act::open_url_in_default_browser(&url) {
                        Ok(()) => Ok(json!({
                            "status": "opened",
                            "driver": "default_browser",
                            "url": url,
                        })),
                        Err(e) => Ok(json!({"error": format!("browser new_tab failed: {e}")})),
                    };
                }
                Ok(browser_os_action("new_tab", json!({"action": "hotkey", "keys": "ctrl+t"})))
            }
            "read" => {
                let lim = match optional_int(args, "limit", 4000, "limit") {
                    Ok(v) => v,
                    Err(e) => return Ok(e),
                };
                let since_last = args.get("since_last").and_then(Value::as_bool).unwrap_or(false);
                Ok(native_read_page(lim, since_last))
            }
            "scroll" => {
                let amt = match optional_int(args, "amount", 600, "amount") {
                    Ok(v) => v,
                    Err(e) => return Ok(e),
                };
                let d = or_empty(args, "direction").trim().to_lowercase();
                let center_pos = find_browser_hwnd().and_then(|(bhwnd, _)| {
                    crate::win32_native::list_windows(false).ok().and_then(|wins| {
                        wins.into_iter().find(|w| w.hwnd == bhwnd && w.rect.len() == 4).map(|w| {
                            ((w.rect[0] + w.rect[2]) / 2, (w.rect[1] + w.rect[3]) / 2)
                        })
                    })
                });
                let act_args = match d.as_str() {
                    // Use wheel scroll at window center (not Home/End hotkeys, which hijack focused sliders/inputs).
                    "top" => {
                        let mut a = json!({"action": "scroll", "direction": "up", "amount": 30});
                        if let Some((cx, cy)) = center_pos { a["x"] = json!(cx); a["y"] = json!(cy); }
                        a
                    }
                    "bottom" => {
                        let mut a = json!({"action": "scroll", "direction": "down", "amount": 30});
                        if let Some((cx, cy)) = center_pos { a["x"] = json!(cx); a["y"] = json!(cy); }
                        a
                    }
                    "up" => {
                        let mut a = json!({"action": "scroll", "direction": "up", "amount": (amt / 120).clamp(2, 12)});
                        if let Some((cx, cy)) = center_pos { a["x"] = json!(cx); a["y"] = json!(cy); }
                        a
                    }
                    _ => {
                        let mut a = json!({"action": "scroll", "direction": "down", "amount": (amt / 120).clamp(2, 12)});
                        if let Some((cx, cy)) = center_pos { a["x"] = json!(cx); a["y"] = json!(cy); }
                        a
                    }
                };
                let mut res = browser_os_action("scroll", act_args);
                if res.get("error").is_none() {
                    if let Some((hwnd, _)) = find_browser_hwnd() {
                        std::thread::sleep(Duration::from_millis(90));
                        let refs = compact_browser_refs(hwnd, 15);
                        if !refs.is_empty() {
                            if let Some(obj) = res.as_object_mut() {
                                obj.insert("elements".to_string(), json!(refs));
                            }
                        }
                    }
                }
                Ok(res)
            }
            "snapshot" => {
                let lim = match optional_int(args, "limit", 60, "limit") {
                    Ok(v) => v,
                    Err(e) => return Ok(e),
                };
                Ok(native_snapshot(lim))
            }
            "back" => Ok(browser_os_action("back", json!({"action": "hotkey", "keys": "alt+left"}))),
            "forward" => Ok(browser_os_action("forward", json!({"action": "hotkey", "keys": "alt+right"}))),
            "reload" => Ok(browser_os_action("reload", json!({"action": "hotkey", "keys": "ctrl+r"}))),
            "media_tab" => Ok(native_media_tab(args)),
            "click" | "fill" | "type" => {
                let ref_raw = args
                    .get("ref")
                    .filter(|v| !v.is_null())
                    .or_else(|| args.get("target_ref").filter(|v| !v.is_null()));
                if ref_raw.is_none() {
                    let visual_target = ["target", "query", "name"]
                        .iter()
                        .map(|k| or_empty(args, k).trim().to_string())
                        .find(|s| !s.is_empty())
                        .unwrap_or_default();
                    let text_arg = or_empty(args, "text");
                    if action == "click" && (!visual_target.is_empty() || !text_arg.trim().is_empty()) {
                        let target = if !visual_target.is_empty() {
                            visual_target
                        } else {
                            text_arg.trim().to_string()
                        };
                        let mut act_args = json!({"action": "click", "target": target});
                        if let Some(role) = args.get("role").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                            act_args["role"] = json!(role.trim());
                        }
                        return Ok(browser_os_action("click", act_args));
                    }
                    if matches!(action.as_str(), "type" | "fill") && !text_arg.is_empty() {
                        let act_args = if !visual_target.is_empty() {
                            json!({"action": "click", "target": visual_target, "text": text_arg})
                        } else {
                            json!({"action": "type", "text": text_arg})
                        };
                        return Ok(browser_os_action(&action, act_args));
                    }
                    return Ok(missing_ref_error(&action));
                }
                let Some(ref_index) = ref_arg(ref_raw) else {
                    return Ok(int_arg_error("ref"));
                };
                Ok(native_uia_ref_action(&action, ref_index, &or_empty(args, "text")))
            }
            "press" => {
                let key = or_empty(args, "key").trim().to_string();
                if key.is_empty() {
                    return Ok(json!({"error": "key is required for press, for example 'Enter' or 'Escape'."}));
                }
                Ok(browser_os_action("press", json!({"action": "hotkey", "keys": key})))
            }
            "hover" => {
                let ref_raw = args
                    .get("ref")
                    .filter(|v| !v.is_null())
                    .or_else(|| args.get("target_ref").filter(|v| !v.is_null()));
                let Some(ref_index) = ref_arg(ref_raw) else {
                    return Ok(missing_ref_error("hover"));
                };
                Ok(native_uia_hover(ref_index))
            }
            "select" | "check" | "upload" | "drag" => Ok(json!({
                "error": format!("browser '{action}' is not supported in native Win32 UIA mode; use act(click/drag/type) or browser(snapshot) + browser(click/fill/type)."),
                "driver": "win32_uia",
            })),
            // Detach only: clear cached UIA snapshot; never close the user's browser.
            "close" => {
                let mut st = lock_state();
                st.uia_hwnd = None;
                st.uia_nodes.clear();
                st.last_read_url.clear();
                st.last_read_lines.clear();
                Ok(json!({"status": "closed", "driver": "win32_uia"}))
            }
            _ => unreachable!("validated above"),
        }
    }
}

// ---------------------------------------------------------------------------
// Native Win32 UIA / WinRT SMTC / WinRT OCR implementations
// ---------------------------------------------------------------------------

fn ensure_browser_focused_for_os_input(action: &str) -> Result<(), Value> {
    if action == "media_tab" {
        return Ok(());
    }
    let active_ok = crate::win32_native::active_window()
        .map(|w| is_browser_window_title(&w.title))
        .unwrap_or(false);
    if active_ok {
        return Ok(());
    }
    if let Some((hwnd, _)) = find_browser_hwnd() {
        let _ = crate::win32_native::focus_window(hwnd);
        std::thread::sleep(Duration::from_millis(80));
        if let Ok(after) = crate::win32_native::active_window() {
            if is_browser_window_title(&after.title) {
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

fn browser_os_action(action: &str, act_args: Value) -> Value {
    if let Err(guard_err) = ensure_browser_focused_for_os_input(action) {
        return guard_err;
    }
    match super::dispatch("act", &act_args) {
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

fn native_media_tab(args: &Value) -> Value {
    let ma = or_empty(args, "media_action").trim().to_lowercase();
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

fn native_list_tabs() -> Value {
    let wins = crate::win32_native::list_windows(false).unwrap_or_default();
    let browser_wins: Vec<_> = wins
        .iter()
        .filter(|w| is_browser_window_title(&w.title))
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

fn native_switch_tab(target: &str) -> Value {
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
                    return json!({
                        "status": "switched",
                        "driver": "win32_uia",
                        "index": idx,
                        "title": sel_title,
                        "hwnd": hwnd,
                    });
                }
                if crate::win32_native::focus_window(hwnd).is_ok() {
                    return json!({
                        "status": "switched",
                        "driver": "win32_windows",
                        "index": idx,
                        "title": title,
                        "hwnd": hwnd,
                    });
                }
            }
        }
    }
    if !target.trim().is_empty() {
        if let Some((hwnd, _)) = find_browser_hwnd() {
            if let Ok(title) = crate::win_com::browser_select_tab(hwnd, target) {
                return json!({
                    "status": "switched",
                    "driver": "win32_uia",
                    "title": title,
                    "hwnd": hwnd,
                });
            }
        }
    }
    let lo = target.trim().to_lowercase();
    let keys = if lo == "prev" || lo == "previous" {
        "ctrl+shift+tab"
    } else {
        "ctrl+tab"
    };
    browser_os_action("switch_tab", json!({"action": "hotkey", "keys": keys}))
}

fn native_snapshot(limit: i64) -> Value {
    let lim = limit.clamp(5, 300) as usize;
    let Some((hwnd, win_title)) = find_browser_hwnd() else {
        return json!({
            "error": "No open browser window found for native UIA snapshot.",
            "driver": "win32_uia",
        });
    };
    let (mut url, mut nodes) = crate::win_com::browser_snapshot_hwnd(hwnd, lim).unwrap_or_default();
    let mut used_ocr = false;
    // Only fall back to WinRT OCR when UIA returned zero controls so browser chrome OCR noise never pollutes DOM snapshots.
    #[cfg(windows)]
    if nodes.is_empty() {
        if let Ok(ocr_lines) = crate::win_com::ocr_window_hwnd(hwnd) {
            for line in ocr_lines {
                if nodes.len() >= lim {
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
    if url.is_empty() {
        if let Ok((u, _)) = crate::win_com::browser_read_hwnd(hwnd, 64) {
            url = u;
        }
    }
    if !nodes.is_empty() {
        let items: Vec<Value> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let mut m = serde_json::Map::new();
                m.insert("ref".to_string(), json!(i + 1));
                m.insert("role".to_string(), json!(n.role));
                m.insert("name".to_string(), json!(n.name));
                if !n.value.is_empty() {
                    m.insert("value".to_string(), json!(n.value));
                }
                m.insert("rect".to_string(), json!(n.rect));
                Value::Object(m)
            })
            .collect();
        {
            let mut st = lock_state();
            st.uia_hwnd = Some(hwnd);
            st.uia_nodes = nodes;
        }
        let minimized = crate::win32_native::is_window_minimized(hwnd);
        let mut out = json!({
            "status": "snapshot",
            "driver": if used_ocr { "win32_msaa_ocr" } else { "win32_uia" },
            "window": win_title,
            "url": url,
            "window_minimized": minimized,
            "count": items.len(),
            "elements": items,
        });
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
        "elements": [],
        "note": "No visible UIA/MSAA/OCR controls found (window may be minimized). Restore/focus the browser or use look() + act(click, target='...')."
    })
}

fn compact_browser_refs(hwnd: i64, limit: usize) -> Vec<Value> {
    let lim = limit.clamp(5, 25);
    let Ok((_, nodes)) = crate::win_com::browser_snapshot_hwnd(hwnd, lim) else {
        return Vec::new();
    };
    if nodes.is_empty() {
        return Vec::new();
    }
    let items: Vec<Value> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| json!({"ref": i + 1, "role": n.role, "name": n.name}))
        .collect();
    {
        let mut st = lock_state();
        st.uia_hwnd = Some(hwnd);
        st.uia_nodes = nodes;
    }
    items
}

/// Captures a deterministic UIA structural snapshot signature for dual-channel click verification.
/// Shared by both `browser(click)` and `act(visual_click)` so `:focus` rings never spoof `verified=true`.
pub(crate) fn uia_state_sig(hwnd: i64, limit: usize) -> Option<(String, usize, Vec<(String, String, String)>)> {
    let (url, nodes) = crate::win_com::browser_snapshot_hwnd(hwnd, limit).ok()?;
    let count = nodes.len();
    let sig = nodes
        .into_iter()
        .map(|el| (el.role, el.name, el.value))
        .collect();
    Some((url, count, sig))
}

fn native_uia_hover(ref_index: i64) -> Value {
    let (hwnd, node) = {
        let st = lock_state();
        let idx = if ref_index >= 1 { (ref_index - 1) as usize } else { usize::MAX };
        (st.uia_hwnd, st.uia_nodes.get(idx).cloned())
    };
    let (Some(hwnd), Some(node)) = (hwnd, node) else {
        return json!({
            "error": format!("browser hover failed: no UIA snapshot ref {ref_index}. Call browser(snapshot) first."),
            "driver": "win32_uia",
        });
    };
    let _ = crate::win32_native::focus_window(hwnd);
    let cx = (node.rect[0] + node.rect[2]) / 2;
    let cy = (node.rect[1] + node.rect[3]) / 2;
    let pre_keys: std::collections::HashSet<(String, String)> = crate::win_com::browser_snapshot_hwnd(hwnd, 150)
        .map(|(_, ns)| ns.into_iter().map(|n| (n.role, n.name)).collect())
        .unwrap_or_default();
    #[cfg(windows)]
    {
        if let Err(e) = super::act::input::win32_input::hover_point(cx, cy) {
            return json!({"error": format!("browser hover failed: {e}"), "driver": "win32_uia"});
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (cx, cy);
        return json!({"error": "browser hover is only available on Windows.", "driver": "win32_uia"});
    }
    let post_nodes = crate::win_com::browser_snapshot_hwnd(hwnd, 150).map(|(_, ns)| ns).unwrap_or_default();
    let revealed: Vec<Value> = post_nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| !pre_keys.contains(&(n.role.clone(), n.name.clone())))
        .map(|(i, n)| json!({"ref": i + 1, "role": n.role, "name": n.name, "rect": n.rect}))
        .collect();
    if !post_nodes.is_empty() {
        let mut st = lock_state();
        st.uia_hwnd = Some(hwnd);
        st.uia_nodes = post_nodes;
    }
    json!({
        "status": "hovered",
        "driver": "win32_uia",
        "ref": ref_index,
        "name": node.name,
        "x": cx,
        "y": cy,
        "revealed_count": revealed.len(),
        "revealed": revealed,
    })
}

fn native_uia_ref_action(action: &str, ref_index: i64, text: &str) -> Value {
    let (hwnd, node) = {
        let st = lock_state();
        let idx = if ref_index >= 1 {
            (ref_index - 1) as usize
        } else {
            usize::MAX
        };
        (st.uia_hwnd, st.uia_nodes.get(idx).cloned())
    };
    let (Some(hwnd), Some(node)) = (hwnd, node) else {
        let mut err = json!({
            "error": format!("browser {action} failed: no UIA snapshot ref {ref_index}. Pick a ref from elements below."),
            "driver": "win32_uia",
        });
        if let Some((bhwnd, _)) = find_browser_hwnd() {
            let refs = compact_browser_refs(bhwnd, 15);
            if !refs.is_empty() {
                err["elements"] = json!(refs);
            }
        }
        return err;
    };
    let cx = (node.rect[0] + node.rect[2]) / 2;
    let cy = (node.rect[1] + node.rect[3]) / 2;
    // Dual-Channel CUA-style verify:
    // A) UIA Structural State Delta (title, url, element count, target name/value)
    // B) Perceptual raw luma pixel delta (>=2.5% of 32x24 patch changed by >=14/255 — ignores 1px focus rings & JPEG noise).
    if action == "click" && !node.name.is_empty() {
        let verify_lim = (ref_index.max(0) as usize).saturating_add(40).clamp(120, 300);
        let pre_title = crate::win32_native::active_window().map(|w| w.title).unwrap_or_default();
        let (pre_url, pre_count, pre_sig) = uia_state_sig(hwnd, verify_lim).unwrap_or_default();
        let pre_interior = crate::win32_native::capture_interior_rgb_samples(node.rect).ok();
        if let Ok((hit, via)) = crate::win_com::ui_invoke_control_in_hwnd_at(
            hwnd,
            &node.name,
            &node.role,
            "",
            Some(node.rect),
            true,
        ) {
            if matches!(via, "background_uia_invoke" | "background_uia_select" | "background_uia_toggle") {
                std::thread::sleep(Duration::from_millis(180));
                let post_title = crate::win32_native::active_window().map(|w| w.title).unwrap_or_default();
                let (post_url, post_count, post_sig) = uia_state_sig(hwnd, verify_lim).unwrap_or_default();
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
                    "ref": ref_index,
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
                if !verified {
                    out["warning"] = json!("No DOM/UIA state delta or interior fill change after click. Do not repeat blindly — report unverified honestly.");
                }
                return out;
            }
        }
    }
    let _ = crate::win32_native::focus_window(hwnd);
    let act_args = match action {
        "click" => json!({"action": "click", "x": cx, "y": cy}),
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
        obj.insert("ref".to_string(), json!(ref_index));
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

fn compute_read_delta(prev_lines: &[String], cur_lines: &[String]) -> (Vec<String>, usize) {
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

fn native_read_page(limit: i64, since_last: bool) -> Value {
    let max_chars = limit.clamp(200, 12000) as usize;
    let active_win = crate::win32_native::active_window().ok();
    let active_title = active_win.as_ref().map(|w| w.title.clone()).unwrap_or_default();

    #[cfg(windows)]
    if let Some((hwnd, win_title)) = find_browser_hwnd() {
        let t_uia = std::time::Instant::now();
        let uia_res = crate::win_com::browser_read_hwnd(hwnd, max_chars);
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
                if !best_url.is_empty() {
                    if let Some(obj) = out.as_object_mut() {
                        obj.insert("url".to_string(), json!(best_url));
                    }
                }
                return out;
            }
        }
    }

    if !is_browser_window_title(&active_title) {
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
    let _ = super::dispatch("act", &json!({"action": "hotkey", "keys": "ctrl+a"}));
    std::thread::sleep(Duration::from_millis(60));
    let _ = super::dispatch("act", &json!({"action": "hotkey", "keys": "ctrl+c"}));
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
    finalize_read_text(trimmed, "os_fallback", &active_title, max_chars)
}

fn finalize_read_text(raw: &str, driver: &str, active_title: &str, max_chars: usize) -> Value {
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

fn parse_seek_seconds(raw: &str) -> Option<i64> {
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

fn find_browser_hwnd() -> Option<(i64, String)> {
    if let Ok(active) = crate::win32_native::active_window() {
        if is_browser_window_title(&active.title) {
            return Some((active.hwnd, active.title));
        }
    }
    let wins = crate::win32_native::list_windows(false).unwrap_or_default();
    wins.into_iter()
        .find(|w| is_browser_window_title(&w.title))
        .map(|w| (w.hwnd, w.title))
}

fn is_browser_window_title(title: &str) -> bool {
    let lo = title.to_lowercase();
    [
        "chrome",
        "brave",
        "edge",
        "firefox",
        "opera",
        "vivaldi",
        "waterfox",
        "zen browser",
        "arc",
        "safari",
    ]
    .iter()
    .any(|kw| lo.contains(kw))
}

// ---------------------------------------------------------------------------
// Argument & URL helpers
// ---------------------------------------------------------------------------

fn scalar_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".to_string()
            } else {
                String::new()
            }
        }
        Some(Value::Number(n)) => {
            if n.as_f64().map(|f| f == 0.0).unwrap_or(false) {
                String::new()
            } else {
                n.to_string()
            }
        }
        Some(_) => String::new(),
    }
}

fn or_empty(args: &Value, key: &str) -> String {
    scalar_string(args.get(key))
}

fn int_arg(val: Option<&Value>) -> Option<i64> {
    match val {
        None | Some(Value::Null) => None,
        Some(Value::Bool(_)) => None,
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Some(i)
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).ok()
            } else {
                let f = n.as_f64()?;
                if f.is_finite() && f.fract() == 0.0 {
                    Some(f as i64)
                } else {
                    None
                }
            }
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                t.parse::<i64>().ok()
            }
        }
        _ => None,
    }
}

fn ref_arg(val: Option<&Value>) -> Option<i64> {
    if let Some(n) = int_arg(val) {
        return Some(n);
    }
    let s = val?.as_str()?.trim();
    let rest = s
        .strip_prefix("@e")
        .or_else(|| s.strip_prefix("@E"))
        .or_else(|| s.strip_prefix('e'))
        .or_else(|| s.strip_prefix('E'))?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<i64>().ok()
}

fn missing_ref_error(action: &str) -> Value {
    json!({
        "error": format!("browser {action} requires ref from the latest snapshot."),
        "code": "invalid_arg", "tool": "browser"
    })
}

fn int_arg_error(field: &str) -> Value {
    let message = match field {
        "limit" => "limit must be a whole number, for example 4000.",
        "amount" => "amount must be a whole number, for example 600.",
        "index" => "index must be a whole number, for example 1.",
        _ => "ref must be the integer ref number from the latest snapshot.",
    };
    json!({"error": message, "code": "invalid_arg"})
}

fn optional_int(args: &Value, key: &str, default: i64, field: &str) -> Result<i64, Value> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) if s.is_empty() => Ok(default),
        Some(v) => match int_arg(Some(v)) {
            Some(i) => Ok(i),
            None => Err(int_arg_error(field)),
        },
    }
}

fn tab_target_arg(args: &Value) -> String {
    for key in ["tab", "url", "query"] {
        let v = or_empty(args, key);
        if !v.is_empty() {
            return v;
        }
    }
    if let Some(idx) = args.get("index").and_then(|v| v.as_i64()) {
        return idx.to_string();
    }
    String::new()
}

fn scheme_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z][A-Za-z0-9+.-]*):").expect("scheme regex"))
}

fn domain_like_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9-]+)+(?:[:/?#].*)?$")
            .expect("domain regex")
    })
}

fn local_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(file:|[a-zA-Z]:[\\/]|\\\\|/)").expect("local path regex"))
}

fn has_netloc(text: &str, scheme: &str) -> bool {
    let rest = &text[scheme.len() + 1..];
    let Some(after) = rest.strip_prefix("//") else {
        return false;
    };
    let authority = after
        .split(|c| c == '/' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    !authority.is_empty()
}

fn normalize_http_url(raw: &str) -> (Option<String>, Option<String>) {
    let text = raw.trim();
    let generic = || Some("open needs an http(s) url.".to_string());
    if text.is_empty() || text.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return (None, generic());
    }
    if let Ok(Some(caps)) = scheme_re().captures(text) {
        let scheme = caps
            .get(1)
            .map(|m| m.as_str().to_lowercase())
            .unwrap_or_default();
        if scheme == "http" || scheme == "https" {
            if !has_netloc(text, &scheme) {
                return (None, generic());
            }
            return (Some(text.to_string()), None);
        }
        return (
            None,
            Some(format!(
                "open needs an http(s) url (scheme '{scheme}:' is not allowed)."
            )),
        );
    }
    if domain_like_re().is_match(text).unwrap_or(false) && !text.contains(' ') {
        return (Some(format!("https://{text}")), None);
    }
    (None, generic())
}

fn open_instead(raw: &str) -> String {
    let text = raw.trim();
    if text.is_empty() {
        return "browser open needs url=<http(s) url or bare domain>. To launch an app or a local file use act(action='open', target=<app name or path>).".to_string();
    }
    if local_path_re().is_match(text).unwrap_or(false) {
        return "browser cannot open local paths. Use act(action='open', target=<path>) to open it in its app, or files(action='read', path=<path>) to read the text here.".to_string();
    }
    "Pass a full http(s) url or a bare domain (example.com). To launch a local app or file use act(action='open', target=<app name or path>).".to_string()
}

// ---------------------------------------------------------------------------
// In-memory UIA snapshot cache
// ---------------------------------------------------------------------------

#[derive(Default)]
struct SessionState {
    uia_hwnd: Option<i64>,
    uia_nodes: Vec<crate::win_com::BrowserUiNode>,
    last_read_url: String,
    last_read_lines: Vec<String>,
}

fn state() -> &'static Mutex<SessionState> {
    static STATE: OnceLock<Mutex<SessionState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(SessionState::default()))
}

fn lock_state() -> std::sync::MutexGuard<'static, SessionState> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_url_allows_http_and_blocks_dangerous_schemes() {
        assert_eq!(normalize_http_url("example.com").0.as_deref(), Some("https://example.com"));
        assert_eq!(normalize_http_url("https://github.com/a").0.as_deref(), Some("https://github.com/a"));
        assert!(normalize_http_url("javascript:alert(1)").0.is_none());
        assert!(normalize_http_url("file:///C:/Windows").0.is_none());
        assert!(normalize_http_url("http://").0.is_none());
    }

    #[test]
    fn parse_seek_supports_secs_mm_ss_and_hh_mm_ss() {
        assert_eq!(parse_seek_seconds("90"), Some(90));
        assert_eq!(parse_seek_seconds("1:30"), Some(90));
        assert_eq!(parse_seek_seconds("1:02:03"), Some(3723));
        assert_eq!(parse_seek_seconds("bad"), None);
    }

    #[test]
    fn ref_arg_accepts_int_and_compact_e_forms() {
        assert_eq!(ref_arg(Some(&json!(4))), Some(4));
        assert_eq!(ref_arg(Some(&json!("@e7"))), Some(7));
        assert_eq!(ref_arg(Some(&json!("e12"))), Some(12));
        assert_eq!(ref_arg(Some(&json!("nope"))), None);
    }

    #[test]
    fn unsupported_dom_actions_fail_honestly_in_native_mode() {
        let out = Browser.call(&json!({"action": "upload", "ref": 1})).expect("ok");
        assert!(out["error"].as_str().unwrap_or("").contains("Win32 UIA"));
        assert_eq!(out["driver"], "win32_uia");
    }

    #[test]
    fn read_delta_reports_only_new_lines_and_removed_count() {
        let prev = vec!["header | row1".into(), "row2".into()];
        let cur = vec!["header | row2 | row3".into(), "row3 | row4".into()];
        let (added, removed) = compute_read_delta(&prev, &cur);
        assert_eq!(added, vec!["row3", "row4"]);
        assert_eq!(removed, 1);
    }

    #[test]
    fn media_tab_status_returns_ok_or_idle_without_cdp_error() {
        let out = Browser.call(&json!({"action": "media_tab", "media_action": "status"})).expect("ok");
        assert_eq!(out["driver"], "winrt_smtc");
        assert!(matches!(out["status"].as_str(), Some("ok") | Some("idle")), "{out}");
    }
}
