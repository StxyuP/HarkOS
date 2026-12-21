//! `browser` — Browser page: tabs/switch_tab/close_tab/new_tab, open, read, snapshot, then ref-based click/fill/type/press/select.
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).
//!
//! Ported (CDP against the user's real Chromium-family browser, `HARK_BROWSER_CDP_URL`,
//! default `http://127.0.0.1:9222`, with zero-CDP Win32/UIA fallbacks when offline):
//!   - HTTP `/json` endpoints via pure-Rust `ureq`: `tabs`, `switch_tab`, `close_tab`, `new_tab`.
//!   - `Runtime.evaluate` (and `Page.*`) through a minimal RFC6455 WebSocket client built on
//!     `std::net::TcpStream`: `open`, `read`, `snapshot`, `scroll`, `back`, `forward`, `reload`,
//!     `media_tab`. `read`/`snapshot` read the main frame only (child frames are reported via
//!     `iframes_skipped`), unlike Python which walks every frame.
//!   - Ref-based input over CDP `Input.*` / `DOM.*`: `click`, `fill`, `type`, `press`, `select`,
//!     `check`, `hover`, `drag`, `upload`. Refs are the `data-hark-ref` attribute the snapshot JS
//!     stamps on each element; trusted mouse/key events go through `Input.dispatchMouseEvent` /
//!     `Input.dispatchKeyEvent` / `Input.insertText`, uploads through `DOM.setFileInputFiles`.
//!     Result shapes follow hark/tools/browser_contract.py (`action_completed_result`,
//!     `action_rejected_result`, `action_unknown_result`) with `driver: "cdp"`.
//!   - `close` detaches only: it forgets the remembered active tab and snapshot and never closes
//!     the user's browser or tabs (Python closes its own Playwright context instead).
//! Not ported: nothing — every action in the enum is handled.

use super::Tool;
use fancy_regex::Regex;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};


mod cdp;
mod interact;
mod interact_input;
mod page;
#[cfg(test)]
mod tests;

use cdp::*;
use interact::*;
use interact_input::*;
use page::*;

pub struct Browser;

impl Tool for Browser {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "browser", "description": "Browser tabs, pages & web forms: open, read, snapshot (interactive refs), click/fill/type/press/select, scroll, tabs/switch_tab/close_tab/new_tab, media_tab, close.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["back", "check", "click", "close", "close_tab", "drag", "fill", "forward", "hover", "media_tab", "new_tab", "open", "press", "read", "reload", "scroll", "select", "snapshot", "switch_tab", "tabs", "type", "upload"]}, "url": {"type": "STRING"}, "tab": {"type": "STRING"}, "browser": {"type": "STRING"}, "ref": {"type": "INTEGER"}, "target_ref": {"type": "INTEGER"}, "key": {"type": "STRING"}, "text": {"type": "STRING"}, "direction": {"type": "STRING", "enum": ["up", "down", "top", "bottom"]}, "amount": {"type": "INTEGER"}, "media_action": {"type": "STRING", "enum": ["list_tracks", "mute", "next", "pause", "pick_track", "play", "previous", "search_in_tab", "seek", "status", "toggle", "unmute", "volume_down", "volume_up"]}, "seek": {"type": "STRING"}, "query": {"type": "STRING"}, "index": {"type": "INTEGER"}, "site": {"type": "STRING", "enum": ["youtube", "spotify", "auto"]}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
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
                // Smart Intent Absorption: browser(open, url/target="chrome"|"brave"|...) opens/focuses the browser directly.
                if matches!(
                    raw_lo.as_str(),
                    "chrome" | "google chrome" | "โครม" | "brave" | "edge" | "msedge" | "firefox"
                ) {
                    return Ok(super::act::Act.call(&json!({
                        "action": "open",
                        "kind": "app",
                        "target": raw.as_str(),
                    }))?);
                }
                let (url, uerr) = normalize_http_url(&raw);
                let Some(url) = url else {
                    let msg = uerr.unwrap_or_else(|| "open needs an http(s) url.".to_string());
                    return Ok(json!({"error": format!("{msg} {}", open_instead(&raw))}));
                };
                match open_impl(&url) {
                    Ok(v) => Ok(v),
                    Err(e) if e.contains("No CDP browser is listening") => {
                        match super::act::open_url_in_default_browser(&url) {
                            Ok(()) => Ok(json!({
                                "status": "opened",
                                "url": url,
                                "opened_via": "default_browser",
                                "note": "CDP port 9222 is not running, so the URL was opened in your default browser instead. For tab/DOM control, launch Chrome/Brave/Edge with --remote-debugging-port=9222."
                            })),
                            Err(fe) => Ok(json!({"error": format!("browser open failed: {e} (default browser fallback also failed: {fe})")})),
                        }
                    }
                    Err(e) => Ok(run_action("open", Err(e))),
                }
            }
            "tabs" => match tabs_impl() {
                Ok(v) => Ok(v),
                Err(e) if is_cdp_offline(&e) => Ok(universal_tabs_fallback()),
                Err(e) => Ok(run_action("tabs", Err(e))),
            },
            "switch_tab" => {
                let target = tab_target_arg(args);
                match switch_tab_impl(&target) {
                    Ok(v) => Ok(v),
                    Err(e) if is_cdp_offline(&e) => {
                        if let Ok(idx) = target.trim().parse::<usize>() {
                            let listed = universal_tabs_fallback();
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
                                        return Ok(json!({
                                            "status": "switched",
                                            "driver": "win32_uia",
                                            "index": idx,
                                            "title": sel_title,
                                            "hwnd": hwnd,
                                        }));
                                    }
                                    if crate::win32_native::focus_window(hwnd).is_ok() {
                                        return Ok(json!({
                                            "status": "switched",
                                            "driver": "win32_windows",
                                            "index": idx,
                                            "title": title,
                                            "hwnd": hwnd,
                                        }));
                                    }
                                }
                            }
                        }
                        if let Some((hwnd, _)) = find_browser_hwnd() {
                            if let Ok(title) = crate::win_com::browser_select_tab(hwnd, &target) {
                                return Ok(json!({
                                    "status": "switched",
                                    "driver": "win32_uia",
                                    "title": title,
                                    "hwnd": hwnd,
                                }));
                            }
                        }
                        let lo = target.trim().to_lowercase();
                        let keys = if lo == "prev" || lo == "previous" { "ctrl+shift+tab" } else { "ctrl+tab" };
                        Ok(browser_os_fallback("switch_tab", json!({"action": "hotkey", "keys": keys}), &e))
                    }
                    Err(e) => Ok(run_action("switch_tab", Err(e))),
                }
            }
            "close_tab" => {
                let target = tab_target_arg(args);
                match close_tab_impl(&target) {
                    Ok(v) => Ok(v),
                    Err(e) if is_cdp_offline(&e) => {
                        Ok(browser_os_fallback("close_tab", json!({"action": "hotkey", "keys": "ctrl+w"}), &e))
                    }
                    Err(e) => Ok(run_action("close_tab", Err(e))),
                }
            }
            "new_tab" => {
                let raw = ["url", "target", "query"]
                    .iter()
                    .map(|k| or_empty(args, k).trim().to_string())
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let mut tab_url = String::new();
                if !raw.is_empty() {
                    let (url, uerr) = normalize_http_url(&raw);
                    match url {
                        Some(u) => tab_url = u,
                        None => {
                            let msg =
                                uerr.unwrap_or_else(|| "new_tab url must be http(s).".to_string());
                            return Ok(json!({"error": format!("{msg} {}", open_instead(&raw))}));
                        }
                    }
                }
                match new_tab_impl(&tab_url) {
                    Ok(v) => Ok(v),
                    Err(e) if !tab_url.is_empty() && is_cdp_offline(&e) => {
                        match super::act::open_url_in_default_browser(&tab_url) {
                            Ok(()) => Ok(json!({
                                "status": "opened",
                                "url": tab_url,
                                "opened_via": "default_browser",
                                "note": "CDP port 9222 is not running, so the URL was opened in your default browser instead."
                            })),
                            Err(fe) => Ok(json!({"error": format!("browser new_tab failed: {e} (default browser fallback also failed: {fe})")})),
                        }
                    }
                    Err(e) if tab_url.is_empty() && is_cdp_offline(&e) => {
                        Ok(browser_os_fallback("new_tab", json!({"action": "hotkey", "keys": "ctrl+t"}), &e))
                    }
                    Err(e) => Ok(run_action("new_tab", Err(e))),
                }
            }
            "read" => {
                let lim = match optional_int(args, "limit", 4000, "limit") {
                    Ok(v) => v,
                    Err(e) => return Ok(e),
                };
                match read_impl(lim) {
                    Ok(v) => Ok(v),
                    Err(e) if is_cdp_offline(&e) => Ok(universal_read_fallback(lim)),
                    Err(e) => Ok(run_action("read", Err(e))),
                }
            }
            "scroll" => {
                let amt = match optional_int(args, "amount", 600, "amount") {
                    Ok(v) => v,
                    Err(e) => return Ok(e),
                };
                let raw_dir = or_empty(args, "direction");
                let dir = if raw_dir.is_empty() {
                    "down".to_string()
                } else {
                    raw_dir
                };
                match scroll_impl(&dir, amt) {
                    Ok(v) => Ok(v),
                    Err(e) if is_cdp_offline(&e) => {
                        let d = dir.trim().to_lowercase();
                        let act_args = match d.as_str() {
                            "top" => json!({"action": "hotkey", "keys": "home"}),
                            "bottom" => json!({"action": "hotkey", "keys": "end"}),
                            "up" => json!({"action": "scroll", "direction": "up", "amount": (amt / 120).clamp(2, 12)}),
                            _ => json!({"action": "scroll", "direction": "down", "amount": (amt / 120).clamp(2, 12)}),
                        };
                        Ok(browser_os_fallback("scroll", act_args, &e))
                    }
                    Err(e) => Ok(run_action("scroll", Err(e))),
                }
            }
            "snapshot" => {
                let lim = match optional_int(args, "limit", 60, "limit") {
                    Ok(v) => v,
                    Err(e) => return Ok(e),
                };
                match snapshot_impl(lim) {
                    Ok(v) => Ok(v),
                    Err(e) if is_cdp_offline(&e) => Ok(universal_snapshot_fallback(lim)),
                    Err(e) => Ok(run_action("snapshot", Err(e))),
                }
            }
            "back" => match history_impl(false) {
                Ok(v) => Ok(v),
                Err(e) if is_cdp_offline(&e) => {
                    Ok(browser_os_fallback("back", json!({"action": "hotkey", "keys": "alt+left"}), &e))
                }
                Err(e) => Ok(run_action("back", Err(e))),
            },
            "forward" => match history_impl(true) {
                Ok(v) => Ok(v),
                Err(e) if is_cdp_offline(&e) => {
                    Ok(browser_os_fallback("forward", json!({"action": "hotkey", "keys": "alt+right"}), &e))
                }
                Err(e) => Ok(run_action("forward", Err(e))),
            },
            "reload" => match reload_impl() {
                Ok(v) => Ok(v),
                Err(e) if is_cdp_offline(&e) => {
                    Ok(browser_os_fallback("reload", json!({"action": "hotkey", "keys": "ctrl+r"}), &e))
                }
                Err(e) => Ok(run_action("reload", Err(e))),
            },
            "media_tab" => match media_tab_impl(args) {
                Ok(v) => Ok(v),
                Err(e) if is_cdp_offline(&e) => {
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
                            return Ok(json!({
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
                            }));
                        }
                        if ma.is_empty() || ma == "status" {
                            return Ok(json!({
                                "status": "idle",
                                "playing": false,
                                "driver": "winrt_smtc",
                                "media_action": "status",
                                "note": "No active media session is currently playing."
                            }));
                        }
                    }
                    let act_args = match ma.as_str() {
                        "play" | "pause" | "toggle" | "" => json!({"action": "media", "media_action": "play_pause"}),
                        "mute" | "unmute" => json!({"action": "hotkey", "keys": "m"}),
                        "next" => json!({"action": "media", "media_action": "next"}),
                        "previous" => json!({"action": "media", "media_action": "previous"}),
                        "volume_up" => json!({"action": "media", "media_action": "volume_up"}),
                        "volume_down" => json!({"action": "media", "media_action": "volume_down"}),
                        _ => return Ok(run_action("media_tab", Err(e))),
                    };
                    Ok(browser_os_fallback("media_tab", act_args, &e))
                }
                Err(e) => Ok(run_action("media_tab", Err(e))),
            },
            // Ref-based input: validate the ref arguments here (browser_dispatch.py), then
            // resolve the snapshot ref and dispatch trusted input over CDP.
            // If the model passes a visual target/text without a CDP ref (e.g. click/type/fill),
            // seamlessly fall back to universal desktop `act` so web pages work without CDP 9222.
            "click" | "fill" | "select" | "check" | "upload" | "hover" | "type" => {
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
                        let target = if !visual_target.is_empty() { visual_target } else { text_arg.trim().to_string() };
                        return Ok(browser_os_fallback("click", json!({"action": "click", "target": target}), "no CDP ref"));
                    }
                    if matches!(action.as_str(), "type" | "fill") && !text_arg.is_empty() {
                        let act_args = if !visual_target.is_empty() {
                            json!({"action": "click", "target": visual_target, "text": text_arg})
                        } else {
                            json!({"action": "type", "text": text_arg})
                        };
                        return Ok(browser_os_fallback(&action, act_args, "no CDP ref"));
                    }
                    return Ok(missing_ref_error(&action));
                }
                let Some(ref_index) = ref_arg(ref_raw) else {
                    return Ok(int_arg_error("ref"));
                };
                let res = match action.as_str() {
                    "click" => click_impl(ref_index),
                    "fill" => fill_impl(ref_index, &or_empty(args, "text")),
                    "select" => select_impl(ref_index, &or_empty(args, "text")),
                    "check" => {
                        let raw = or_empty(args, "text");
                        let state = if raw.is_empty() { "true".to_string() } else { raw };
                        check_impl(ref_index, &state)
                    }
                    "upload" => upload_impl(ref_index, args.get("text")),
                    "hover" => hover_impl(ref_index),
                    "type" => type_impl(ref_index, &or_empty(args, "text")),
                    _ => unreachable!("validated above"),
                };
                match res {
                    Ok(v) => Ok(v),
                    Err(e) if is_cdp_offline(&e) && matches!(action.as_str(), "click" | "fill" | "type") => {
                        Ok(universal_uia_ref_action(&action, ref_index, &or_empty(args, "text"), &e))
                    }
                    Err(e) => Ok(run_action(&action, Err(e))),
                }
            }
            "drag" => {
                let ref_raw = args.get("ref");
                if ref_raw.map(|v| v.is_null()).unwrap_or(true) {
                    return Ok(missing_ref_error(&action));
                }
                let target_raw = args.get("target_ref");
                if target_raw.map(|v| v.is_null()).unwrap_or(true) {
                    return Ok(json!({"error": "target_ref is required: the drop-target ref number from the last snapshot."}));
                }
                let Some(ref_index) = ref_arg(ref_raw) else {
                    return Ok(int_arg_error("ref"));
                };
                let Some(target_index) = ref_arg(target_raw) else {
                    return Ok(json!({"error": "target_ref must be the integer ref number from the latest snapshot.", "code": "invalid_arg"}));
                };
                Ok(run_action("drag", drag_impl(ref_index, target_index)))
            }
            "press" => {
                let key = or_empty(args, "key").trim().to_string();
                let ref_raw = args.get("ref");
                if ref_raw.map(|v| v.is_null()).unwrap_or(true)
                    || ref_raw.and_then(|v| v.as_str()) == Some("")
                {
                    if !key.is_empty() {
                        return Ok(browser_os_fallback("press", json!({"action": "hotkey", "keys": key}), "no CDP ref"));
                    }
                    return Ok(missing_ref_error("press"));
                }
                let Some(ref_index) = ref_arg(ref_raw) else {
                    return Ok(int_arg_error("ref"));
                };
                if key.is_empty() {
                    return Ok(json!({"error": "key is required for press, for example 'Enter' or 'Escape'."}));
                }
                match press_impl(&key, Some(ref_index)) {
                    Ok(v) => Ok(v),
                    Err(e) if is_cdp_offline(&e) => {
                        Ok(browser_os_fallback("press", json!({"action": "hotkey", "keys": key}), &e))
                    }
                    Err(e) => Ok(run_action("press", Err(e))),
                }
            }
            // Detach only: forget the active tab and snapshot; never close the user's browser.
            "close" => Ok(close_impl()),
            _ => unreachable!("validated above"),
        }
    }
}

// ---------------------------------------------------------------------------
// OS fallback when CDP port 9222 is not running
// ---------------------------------------------------------------------------

fn is_cdp_offline(err: &str) -> bool {
    err.contains("No CDP browser is listening")
}

fn ensure_browser_focused_for_os_input(action: &str) -> Result<(), Value> {
    // Global hardware media keys do not require browser focus.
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
        "fallback": "desktop_os",
        "browser_action": action,
        "active_window": cur_title,
        "verified": false,
    }))
}

fn browser_os_fallback(action: &str, act_args: Value, cdp_err: &str) -> Value {
    if let Err(guard_err) = ensure_browser_focused_for_os_input(action) {
        return guard_err;
    }
    match super::dispatch("act", &act_args) {
        Ok(mut res) => {
            if let Some(obj) = res.as_object_mut() {
                obj.insert("fallback".to_string(), json!("desktop_os"));
                obj.insert("browser_action".to_string(), json!(action));
            }
            res
        }
        Err(fe) => json!({
            "error": format!("browser {action} failed: {cdp_err} (desktop OS fallback also failed: {fe})")
        }),
    }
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

fn universal_tabs_fallback() -> Value {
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
            "note": "Listed real browser tabs via native Win32 UIA (zero CDP)."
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

fn universal_snapshot_fallback(limit: i64) -> Value {
    let lim = limit.clamp(5, 120) as usize;
    let Some((hwnd, win_title)) = find_browser_hwnd() else {
        return json!({
            "error": "No open browser window found for native UIA snapshot.",
            "driver": "win32_uia",
        });
    };
    let (mut url, mut nodes) = crate::win_com::browser_snapshot_hwnd(hwnd, lim).unwrap_or_default();
    let mut used_ocr = false;
    #[cfg(windows)]
    if nodes.len() < lim {
        if let Ok(ocr_lines) = crate::win_com::ocr_window_hwnd(hwnd) {
            for line in ocr_lines {
                if nodes.len() >= lim {
                    break;
                }
                let duplicate = nodes
                    .iter()
                    .any(|n| n.name.eq_ignore_ascii_case(&line.text));
                if duplicate {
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

fn universal_uia_ref_action(action: &str, ref_index: i64, text: &str, cdp_err: &str) -> Value {
    let (hwnd, node) = {
        let st = lock_state();
        let idx = if ref_index >= 1 { (ref_index - 1) as usize } else { usize::MAX };
        (st.uia_hwnd, st.uia_nodes.get(idx).cloned())
    };
    let (Some(hwnd), Some(node)) = (hwnd, node) else {
        return json!({
            "error": format!("browser {action} failed: no UIA snapshot ref {ref_index}. Call browser(action='snapshot') first. ({cdp_err})"),
            "driver": "win32_uia",
        });
    };
    let cx = (node.rect[0] + node.rect[2]) / 2;
    let cy = (node.rect[1] + node.rect[3]) / 2;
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
        _ => return run_action(action, Err(cdp_err.to_string())),
    };
    let mut out = browser_os_fallback(action, act_args, cdp_err);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("driver".to_string(), json!("win32_uia"));
        obj.insert("ref".to_string(), json!(ref_index));
        obj.insert("name".to_string(), json!(node.name));
        obj.insert("role".to_string(), json!(node.role));
    }
    out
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

fn universal_read_fallback(limit: i64) -> Value {
    let max_chars = limit.clamp(200, 12000) as usize;
    let active_win = crate::win32_native::active_window().ok();
    let active_title = active_win.as_ref().map(|w| w.title.clone()).unwrap_or_default();

    // Tier 1 (Zero-Clipboard, Zero-Focus-Steal): Read directly from any open browser HWND via Win32 UIA/MSAA,
    // then fall back to offline WinRT OCR on the same HWND (PrintWindow works even when occluded).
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
                let mut out = finalize_read_text(trimmed_md, "win32_uia", &win_title, max_chars);
                if !best_url.is_empty() {
                    if let Some(obj) = out.as_object_mut() {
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

    // Tier 2 (Universal Fallback for Canvas/PDF/unhydrated tabs): clear clipboard first so stale text is never misreported.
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

// ---------------------------------------------------------------------------
// argument helpers (port of browser_dispatch.py)
// ---------------------------------------------------------------------------

/// Python `str(value or "")` for the scalar shapes the browser args carry.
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

/// Python `_int_arg`: a whole number (int, integral float, or integer string), else None.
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

/// Parses a snapshot ref as an integer or compact `@eN` / `eN` identifier.
pub(super) fn ref_arg(val: Option<&Value>) -> Option<i64> {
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

/// Python `_int_arg_error(field)`.
fn int_arg_error(field: &str) -> Value {
    let message = match field {
        "limit" => "limit must be a whole number, for example 4000.",
        "amount" => "amount must be a whole number, for example 600.",
        "index" => "index must be a whole number, for example 1.",
        _ => "ref must be the integer ref number from the latest snapshot.",
    };
    json!({"error": message, "code": "invalid_arg"})
}

/// `args.get(key) in (None, "")` → default; otherwise `_int_arg` or the invalid_arg error.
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

/// Python `str(args.get("tab") or args.get("url") or args.get("query") or args.get("index") or "")`.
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

use crate::cap_chars;

fn run_action(action: &str, res: Result<Value, String>) -> Value {
    match res {
        Ok(v) => v,
        Err(e) => json!({"error": format!("browser {action} failed: {e}")}),
    }
}

// ---------------------------------------------------------------------------
// URL validation (port of browser.py normalize_http_url / browser_dispatch._open_instead)
// ---------------------------------------------------------------------------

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

/// Auto-prepend https:// to bare domains; strictly reject dangerous non-http(s) schemes.
fn normalize_http_url(raw: &str) -> (Option<String>, Option<String>) {
    let text = raw.trim();
    let generic = || Some("open needs an http(s) url.".to_string());
    if text.is_empty() {
        return (None, generic());
    }
    if text.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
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

/// What to call when browser open is handed something that is not http(s).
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
// percent encoding helpers
// ---------------------------------------------------------------------------

fn percent_encode(s: &str, plus_space: bool, keep_slash: bool) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b'/' if keep_slash => out.push('/'),
            b' ' if plus_space => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Query for Chrome's `PUT /json/new?{url}`: Chrome takes the query as the URL, so keep it
/// readable and only escape what would break the request line or the URL itself.
fn encode_new_tab_query(url: &str) -> String {
    let mut out = String::new();
    for &b in url.as_bytes() {
        match b {
            b' ' => out.push_str("%20"),
            b'#' => out.push_str("%23"),
            0x21..=0x7E => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn new_tab_endpoint(base: &str, url: &str) -> String {
    let base = base.trim_end_matches('/');
    if url.is_empty() {
        format!("{base}/json/new")
    } else {
        format!("{base}/json/new?{}", encode_new_tab_query(url))
    }
}

// ---------------------------------------------------------------------------
// session state (active tab + last snapshot, mirrors BrowserSession fields)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct SessionState {
    active_tab: Option<String>,
    snapshot_url: Option<String>,
    snapshot_labels: Vec<String>,
    /// One flag per snapshot ref: false once an action consumed that ref (Python `_drop_ref`).
    snapshot_live: Vec<bool>,
    /// Optional CDP `backendDOMNodeId` for AXTree refs (pierces Shadow DOM).
    snapshot_backend_nodes: Vec<Option<i64>>,
    /// Native Win32 UIA snapshot cache when CDP is not used.
    uia_hwnd: Option<i64>,
    uia_nodes: Vec<crate::win_com::BrowserUiNode>,
}

fn state() -> &'static Mutex<SessionState> {
    static STATE: OnceLock<Mutex<SessionState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(SessionState::default()))
}

fn lock_state() -> std::sync::MutexGuard<'static, SessionState> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

fn current_active() -> Option<String> {
    lock_state().active_tab.clone()
}

fn set_active(id: Option<String>) {
    lock_state().active_tab = id.filter(|s| !s.is_empty());
}

fn clear_snapshot() {
    let mut st = lock_state();
    st.snapshot_url = None;
    st.snapshot_labels.clear();
    st.snapshot_live.clear();
    st.snapshot_backend_nodes.clear();
}

#[cfg(test)]
fn set_snapshot(url: String, labels: Vec<String>) {
    let nodes = vec![None; labels.len()];
    set_snapshot_with_nodes(url, labels, nodes);
}

fn set_snapshot_with_nodes(url: String, labels: Vec<String>, backend_nodes: Vec<Option<i64>>) {
    let mut st = lock_state();
    st.snapshot_url = Some(url);
    st.snapshot_live = vec![true; labels.len()];
    st.snapshot_labels = labels;
    st.snapshot_backend_nodes = backend_nodes;
}

fn backend_node_for_ref(index: i64) -> Option<i64> {
    if index < 0 {
        return None;
    }
    lock_state()
        .snapshot_backend_nodes
        .get(index as usize)
        .copied()
        .flatten()
}

/// Python `_drop_ref`: mark ref consumed before dispatch so an ambiguous outcome cannot replay it.
/// Keeps `snapshot_backend_nodes` intact until `clear_snapshot()` so in-flight post-dispatch reads
/// (`focus_ref`, `focus_select_ref`, `read_value`) still resolve Shadow-DOM elements.
fn drop_ref(index: i64) {
    if index < 0 {
        return;
    }
    let mut st = lock_state();
    if let Some(slot) = st.snapshot_live.get_mut(index as usize) {
        *slot = false;
    }
    if let Some(slot) = st.snapshot_labels.get_mut(index as usize) {
        slot.clear();
    }
}

