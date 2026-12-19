use super::*;

#[cfg(windows)]
mod win32_input {
    use std::mem::size_of;
    use std::thread;
    use std::time::Duration;

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;
    const MOUSEEVENTF_HWHEEL: u32 = 0x01000;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_UNICODE: u32 = 0x0004;
    const VK_RETURN: u16 = 0x0D;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeybdInput {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct HardwareInput {
        u_msg: u32,
        w_param_l: u16,
        w_param_h: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputUnion {
        mi: MouseInput,
        ki: KeybdInput,
        hi: HardwareInput,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct Input {
        r#type: u32,
        u: InputUnion,
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn SendInput(c_inputs: u32, p_inputs: *const Input, cb_size: i32) -> u32;
    }

    fn ensure_dpi() {
        crate::win32_native::ensure_per_monitor_dpi();
    }

    fn mouse_ev(flags: u32, data: u32) -> Input {
        Input {
            r#type: INPUT_MOUSE,
            u: InputUnion {
                mi: MouseInput {
                    dx: 0,
                    dy: 0,
                    mouse_data: data,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    fn key_ev(vk: u16, scan: u16, flags: u32) -> Input {
        Input {
            r#type: INPUT_KEYBOARD,
            u: InputUnion {
                ki: KeybdInput {
                    w_vk: vk,
                    w_scan: scan,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    fn send_all(events: &[Input]) -> Result<(), String> {
        if events.is_empty() {
            return Ok(());
        }
        let sent = unsafe {
            SendInput(
                events.len() as u32,
                events.as_ptr(),
                size_of::<Input>() as i32,
            )
        };
        if sent == 0 {
            Err("Win32 SendInput failed (possibly blocked by UIPI)".to_string())
        } else {
            Ok(())
        }
    }

    pub(super) fn click_point(x: i32, y: i32, button: &str, clicks: i64) -> Result<(), String> {
        ensure_dpi();
        unsafe {
            let _ = SetCursorPos(x, y);
        }
        thread::sleep(Duration::from_millis(8));
        let (down, up) = if button == "right" {
            (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
        } else {
            (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
        };
        let n = clicks.clamp(1, 3);
        for i in 0..n {
            send_all(&[mouse_ev(down, 0), mouse_ev(up, 0)])?;
            if i + 1 < n {
                thread::sleep(Duration::from_millis(35));
            }
        }
        Ok(())
    }

    pub(super) fn drag(x1: i32, y1: i32, x2: i32, y2: i32) -> Result<(), String> {
        ensure_dpi();
        unsafe {
            let _ = SetCursorPos(x1, y1);
        }
        thread::sleep(Duration::from_millis(12));
        send_all(&[mouse_ev(MOUSEEVENTF_LEFTDOWN, 0)])?;
        let steps = 12i32;
        for i in 1..=steps {
            let nx = x1 + ((x2 - x1) * i) / steps;
            let ny = y1 + ((y2 - y1) * i) / steps;
            unsafe {
                let _ = SetCursorPos(nx, ny);
            }
            thread::sleep(Duration::from_millis(10));
        }
        send_all(&[mouse_ev(MOUSEEVENTF_LEFTUP, 0)])?;
        Ok(())
    }

    pub(super) fn scroll(direction: &str, clicks: i64, pos: Option<(i32, i32)>) -> Result<(), String> {
        ensure_dpi();
        if let Some((x, y)) = pos {
            unsafe {
                let _ = SetCursorPos(x, y);
            }
            thread::sleep(Duration::from_millis(8));
        }
        let (flag, sign): (u32, i32) = match direction {
            "up" => (MOUSEEVENTF_WHEEL, 1),
            "down" => (MOUSEEVENTF_WHEEL, -1),
            "right" => (MOUSEEVENTF_HWHEEL, 1),
            "left" => (MOUSEEVENTF_HWHEEL, -1),
            _ => (MOUSEEVENTF_WHEEL, -1),
        };
        let delta = (120 * (clicks as i32) * sign) as u32;
        send_all(&[mouse_ev(flag, delta)])
    }

    pub(super) fn type_text(text: &str) -> Result<(), String> {
        let mut batch: Vec<Input> = Vec::with_capacity(64);
        let mut prev_cr = false;
        for ch in text.chars() {
            if ch == '\r' {
                prev_cr = true;
                batch.push(key_ev(VK_RETURN, 0, 0));
                batch.push(key_ev(VK_RETURN, 0, KEYEVENTF_KEYUP));
            } else if ch == '\n' {
                if !prev_cr {
                    batch.push(key_ev(VK_RETURN, 0, 0));
                    batch.push(key_ev(VK_RETURN, 0, KEYEVENTF_KEYUP));
                }
                prev_cr = false;
            } else {
                prev_cr = false;
                let mut buf = [0u16; 2];
                for u in ch.encode_utf16(&mut buf).iter().copied() {
                    batch.push(key_ev(0, u, KEYEVENTF_UNICODE));
                    batch.push(key_ev(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
            }
            if batch.len() >= 64 {
                send_all(&batch)?;
                batch.clear();
                thread::sleep(Duration::from_millis(2));
            }
        }
        if !batch.is_empty() {
            send_all(&batch)?;
        }
        Ok(())
    }

    pub(super) fn send_hotkey(vk_codes: &[i64]) -> Result<(), String> {
        let mut downs = Vec::with_capacity(vk_codes.len());
        let mut ups = Vec::with_capacity(vk_codes.len());
        for &vk in vk_codes {
            downs.push(key_ev(vk as u16, 0, 0));
        }
        for &vk in vk_codes.iter().rev() {
            ups.push(key_ev(vk as u16, 0, KEYEVENTF_KEYUP));
        }
        send_all(&downs)?;
        thread::sleep(Duration::from_millis(18));
        send_all(&ups)
    }

    pub(super) fn send_media_key(vk: i64, steps: i64) -> Result<(), String> {
        let n = steps.clamp(1, 10);
        for i in 0..n {
            send_all(&[
                key_ev(vk as u16, 0, 0),
                key_ev(vk as u16, 0, KEYEVENTF_KEYUP),
            ])?;
            if i + 1 < n {
                thread::sleep(Duration::from_millis(35));
            }
        }
        Ok(())
    }
}

pub(super) fn click_action(action: &str, args: &Value) -> Value {
    let x = args.get("x");
    let y = args.get("y");
    if is_number(x) && is_number(y) {
        let xi = x.and_then(py_int).unwrap_or(0);
        let yi = y.and_then(py_int).unwrap_or(0);
        let btn = if action == "right_click" { "right" } else { "left" };
        let clicks = if action == "double_click" { 2 } else { 1 };
        #[cfg(windows)]
        {
            return match win32_input::click_point(xi as i32, yi as i32, btn, clicks) {
                Ok(()) => json!({"status": "clicked", "x": xi, "y": yi, "button": btn, "clicks": clicks}),
                Err(e) => json!({"error": e}),
            };
        }
        #[cfg(not(windows))]
        {
            let payload = json!({"x": xi, "y": yi, "button": btn, "clicks": clicks});
            let v = ps_file(POINT_CLICK_PS, &payload, 15.0);
            if v.get("status").is_none() {
                return json!({"error": py_or_empty(v.get("error"))});
            }
            return v;
        }
    }
    // Unified click: try fast Win32 UIA control resolution first, then fall back to
    // vision_grounding automatically when UIA cannot find the control (e.g. canvas/icon).
    let raw_name = first_truthy_str(args, &["name", "target"]);
    let name = cap_chars(raw_name.trim(), 120);
    let role = cap_chars(py_or_empty(args.get("role")).trim(), 30);
    let element_id = cap_chars(py_or_empty(args.get("id")).trim(), 80);
    if name.is_empty() && element_id.is_empty() {
        return json!({"error": "Give the control's visible name or id, or x and y to click a point."});
    }
    let index: i64 = match args.get("index") {
        Some(v) if truthy(Some(v)) => py_int(v).unwrap_or(0),
        _ => 0,
    };
    #[cfg(windows)]
    if index == 0 {
        if let Ok(hit) = crate::win_com::ui_find_control(&name, &role, &element_id) {
            let btn = if action == "right_click" { "right" } else { "left" };
            let clicks = if action == "double_click" { 2 } else { 1 };
            if win32_input::click_point(hit.cx, hit.cy, btn, clicks).is_ok() {
                return json!({
                    "status": "clicked",
                    "name": hit.name,
                    "role": hit.role,
                    "x": hit.cx,
                    "y": hit.cy,
                    "button": btn,
                    "clicks": clicks,
                    "via": "com_uia",
                });
            }
        }
    }
    let payload = json!({"name": name, "role": role, "index": index, "id": element_id});
    let uia_res = ps_file(CLICK_PS, &payload, 15.0);
    if uia_res.get("error").is_none() {
        return uia_res;
    }
    // Automatic vision-grounding fallback when UIA misses a named/visual target.
    let skip_vision = args.get("no_vision").and_then(|v| v.as_bool()).unwrap_or(false);
    if !skip_vision && !name.is_empty() {
        let op = match action {
            "right_click" => "right",
            "double_click" => "double",
            _ => "",
        };
        let mut vis_args = json!({ "target": name, "op": op });
        if let Some(browser) = args.get("browser").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            vis_args["browser"] = json!(browser);
        }
        if let Ok(mut vis_res) = visual_click_action(&vis_args) {
            if vis_res.get("error").is_none() {
                if let Some(obj) = vis_res.as_object_mut() {
                    obj.insert("fallback".to_string(), json!("vision"));
                }
                return vis_res;
            }
            if let Some(vis_err) = vis_res.get("error").cloned() {
                let mut merged = uia_res;
                if let Some(obj) = merged.as_object_mut() {
                    obj.insert("vision_error".to_string(), vis_err);
                }
                return merged;
            }
        }
    }
    uia_res
}

pub(super) fn drag_action(args: &Value) -> Value {
    let mut nums = [0i64; 4];
    for (i, k) in ["x1", "y1", "x2", "y2"].iter().enumerate() {
        match args.get(*k).and_then(py_int) {
            Some(n) => nums[i] = n,
            None => return json!({"error": "drag requires integer x1, y1, x2, y2."}),
        }
    }
    #[cfg(windows)]
    {
        match win32_input::drag(nums[0] as i32, nums[1] as i32, nums[2] as i32, nums[3] as i32) {
            Ok(()) => json!({"status": "dragged", "from": [nums[0], nums[1]], "to": [nums[2], nums[3]]}),
            Err(e) => json!({"error": e}),
        }
    }
    #[cfg(not(windows))]
    {
        let payload = json!({"x1": nums[0], "y1": nums[1], "x2": nums[2], "y2": nums[3]});
        let v = ps_file(DRAG_PS, &payload, 15.0);
        if v.get("status").is_none() {
            return json!({"error": py_or_empty(v.get("error"))});
        }
        v
    }
}

pub(super) fn scroll_action(args: &Value) -> Value {
    let direction_raw = {
        let s = first_truthy_str(args, &["direction"]);
        if s.trim().is_empty() {
            "down".to_string()
        } else {
            s
        }
    };
    let direction = direction_raw.trim().to_lowercase();
    let clicks: i64 = {
        let base = match args.get("amount") {
            Some(v) if truthy(Some(v)) => v.clone(),
            _ => json!(3),
        };
        match py_float(&base) {
            Some(f) => (f as i64).clamp(1, 30),
            None => {
                return json!({"error": "scroll amount must be a number of wheel steps, for example 3."})
            }
        }
    };
    if !["up", "down", "left", "right"].contains(&direction.as_str()) {
        return json!({"error": format!("Invalid direction '{}'.", direction_raw)});
    }
    let opt_pos = match (args.get("x"), args.get("y")) {
        (Some(x), Some(y)) if is_number(Some(x)) && is_number(Some(y)) => {
            Some((py_int(x).unwrap_or(0) as i32, py_int(y).unwrap_or(0) as i32))
        }
        _ => None,
    };
    #[cfg(windows)]
    {
        match win32_input::scroll(&direction, clicks, opt_pos) {
            Ok(()) => json!({"status": "scrolled", "direction": direction, "amount": clicks}),
            Err(e) => json!({"error": e}),
        }
    }
    #[cfg(not(windows))]
    {
        let mut payload = json!({"direction": direction, "amount": clicks});
        if let Some((x, y)) = opt_pos {
            payload["x"] = json!(x);
            payload["y"] = json!(y);
        }
        let v = ps_file(SCROLL_PS, &payload, 15.0);
        if v.get("status").is_none() {
            return json!({"error": py_or_empty(v.get("error"))});
        }
        json!({"status": "scrolled", "direction": direction, "amount": clicks})
    }
}

pub(super) fn type_action(args: &Value) -> Value {
    let text = py_truthy_str(args.get("text"));
    type_text(&text)
}

pub(crate) fn type_text_native_direct(text: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        win32_input::type_text(text)
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err("Windows API unavailable".to_string())
    }
}

pub(super) fn type_text(text: &str) -> Value {
    if text.is_empty() {
        return json!({"error": "Text is required."});
    }
    #[cfg(windows)]
    {
        return match win32_input::type_text(text) {
            Ok(()) => json!({
                "status": "typed",
                "chars": text.chars().count(),
                "clipboard_restored": true,
            }),
            Err(e) => json!({"error": e}),
        };
    }
    #[cfg(not(windows))]
    {
        let v = ps_file(TYPE_PS, &json!({"text": text}), 20.0);
        if v.get("status").is_none() {
            return json!({"error": py_or_empty(v.get("error"))});
        }
        json!({
            "status": "typed",
            "chars": text.chars().count(),
            "clipboard_restored": truthy(v.get("clipboard_restored")),
        })
    }
}

/// desktop._VK_MAP.
pub(super) fn vk_code(name: &str) -> Option<i64> {
    Some(match name {
        "ctrl" | "control" => 0x11,
        "alt" => 0x12,
        "shift" => 0x10,
        "win" | "meta" => 0x5B,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "backspace" => 0x08,
        "delete" | "del" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "f1" => 0x70,
        "f2" => 0x71,
        "f3" => 0x72,
        "f4" => 0x73,
        "f5" => 0x74,
        "f6" => 0x75,
        "f7" => 0x76,
        "f8" => 0x77,
        "f9" => 0x78,
        "f10" => 0x79,
        "f11" => 0x7A,
        "f12" => 0x7B,
        "0" => 0x30,
        "1" => 0x31,
        "2" => 0x32,
        "3" => 0x33,
        "4" => 0x34,
        "5" => 0x35,
        "6" => 0x36,
        "7" => 0x37,
        "8" => 0x38,
        "9" => 0x39,
        _ => {
            let chars: Vec<char> = name.chars().collect();
            if chars.len() == 1 && chars[0].is_ascii_alphabetic() {
                chars[0].to_ascii_uppercase() as i64
            } else {
                return None;
            }
        }
    })
}

/// desktop.parse_hotkey: "ctrl+shift+esc" -> VK codes; unknown names raise.
pub(super) fn parse_hotkey(keys: &str) -> Result<Vec<i64>, String> {
    let parts: Vec<String> = keys
        .split('+')
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("Hotkey string is empty.".to_string());
    }
    let mut codes = Vec::with_capacity(parts.len());
    for p in &parts {
        match vk_code(p) {
            Some(vk) => codes.push(vk),
            None => return Err(format!("Unknown key name: '{}'", p)),
        }
    }
    Ok(codes)
}

pub(super) fn hotkey_action(args: &Value) -> Value {
    let keys = first_truthy_str(args, &["keys", "target"]);
    hotkey_send(&keys)
}

pub(super) fn hotkey_send(keys: &str) -> Value {
    let codes = match parse_hotkey(keys) {
        Ok(c) => c,
        Err(e) => return json!({"error": e}),
    };
    #[cfg(windows)]
    {
        return match win32_input::send_hotkey(&codes) {
            Ok(()) => json!({"status": "sent", "keys": keys, "vk_codes": codes}),
            Err(e) => json!({"error": e}),
        };
    }
    #[cfg(not(windows))]
    {
        let payload = json!({"mode": "hotkey", "vk_codes": codes, "repeat": 1});
        let v = ps_file(KEY_PS, &payload, 15.0);
        if v.get("status").is_none() {
            return json!({"error": py_or_empty(v.get("error"))});
        }
        json!({"status": "sent", "keys": keys, "vk_codes": codes})
    }
}

pub(super) const WIN_MEDIA_KEYS: &[(&str, i64)] = &[
    ("play_pause", 0xB3),
    ("next", 0xB0),
    ("previous", 0xB1),
    ("stop", 0xB2),
    ("volume_up", 0xAF),
    ("volume_down", 0xAE),
    ("mute", 0xAD),
];

pub(super) const WIN_MEDIA_KEYS_SORTED: &str = "mute, next, play_pause, previous, stop, volume_down, volume_up";

pub(super) fn media_alias(raw: &str) -> Option<&'static str> {
    Some(match raw {
        "play" | "pause" | "toggle" => "play_pause",
        "prev" => "previous",
        "vol_up" => "volume_up",
        "vol_down" => "volume_down",
        _ => return None,
    })
}

pub(super) fn media_action(args: &Value) -> Value {
    let raw = first_truthy_str(args, &["media_action", "command", "target"])
        .trim()
        .to_lowercase();
    let action = media_alias(&raw).unwrap_or(raw.as_str()).to_string();
    let vk = match WIN_MEDIA_KEYS.iter().find(|(k, _)| *k == action) {
        Some((_, v)) => *v,
        None => {
            return json!({
                "error": format!("Unknown action. Choose one of: {}.", WIN_MEDIA_KEYS_SORTED),
                "code": "invalid_arg",
            })
        }
    };
    let mut steps: i64 = match args.get("steps") {
        Some(v) if truthy(Some(v)) => match py_int(v) {
            Some(i) => i,
            None => {
                return json!({
                    "error": "steps must be a whole number of key presses, for example 3.",
                    "code": "invalid_arg",
                })
            }
        },
        _ => 1,
    };
    steps = steps.clamp(1, 10);
    if action != "volume_up" && action != "volume_down" {
        steps = 1;
    }
    #[cfg(windows)]
    {
        return match win32_input::send_media_key(vk, steps) {
            Ok(()) => json!({"status": "ok", "action": action, "steps": steps}),
            Err(e) => json!({"error": format!("Could not control media: {e}")}),
        };
    }
    #[cfg(not(windows))]
    {
        let payload = json!({"mode": "media", "vk_codes": [vk], "repeat": steps});
        let v = ps_file(KEY_PS, &payload, 15.0);
        if v.get("status").is_none() {
            return json!({"error": format!("Could not control media: {}", py_or_empty(v.get("error")))});
        }
        json!({"status": "ok", "action": action, "steps": steps})
    }
}

#[cfg(all(test, windows, target_pointer_width = "64"))]
mod win32_input_abi_tests {
    use super::win32_input::Input;

    #[test]
    fn win32_input_struct_matches_x64_abi_size() {
        assert_eq!(std::mem::size_of::<Input>(), 40);
    }
}

// ---------------------------------------------------------------------------
// apps (Start Menu .lnk scan + PATH builtins; app_discovery.AppCatalog.search)
// ---------------------------------------------------------------------------
