//! `browser` — Pure native Windows browser control (Win32 UIA + WinRT SMTC + WinRT OCR + OS shortcuts).
//! Zero CDP / zero port 9222 dependency. Works on real user Chrome/Brave/Edge/Firefox tabs out of the box.

use super::Tool;
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

mod args;
mod native;

use args::{
    int_arg_error, normalize_http_url, open_instead, optional_int, or_empty, parse_ref_token,
    tab_target_arg,
};
#[cfg(test)]
use args::ref_arg;
use native::{
    attach_browser_open_verification, browser_os_action, compact_browser_refs, find_browser_hwnd,
    missing_ref_with_elements, native_list_tabs, native_media_tab, native_read_page,
    native_snapshot, native_switch_tab, native_uia_drag, native_uia_hover, native_uia_ref_action,
};
#[cfg(test)]
use native::{
    annotate_short_page_read, compute_read_delta, finalize_read_text, parse_seek_seconds,
    verify_browser_open_postcondition, verify_switch_tab_postcondition,
};
pub(crate) use native::uia_state_sig;

pub struct Browser;

impl Tool for Browser {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name":"browser","description":"Browser tabs, pages, forms, tab media.","parameters":{"type":"OBJECT","properties":{"action":{"type":"STRING","enum":["back","check","click","close","close_tab","drag","fill","forward","hover","media_tab","new_tab","open","press","read","reload","scroll","search_in_tab","select","snapshot","switch_tab","tabs","type"]},"url":{"type":"STRING"},"tab":{"type":"STRING"},"role":{"type":"STRING"},"ref":{"type":"STRING"},"target_ref":{"type":"STRING"},"key":{"type":"STRING"},"text":{"type":"STRING"},"direction":{"type":"STRING"},"amount":{"type":"INTEGER"},"media_action":{"type":"STRING"},"seek":{"type":"STRING"},"query":{"type":"STRING"},"limit":{"type":"INTEGER"}},"required":["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Browser tabs, web pages, media_tab (tab media via SMTC), and web forms (read, snapshot, click/fill/type/select, switch_tab/close_tab)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let action = normalize_browser_action(&or_empty(args, "action"));
        const VALID: [&str; 22] = [
            "open", "read", "scroll", "tabs", "switch_tab", "snapshot", "click", "fill", "press",
            "select", "check", "hover", "drag", "type", "back", "forward", "reload",
            "new_tab", "close_tab", "media_tab", "search_in_tab", "close",
        ];
        if !VALID.contains(&action.as_str()) {
            return Ok(json!({"error": "browser action must be open, read, scroll, tabs, switch_tab, snapshot, click, fill, press, select, check, hover, drag, type, back, forward, reload, new_tab, close_tab, media_tab, search_in_tab, or close."}));
        }
        match action.as_str() {
            "open" => {
                let raw = ["url", "target", "query"]
                    .iter()
                    .map(|k| or_empty(args, k).trim().to_string())
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let (url, uerr) = normalize_http_url(&raw);
                let Some(url) = url else {
                    if is_plain_app_or_site_target(&raw) {
                        return super::act::Act.call(&json!({
                            "action": "open",
                            "target": raw.as_str(),
                        }));
                    }
                    let msg = uerr.unwrap_or_else(|| "open needs an http(s) url.".to_string());
                    return Ok(json!({"error": format!("{msg} {}", open_instead(&raw))}));
                };
                match super::act::open_url_in_default_browser(&url) {
                    Ok(()) => {
                        let mut out = json!({
                            "status": "opened",
                            "driver": "default_browser",
                            "url": url,
                        });
                        attach_browser_open_verification(&mut out, &url);
                        Ok(out)
                    }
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
                        if let Some(snap_lines) = compact_browser_refs(hwnd, 15) {
                            if let Some(obj) = res.as_object_mut() {
                                obj.insert("snapshot".to_string(), json!(snap_lines));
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
                let query = or_empty(args, "query");
                let role = or_empty(args, "role");
                Ok(native_snapshot(lim, &query, &role))
            }
            "back" => Ok(browser_os_action("back", json!({"action": "hotkey", "keys": "alt+left"}))),
            "forward" => Ok(browser_os_action("forward", json!({"action": "hotkey", "keys": "alt+right"}))),
            "reload" => Ok(browser_os_action("reload", json!({"action": "hotkey", "keys": "ctrl+r"}))),
            "media_tab" => Ok(native_media_tab(args)),
            "search_in_tab" => {
                let mut m = match args {
                    Value::Object(map) => map.clone(),
                    _ => serde_json::Map::new(),
                };
                m.insert("media_action".to_string(), json!("search_in_tab"));
                if !m.contains_key("query") {
                    let q = ["text", "target"]
                        .iter()
                        .map(|k| or_empty(args, k).trim().to_string())
                        .find(|s| !s.is_empty());
                    if let Some(q) = q {
                        m.insert("query".to_string(), json!(q));
                    }
                }
                Ok(native_media_tab(&Value::Object(m)))
            }
            "click" | "check" | "select" | "fill" | "type" => {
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
                    if matches!(action.as_str(), "click" | "check" | "select")
                        && (!visual_target.is_empty() || !text_arg.trim().is_empty())
                    {
                        let target = if !visual_target.is_empty() {
                            visual_target
                        } else {
                            text_arg.trim().to_string()
                        };
                        let mut act_args = json!({"action": "click", "target": target});
                        if let Some(role) = args.get("role").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                            act_args["role"] = json!(role.trim());
                        }
                        return Ok(browser_os_action(&action, act_args));
                    }
                    if matches!(action.as_str(), "type" | "fill") && (!text_arg.is_empty() || (action == "type" && !visual_target.is_empty())) {
                        if !text_arg.is_empty() && is_search_box_target(&visual_target) {
                            return Ok(native_media_tab(&json!({
                                "media_action": "search_in_tab",
                                "query": text_arg,
                                "site": args.get("site").and_then(|v| v.as_str()).unwrap_or("auto"),
                            })));
                        }
                        let act_args = if text_arg.is_empty() {
                            // Treat `browser.type(target="query")` with no `text` as typing directly into the focused field.
                            json!({"action": "type", "text": visual_target})
                        } else if !visual_target.is_empty() {
                            json!({"action": "click", "target": visual_target, "text": text_arg})
                        } else {
                            json!({"action": "type", "text": text_arg})
                        };
                        return Ok(browser_os_action(&action, act_args));
                    }
                    return Ok(missing_ref_with_elements(&action));
                }
                let Some((token_gen, ref_index)) = parse_ref_token(ref_raw) else {
                    return Ok(int_arg_error("ref"));
                };
                Ok(native_uia_ref_action(&action, token_gen, ref_index, &or_empty(args, "text")))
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
                let Some((token_gen, ref_index)) = parse_ref_token(ref_raw) else {
                    return Ok(missing_ref_with_elements("hover"));
                };
                Ok(native_uia_hover(token_gen, ref_index))
            }
            "drag" => {
                let Some((from_gen, from_ref)) = parse_ref_token(args.get("ref").filter(|v| !v.is_null())) else {
                    return Ok(missing_ref_with_elements("drag"));
                };
                let Some((to_gen, to_ref)) = parse_ref_token(args.get("target_ref").filter(|v| !v.is_null())) else {
                    return Ok(json!({
                        "error": "browser drag requires both ref and target_ref from the latest snapshot. Use browser(snapshot) first, or act(action='drag', x1, y1, x2, y2).",
                        "driver": "win32_uia",
                    }));
                };
                Ok(native_uia_drag(from_gen, from_ref, to_gen, to_ref))
            }
            // Detach only: clear cached UIA snapshot and bump generation so old refs fail closed.
            "close" => {
                let mut st = lock_state();
                st.next_snapshot_gen();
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
// In-memory UIA snapshot cache
// ---------------------------------------------------------------------------

/// Normalizes common model verb aliases before validation (empty -> `snapshot`).
fn normalize_browser_action(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "" => "snapshot".to_string(),
        "media_action" => "media_tab".to_string(),
        "open_tab" | "create_tab" | "add_tab" => "new_tab".to_string(),
        "find_in_tab" => "search_in_tab".to_string(),
        other => other.to_string(),
    }
}

/// Returns true for plain app/site names without a URL scheme (safe to delegate to `act.open`).
fn is_plain_app_or_site_target(raw: &str) -> bool {
    let t = raw.trim();
    !t.is_empty() && !t.contains(':') && !t.starts_with('/') && !t.starts_with('\\')
}

/// Returns true when a semantic browser `type`/`fill` target refers to a page search box
/// (so we can route directly to `search_in_tab` instead of fragile UIA/OCR name matching).
fn is_search_box_target(raw: &str) -> bool {
    let norm: String = raw
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    matches!(
        norm.as_str(),
        "search"
            | "search bar"
            | "search box"
            | "search input"
            | "search field"
            | "youtube search"
            | "youtube search bar"
            | "youtube search box"
            | "ค้นหา"
            | "ช่องค้นหา"
            | "แถบค้นหา"
            | "ช่อง search"
    )
}

#[derive(Default)]
struct SessionState {
    snapshot_gen: u32,
    uia_hwnd: Option<i64>,
    uia_nodes: Vec<crate::win_com::BrowserUiNode>,
    last_read_url: String,
    last_read_lines: Vec<String>,
}

impl SessionState {
    /// Advances the snapshot generation counter so stale refs from older snapshots fail closed.
    fn next_snapshot_gen(&mut self) -> u32 {
        self.snapshot_gen = self.snapshot_gen.wrapping_add(1).max(1);
        self.snapshot_gen
    }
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
        assert_eq!(parse_ref_token(Some(&json!("s0000000a:3"))), Some((Some(10), 3)));
        assert_eq!(parse_ref_token(Some(&json!("S0000000F:12"))), Some((Some(15), 12)));
        assert_eq!(parse_ref_token(Some(&json!("s00000000:1"))), None);
        assert_eq!(parse_ref_token(Some(&json!("s00000001:0"))), None);
        assert_eq!(parse_ref_token(Some(&json!("s0001:2"))), None);
        assert_eq!(parse_ref_token(Some(&json!("szzzzzzzz:1"))), None);
    }

    #[test]
    fn stale_snapshot_ref_fails_closed_without_acting() {
        let current_gen = {
            let mut st = lock_state();
            let g = st.next_snapshot_gen();
            st.uia_hwnd = Some(12345);
            st.uia_nodes = vec![crate::win_com::BrowserUiNode {
                role: "button".to_string(),
                name: "Submit".to_string(),
                value: String::new(),
                rect: [10, 10, 100, 40],
            }];
            g
        };
        let stale_gen = current_gen.wrapping_add(99).max(1);
        let stale_token = native::format_ref_token(stale_gen, 1);
        let out = Browser
            .call(&json!({"action": "click", "ref": stale_token}))
            .expect("ok");
        assert_eq!(out["stale_ref"], true, "{out}");
        assert_eq!(out["driver"], "win32_uia");
        assert!(out["error"].as_str().unwrap_or("").contains("stale ref"));
    }

    #[test]
    fn format_snapshot_lines_is_compact_and_omits_rects() {
        let nodes = vec![
            crate::win_com::BrowserUiNode {
                role: "button".to_string(),
                name: "Subscribe".to_string(),
                value: String::new(),
                rect: [800, 400, 920, 440],
            },
            crate::win_com::BrowserUiNode {
                role: "input".to_string(),
                name: "Search".to_string(),
                value: "rust".to_string(),
                rect: [100, 20, 500, 60],
            },
        ];
        let text = native::format_snapshot_lines(1, &nodes);
        assert_eq!(text, "s00000001:1 button \"Subscribe\"\ns00000001:2 input \"Search\" val=\"rust\"");
        assert!(!text.contains("800"));
    }

    #[test]
    fn removed_upload_action_is_rejected_by_validator() {
        let out = Browser.call(&json!({"action": "upload", "ref": 1})).expect("ok");
        assert!(out["error"].as_str().unwrap_or("").contains("browser action must be"));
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
    fn plain_app_fallback_allows_names_and_blocks_schemes_or_paths() {
        assert!(is_plain_app_or_site_target("YouTube"));
        assert!(is_plain_app_or_site_target("Notepad"));
        assert!(!is_plain_app_or_site_target("javascript:alert(1)"));
        assert!(!is_plain_app_or_site_target("file:///etc/passwd"));
        assert!(!is_plain_app_or_site_target("C:\\Windows\\System32\\cmd.exe"));
        assert!(!is_plain_app_or_site_target(""));
    }

    #[test]
    fn media_tab_status_returns_ok_or_idle_without_cdp_error() {
        let out = Browser.call(&json!({"action": "media_tab", "media_action": "status"})).expect("ok");
        assert_eq!(out["driver"], "winrt_smtc");
        assert!(matches!(out["status"].as_str(), Some("ok") | Some("idle")), "{out}");
    }

    #[test]
    fn browser_action_aliases_map_tab_creation_to_new_tab() {
        assert_eq!(normalize_browser_action(""), "snapshot");
        assert_eq!(normalize_browser_action("media_action"), "media_tab");
        assert_eq!(normalize_browser_action("open_tab"), "new_tab");
        assert_eq!(normalize_browser_action("CREATE_TAB"), "new_tab");
        assert_eq!(normalize_browser_action("add_tab"), "new_tab");
        assert_eq!(normalize_browser_action("find_in_tab"), "search_in_tab");
        let miss = Browser.call(&json!({"action": "search_in_tab"})).expect("ok");
        assert!(miss["error"].as_str().unwrap_or("").contains("query"));
    }

    #[test]
    fn browser_declaration_omits_unsupported_upload_and_drag_checks_target_ref() {
        let decl = Browser.declaration();
        let actions = decl["parameters"]["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum");
        assert!(!actions.iter().any(|v| v == "upload"));
        assert!(actions.iter().any(|v| v == "check"));
        assert!(actions.iter().any(|v| v == "select"));
        assert!(actions.iter().any(|v| v == "drag"));
        assert!(actions.iter().any(|v| v == "search_in_tab"));
        assert!(decl["parameters"]["properties"].get("role").is_some());

        let drag_err = Browser.call(&json!({"action": "drag", "ref": 1})).expect("ok");
        assert!(drag_err["error"].as_str().unwrap_or("").contains("target_ref"));
        let same_ref = Browser.call(&json!({"action": "drag", "ref": 2, "target_ref": 2})).expect("ok");
        assert!(same_ref["error"].as_str().unwrap_or("").contains("different"));
    }

    #[test]
    fn short_page_read_flags_incomplete_or_loading_honestly() {
        let mut short = finalize_read_text("OpenRouter loading...", "win32_uia", "OpenRouter - Brave", 4000);
        annotate_short_page_read(&mut short);
        assert_eq!(short["incomplete_or_loading"], true);
        assert!(short["warning"].as_str().unwrap_or("").contains("Do NOT guess"));

        let rich_body = "model-a free ".repeat(30);
        let mut rich = finalize_read_text(&rich_body, "win32_uia", "OpenRouter - Brave", 4000);
        annotate_short_page_read(&mut rich);
        assert!(rich.get("incomplete_or_loading").is_none());
        assert!(rich.get("warning").is_none());
    }

    #[test]
    fn search_box_target_matcher_handles_en_and_th_and_rejects_other_fields() {
        assert!(is_search_box_target("search"));
        assert!(is_search_box_target("  Search  Bar "));
        assert!(is_search_box_target("YouTube search box"));
        assert!(is_search_box_target("ค้นหา"));
        assert!(is_search_box_target("ช่องค้นหา"));
        assert!(!is_search_box_target("Email"));
        assert!(!is_search_box_target("Add a comment"));
        assert!(!is_search_box_target(""));
    }

    #[test]
    fn browser_open_and_switch_tab_postconditions_verify_expected_vs_actual() {
        let (ok_url, exp_url, act_url) = verify_browser_open_postcondition(
            "https://www.youtube.com/watch?v=abc",
            "RimWorld - YouTube - Brave",
            "https://youtube.com/watch?v=abc",
        );
        assert!(ok_url, "expected={exp_url} actual={act_url}");
        assert!(exp_url.contains("youtube.com"));

        let (ok_title, _, _) = verify_browser_open_postcondition(
            "https://github.com/rust-lang/rust",
            "GitHub · Build and ship software",
            "",
        );
        assert!(ok_title);

        let (miss, _, _) = verify_browser_open_postcondition(
            "https://github.com/rust-lang/rust",
            "New Tab - Brave",
            "chrome://newtab/",
        );
        assert!(!miss);

        let (sw_ok, _, _) = verify_switch_tab_postcondition(
            "YouTube",
            "Docs - Brave",
            "RimWorld - YouTube - Brave",
        );
        assert!(sw_ok);

        let (sw_miss, _, _) = verify_switch_tab_postcondition(
            "YouTube",
            "Docs - Brave",
            "Docs - Brave",
        );
        assert!(!sw_miss);

        let (rel_ok, _, _) = verify_switch_tab_postcondition("next", "Tab A", "Tab B");
        assert!(rel_ok);
        let (rel_miss, _, _) = verify_switch_tab_postcondition("prev", "Tab A", "Tab A");
        assert!(!rel_miss);
    }

    #[test]
    fn browser_detection_rejects_arc_substrings_and_matches_processes() {
        assert!(native::is_browser_process("brave.exe"));
        assert!(native::is_browser_process("msedge"));
        assert!(native::is_browser_process("Arc"));
        assert!(!native::is_browser_process("Code.exe"));
        assert!(!native::is_browser_process("explorer"));

        assert!(!native::is_browser_window_title("architecture.md - Visual Studio Code"));
        assert!(!native::is_browser_window_title("Search - Settings"));
        assert!(!native::is_browser_window_title("archive.zip - File Explorer"));
        assert!(native::is_browser_window_title("YouTube - Arc"));
        assert!(native::is_browser_window_title("Docs - Brave"));
        assert!(native::is_browser_window_title("GitHub - Google Chrome"));
    }

    #[test]
    fn target_drift_uses_live_center_within_threshold_and_rejects_large_shift() {
        use native::{check_target_drift, TargetDrift};
        // Cached button rect centered at (150, 220).
        let rect = [100, 200, 200, 240];
        // Small layout shift (12px right, 6px down) -> uses fresh live center (162, 226).
        assert_eq!(check_target_drift(rect, (162, 226), 48), TargetDrift::Ready(162, 226));
        // Banner pushed page down by 90px -> fail closed with Moved { dx: 0, dy: 90 }.
        assert_eq!(check_target_drift(rect, (150, 310), 48), TargetDrift::Moved { dx: 0, dy: 90 });
        // Degenerate/off-screen cached rect -> InvalidBounds.
        assert_eq!(check_target_drift([0, 0, 0, 0], (10, 10), 48), TargetDrift::InvalidBounds);
    }

    #[test]
    fn filter_snapshot_nodes_supports_multi_token_query_and_role_aliases() {
        let nodes = vec![
            crate::win_com::BrowserUiNode {
                role: "button".into(),
                name: "Subscribe to HarkOS".into(),
                value: String::new(),
                rect: [800, 400, 920, 440],
            },
            crate::win_com::BrowserUiNode {
                role: "input".into(),
                name: "Search".into(),
                value: "rust youtube".into(),
                rect: [300, 20, 800, 56],
            },
            crate::win_com::BrowserUiNode {
                role: "link".into(),
                name: "Rust 2026 Deep Dive".into(),
                value: "https://youtube.com/watch?v=1".into(),
                rect: [100, 200, 400, 240],
            },
        ];
        // Multi-token query matches across name/value case-insensitively.
        let sub = native::filter_snapshot_nodes(nodes.clone(), "subscribe harkos", "", 10);
        assert_eq!(sub.len(), 1);
        assert_eq!(sub[0].name, "Subscribe to HarkOS");

        // Role alias (`edit` -> `input`) + value query match.
        let inp = native::filter_snapshot_nodes(nodes.clone(), "youtube", "edit", 10);
        assert_eq!(inp.len(), 1);
        assert_eq!(inp[0].role, "input");

        // Role alias (`hyperlink` -> `link`) + limit cap.
        let lnk = native::filter_snapshot_nodes(nodes, "rust", "hyperlink", 1);
        assert_eq!(lnk.len(), 1);
        assert_eq!(lnk[0].name, "Rust 2026 Deep Dive");
    }

    #[test]
    fn format_snapshot_lines_adds_spatial_hint_only_for_duplicate_labels() {
        let nodes = vec![
            crate::win_com::BrowserUiNode {
                role: "button".into(),
                name: "Action menu".into(),
                value: String::new(),
                rect: [1260, 220, 1300, 260],
            },
            crate::win_com::BrowserUiNode {
                role: "button".into(),
                name: "Subscribe".into(),
                value: String::new(),
                rect: [800, 400, 920, 440],
            },
            crate::win_com::BrowserUiNode {
                role: "button".into(),
                name: "Action menu".into(),
                value: String::new(),
                rect: [1260, 540, 1300, 580],
            },
        ];
        let text = native::format_snapshot_lines(1, &nodes);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "s00000001:1 button \"Action menu\" @(1280,240)");
        assert_eq!(lines[1], "s00000001:2 button \"Subscribe\"");
        assert_eq!(lines[2], "s00000001:3 button \"Action menu\" @(1280,560)");
    }

    #[test]
    fn diff_revealed_lines_returns_only_newly_appeared_controls() {
        let before = vec![crate::win_com::BrowserUiNode {
            role: "button".into(),
            name: "Settings".into(),
            value: String::new(),
            rect: [1100, 700, 1140, 740],
        }];
        let after = vec![
            before[0].clone(),
            crate::win_com::BrowserUiNode {
                role: "menuitem".into(),
                name: "Quality".into(),
                value: "1080p".into(),
                rect: [1020, 620, 1140, 650],
            },
            crate::win_com::BrowserUiNode {
                role: "menuitem".into(),
                name: "Playback speed".into(),
                value: "Normal".into(),
                rect: [1020, 580, 1140, 610],
            },
        ];
        let rev = native::diff_revealed_lines(&before, &after, 2, 10);
        assert_eq!(rev.len(), 2);
        assert_eq!(rev[0], "s00000002:2 menuitem \"Quality\" val=\"1080p\"");
        assert_eq!(rev[1], "s00000002:3 menuitem \"Playback speed\" val=\"Normal\"");
    }
}
