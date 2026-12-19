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
];

pub(super) const SYSTEM_OPS_SORTED: &str = "battery, brief, brightness, capture, clip_history, copy, dark_mode, dnd, empty_trash, kill, listen_audio, lock, mute, network, notify, paste, region_ocr, reveal, screenshot_save, sleep, toggle_mute, transform_selection, unmute, volume";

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
    if let Ok(next_on) = crate::win_com::registry_toggle(subkey, names, want, true) {
        let mut out = json!({"status": "ok", "op": op});
        if op == "dark_mode" {
            out["dark_mode"] = json!(next_on);
        } else {
            out["dnd"] = json!(next_on);
        }
        return out;
    }
    let payload = json!({"subkey": subkey, "names": names, "want": want, "active_is_zero": true});
    let v = ps_file(REGISTRY_TOGGLE_PS, &payload, 15.0);
    if v.get("ok") == Some(&json!(true)) {
        let next_on = truthy(v.get("next_on"));
        let mut out = json!({"status": "ok", "op": op});
        if op == "dark_mode" {
            out["dark_mode"] = json!(next_on);
        } else {
            out["dnd"] = json!(next_on);
        }
        return out;
    }
    let detail = if v.get("message").is_some() {
        py_or_empty(v.get("message"))
    } else {
        py_or_empty(v.get("error"))
    };
    json!({"error": format!("{} failed: {}", op, detail)})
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
        if let Ok((matched, level, muted)) = crate::win_com::audio_app_op(&app, pct, mute_mode) {
            if matched == 0 {
                return json!({"error": format!("No active audio session matched '{}'.", app)});
            }
            return json!({
                "status": "ok",
                "op": op,
                "target": app,
                "sessions": matched,
                "volume": level,
                "muted": muted,
            });
        }
    } else if let Ok((level, muted)) = crate::win_com::audio_master_op(pct, mute_mode) {
        return json!({
            "status": "ok",
            "op": op,
            "volume": level,
            "muted": muted,
        });
    }
    let payload = json!({"app": app, "pct": pct, "mute_mode": mute_mode});
    let v = ps_file(AUDIO_PS, &payload, 25.0);
    if v.get("out").is_none() {
        return json!({"error": format!("Audio control failed: {}", py_or_empty(v.get("error")))});
    }
    let out = py_or_empty(v.get("out"));
    let lines: Vec<&str> = out
        .split(|c| c == '\n' || c == '\r')
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    let last = match lines.last() {
        Some(l) => *l,
        None => return json!({"error": "Unexpected empty audio output."}),
    };
    let parts: Vec<&str> = last.split('|').collect();
    if !app.is_empty() {
        if parts.len() < 3 {
            return json!({"error": format!("Unexpected audio output: {}", out)});
        }
        let (matched, level) = match (parts[0].trim().parse::<i64>(), parts[1].trim().parse::<i64>()) {
            (Ok(m), Ok(l)) => (m, l),
            _ => return json!({"error": format!("Unexpected audio output: {}", out)}),
        };
        let muted = parts[2].trim() == "1";
        if matched == 0 {
            return json!({"error": format!("No active audio session matched '{}'.", app)});
        }
        return json!({
            "status": "ok",
            "op": op,
            "target": app,
            "sessions": matched,
            "volume": level,
            "muted": muted,
        });
    }
    if parts.len() < 2 {
        return json!({"error": format!("Unexpected audio output: {}", out)});
    }
    let level = match parts[0].trim().parse::<i64>() {
        Ok(l) => l,
        Err(_) => return json!({"error": format!("Unexpected audio output: {}", out)}),
    };
    json!({"status": "ok", "op": op, "volume": level, "muted": parts[1].trim() == "1"})
}

pub(super) fn brightness_result(value: &Value) -> Value {
    let has_value = !value.is_null() && !py_str(value).trim().is_empty();
    if !has_value {
        let v = match ps_file_try(BRIGHTNESS_PS, &json!({"pct": -1}), 20.0) {
            Ok(v) => v,
            Err(e) => {
                return json!({"error": format!("Brightness read unavailable (external monitors may not support WMI): {}", e)})
            }
        };
        if v.get("brightness").is_none() {
            return json!({"error": format!(
                "Brightness read unavailable (external monitors may not support WMI): {}",
                py_or_empty(v.get("error"))
            )});
        }
        let b = v.get("brightness").and_then(|x| x.as_i64()).unwrap_or(0);
        return json!({"status": "ok", "op": "brightness", "brightness": b});
    }
    let pct = match clamp_pct(value) {
        Some(p) => p,
        None => return json!({"error": "brightness requires a percentage 0-100."}),
    };
    let v = match ps_file_try(BRIGHTNESS_PS, &json!({"pct": pct}), 20.0) {
        Ok(v) => v,
        Err(e) => {
            return json!({"error": format!("Brightness control unavailable (external monitors may not support DDC/WMI): {}", e)})
        }
    };
    if v.get("brightness").is_none() {
        return json!({"error": format!(
            "Brightness control unavailable (external monitors may not support DDC/WMI): {}",
            py_or_empty(v.get("error"))
        )});
    }
    json!({"status": "ok", "op": "brightness", "brightness": pct})
}

pub(super) fn battery_result() -> Value {
    if let Ok((ac, flag, pct_raw)) = crate::win32_native::system_power_status() {
        let percent = if pct_raw == 255 { Value::Null } else { json!(pct_raw) };
        return json!({
            "status": "ok",
            "op": "battery",
            "percent": percent,
            "plugged_in": ac == 1,
            "charging": (flag & 8) != 0,
            "no_battery": (flag & 128) != 0,
        });
    }
    let v = ps_file(BATTERY_PS, &json!({}), 15.0);
    if v.get("pct").is_none() {
        return json!({"error": py_or_empty(v.get("error"))});
    }
    let ac = v.get("ac").and_then(|x| x.as_i64()).unwrap_or(0);
    let flag = v.get("flag").and_then(|x| x.as_i64()).unwrap_or(0);
    let pct_raw = v.get("pct").and_then(|x| x.as_i64()).unwrap_or(255);
    let percent = if pct_raw == 255 { Value::Null } else { json!(pct_raw) };
    json!({
        "status": "ok",
        "op": "battery",
        "percent": percent,
        "plugged_in": (ac & 0xFF) == 1,
        "charging": (flag & 0xFF & 8) != 0,
        "no_battery": (flag & 0xFF & 128) != 0,
    })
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
    let mut cmd = Command::new("taskkill");
    if is_pid {
        cmd.args(["/F", "/PID", &raw_t]);
    } else {
        let im = if raw_t.to_lowercase().ends_with(".exe") {
            raw_t.clone()
        } else {
            format!("{}.exe", raw_t)
        };
        cmd.args(["/F", "/IM", &im]);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    match cmd.output() {
        Err(e) => json!({"error": format!("taskkill failed: {}", e)}),
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if !o.status.success() {
                let detail = if !stderr.is_empty() {
                    stderr
                } else if !stdout.is_empty() {
                    stdout
                } else {
                    format!("taskkill failed ({})", o.status.code().unwrap_or(-1))
                };
                return json!({"error": detail});
            }
            let detail = if stdout.is_empty() {
                "terminated".to_string()
            } else {
                stdout
            };
            json!({"status": "ok", "op": "kill", "target": raw_t, "detail": detail})
        }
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
    let ok = if crate::win32_native::clipboard_write_text(&payload).is_ok() {
        true
    } else {
        let v = ps_file(COPY_PS, &json!({"text": payload}), 15.0);
        truthy(v.get("ok"))
    };
    if !ok {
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
    if crate::win_com::show_toast_notification(&title, &msg).is_ok() {
        return json!({"status": "ok", "op": "notify", "title": title, "message": msg});
    }
    let v = ps_file(NOTIFY_PS, &json!({"title": title, "message": msg}), 15.0);
    if v.get("ok").is_none() {
        return json!({"error": format!("Could not show notification: {}", py_or_empty(v.get("error")))});
    }
    json!({"status": "ok", "op": "notify", "title": title, "message": msg})
}

pub(super) fn lock_sleep_result(op: &str) -> Value {
    let native_res = match op {
        "lock" => crate::win32_native::lock_workstation(),
        "sleep" => crate::win32_native::suspend_system(),
        _ => Err("unsupported op".to_string()),
    };
    if native_res.is_ok() {
        return json!({"status": "ok", "op": op});
    }
    let v = ps_file(LOCK_SLEEP_PS, &json!({"op": op}), 15.0);
    if v.get("ok").is_none() {
        return json!({"error": format!("{} failed: {}", op, py_or_empty(v.get("error")))});
    }
    json!({"status": "ok", "op": op})
}

pub(super) const EMPTY_TRASH_PS: &str = r#"
param([string]$ArgFile)
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkOSRecycle {
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
  public static extern int SHEmptyRecycleBinW(IntPtr hwnd, string root, uint flags);
  public static int Empty() { return SHEmptyRecycleBinW(IntPtr.Zero, null, 7u); }
}
"@
$rc = [HarkOSRecycle]::Empty()
@{ rc = [int]$rc } | ConvertTo-Json -Compress
"#;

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
    let mut ssid = String::new();
    let mut signal = String::new();
    let mut cmd = Command::new("netsh");
    cmd.args(["wlan", "show", "interfaces"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if let Ok(out) = cmd.output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let (s, g) = parse_netsh_wlan(&text);
            ssid = s;
            signal = g;
        }
    }
    json!({
        "status": "ok",
        "op": "network",
        "online": online,
        "local_ip": local_ip,
        "ssid": ssid,
        "signal": signal,
    })
}

pub(super) fn empty_trash_result() -> Value {
    let rc = if let Ok(native_rc) = crate::win32_native::empty_recycle_bin() {
        native_rc as i64
    } else {
        let v = ps_file(EMPTY_TRASH_PS, &json!({}), 20.0);
        let Some(ps_rc) = v.get("rc").and_then(py_int) else {
            return json!({"error": format!("SHEmptyRecycleBinW failed ({})", py_or_empty(v.get("error")))});
        };
        ps_rc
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
            Ok(screenshot_save_result(
                &raw,
                &super::screen::home_dir().join("Pictures").join("HarkOS"),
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
