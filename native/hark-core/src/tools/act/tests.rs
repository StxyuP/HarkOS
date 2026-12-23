use super::*;

fn scratch_dir(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("tmp")
        .join(format!("act-tests-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

#[test]
fn validate_derives_action_from_op_and_aliases() {
    let tool = Act;
    // missing action and op -> the long "requires an action" message
    let missing = tool.call(&json!({})).expect("invalid returns a value");
    assert_eq!(missing["code"], "invalid_arg");
    assert_eq!(missing["tool"], "act");
    assert!(missing["error"].as_str().unwrap().starts_with("act requires an action"));

    let bad_op = tool.call(&json!({"op": "bogus"})).expect("invalid op");
    assert_eq!(
        bad_op["error"],
        "Unknown act op 'bogus'. Accepted actions: click, close, center, focus, map, maximize, minimize, open, snap_left, snap_right, tab, visual_click. To maximize a window use {'action': 'window', 'op': 'max', 'target': ...} or {'op': 'map', 'target': ...}."
    );

    // op-as-verb -> window with op kept
    let map = normalize_act_args(&json!({"op": "map", "target": "Brave"})).expect("map");
    assert_eq!(map["action"], "window");
    assert_eq!(map["op"], "map");

    // aliases
    assert_eq!(normalize_act_args(&json!({"action": "launch", "target": "x"})).unwrap()["action"], "open");
    assert_eq!(normalize_act_args(&json!({"action": "start"})).unwrap()["action"], "open");
    assert_eq!(normalize_act_args(&json!({"action": "snap", "op": "left"})).unwrap()["action"], "window");
    assert_eq!(normalize_act_args(&json!({"action": "point", "target": "x"})).unwrap()["action"], "visual_point");
    assert_eq!(normalize_act_args(&json!({"action": "visualclick"})).unwrap()["action"], "visual_click");

    // volume / brightness fold into system with the op preserved
    let vol = normalize_act_args(&json!({"action": "volume", "value": "40"})).unwrap();
    assert_eq!(vol["action"], "system");
    assert_eq!(vol["op"], "volume");
    let bright = normalize_act_args(&json!({"action": "brightness", "value": 70})).unwrap();
    assert_eq!(bright["action"], "system");
    assert_eq!(bright["op"], "brightness");

    // unknown action lists the sorted valid set
    let bogus = tool.call(&json!({"action": "bogus"})).expect("invalid action");
    assert_eq!(
        bogus["error"],
        format!("Unknown act action 'bogus'. Valid actions: {VALID_ACTIONS_SORTED}.")
    );
}

#[test]
fn validate_click_hotkey_type_and_drag_shapes() {
    let tool = Act;
    let no_label = tool.call(&json!({"action": "click"})).expect("invalid");
    assert_eq!(
        no_label["error"],
        "Give the control's visible name or id, or x and y to click a point."
    );
    let bad_point = tool
        .call(&json!({"action": "click", "x": "left", "y": 10}))
        .expect("invalid");
    assert_eq!(
        bad_point["error"],
        "x and y must be numbers to click a point; or give the control's visible name or id."
    );
    let bool_point = tool
        .call(&json!({"action": "double_click", "x": true, "y": 10}))
        .expect("invalid");
    assert_eq!(bool_point["code"], "invalid_arg");
    // label or numeric point passes validation
    assert!(normalize_act_args(&json!({"action": "click", "x": 1, "y": 2})).is_ok());
    assert!(normalize_act_args(&json!({"action": "right_click", "name": "Save"})).is_ok());
    assert!(normalize_act_args(&json!({"action": "click", "target": "Save"})).is_ok());

    let empty_hotkey = tool.call(&json!({"action": "hotkey"})).expect("invalid");
    assert_eq!(empty_hotkey["error"], "Hotkey string is empty.");
    let empty_hotkey2 = tool.call(&json!({"action": "hotkey", "keys": "  "})).expect("invalid");
    assert_eq!(empty_hotkey2["error"], "Hotkey string is empty.");

    let empty_type = tool.call(&json!({"action": "type"})).expect("invalid");
    assert_eq!(empty_type["error"], "Text is required.");
    let empty_type2 = tool.call(&json!({"action": "type", "text": ""})).expect("invalid");
    assert_eq!(empty_type2["error"], "Text is required.");

    let drag_missing = tool.call(&json!({"action": "drag", "x1": 1, "y1": 2})).expect("invalid");
    assert_eq!(drag_missing["error"], "drag requires x1, y1, x2, y2 numbers.");
    let drag_same = tool
        .call(&json!({"action": "drag", "x1": 5, "y1": 5, "x2": 5, "y2": 5}))
        .expect("invalid");
    assert_eq!(drag_same["error"], "drag start and end point are the same.");
    assert!(normalize_act_args(&json!({"action": "drag", "x1": "1", "y1": 2, "x2": 3, "y2": 4})).is_ok());

    // Empty click must still return the validation prompt; `target` is accepted by unified click.
    let missing = click_action("click", &json!({"action": "click"}));
    assert_eq!(
        missing["error"],
        "Give the control's visible name or id, or x and y to click a point."
    );
    let with_target = click_action(
        "click",
        &json!({"action": "click", "target": "Save", "no_vision": true}),
    );
    assert_ne!(
        with_target["error"],
        "Give the control's visible name or id, or x and y to click a point."
    );
}

#[test]
fn parse_hotkey_maps_names_and_rejects_unknown() {
    assert_eq!(parse_hotkey("ctrl+shift+esc").unwrap(), vec![0x11, 0x10, 0x1B]);
    assert_eq!(parse_hotkey(" CTRL + v ").unwrap(), vec![0x11, 0x56]);
    assert_eq!(parse_hotkey("win+ctrl+left").unwrap(), vec![0x5B, 0x11, 0x25]);
    assert_eq!(parse_hotkey("alt+f4").unwrap(), vec![0x12, 0x73]);
    assert_eq!(parse_hotkey("ctrl+alt+delete").unwrap(), vec![0x11, 0x12, 0x2E]);
    assert_eq!(parse_hotkey("ctrl+7").unwrap(), vec![0x11, 0x37]);
    assert_eq!(parse_hotkey("ctrl+pgdn").unwrap(), vec![0x11, 0x22]);
    assert_eq!(parse_hotkey("ctrl+meta+space").unwrap(), vec![0x11, 0x5B, 0x20]);
    assert_eq!(parse_hotkey("").unwrap_err(), "Hotkey string is empty.");
    assert_eq!(parse_hotkey("+++").unwrap_err(), "Hotkey string is empty.");
    assert_eq!(parse_hotkey("ctrl+bogus").unwrap_err(), "Unknown key name: 'bogus'");
    assert_eq!(parse_hotkey("ctrl+ab").unwrap_err(), "Unknown key name: 'ab'");
    // the hotkey action reports parse errors as a dict, never sends keys
    let out = hotkey_action(&json!({"action": "hotkey", "keys": "ctrl+nope"}));
    assert_eq!(out["error"], "Unknown key name: 'nope'");
}

#[test]
fn compute_window_rect_matches_python_layout() {
    let work = [0, 0, 1920, 1040];
    assert_eq!(compute_window_rect("snap_left", work), Some([0, 0, 960, 1040]));
    assert_eq!(compute_window_rect("snap_right", work), Some([960, 0, 960, 1040]));
    assert_eq!(compute_window_rect("snap_top", work), Some([0, 0, 1920, 520]));
    assert_eq!(compute_window_rect("snap_bottom", work), Some([0, 520, 1920, 520]));
    // center: cw = round(1920*0.75) = 1440, ch = round(1040*0.80) = 832
    assert_eq!(compute_window_rect("center", work), Some([240, 104, 1440, 832]));
    assert_eq!(compute_window_rect("bogus", work), None);
    // odd width keeps the right half one pixel wider, like Python's w - half
    assert_eq!(compute_window_rect("snap_right", [0, 0, 101, 100]), Some([50, 0, 51, 100]));
    // small work area floors at 200x150 and the offset floors toward -inf
    assert_eq!(compute_window_rect("center", [0, 0, 100, 100]), Some([-50, -25, 200, 150]));
    // secondary monitor with a negative origin
    assert_eq!(compute_window_rect("snap_left", [-1920, 0, 0, 1080]), Some([-1920, 0, 960, 1080]));
}

#[test]
fn monitor_sorting_and_current_index_match_python() {
    let raw = json!([
        {"primary": false, "bounds": [1920, 0, 3840, 1080], "work": [1920, 0, 3840, 1040]},
        {"primary": true, "bounds": [0, 0, 1920, 1080], "work": [0, 0, 1920, 1040]}
    ]);
    let monitors = normalize_monitors(Some(&raw));
    assert_eq!(monitors.len(), 2);
    assert!(monitors[0].primary);
    assert_eq!(monitors[0].index, 1);
    assert_eq!(monitors[0].work, [0, 0, 1920, 1040]);
    assert_eq!(monitors[1].index, 2);
    assert_eq!(monitors[1].bounds, [1920, 0, 3840, 1080]);

    // center point inside monitor 2
    assert_eq!(current_monitor_index(Some([2000, 100, 3000, 800]), &monitors), 2);
    // center point inside monitor 1
    assert_eq!(current_monitor_index(Some([0, 0, 1000, 800]), &monitors), 1);
    // outside every monitor -> nearest by center distance
    assert_eq!(current_monitor_index(Some([5000, 0, 5200, 200]), &monitors), 2);
    // missing rect -> first monitor
    assert_eq!(current_monitor_index(None, &monitors), 1);
    assert_eq!(current_monitor_index(None, &[]), 1);

    // PS-shaped single object also normalizes
    let one = normalize_monitors(Some(&json!({"primary": true, "bounds": [0,0,1280,720], "work": [0,0,1280,680]})));
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].index, 1);
    assert!(normalize_monitors(Some(&Value::Null)).is_empty());
}

#[test]
fn window_title_and_target_matching_follow_python_order() {
    let wins = vec![
        json!({"hwnd": 1, "title": "Profiles - Brave", "process": "brave.exe", "pid": 10, "rect": [0,0,10,10]}),
        json!({"hwnd": 2, "title": "File Explorer", "process": "explorer.exe", "pid": 11, "rect": [0,0,10,10]}),
        json!({"hwnd": 3, "title": "main.rs - Visual Studio Code", "process": "Code.exe", "pid": 12, "rect": [0,0,10,10]}),
    ];
    // exact title wins over a prefix match even when listed later
    let hit = find_window_by_title(&wins, "file explorer").expect("exact");
    assert_eq!(hit["hwnd"], 2);
    // prefix
    let hit = find_window_by_title(&wins, "main.rs").expect("prefix");
    assert_eq!(hit["hwnd"], 3);
    // substring
    let hit = find_window_by_title(&wins, "visual studio").expect("substring");
    assert_eq!(hit["hwnd"], 3);
    assert!(find_window_by_title(&wins, "notepad").is_none());
    assert!(find_window_by_title(&wins, "   ").is_none());

    // process stem matching + .exe-insensitive compare
    let hit = match_window_target("brave", &wins).expect("process");
    assert_eq!(hit["hwnd"], 1);
    let hit = match_window_target("Code.exe", &wins).expect("process with exe");
    assert_eq!(hit["hwnd"], 3);
    // Thai alias -> notepad family is not open, so no match
    assert!(match_window_target("โครม", &wins).is_none());
    let with_chrome = vec![json!({"hwnd": 9, "title": "New Tab", "process": "chrome.exe", "pid": 1, "rect": [0,0,1,1]})];
    assert_eq!(match_window_target("โครม", &with_chrome).unwrap()["hwnd"], 9);
    assert_eq!(match_window_target("chrome", &with_chrome).unwrap()["hwnd"], 9);
    assert_eq!(match_window_target("new tab", &with_chrome).unwrap()["hwnd"], 9);
    assert!(match_window_target("", &wins).is_none());
    assert_eq!(
        available_titles(&wins, 30),
        vec!["Profiles - Brave", "File Explorer", "main.rs - Visual Studio Code"]
    );
}

#[test]
fn app_scan_skips_blocked_and_noise_shortcuts_and_searches() {
    let root = scratch_dir("apps");
    let sub = root.join("Vendor");
    std::fs::create_dir_all(&sub).expect("subdir");
    for name in [
        "Google Chrome.lnk",
        "Notepad.lnk",
        "Uninstall Helper.lnk",
        "PowerShell 7.lnk",
        "Update Manager.lnk",
        "Release Notes.lnk",
        "readme.lnk",
    ] {
        std::fs::write(root.join(name), b"stub").expect("write lnk");
    }
    std::fs::write(sub.join("Obsidian.lnk"), b"stub").expect("write nested lnk");
    std::fs::write(root.join("notes.txt"), b"ignored").expect("write txt");

    let entries = scan_start_menu(&[root.clone()]);
    let mut names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    names.sort();
    assert_eq!(names, vec!["Google Chrome", "Notepad", "Obsidian"]);
    let chrome = entries.iter().find(|e| e.name == "Google Chrome").unwrap();
    assert_eq!(chrome.id, "google_chrome");
    assert_eq!(chrome.source, "start_menu");
    assert_eq!(chrome.launch_kind, "lnk");
    assert!(chrome.aliases.contains(&"google chrome".to_string()));
    assert!(chrome.aliases.contains(&"chrome".to_string()));
    assert!(chrome.aliases.contains(&"googlechrome".to_string()));

    // search by substring and by alias, limit applied, shaped like the Python rows
    let rows = search_apps(&entries, "chrome", 40);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0], json!({"id": "google_chrome", "name": "Google Chrome", "source": "start_menu"}));
    assert_eq!(search_apps(&entries, "obsid", 40).len(), 1);
    assert_eq!(search_apps(&entries, "zzz-nothing", 40).len(), 0);
    assert_eq!(search_apps(&entries, "", 2).len(), 2);
    assert_eq!(search_apps(&entries, "", 500).len(), 3);
    assert_eq!(search_apps(&entries, "", 0).len(), 3);

    // blocked-app guard
    assert!(is_blocked_app("PowerShell"));
    assert!(is_blocked_app("cmd"));
    assert!(is_blocked_app("C:\\Windows\\System32\\powershell.exe"));
    assert!(is_blocked_app("run taskkill now"));
    assert!(!is_blocked_app("Google Chrome"));
    assert!(!is_blocked_app("Notepad"));
    assert!(!is_blocked_app("Visual Studio Code"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn kill_and_reveal_refuse_without_touching_processes() {
    let tool = Act;
    // protected names and invalid names are rejected before any taskkill spawn
    let prot = tool
        .call(&json!({"action": "system", "op": "kill", "target": "explorer"}))
        .expect("kill result");
    assert_eq!(prot["error"], "Refused: 'explorer' is a protected system or host process.");
    let prot2 = tool
        .call(&json!({"action": "system", "op": "kill", "target": "SVCHOST.EXE"}))
        .expect("kill result");
    assert_eq!(prot2["error"], "Refused: 'SVCHOST.EXE' is a protected system or host process.");
    let bad = tool
        .call(&json!({"action": "system", "op": "kill", "target": "bad;name"}))
        .expect("kill result");
    assert_eq!(bad["error"], "Invalid process name or PID.");
    let empty = tool
        .call(&json!({"action": "system", "op": "kill"}))
        .expect("kill result");
    assert_eq!(empty["error"], "kill requires target process name or PID.");

    // reveal: missing path and empty args return dict errors (no explorer spawn)
    let no_path = tool
        .call(&json!({"action": "system", "op": "reveal", "target": "C:\\definitely\\not\\here_12345"}))
        .expect("reveal result");
    assert_eq!(no_path["error"], "Path not found: C:\\definitely\\not\\here_12345");
    let none = tool.call(&json!({"action": "system", "op": "reveal"})).expect("reveal result");
    assert_eq!(none["error"], "reveal requires a file or folder path in target or value.");
}

#[test]
fn system_ops_validate_and_report_unknown_and_unported() {
    let tool = Act;
    let unknown = tool
        .call(&json!({"action": "system", "op": "warp_drive"}))
        .expect("unknown op returns a value");
    assert_eq!(
        unknown["error"],
        format!("Unknown system op 'warp_drive'. Use {}.", SYSTEM_OPS_SORTED)
    );
    // aliases fold into canonical ops
    assert_eq!(system_op_alias("vol"), Some("volume"));
    assert_eq!(system_op_alias("dark"), Some("dark_mode"));
    assert_eq!(system_op_alias("open_folder"), Some("reveal"));
    assert_eq!(system_op_alias("loopback"), Some("listen_audio"));
    assert_eq!(system_op_alias("nope"), None);

    assert_eq!(listen_and_summarize_core(
        &json!(5),
        "",
        |_| json!({"status": "ok", "path": "x.wav", "seconds": 5.0, "backend": "ffmpeg:test"}),
        |path, prompt| {
            assert_eq!(path, "x.wav");
            assert_eq!(prompt, "");
            json!({"status": "ok", "model": "fake-model", "summary": "spoken words"})
        }
    )["summary"], "spoken words");
    // capture runs fully local; test the injectable helper instead of user storage
    let dir = scratch_dir("capture");
    let path = dir.join("captures.md");
    let saved = quick_capture_at("  remember   the milk ", &path, ("Code.exe", " main script "), "2026-12-18 09:30");
    assert_eq!(saved["status"], "ok");
    assert_eq!(saved["saved"], "remember the milk");
    assert_eq!(saved["context"], "Code: main script");
    let listed = quick_capture_at("list", &path, ("", ""), "");
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["items"][0], "- **2026-12-18 09:30** [Code: main script] remember the milk");
    let _ = std::fs::remove_dir_all(&dir);
    let brief = tool
        .call(&json!({"action": "system", "op": "brief"}))
        .expect("brief result");
    assert_eq!(brief["status"], "ok");
    assert_eq!(brief["op"], "brief");
    assert!(brief["network"]["status"] == "ok" || brief["network"].get("error").is_some());
    assert_eq!(screenshot_mode("WINDOW"), "window");
    assert_eq!(screenshot_mode(" cursor "), "cursor");
    assert_eq!(screenshot_mode("desktop"), "desktop");
    assert_eq!(screenshot_mode("bogus"), "desktop");
    let bad_shot_rect = tool
        .call(&json!({"action": "system", "op": "screenshot_save", "rect": [10, 10, 20, 100]}))
        .expect("screenshot_save invalid rect");
    assert_eq!(bad_shot_rect["code"], "invalid_arg");
    let bad_handoff = tool
        .call(&json!({"action": "system", "op": "handoff_pause"}))
        .expect("handoff_pause missing goal");
    assert_eq!(bad_handoff["code"], "invalid_arg");
    let hs = tool
        .call(&json!({"action": "system", "op": "handoff_status"}))
        .expect("handoff_status");
    assert_eq!(hs["status"], "ok");

    // clip_history lives in `screen`; `network` is local inside `act(system)`.
    let clip = super::screen::Screen
        .call(&json!({"action": "clip_history", "limit": 3}))
        .expect("clip_history result");
    assert_eq!(clip["status"], "ok");
    assert!(clip["items"].is_array());
    let dup_clip = tool
        .call(&json!({"action": "system", "op": "clip_history", "value": 3}))
        .expect("removed duplicate op");
    assert!(dup_clip.get("error").is_some(), "clip_history should live only in screen: {dup_clip}");
    let net = tool
        .call(&json!({"action": "system", "op": "network"}))
        .expect("network result");
    assert_eq!(net["status"], "ok");
    assert_eq!(net["op"], "network");
    assert!(net["online"].is_boolean());
    assert!(net["local_ip"].is_string());
    assert!(net["ssid"].is_string());
    assert!(net["signal"].is_string());
    let sample = "    Name                   : Wi-Fi\r\n    SSID                   : HomeNet\r\n    BSSID                  : aa:bb\r\n    Signal                 : 87% \r\n";
    let (ssid, signal) = parse_netsh_wlan(sample);
    assert_eq!(ssid, "HomeNet");
    assert_eq!(signal, "87%");
    assert_eq!(parse_netsh_wlan("    BSSID : aa\r\n    SSID : \r\n"), (String::new(), String::new()));
    // bad audio value and bad app name fail before any PowerShell call
    let bad_vol = tool
        .call(&json!({"action": "system", "op": "volume", "value": "loud"}))
        .expect("volume result");
    assert_eq!(bad_vol["error"], "volume requires a percentage 0-100.");
    let bad_app = tool
        .call(&json!({"action": "system", "op": "mute", "target": "bad;app"}))
        .expect("mute result");
    assert_eq!(bad_app["error"], "Invalid app name for audio control.");
    let bad_bright = tool
        .call(&json!({"action": "brightness", "value": "dim"}))
        .expect("brightness result");
    assert_eq!(bad_bright["error"], "brightness requires a percentage 0-100.");
    let bad_notify = tool
        .call(&json!({"action": "system", "op": "notify", "value": "   "}))
        .expect("notify result");
    assert_eq!(bad_notify["error"], "notify requires message text in value.");
    let bad_opacity = window_action(&json!({"action": "window", "op": "opacity", "target": "no-such-window-xyz"})).unwrap();
    // target resolution fails first; opacity validation is covered below via helper
    assert!(bad_opacity.get("error").is_some());
}

#[test]
fn paste_refuses_secret_text_and_copy_requires_payload() {
    let tool = Act;
    let secret = tool
        .call(&json!({"action": "system", "op": "paste", "value": "api_key = abc123"}))
        .expect("paste result");
    assert_eq!(secret["error"], "Refused: paste text matched secret pattern.");
    let empty_paste = tool
        .call(&json!({"action": "system", "op": "paste"}))
        .expect("paste result");
    assert_eq!(empty_paste["error"], "paste needs text in value or target.");
    let empty_copy = tool
        .call(&json!({"action": "system", "op": "copy"}))
        .expect("copy result");
    assert_eq!(empty_copy["error"], "copy needs text in value or target.");
}

#[test]
fn file_url_to_local_path_allows_safe_local_files_and_blocks_executables_and_unc() {
    let ok = file_url_to_local_path("file:///C:/Users/test/my%20doc.pdf").expect("safe local pdf");
    assert_eq!(ok.to_string_lossy(), "C:\\Users\\test\\my doc.pdf");
    let localhost = file_url_to_local_path("file://localhost/C:/notes.txt").expect("localhost txt");
    assert_eq!(localhost.to_string_lossy(), "C:\\notes.txt");
    assert!(file_url_to_local_path("file://server/share/doc.txt").is_err(), "UNC must be rejected");
    assert!(file_url_to_local_path("file:///C:/evil.exe").is_err(), "exe must be blocked");
    assert!(file_url_to_local_path("file:///C:/script.ps1").is_err(), "ps1 must be blocked");
}

#[test]
fn parse_bool_arg_and_media_helpers_match_python() {
    assert_eq!(parse_bool_arg(""), "toggle");
    assert_eq!(parse_bool_arg("  "), "toggle");
    assert_eq!(parse_bool_arg("on"), "on");
    assert_eq!(parse_bool_arg("DARK"), "on");
    assert_eq!(parse_bool_arg("enabled"), "on");
    assert_eq!(parse_bool_arg("off"), "off");
    assert_eq!(parse_bool_arg("light"), "off");
    assert_eq!(parse_bool_arg("disabled"), "off");
    assert_eq!(parse_bool_arg("toggle"), "toggle");
    assert_eq!(parse_bool_arg("maybe"), "invalid");

    // `str(value or target or "toggle")` then parse
    assert_eq!(desired_bool_arg(&Value::Null, ""), "toggle");
    assert_eq!(desired_bool_arg(&Value::Null, "off"), "off");
    assert_eq!(desired_bool_arg(&json!("on"), "off"), "on");
    assert_eq!(desired_bool_arg(&json!(0), "dark"), "on");
    assert_eq!(desired_bool_arg(&json!("maybe"), ""), "invalid");

    assert_eq!(media_alias("play"), Some("play_pause"));
    assert_eq!(media_alias("prev"), Some("previous"));
    assert_eq!(media_alias("vol_up"), Some("volume_up"));
    assert_eq!(media_alias("mute"), None);
    let unknown = media_action(&json!({"action": "media", "media_action": "rewind"}));
    assert_eq!(
        unknown["error"],
        "Unknown action. Choose one of: mute, next, play_pause, previous, stop, volume_down, volume_up."
    );
    assert_eq!(unknown["code"], "invalid_arg");
    let bad_steps = media_action(&json!({"action": "media", "media_action": "volume_up", "steps": "two"}));
    assert_eq!(bad_steps["error"], "steps must be a whole number of key presses, for example 3.");
    let bad_steps2 = media_action(&json!({"action": "media", "media_action": "volume_up", "steps": "2.5"}));
    assert_eq!(bad_steps2["error"], "steps must be a whole number of key presses, for example 3.");
}

#[test]
fn scroll_and_scroll_amount_validation_happen_before_any_input() {
    let tool = Act;
    let bad_amount = tool
        .call(&json!({"action": "scroll", "amount": "lots"}))
        .expect("scroll result");
    assert_eq!(
        bad_amount["error"],
        "scroll amount must be a number of wheel steps, for example 3."
    );
    let bad_dir = tool
        .call(&json!({"action": "scroll", "direction": "sideways"}))
        .expect("scroll result");
    assert_eq!(bad_dir["error"], "Invalid direction 'sideways'.");
    // amount parsing precedes direction checking, like v3_act
    let both = tool
        .call(&json!({"action": "scroll", "direction": "sideways", "amount": "lots"}))
        .expect("scroll result");
    assert_eq!(
        both["error"],
        "scroll amount must be a number of wheel steps, for example 3."
    );
    // `steps` is accepted as an alias when `amount` is omitted.
    let bad_steps = tool
        .call(&json!({"action": "scroll", "steps": "lots"}))
        .expect("scroll steps result");
    assert_eq!(
        bad_steps["error"],
        "scroll amount must be a number of wheel steps, for example 3."
    );
}

#[test]
fn visual_actions_validate_target_and_workspaces_are_ported() {
    let tool = Act;
    let no_click = tool
        .call(&json!({"action": "visual_click"}))
        .expect("visual_click error value");
    assert_eq!(
        no_click["error"],
        "visual_click requires target (description of what to click on screen)."
    );
    let no_point = tool
        .call(&json!({"action": "visual_point"}))
        .expect("visual_point error value");
    assert_eq!(
        no_point["error"],
        "visual_point requires target (description of what to highlight on screen)."
    );
    let listed = tool
        .call(&json!({"action": "window", "op": "workspaces"}))
        .expect("list_workspaces returns a value");
    assert_eq!(listed["status"], "ok");
    assert_eq!(listed["op"], "list_workspaces");
    // unknown window op is an invalid_arg value listing the sorted valid ops
    let bad = tool
        .call(&json!({"action": "window", "op": "explode"}))
        .expect("invalid window op");
    assert_eq!(bad["code"], "invalid_arg");
    let msg = bad["error"].as_str().unwrap();
    assert!(msg.starts_with("Unknown window op 'explode'. Valid ops: "), "{msg}");
    assert!(msg.ends_with("To maximize a window use op='max' (or 'map')."), "{msg}");
    let ops: Vec<&str> = bad["valid_ops"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(ops.contains(&"snap_left"));
    assert!(ops.contains(&"tile_pair"));
    assert!(ops.len() <= 40);
}

#[test]
fn workspace_store_saves_lists_and_restores_without_live_desktop() {
    let dir = scratch_dir("workspaces");
    let path = dir.join("workspaces.json");
    let wins = vec![
        json!({"hwnd": 11, "title": "Code - main", "process": "Code.exe", "rect": [10, 20, 810, 620]}),
        json!({"hwnd": 22, "title": "Tiny", "process": "x.exe", "rect": [0, 0, 10, 10]}),
    ];
    let saved = save_workspace_at(&path, "  coding   mode ", &wins);
    assert_eq!(saved["status"], "ok");
    assert_eq!(saved["op"], "save_workspace");
    assert_eq!(saved["name"], "coding mode");
    assert_eq!(saved["count"], 1, "tiny windows are filtered out");
    assert!(path.is_file());

    let listed = list_workspaces_at(&path);
    assert_eq!(listed["status"], "ok");
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["workspaces"]["coding mode"], 1);

    let mut moved: Vec<(i64, i64, i64, i64, i64)> = Vec::new();
    let current = vec![json!({"hwnd": 77, "title": "Code - main", "process": "code.exe", "rect": [0, 0, 100, 100]})];
    let loaded = load_workspace_at(&path, "CODING MODE", &current, |hwnd, x, y, w, h| {
        moved.push((hwnd, x, y, w, h));
        Ok(())
    });
    assert_eq!(loaded["status"], "ok");
    assert_eq!(loaded["op"], "load_workspace");
    assert_eq!(loaded["name"], "coding mode");
    assert_eq!(loaded["restored"], 1);
    assert_eq!(moved, vec![(77, 10, 20, 800, 600)]);

    let missing = load_workspace_at(&path, "gaming", &current, |_, _, _, _, _| Ok(()));
    assert_eq!(missing["error"], "Workspace 'gaming' not found.");
    assert_eq!(missing["available"], json!(["coding mode"]));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn workspace_store_tolerates_corrupt_json_and_rejects_empty_names() {
    let dir = scratch_dir("workspaces-corrupt");
    let path = dir.join("workspaces.json");
    std::fs::write(&path, "{not json").unwrap();
    let listed = list_workspaces_at(&path);
    assert_eq!(listed["count"], 0);
    assert_eq!(listed["workspaces"], json!({}));

    let empty_save = save_workspace_at(&path, "   ", &[]);
    assert_eq!(empty_save["error"], "save_workspace requires a profile name, e.g. 'coding'.");
    let empty_load = load_workspace_at(&path, "", &[], |_, _, _, _, _| Ok(()));
    assert_eq!(empty_load["error"], "load_workspace requires a profile name.");

    // a corrupt store is overwritten cleanly by the next save
    let saved = save_workspace_at(&path, "work", &[]);
    assert_eq!(saved["count"], 0);
    assert_eq!(list_workspaces_at(&path)["count"], 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn screenshot_save_live_writes_a_real_jpeg_to_a_scratch_dir() {
    let dir = scratch_dir("screenshot-live");
    let res = screenshot_save_result("desktop", &dir);
    assert_eq!(res["status"], "ok", "{res}");
    assert_eq!(res["op"], "screenshot_save");
    let path = PathBuf::from(res["path"].as_str().unwrap());
    let bytes = std::fs::read(&path).expect("jpeg written");
    assert!(bytes.len() > 1000, "{}", bytes.len());
    assert_eq!(&bytes[..2], &[0xFF, 0xD8], "JPEG magic");
    assert_eq!(bytes.len() as u64, res["bytes"].as_u64().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn region_capture_live_returns_jpeg_bytes() {
    let bytes = capture_region_jpeg(&[10, 10, 310, 210]).expect("region jpeg");
    assert!(bytes.len() > 1000, "{}", bytes.len());
    assert_eq!(&bytes[..2], &[0xFF, 0xD8], "JPEG magic");
}

#[test]
fn listen_audio_clamps_duration_and_reports_backend_errors() {
    assert_eq!(clamp_duration(&json!(0)), 1.0);
    assert_eq!(clamp_duration(&json!(-5)), 1.0);
    assert_eq!(clamp_duration(&json!(12.5)), 12.5);
    assert_eq!(clamp_duration(&json!("30")), 30.0);
    assert_eq!(clamp_duration(&json!("bad")), 8.0);
    assert_eq!(clamp_duration(&json!(null)), 8.0);
    assert_eq!(clamp_duration(&json!(100)), 60.0);

    let ok = listen_and_summarize_core(
        &json!(5),
        "translate to English",
        |_| json!({"status": "ok", "path": "clip.wav", "seconds": 5.0, "backend": "ffmpeg:Stereo Mix"}),
        |path, prompt| {
            assert_eq!(path, "clip.wav");
            assert_eq!(prompt, "translate to English");
            json!({"status": "ok", "model": "fake-model", "summary": "  hello  "})
        },
    );
    assert_eq!(ok["status"], "ok");
    assert_eq!(ok["op"], "listen_audio");
    assert_eq!(ok["seconds"], 5.0);
    assert_eq!(ok["backend"], "ffmpeg:Stereo Mix");
    assert_eq!(ok["model"], "fake-model");

    let capture_err = listen_and_summarize_core(
        &json!(5),
        "",
        |_| json!({"error": "No Windows WASAPI loopback backend available."}),
        |_, _| json!({"status": "ok", "summary": "never"}),
    );
    assert_eq!(capture_err["error"], "No Windows WASAPI loopback backend available.");

    let summary_err = listen_and_summarize_core(
        &json!(5),
        "",
        |_| json!({"status": "ok", "path": "clip.wav", "seconds": 5.0, "backend": "ffmpeg:x"}),
        |_, _| json!({"error": "Audio file not found: clip.wav"}),
    );
    assert_eq!(summary_err["error"], "Audio file not found: clip.wav");
}

#[test]
fn region_ocr_spec_rect_validation_and_core_flow() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let (rect, q) = parse_ocr_spec("10, 20, 300, 400|what does this say?").expect("spec");
    assert_eq!(rect, [10, 20, 300, 400]);
    assert_eq!(q, "what does this say?");
    let (rect2, q2) = parse_ocr_spec("-5,10,200,100").expect("no question");
    assert_eq!(rect2, [-5, 10, 200, 100]);
    assert_eq!(q2, "");
    assert_eq!(
        parse_ocr_spec("1,2,3").expect_err("too few")["error"],
        "region_ocr requires 'x1,y1,x2,y2' (optional '|question')."
    );
    assert_eq!(
        parse_ocr_spec("a,b,c,d").expect_err("garbage")["error"],
        "region_ocr requires 'x1,y1,x2,y2' (optional '|question')."
    );

    let tiny = region_ocr_core(
        [10, 10, 25, 200],
        "",
        |_| Ok(vec![]),
        |_, _| json!({"text": "unused"}),
    );
    assert_eq!(tiny["error"], "Selected region is too small (minimum 16x16 pixels).");

    let seen_rect = Rc::new(RefCell::new([0i64; 4]));
    let seen_q = Rc::new(RefCell::new(String::new()));
    let seen_rect_c = seen_rect.clone();
    let seen_q_c = seen_q.clone();
    let res = region_ocr_core(
        [300, 400, 100, 200],
        "extract text",
        move |r| {
            *seen_rect_c.borrow_mut() = r;
            Ok(vec![1u8, 2, 3, 4])
        },
        move |b64: &str, prompt: &str| {
            assert!(!b64.is_empty());
            *seen_q_c.borrow_mut() = prompt.to_string();
            json!({"text": " hello "})
        },
    );
    assert_eq!(res["status"], "ok");
    assert_eq!(res["op"], "region_ocr");
    assert_eq!(res["rect"], json!([100, 200, 300, 400]), "reversed coords normalize");
    assert_eq!(res["text"], "hello");
    assert_eq!(res["bytes"], 4);
    assert_eq!(*seen_rect.borrow(), [100, 200, 300, 400]);
    assert_eq!(seen_q.borrow().as_str(), "extract text");

    // negative top/left clamp to 0; default prompt and empty error fallback
    let seen_rect2 = Rc::new(RefCell::new([0i64; 4]));
    let seen_rect2_c = seen_rect2.clone();
    let q2 = Rc::new(RefCell::new(String::new()));
    let q2_c = q2.clone();
    let res2 = region_ocr_core(
        [-10, -20, 100, 100],
        "   ",
        move |r| {
            *seen_rect2_c.borrow_mut() = r;
            Ok(vec![0u8; 2])
        },
        move |_, prompt: &str| {
            *q2_c.borrow_mut() = prompt.to_string();
            json!({"text": ""})
        },
    );
    assert_eq!(res2["rect"], json!([0, 0, 100, 100]));
    assert!(q2.borrow().starts_with("Extract all visible text"));

    let fail = region_ocr_core(
        [0, 0, 100, 100],
        "",
        |_| Err("boom".to_string()),
        |_, _| json!({"text": "never"}),
    );
    assert_eq!(fail["error"], "Region capture failed: boom");
    let api_err = region_ocr_core(
        [0, 0, 100, 100],
        "",
        |_| Ok(vec![1]),
        |_, _| json!({"error": ""}),
    );
    assert_eq!(api_err["error"], "Region OCR failed.");
}

#[test]
fn transform_selection_helpers_mirror_presets_tones_and_core_flow() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    assert!(transform_prompt("FIX_GRAMMAR").starts_with("Fix grammar, spelling"));
    assert_eq!(
        transform_prompt("shorter"),
        "Make this shorter and punchier while preserving the core meaning and language. Return ONLY the rewritten text."
    );
    assert_eq!(
        transform_prompt("be polite"),
        "be polite. Return ONLY the transformed text."
    );
    assert_eq!(infer_app_tone(""), "");
    assert_eq!(infer_app_tone("LINE"), "casual, concise, natural chat tone");
    assert_eq!(infer_app_tone("Outlook mail"), "polite, clear, professional tone");
    assert!(infer_app_tone("Code.exe - main.rs").starts_with("technical precision"));
    assert_eq!(infer_app_tone("notepad"), "");

    let clip = Rc::new(RefCell::new("old clipboard".to_string()));
    let restored = Rc::new(RefCell::new(String::new()));
    let typed = Rc::new(RefCell::new(String::new()));
    let prompt_seen = Rc::new(RefCell::new(String::new()));
    let clip_r = clip.clone();
    let clip_h = clip.clone();
    let restored_w = restored.clone();
    let typed_c = typed.clone();
    let prompt_c = prompt_seen.clone();
    let res = transform_selection_core(
        "fix_grammar",
        Some("Code.exe - main.rs"),
        move || Ok(clip_r.borrow().clone()),
        move |text: &str| {
            *restored_w.borrow_mut() = text.to_string();
            Ok(())
        },
        move |keys: &str| {
            assert_eq!(keys, "ctrl+c");
            *clip_h.borrow_mut() = "Helo wrld ".to_string();
            json!({"status": "sent", "keys": keys})
        },
        move |text: &str| {
            *typed_c.borrow_mut() = text.to_string();
            json!({"status": "typed"})
        },
        move |prompt: &str| {
            *prompt_c.borrow_mut() = prompt.to_string();
            json!({"model": "fake", "text": "Hello world"})
        },
    );
    assert_eq!(res["status"], "ok", "{res}");
    assert_eq!(res["op"], "transform_selection");
    assert_eq!(res["instruction"], "fix_grammar");
    assert_eq!(res["input_chars"], 9);
    assert_eq!(res["output_chars"], 11);
    assert_eq!(res["preview"], "Hello world");
    assert!(res["tone"].as_str().unwrap().starts_with("technical precision"));
    assert_eq!(typed.borrow().as_str(), "Hello world");
    assert_eq!(restored.borrow().as_str(), "old clipboard");
    let prompt = prompt_seen.borrow().clone();
    assert!(prompt.contains("Context tone: technical precision"), "{prompt}");
    assert!(prompt.ends_with("---\nHelo wrld"), "{prompt}");

    // secret selection is refused before any LLM call, and the clipboard is restored
    let restored2 = Rc::new(RefCell::new(String::new()));
    let called = Rc::new(Cell::new(false));
    let reads = Rc::new(Cell::new(0));
    let reads_c = reads.clone();
    let restored_w2 = restored2.clone();
    let called_c = called.clone();
    let refused = transform_selection_core(
        "fix_grammar",
        Some("notepad"),
        move || {
            let n = reads_c.get();
            reads_c.set(n + 1);
            Ok(if n == 0 { "orig".to_string() } else { "api_key = abc123".to_string() })
        },
        move |text: &str| {
            *restored_w2.borrow_mut() = text.to_string();
            Ok(())
        },
        |_| json!({"status": "sent"}),
        |_| json!({"status": "typed"}),
        move |_| {
            called_c.set(true);
            json!({"text": "nope"})
        },
    );
    assert_eq!(refused["refused"], true);
    assert!(!called.get(), "secret text must never reach the LLM");
    assert_eq!(restored2.borrow().as_str(), "orig");

    // empty selection, LLM error and hotkey error paths
    let empty = transform_selection_core(
        "shorter",
        Some("notepad"),
        || Ok("   ".to_string()),
        |_| Ok(()),
        |_| json!({"status": "sent"}),
        |_| json!({"status": "typed"}),
        |_| json!({"text": "unused"}),
    );
    assert_eq!(empty["error"], "No text selected (clipboard unchanged). Highlight text first.");

    let reads = Rc::new(Cell::new(0));
    let reads_c = reads.clone();
    let llm_err = transform_selection_core(
        "shorter",
        Some("notepad"),
        move || {
            let n = reads_c.get();
            reads_c.set(n + 1);
            Ok(if n == 0 { "orig".to_string() } else { "some selection".to_string() })
        },
        |_| Ok(()),
        |_| json!({"status": "sent"}),
        |_| json!({"status": "typed"}),
        |_| json!({"error": "rate limited"}),
    );
    assert_eq!(llm_err["error"], "rate limited");

    let restored3 = Rc::new(RefCell::new(String::new()));
    let reads = Rc::new(Cell::new(0));
    let reads_c = reads.clone();
    let restored_w3 = restored3.clone();
    let hk_err = transform_selection_core(
        "shorter",
        Some("notepad"),
        move || {
            let n = reads_c.get();
            reads_c.set(n + 1);
            Ok(if n == 0 { "orig".to_string() } else { "sel".to_string() })
        },
        move |text: &str| {
            *restored_w3.borrow_mut() = text.to_string();
            Ok(())
        },
        |_| json!({"error": "hotkey blocked"}),
        |_| json!({"status": "typed"}),
        |_| json!({"text": "unused"}),
    );
    assert_eq!(hk_err["error"], "hotkey blocked");
    assert_eq!(restored3.borrow().as_str(), "orig");
}

#[test]
fn chain_validates_shape_and_reports_partial_without_side_effects() {
    let tool = Act;
    let empty = tool.call(&json!({"action": "chain"})).expect("chain result");
    assert_eq!(empty["error"], "chain requires a non-empty actions list of act step dicts.");
    let empty2 = tool.call(&json!({"action": "chain", "actions": []})).expect("chain result");
    assert_eq!(empty2["error"], "chain requires a non-empty actions list of act step dicts.");
    let steps: Vec<Value> = (0..11).map(|i| json!({"action": "scroll", "amount": i})).collect();
    let too_many = tool
        .call(&json!({"action": "chain", "actions": steps}))
        .expect("chain result");
    assert_eq!(too_many["error"], "chain supports at most 10 steps (got 11).");

    // non-dict step -> partial result, no dispatch
    let partial = tool
        .call(&json!({"action": "chain", "actions": ["nope"]}))
        .expect("chain result");
    assert_eq!(partial["status"], "partial");
    assert_eq!(partial["completed"], 0);
    assert_eq!(partial["total"], 1);
    assert_eq!(partial["results"][0], json!({"step": 0, "error": "each chain step must be a dict"}));

    // nested chain is refused inside a chain
    let nested = tool
        .call(&json!({"action": "chain", "actions": [{"action": "chain", "actions": []}], "continue_on_error": true}))
        .expect("chain result");
    assert_eq!(nested["status"], "partial");
    assert_eq!(nested["results"][0], json!({"step": 0, "error": "nested chain is not allowed"}));

    // a step that only fails validation is reported inside the chain, not as Err
    let step_err = tool
        .call(&json!({"action": "chain", "actions": [{"action": "hotkey"}]}))
        .expect("chain result");
    assert_eq!(step_err["status"], "partial");
    assert_eq!(step_err["results"][0]["action"], "hotkey");
    assert_eq!(step_err["results"][0]["result"]["error"], "Hotkey string is empty.");
}

#[test]
fn quotes_and_open_kind_helpers_match_python() {
    assert_eq!(quote_plus("hello world & more"), "hello+world+%26+more");
    assert_eq!(quote_plus("ทดสอบ"), "%E0%B8%97%E0%B8%94%E0%B8%AA%E0%B8%AD%E0%B8%9A");
    assert_eq!(quote_path("a b/c"), "a%20b/c");
    assert_eq!(quote_path("lofi hip hop"), "lofi%20hip%20hop");

    assert_eq!(validate_http_url("https://example.com/x").unwrap(), "https://example.com/x");
    assert!(validate_http_url("ftp://example.com").is_err());
    assert!(validate_http_url("https:///nohost").is_err());
    assert!(validate_http_url("http://exa mple.com").is_err());

    // Universal app matching resolves aliases, compact keys, AUMIDs, and blocks shells.
    let mock_apps = vec![
        AppEntry {
            id: "google_chrome".to_string(),
            name: "Google Chrome".to_string(),
            launch_kind: "aumid".to_string(),
            target: "shell:AppsFolder\\Chrome".to_string(),
            source: "apps_folder".to_string(),
            aliases: build_aliases("Google Chrome"),
        },
        AppEntry {
            id: "antigravity".to_string(),
            name: "Antigravity".to_string(),
            launch_kind: "aumid".to_string(),
            target: "shell:AppsFolder\\electron.app.Antigravity".to_string(),
            source: "apps_folder".to_string(),
            aliases: build_aliases("Antigravity"),
        },
        AppEntry {
            id: "notepads".to_string(),
            name: "Notepads".to_string(),
            launch_kind: "aumid".to_string(),
            target: "shell:AppsFolder\\19282JackieLiu.Notepads-Beta_echhpq9pdbte8!App".to_string(),
            source: "apps_folder".to_string(),
            aliases: build_aliases("Notepads"),
        },
    ];
    assert_eq!(
        match_app_in_entries("chrome", &mock_apps, None).map(|r| (r.id, r.via)),
        Some(("google_chrome".to_string(), "apps_folder".to_string()))
    );
    assert_eq!(
        match_app_in_entries("Google Chrome", &mock_apps, None).map(|r| r.target),
        Some("shell:AppsFolder\\Chrome".to_string())
    );
    assert_eq!(
        match_app_in_entries("โครม", &mock_apps, None).map(|r| r.id),
        Some("google_chrome".to_string())
    );
    assert_eq!(
        match_app_in_entries("AGY", &mock_apps, None).map(|r| r.id),
        Some("antigravity".to_string())
    );
    assert!(match_app_in_entries("powershell", &mock_apps, None).is_none());
    assert!(resolve_app_launch("powershell").is_none());

    // open: missing target and bad kind are dict errors, no launcher spawn
    let tool = Act;
    let missing = tool.call(&json!({"action": "open"})).expect("open result");
    assert_eq!(missing["error"], "target is required (app name, song, URL, or search query).");
    let bad_kind = tool
        .call(&json!({"action": "open", "kind": "teleport", "target": "x"}))
        .expect("open result");
    assert_eq!(bad_kind["error"], "kind must be auto, app, music, url, or search.");
    let blocked = tool
        .call(&json!({"action": "open", "kind": "app", "target": "powershell"}))
        .expect("open result");
    assert_eq!(blocked["blocked"], true);
    assert!(blocked["error"].as_str().unwrap().contains("blocked by HarkOS safety policy"));
}

#[test]
fn helper_coercions_mirror_python() {
    assert_eq!(py_int(&json!(5)), Some(5));
    assert_eq!(py_int(&json!(5.9)), Some(5));
    assert_eq!(py_int(&json!(-2.7)), Some(-2));
    assert_eq!(py_int(&json!(true)), Some(1));
    assert_eq!(py_int(&json!(" 7 ")), Some(7));
    assert_eq!(py_int(&json!("7.5")), None);
    assert_eq!(py_int(&json!(null)), None);
    assert_eq!(py_float(&json!("2.5")), Some(2.5));
    assert_eq!(py_float(&json!(true)), Some(1.0));
    assert_eq!(py_float(&json!("abc")), None);
    assert_eq!(py_round(7.5), 8);
    assert_eq!(py_round(4.5), 4); // ties to even
    assert_eq!(py_round(2.5), 2);
    assert_eq!(py_round(2.4), 2);
    assert_eq!(floor_div(-199, 2), -100);
    assert_eq!(clamp_pct(&json!(55)), Some(55));
    assert_eq!(clamp_pct(&json!("55.5")), Some(56));
    assert_eq!(clamp_pct(&json!(150)), Some(100));
    assert_eq!(clamp_pct(&json!(-3)), Some(0));
    assert_eq!(clamp_pct(&json!("")), None);
    assert_eq!(clamp_pct(&json!(null)), None);
    assert_eq!(clamp_pct(&json!("loud")), None);
    assert_eq!(first_truthy_str(&json!({"target": "", "name": "Save"}), &["target", "name"]), "Save");
    assert_eq!(first_truthy_str(&json!({"target": 0, "name": "Save"}), &["target", "name"]), "Save");
    assert_eq!(first_truthy_str(&json!({}), &["target", "name"]), "");
    assert_eq!(clean_ctrl("  a\r\n\tb  "), "a b");
    assert_eq!(py_str(&json!(null)), "None");
    assert_eq!(py_str(&json!(true)), "True");
    assert_eq!(py_str(&json!(12)), "12");
    assert_eq!(slug("Google Chrome!"), "google_chrome");
    assert_eq!(slug("???"), "app");
    assert_eq!(norm_text("  Foo   BAR "), "foo bar");
}

#[test]
fn window_op_focus_routes_instead_of_returning_unknown_op() {
    let res = window_action(&json!({"op": "focus", "target": ""})).unwrap();
    let err = res["error"].as_str().unwrap_or("");
    assert!(!err.contains("Unknown window op"), "unexpected error: {err}");
}

#[test]
fn open_action_accepts_name_alias_past_missing_target_check() {
    let res = open_action(&json!({"name": "file:///C:/nonexistent_hark_xyz.nope"}));
    let err = res["error"].as_str().unwrap_or("");
    assert!(!err.contains("target is required"), "unexpected error: {err}");
}

#[test]
fn press_action_aliases_to_hotkey_and_maps_key_to_keys() {
    let norm = normalize_act_args(&json!({"action": "press", "key": "Enter"})).expect("normalized");
    assert_eq!(norm["action"], "hotkey");
    assert_eq!(norm["keys"], "Enter");
}

#[test]
#[ignore = "needs a live desktop session"]
fn windows_live_lists_visible_windows_with_process() {
    let out = Act.call(&json!({"action": "windows"})).expect("windows");
    assert_eq!(out["status"], "ok");
    let wins = out["windows"].as_array().expect("windows");
    assert_eq!(out["count"].as_u64().unwrap() as usize, wins.len());
    for w in wins {
        assert!(w["hwnd"].is_i64(), "{w}");
        assert!(w["title"].is_string(), "{w}");
        assert!(w["process"].is_string(), "{w}");
        assert_eq!(w["rect"].as_array().expect("rect").len(), 4, "{w}");
    }
}

#[test]
#[ignore = "needs a live desktop session"]
fn window_list_live_returns_status_ok() {
    let out = Act
        .call(&json!({"action": "window", "op": "list"}))
        .expect("window list");
    assert_eq!(out["status"], "ok");
    assert!(out["windows"].is_array(), "{out}");
}

#[test]
#[ignore = "needs a live desktop session"]
fn monitors_battery_and_audio_read_live() {
    let monitors = list_monitors();
    assert!(!monitors.is_empty(), "no monitors reported");
    assert_eq!(monitors[0].index, 1);
    assert!(monitors[0].bounds[2] > monitors[0].bounds[0]);

    let battery = battery_result();
    assert_eq!(battery["status"], "ok", "{battery}");
    assert_eq!(battery["op"], "battery");

    let audio = audio_result("volume", &Value::Null, "");
    assert_eq!(audio["status"], "ok", "{audio}");
}

#[test]
fn post_verify_detects_focus_failure_and_tracks_window_transitions() {
    let before = WindowSnap { hwnd: 100, title: "VS Code - HarkOS".to_string(), pid: 10 };
    let same = before.clone();
    let switched = WindowSnap { hwnd: 200, title: "Untitled - Notepad".to_string(), pid: 20 };

    // Focus requested Notepad but foreground stayed on VS Code -> verified: false.
    let failed = evaluate_post_verify("focus", &json!({"target": "Notepad"}), Some(&before), Some(&same));
    assert_eq!(failed["verified"], false);
    assert_eq!(failed["window_changed"], false);
    assert!(failed.get("warning").is_some());

    // Focus switched to Notepad -> verified: true.
    let ok = evaluate_post_verify("focus", &json!({"target": "Notepad"}), Some(&before), Some(&switched));
    assert_eq!(ok["verified"], true);
    assert_eq!(ok["window_changed"], true);
    assert_eq!(ok["title_changed"], true);
    assert_eq!(ok["active_title"], "Untitled - Notepad");

    // In-app click doesn't change foreground window -> verified remains true with truthful telemetry.
    let click = evaluate_post_verify("click", &json!({"name": "Save"}), Some(&before), Some(&same));
    assert_eq!(click["verified"], true);
    assert_eq!(click["window_changed"], false);
    assert_eq!(click["observed"], true);
}

#[test]
fn launcher_compact_key_fuzzy_and_known_shell_targets() {
    assert_eq!(compact_key("Anti-Gravity"), compact_key("Antigravity"));
    assert_eq!(compact_key("VS Code"), "vscode");
    assert!(dice_similarity("Anti-Gravity", "Antigravity") > 0.99);
    assert!(dice_similarity("RLCraft Launcher", "ArtCraft Launcher") > 0.65);

    assert_eq!(
        resolve_known_shell_target("Recycle Bin").map(|(id, target)| (id, target)),
        Some(("recycle_bin".to_string(), "shell:RecycleBinFolder".to_string()))
    );
    assert_eq!(
        resolve_known_shell_target("ถังขยะ").map(|(id, _)| id),
        Some("recycle_bin".to_string())
    );
    assert_eq!(
        resolve_known_shell_target("downloads").map(|(id, _)| id),
        Some("downloads".to_string())
    );
    assert_eq!(
        resolve_known_shell_target("ตั้งค่า").map(|(id, target)| (id, target)),
        Some(("settings".to_string(), "ms-settings:".to_string()))
    );

    let root = std::env::temp_dir().join(format!("hark_desktop_shallow_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("nested")).unwrap();
    std::fs::write(root.join("Antigravity.lnk"), b"").unwrap();
    std::fs::write(root.join("Docs.url"), b"").unwrap();
    std::fs::write(root.join("nested").join("Hidden.lnk"), b"").unwrap();
    let found = scan_shortcut_dir_shallow(&[root.clone()], "desktop");
    let _ = std::fs::remove_dir_all(&root);
    let names: Vec<&str> = found.iter().map(|e| e.name.as_str()).collect();
    assert!(names.contains(&"Antigravity"), "got {names:?}");
    assert!(names.contains(&"Docs"), "got {names:?}");
    assert!(!names.contains(&"Hidden"), "must not recurse into desktop subdirs: {names:?}");
    assert!(found.iter().all(|e| e.source == "desktop"));
}

#[test]
fn native_snap_hotkey_maps_horizontal_snaps_only() {
    assert_eq!(native_snap_hotkey("snap_left"), Some("win+left"));
    assert_eq!(native_snap_hotkey("snap_right"), Some("win+right"));
    assert_eq!(native_snap_hotkey("SNAP_LEFT"), Some("win+left"));
    assert_eq!(native_snap_hotkey("snap_top"), None);
    assert_eq!(native_snap_hotkey("snap_bottom"), None);
    assert_eq!(native_snap_hotkey("center"), None);
}

#[test]
fn window_aliases_resolve_agy_and_env_overrides() {
    let wins = vec![
        json!({"hwnd": 99, "title": "Work - Antigravity", "process": "Antigravity.exe", "pid": 42, "rect": [0,0,10,10]}),
        json!({"hwnd": 100, "title": "Docs - Google Chrome", "process": "chrome.exe", "pid": 43, "rect": [0,0,10,10]}),
    ];
    let hit = match_window_target("AGY", &wins).expect("AGY matches Antigravity");
    assert_eq!(hit["hwnd"], 99);
    let gc = match_window_target("gc", &wins).expect("gc matches Chrome");
    assert_eq!(gc["hwnd"], 100);
    let expanded = expand_target_aliases("myide", Some("foo=bar, myide = Antigravity "));
    assert_eq!(expanded, vec!["myide", "antigravity"]);
}

#[test]
fn act_type_normalizes_value_content_query_and_message_aliases() {
    for key in ["value", "content", "query", "message"] {
        let mut raw = json!({"action": "type"});
        raw[key] = json!("hello world");
        let norm = normalize_act_args(&raw).expect("alias should validate");
        assert_eq!(norm["text"], "hello world", "key={key}");
    }
    assert!(normalize_act_args(&json!({"action": "type"})).is_err());
    assert!(normalize_act_args(&json!({"action": "type", "value": ""})).is_err());
}

#[test]
fn match_window_target_survives_truncated_titles_and_suffix_changes() {
    let wins = vec![
        json!({"hwnd": 11, "title": "Compare AI Models: Pricing, Context & Benchmarks | OpenRouter - Google Chrome", "process": "chrome.exe", "pid": 1, "rect": [0,0,10,10]}),
        json!({"hwnd": 22, "title": "Inbox - Outlook", "process": "olk.exe", "pid": 2, "rect": [0,0,10,10]}),
    ];
    let trunc = match_window_target("Compare AI Models: Pricing, Context & Benchmarks | Op", &wins)
        .expect("truncated title matches");
    assert_eq!(trunc["hwnd"], 11);

    let seg = match_window_target("Compare AI Models: Pricing, Context & Benchmarks | Brave", &wins)
        .expect("segment match ignores changed suffix");
    assert_eq!(seg["hwnd"], 11);

    let tok = match_window_target("Models Benchmarks OpenRouter", &wins)
        .expect("token overlap matches");
    assert_eq!(tok["hwnd"], 11);

    assert!(match_window_target("Totally Unrelated Window Title", &wins).is_none());
}
