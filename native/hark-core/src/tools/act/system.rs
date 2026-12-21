use super::*;

pub(super) const SYSTEM_OPS: &[&str] = &[
    "volume",
    "mute",
    "unmute",
    "toggle_mute",
    "brightness",
    "dark_mode",
    "dnd",
    "lock",
    "sleep",
    "kill",
    "copy",
    "clip_history",
    "battery",
    "reveal",
    "paste",
    "notify",
    "listen_audio",
    "network",
    "screenshot_save",
    "empty_trash",
    "transform_selection",
    "capture",
    "brief",
    "region_ocr",
    "handoff_pause",
    "handoff_status",
    "handoff_clear",
];

pub(super) const SYSTEM_OPS_SORTED: &str = "battery, brief, brightness, capture, clip_history, copy, dark_mode, dnd, empty_trash, handoff_clear, handoff_pause, handoff_status, kill, listen_audio, lock, mute, network, notify, paste, region_ocr, reveal, screenshot_save, sleep, toggle_mute, transform_selection, unmute, volume";

pub(super) const PROTECTED_PROCESSES: &[&str] = &[
    "system",
    "idle",
    "registry",
    "smss",
    "csrss",
    "wininit",
    "services",
    "lsass",
    "lsaiso",
    "svchost",
    "winlogon",
    "dwm",
    "explorer",
    "fontdrvhost",
    "memory compression",
    "ntoskrnl",
    "audiodg",
    "sihost",
    "taskhostw",
    "ctfmon",
    "securityhealthservice",
    "msmpeng",
];

pub(super) fn system_op_alias(raw: &str) -> Option<&'static str> {
    Some(match raw {
        "vol" | "sound" => "volume",
        "bright" => "brightness",
        "dark" => "dark_mode",
        "do_not_disturb" => "dnd",
        "silence" => "mute",
        "open_folder" | "show_in_explorer" => "reveal",
        "power" => "battery",
        "toast" => "notify",
        "system_audio" | "loopback" => "listen_audio",
        _ => return None,
    })
}

/// win_system._parse_bool_arg: "" / None -> toggle; on/off/toggle; anything else -> invalid.
pub(super) fn parse_bool_arg(val: &str) -> &'static str {
    let s = val.trim().to_lowercase();
    if s.is_empty() || s == "none" {
        return "toggle";
    }
    match s.as_str() {
        "on" | "true" | "1" | "yes" | "dark" | "enable" | "enabled" => "on",
        "off" | "false" | "0" | "no" | "light" | "disable" | "disabled" => "off",
        "toggle" => "toggle",
        _ => "invalid",
    }
}

/// Python `_registry_toggle` desired value: `str(value or target or "toggle")`.
pub(super) fn desired_bool_arg(value: &Value, target: &str) -> &'static str {
    let raw = if truthy(Some(value)) {
        py_or_empty(Some(value))
    } else if !target.is_empty() {
        target.to_string()
    } else {
        "toggle".to_string()
    };
    parse_bool_arg(&raw)
}

pub(super) fn registry_toggle_result(op: &str, subkey: &str, names: &[&str], value: &Value, target: &str) -> Value {
    let want = desired_bool_arg(value, target);
    if want == "invalid" {
        return json!({"error": format!("{} failed: Value must be on, off, or toggle.", op)});
    }
    match crate::win_com::registry_toggle(subkey, names, want, true) {
        Ok(next_on) => {
            let mut out = json!({"status": "ok", "op": op});
            if op == "dark_mode" {
                out["dark_mode"] = json!(next_on);
            } else {
                out["dnd"] = json!(next_on);
            }
            out
        }
        Err(e) => json!({"error": format!("{} failed: {}", op, e)}),
    }
}

pub(super) fn valid_audio_app_name(app: &str) -> bool {
    !app.is_empty()
        && app
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
}

pub(super) fn audio_result(op: &str, value: &Value, target: &str) -> Value {
    let mute_mode: i64 = match op {
        "mute" => 1,
        "unmute" => 0,
        "toggle_mute" => 2,
        _ => -1,
    };
    let mut pct: i64 = -1;
    if op == "volume" && !value.is_null() && !py_str(value).trim().is_empty() {
        match clamp_pct(value) {
            Some(p) => pct = p,
            None => return json!({"error": "volume requires a percentage 0-100."}),
        }
    }
    let app = target.trim().to_string();
    if !app.is_empty() && !valid_audio_app_name(&app) {
        return json!({"error": "Invalid app name for audio control."});
    }
    if !app.is_empty() {
        match crate::win_com::audio_app_op(&app, pct, mute_mode) {
            Ok((0, _, _)) => json!({"error": format!("No active audio session matched '{}'.", app)}),
            Ok((matched, level, muted)) => json!({
                "status": "ok",
                "op": op,
                "target": app,
                "sessions": matched,
                "volume": level,
                "muted": muted,
            }),
            Err(e) => json!({"error": format!("Audio control failed: {e}")}),
        }
    } else {
        match crate::win_com::audio_master_op(pct, mute_mode) {
            Ok((level, muted)) => json!({
                "status": "ok",
                "op": op,
                "volume": level,
                "muted": muted,
            }),
            Err(e) => json!({"error": format!("Audio control failed: {e}")}),
        }
    }
}

pub(super) fn brightness_result(value: &Value) -> Value {
    let has_value = !value.is_null() && !py_str(value).trim().is_empty();
    if !has_value {
        return match crate::win32_native::display_brightness(None) {
            Ok(b) => json!({"status": "ok", "op": "brightness", "brightness": b}),
            Err(e) => json!({"error": format!("Brightness read unavailable (external monitors may not support LCD IOCTL): {e}")}),
        };
    }
    let pct = match clamp_pct(value) {
        Some(p) => p,
        None => return json!({"error": "brightness requires a percentage 0-100."}),
    };
    match crate::win32_native::display_brightness(Some(pct as u8)) {
        Ok(b) => json!({"status": "ok", "op": "brightness", "brightness": b}),
        Err(e) => json!({"error": format!("Brightness control unavailable (external monitors may not support LCD IOCTL): {e}")}),
    }
}

pub(super) fn battery_result() -> Value {
    match crate::win32_native::system_power_status() {
        Ok((ac, flag, pct_raw)) => {
            let percent = if pct_raw == 255 { Value::Null } else { json!(pct_raw) };
            json!({
                "status": "ok",
                "op": "battery",
                "percent": percent,
                "plugged_in": ac == 1,
                "charging": (flag & 8) != 0,
                "no_battery": (flag & 128) != 0,
            })
        }
        Err(e) => json!({"error": e}),
    }
}

pub(super) fn valid_process_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
}

pub(super) fn kill_result(value: &Value, target: &str) -> Value {
    let raw_t = {
        let t = target.trim();
        if !t.is_empty() {
            t.to_string()
        } else {
            py_truthy_str(Some(value)).trim().to_string()
        }
    };
    if raw_t.is_empty() {
        return json!({"error": "kill requires target process name or PID."});
    }
    let stem = strip_exe(&raw_t);
    let my_pid = std::process::id().to_string();
    if PROTECTED_PROCESSES.contains(&stem.as_str()) || raw_t == my_pid {
        return json!({"error": format!("Refused: '{}' is a protected system or host process.", raw_t)});
    }
    if !valid_process_name(&raw_t) {
        return json!({"error": "Invalid process name or PID."});
    }
    let is_pid = raw_t.chars().all(|c| c.is_ascii_digit());
    match crate::win32_native::terminate_process(&raw_t, is_pid) {
        Ok(killed) => json!({
            "status": "ok",
            "op": "kill",
            "target": raw_t,
            "terminated": killed,
            "via": "win32_native",
            "detail": format!("terminated {killed} process(es)"),
        }),
        Err(e) => json!({"error": e}),
    }
}

pub(super) fn expand_tilde(raw: &str) -> String {
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        if !home.is_empty() {
            return format!("{}{}", home, &raw[1..]);
        }
    }
    raw.to_string()
}

pub(super) fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", rest));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    p.to_path_buf()
}

pub(super) fn reveal_result(value: &Value, target: &str) -> Value {
    let raw_path = {
        let t = target.trim();
        if !t.is_empty() {
            t.to_string()
        } else {
            py_truthy_str(Some(value)).trim().to_string()
        }
    };
    if raw_path.is_empty() {
        return json!({"error": "reveal requires a file or folder path in target or value."});
    }
    let expanded = expand_tilde(&raw_path);
    let p = PathBuf::from(&expanded);
    if !p.exists() {
        return json!({"error": format!("Path not found: {}", expanded)});
    }
    let resolved = std::fs::canonicalize(&p)
        .map(|c| strip_verbatim(&c))
        .unwrap_or_else(|_| p.clone());
    let mut cmd = Command::new("explorer.exe");
    if p.is_file() {
        cmd.arg(format!("/select,{}", resolved.display()));
    } else {
        cmd.arg(resolved.display().to_string());
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match cmd.spawn() {
        Ok(_) => json!({"status": "ok", "op": "reveal", "path": resolved.display().to_string()}),
        Err(e) => json!({"error": format!("Could not open Explorer: {}", e)}),
    }
}

pub(super) fn copy_result(value: &Value, target: &str) -> Value {
    let payload = if !value.is_null() {
        py_str(value)
    } else {
        target.to_string()
    };
    if payload.is_empty() {
        return json!({"error": "copy needs text in value or target."});
    }
    if crate::win32_native::clipboard_write_text(&payload).is_err() {
        return json!({"error": "Could not set Windows clipboard."});
    }
    let saved = super::screen::record_clipboard_at(
        &super::screen::default_clip_history_path(),
        &payload,
    );
    json!({"status": "ok", "op": "copy", "chars": payload.chars().count(), "history_saved": saved})
}

pub(super) fn paste_result(value: &Value, target: &str) -> Value {
    let payload = if !value.is_null() {
        py_str(value)
    } else {
        target.to_string()
    };
    if payload.is_empty() {
        return json!({"error": "paste needs text in value or target."});
    }
    if is_secret_clip(&payload) {
        return json!({"error": "Refused: paste text matched secret pattern."});
    }
    let typed = type_text(&payload);
    if typed.get("error").is_some() {
        return typed;
    }
    json!({
        "status": "ok",
        "op": "paste",
        "chars": payload.chars().count(),
        "clipboard_restored": truthy(typed.get("clipboard_restored")),
    })
}

pub(super) fn clean_ctrl(s: &str) -> String {
    let mut out = String::new();
    let mut last_space = false;
    for c in s.chars() {
        if matches!(c, '\r' | '\n' | '\t' | '\0') {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(c);
            last_space = c == ' ';
        }
    }
    out.trim().to_string()
}

pub(super) fn notify_result(value: &Value, target: &str) -> Value {
    let title_src = if target.trim().is_empty() {
        "HarkOS".to_string()
    } else {
        target.to_string()
    };
    let title = cap_chars(&clean_ctrl(&title_src), 80);
    let msg_src = if value.is_null() {
        String::new()
    } else {
        py_str(value)
    };
    let msg = cap_chars(&clean_ctrl(&msg_src), 240);
    if msg.is_empty() {
        return json!({"error": "notify requires message text in value."});
    }
    match crate::win_com::show_toast_notification(&title, &msg) {
        Ok(()) => json!({"status": "ok", "op": "notify", "title": title, "message": msg}),
        Err(e) => json!({"error": format!("Could not show notification: {e}")}),
    }
}

pub(super) fn lock_sleep_result(op: &str) -> Value {
    let native_res = match op {
        "lock" => crate::win32_native::lock_workstation(),
        "sleep" => crate::win32_native::suspend_system(),
        _ => Err("unsupported op".to_string()),
    };
    match native_res {
        Ok(()) => json!({"status": "ok", "op": op}),
        Err(e) => json!({"error": format!("{op} failed: {e}")}),
    }
}

#[cfg(test)]
pub(super) fn parse_netsh_wlan(out: &str) -> (String, String) {
    let mut ssid = String::new();
    let mut signal = String::new();
    for line in out.lines() {
        let t = line.trim_start();
        for (key, slot) in [("SSID", &mut ssid), ("Signal", &mut signal)] {
            if slot.is_empty() && t.starts_with(key) {
                let rest = &t[key.len()..];
                let rest = rest.trim_start();
                if let Some(after) = rest.strip_prefix(':') {
                    *slot = after.trim().to_string();
                }
            }
        }
        if !ssid.is_empty() && !signal.is_empty() {
            break;
        }
    }
    (ssid, signal)
}

pub(super) fn network_result() -> Value {
    let mut local_ip = String::new();
    let mut online = false;
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                local_ip = addr.ip().to_string();
                online = !local_ip.is_empty();
            }
        }
    }
    let (ssid, signal) = crate::win32_native::wifi_connection_info();
    json!({
        "status": "ok",
        "op": "network",
        "online": online,
        "local_ip": local_ip,
        "ssid": ssid,
        "signal": signal,
        "via": "wlanapi_native",
    })
}

pub(super) fn empty_trash_result() -> Value {
    let rc = match crate::win32_native::empty_recycle_bin() {
        Ok(native_rc) => native_rc as i64,
        Err(e) => return json!({"error": format!("SHEmptyRecycleBinW failed ({e})")}),
    };
    if rc == 0 || rc == -2_147_418_113 || (rc as u32) == 0x8000_FFFF {
        return json!({"status": "ok", "op": "empty_trash", "already_empty": rc != 0});
    }
    json!({"error": format!("SHEmptyRecycleBinW failed ({rc})")})
}

pub(super) fn system_action(args: &Value) -> Result<Value, String> {
    let op_original = first_truthy_str(args, &["op", "kind", "media_action"]);
    let raw = op_original.trim().to_lowercase();
    if matches!(raw.as_str(), "volume_down" | "volume_up" | "vol_down" | "vol_up") {
        let mut m = json!({ "media_action": raw });
        if let Some(steps) = args
            .get("steps")
            .or_else(|| args.get("amount"))
            .or_else(|| args.get("value"))
            .and_then(py_int)
            .filter(|&n| n > 0)
        {
            m["steps"] = json!(steps);
        }
        return Ok(media_action(&m));
    }
    let norm = system_op_alias(&raw).unwrap_or(raw.as_str()).to_string();
    if !SYSTEM_OPS.contains(&norm.as_str()) {
        return Ok(json!({"error": format!("Unknown system op '{}'. Use {}.", op_original, SYSTEM_OPS_SORTED)}));
    }
    let value = if let Some(v) = args.get("value") {
        v.clone()
    } else if let Some(v) = args.get("amount") {
        v.clone()
    } else {
        args.get("text").cloned().unwrap_or(Value::Null)
    };
    let target = first_truthy_str(args, &["target", "name"]);
    match norm.as_str() {
        "clip_history" => {
            let lim = match clamp_pct(&value) {
                Some(v) if v != 0 => v,
                _ => 10,
            };
            Ok(super::screen::get_clip_history_at(
                &super::screen::default_clip_history_path(),
                lim,
            ))
        }
        "network" => Ok(network_result()),
        "empty_trash" => Ok(empty_trash_result()),
        "capture" => {
            let note = if value.is_null() { target.clone() } else { py_str(&value) };
            let ctx = passive_context();
            Ok(quick_capture_at(
                &note,
                &captures_path(),
                (&ctx.0, &ctx.1),
                &super::screen::local_stamp(false),
            ))
        }
        "brief" => Ok(brief_at(&captures_path())),
        "screenshot_save" => {
            let raw = if truthy(Some(&value)) {
                py_str(&value)
            } else if !target.is_empty() {
                target.clone()
            } else {
                "desktop".to_string()
            };
            let rect = match args.get("rect") {
                Some(v) if !v.is_null() => match super::look::parse_rect_arg(v) {
                    Ok(r) => Some(r),
                    Err(msg) => return Ok(json!({"error": msg, "code": "invalid_arg"})),
                },
                _ => None,
            };
            let open_after = args.get("open").and_then(Value::as_bool).unwrap_or(false);
            Ok(screenshot_save_result_opts(
                &raw,
                &super::screen::home_dir().join("Pictures").join("HarkOS"),
                rect,
                open_after,
            ))
        }
        "transform_selection" => {
            let raw = if !value.is_null() {
                py_str(&value)
            } else if !target.trim().is_empty() {
                target.clone()
            } else {
                "fix_grammar".to_string()
            };
            let inst = if raw.trim().is_empty() { "fix_grammar".to_string() } else { raw.trim().to_string() };
            Ok(transform_selection_result(&inst))
        }
        "region_ocr" => {
            let spec = if !value.is_null() { py_str(&value) } else { target.clone() };
            match parse_ocr_spec(spec.trim()) {
                Ok((rect, question)) => Ok(region_ocr_with_copy(rect, &question)),
                Err(e) => Ok(e),
            }
        }
        "handoff_pause" => {
            let spec = if !value.is_null() { py_str(&value) } else { String::new() };
            let mut parts = spec.splitn(3, '|').map(str::trim);
            let blocker = parts.next().unwrap_or("error");
            let detail = parts.next().unwrap_or("");
            let next_step = parts.next().unwrap_or("");
            let win_title = crate::win32_native::active_window()
                .ok()
                .map(|w| w.title)
                .filter(|t| !t.is_empty() && !crate::privacy_mask::is_window_title_excluded(t))
                .unwrap_or_default();
            match crate::handoff::build_handoff(&target, blocker, detail, &win_title, next_step, Vec::new()) {
                Ok(h) => match crate::handoff::save(&h) {
                    Ok(()) => Ok(json!({
                        "status": "paused",
                        "op": "handoff_pause",
                        "handoff": h,
                    })),
                    Err(e) => Ok(json!({"error": e})),
                },
                Err(e) => Ok(json!({"error": e, "code": "invalid_arg"})),
            }
        }
        "handoff_status" => Ok(crate::handoff::to_status_json(crate::handoff::load_active().as_ref())),
        "handoff_clear" => Ok(json!({
            "status": "ok",
            "op": "handoff_clear",
            "cleared": crate::handoff::clear(),
        })),
        "listen_audio" => Ok(listen_audio_result(&value, &target)),
        "battery" => Ok(battery_result()),
        "reveal" => Ok(reveal_result(&value, &target)),
        "paste" => Ok(paste_result(&value, &target)),
        "notify" => Ok(notify_result(&value, &target)),
        "copy" => Ok(copy_result(&value, &target)),
        "kill" => Ok(kill_result(&value, &target)),
        "volume" | "mute" | "unmute" | "toggle_mute" => Ok(audio_result(&norm, &value, &target)),
        "brightness" => Ok(brightness_result(&value)),
        "dark_mode" => Ok(registry_toggle_result(
            "dark_mode",
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            &["AppsUseLightTheme", "SystemUsesLightTheme"],
            &value,
            &target,
        )),
        "dnd" => Ok(registry_toggle_result(
            "dnd",
            r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings",
            &["NOC_GLOBAL_SETTING_TOASTS_ENABLED"],
            &value,
            &target,
        )),
        "lock" => Ok(lock_sleep_result("lock")),
        "sleep" => Ok(lock_sleep_result("sleep")),
        _ => unreachable!("validated against SYSTEM_OPS"),
    }
}
