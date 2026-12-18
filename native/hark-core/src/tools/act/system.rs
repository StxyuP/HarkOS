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
    let v = ps_file(COPY_PS, &json!({"text": payload}), 15.0);
    let ok = truthy(v.get("ok"));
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
    let v = ps_file(NOTIFY_PS, &json!({"title": title, "message": msg}), 15.0);
    if v.get("ok").is_none() {
        return json!({"error": format!("Could not show notification: {}", py_or_empty(v.get("error")))});
    }
    json!({"status": "ok", "op": "notify", "title": title, "message": msg})
}

pub(super) fn lock_sleep_result(op: &str) -> Value {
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
    let v = ps_file(EMPTY_TRASH_PS, &json!({}), 20.0);
    let Some(rc) = v.get("rc").and_then(py_int) else {
        return json!({"error": format!("SHEmptyRecycleBinW failed ({})", py_or_empty(v.get("error")))});
    };
    if rc == 0 || rc == -2_147_418_113 || (rc as u32) == 0x8000_FFFF {
        return json!({"status": "ok", "op": "empty_trash", "already_empty": rc != 0});
    }
    json!({"error": format!("SHEmptyRecycleBinW failed ({rc})")})
}

pub(super) fn captures_path() -> PathBuf {
    super::vision_grounding::user_root().join("captures.md")
}

pub(super) fn passive_context() -> (String, String) {
    match active_window_value() {
        Ok(v) => (
            py_or_empty(v.get("process")),
            py_or_empty(v.get("title")),
        ),
        Err(_) => (String::new(), String::new()),
    }
}

/// `_quick_capture(note, capture_file=...)` with injectable path/context/time.
pub(super) fn quick_capture_at(note: &str, path: &Path, ctx: (&str, &str), stamp: &str) -> Value {
    let clean = note.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() || clean.eq_ignore_ascii_case("list") {
        if !path.is_file() {
            return json!({
                "status": "ok",
                "op": "capture",
                "mode": "list",
                "count": 0,
                "items": [],
                "path": path.display().to_string(),
            });
        }
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let lines: Vec<String> = text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        let start = lines.len().saturating_sub(10);
        let recent: Vec<Value> = lines[start..].iter().cloned().map(Value::String).collect();
        let count = recent.len();
        return json!({
            "status": "ok",
            "op": "capture",
            "mode": "list",
            "count": count,
            "items": recent,
            "path": path.display().to_string(),
        });
    }
    if is_secret_clip(&clean) {
        return json!({
            "refused": true,
            "layer": "secrets",
            "reason": "Capture looks like a secret/credential; refused to save.",
        });
    }
    let proc_raw = ctx.0;
    let proc_name = proc_raw.strip_suffix(".exe").unwrap_or(proc_raw).trim();
    let title = cap_chars(ctx.1.trim(), 60);
    let tag = if !proc_name.is_empty() && !title.is_empty() {
        format!("{proc_name}: {title}")
    } else if !proc_name.is_empty() {
        proc_name.to_string()
    } else if !title.is_empty() {
        title
    } else {
        "desktop".to_string()
    };
    let entry = format!("- **{stamp}** [{tag}] {clean}\n");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut fh| fh.write_all(entry.as_bytes()));
    if let Err(e) = written {
        return json!({"error": format!("Could not save capture: {e}")});
    }
    json!({
        "status": "ok",
        "op": "capture",
        "path": path.display().to_string(),
        "saved": clean,
        "context": tag,
    })
}

pub(super) fn brief_at(path: &Path) -> Value {
    let dl = super::screen::recent_downloads(3, "", &super::screen::home_dir().join("Downloads"));
    let caps = quick_capture_at("list", path, ("", ""), "");
    let (proc_name, title) = passive_context();
    let active_window = if cfg!(windows) {
        json!({"process": proc_name, "title": title})
    } else {
        json!({"process": "", "title": ""})
    };
    let battery = if cfg!(windows) { battery_result() } else { json!({}) };
    let recent_downloads = dl.get("files").cloned().unwrap_or_else(|| json!([]));
    let caps_items = caps
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let start = caps_items.len().saturating_sub(5);
    let recent_captures: Vec<Value> = caps_items[start..].to_vec();
    json!({
        "status": "ok",
        "op": "brief",
        "time": super::screen::local_stamp(true),
        "active_window": active_window,
        "battery": battery,
        "network": network_result(),
        "recent_downloads": recent_downloads,
        "recent_captures": recent_captures,
    })
}

pub(super) fn transform_prompt(instruction: &str) -> String {
    match instruction.to_lowercase().as_str() {
        "translate_en" => "Translate the text to natural, clear English. Return ONLY the translated text.".to_string(),
        "translate_th" => "แปลข้อความนี้เป็นภาษาไทยที่เป็นธรรมชาติและสละสลวย ส่งกลับเฉพาะข้อความที่แปลแล้วเท่านั้น".to_string(),
        "fix_grammar" => "Fix grammar, spelling, and clarity while preserving the original language and tone. Return ONLY the corrected text.".to_string(),
        "summarize" => "Summarize concisely in 1-3 short bullet points in the same language. Return ONLY the summary.".to_string(),
        "shorter" => "Make this shorter and punchier while preserving the core meaning and language. Return ONLY the rewritten text.".to_string(),
        "formal" => "Rewrite in a polished professional tone in the same language. Return ONLY the rewritten text.".to_string(),
        _ => format!("{instruction}. Return ONLY the transformed text."),
    }
}

pub(super) fn infer_app_tone(active_app: &str) -> &'static str {
    let low = active_app.trim().to_lowercase();
    if low.is_empty() {
        return "";
    }
    let chat = ["line", "discord", "slack", "telegram", "messenger", "whatsapp"];
    if chat.iter().any(|k| low.contains(k)) {
        return "casual, concise, natural chat tone";
    }
    let mail = ["outlook", "thunderbird", "gmail", "mail", "winword", "word", "google docs"];
    if mail.iter().any(|k| low.contains(k)) {
        return "polite, clear, professional tone";
    }
    let code = [
        "code",
        "cursor",
        "windowsterminal",
        "powershell",
        "cmd",
        "pycharm",
        "rider",
        "terminal",
    ];
    if code.iter().any(|k| low.contains(k)) {
        return "technical precision; preserve code identifiers, flags, and English technical terms verbatim";
    }
    ""
}

pub(super) fn clipboard_set_raw(text: &str) -> Result<(), String> {
    let v = ps_file(COPY_PS, &json!({"text": text}), 15.0);
    if truthy(v.get("ok")) {
        Ok(())
    } else {
        Err("Could not open Windows clipboard.".to_string())
    }
}

/// `_transform_selection` with injectable clipboard, hotkey, typing and LLM so
/// tests never touch the real clipboard, keyboard or network.
pub(super) fn transform_selection_core<R, W, H, T, L>(
    instruction: &str,
    active_app: Option<&str>,
    mut read_clip: R,
    mut write_clip: W,
    mut hotkey: H,
    mut send_type: T,
    mut llm: L,
) -> Value
where
    R: FnMut() -> Result<String, String>,
    W: FnMut(&str) -> Result<(), String>,
    H: FnMut(&str) -> Value,
    T: FnMut(&str) -> Value,
    L: FnMut(&str) -> Value,
{
    let orig_clip = read_clip().unwrap_or_default();
    let result = (|| -> Value {
        let hk = hotkey("ctrl+c");
        if hk.get("error").is_some() {
            return hk;
        }
        std::thread::sleep(Duration::from_millis(90));
        let selected = match read_clip() {
            Ok(s) => s.trim().to_string(),
            Err(e) => {
                return json!({"error": format!("Could not read selected text from clipboard: {e}")})
            }
        };
        if selected.is_empty() {
            return json!({"error": "No text selected (clipboard unchanged). Highlight text first."});
        }
        if is_secret_clip(&selected) {
            return json!({
                "refused": true,
                "layer": "secrets",
                "reason": "Selected text looks like a secret/credential; refused to send to LLM.",
            });
        }
        let norm_inst = {
            let t = instruction.trim();
            if t.is_empty() { "fix_grammar".to_string() } else { t.to_string() }
        };
        let mut prompt = transform_prompt(&norm_inst);
        let app_ctx = match active_app {
            Some(a) => a.to_string(),
            None => {
                let (p, t) = passive_context();
                format!("{p} {t}").trim().to_string()
            }
        };
        let tone = infer_app_tone(&app_ctx);
        let lower = norm_inst.to_lowercase();
        if !tone.is_empty() && (lower == "fix_grammar" || lower == "shorter") {
            prompt = format!("{prompt} Context tone: {tone}.");
        }
        let input_text: String = selected.chars().take(4000).collect();
        let out = llm(&format!("{prompt}\n\n---\n{input_text}"));
        let out_text = py_or_empty(out.get("text")).trim().to_string();
        if out.get("error").is_some() || out_text.is_empty() {
            let err_msg = if let Some(e) = out.get("error") {
                let s = py_or_empty(Some(e));
                if s.is_empty() { "Transform returned empty text.".to_string() } else { s }
            } else {
                "Transform failed.".to_string()
            };
            return json!({"error": err_msg});
        }
        let tp = send_type(&out_text);
        if tp.get("error").is_some() {
            return tp;
        }
        let mut res = json!({
            "status": "ok",
            "op": "transform_selection",
            "instruction": norm_inst,
            "input_chars": selected.chars().count(),
            "output_chars": out_text.chars().count(),
            "preview": cap_chars(&out_text, 120),
        });
        if !tone.is_empty() {
            res["tone"] = json!(tone);
        }
        res
    })();
    if !orig_clip.is_empty() {
        let _ = write_clip(&orig_clip);
    }
    result
}

pub(super) fn transform_selection_result(instruction: &str) -> Value {
    transform_selection_core(
        instruction,
        None,
        super::screen::clipboard_read_raw,
        clipboard_set_raw,
        |keys| hotkey_send(keys),
        |text| type_text(text),
        |prompt| {
            super::vision_grounding::generate_multimodal(
                vec![json!({"text": prompt})],
                0.2,
                256,
                "",
                20,
            )
        },
    )
}

pub(super) const REGION_JPEG_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class HarkRegionDpi {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public static void Init() {
    try { SetProcessDpiAwarenessContext(new IntPtr(-4)); } catch {}
    try { SetProcessDPIAware(); } catch {}
  }
}
"@
[HarkRegionDpi]::Init()
$left = [int]$cfg.left
$top = [int]$cfg.top
$w = [Math]::Max(1, [int]$cfg.right - $left)
$h = [Math]::Max(1, [int]$cfg.bottom - $top)
$maxW = [int]$cfg.max_width
$img = $null
$ms = $null
try {
  $img = [System.Drawing.Bitmap]::new($w, $h)
  $g = [System.Drawing.Graphics]::FromImage($img)
  try {
    $g.CopyFromScreen($left, $top, 0, 0, [System.Drawing.Size]::new($w, $h))
  } finally {
    $g.Dispose()
  }
  if ($maxW -gt 0 -and $w -gt $maxW) {
    $newW = $maxW
    $newH = [Math]::Max(1, [Math]::Floor($h * ($maxW / [double]$w)))
    $dst = [System.Drawing.Bitmap]::new($newW, $newH)
    $gd = [System.Drawing.Graphics]::FromImage($dst)
    try {
      $gd.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
      $gd.DrawImage($img, 0, 0, $newW, $newH)
    } finally {
      $gd.Dispose()
    }
    $img.Dispose()
    $img = $dst
    $w = $newW
    $h = $newH
  }
  $codec = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' } | Select-Object -First 1
  $ep = [System.Drawing.Imaging.EncoderParameters]::new(1)
  $ep.Param[0] = [System.Drawing.Imaging.EncoderParameter]::new([System.Drawing.Imaging.Encoder]::Quality, [long]85)
  $ms = [System.IO.MemoryStream]::new()
  $img.Save($ms, $codec, $ep)
  $b64 = [Convert]::ToBase64String($ms.ToArray())
  @{ ok = $true; width = $w; height = $h; b64 = $b64 } | ConvertTo-Json -Compress
} catch {
  @{ error = $_.Exception.Message } | ConvertTo-Json -Compress
} finally {
  if ($null -ne $ms) { $ms.Dispose() }
  if ($null -ne $img) { $img.Dispose() }
}
"#;

pub(super) fn capture_region_jpeg(rect: &[i64; 4]) -> Result<Vec<u8>, String> {
    let v = ps_file(
        REGION_JPEG_PS,
        &json!({
            "left": rect[0],
            "top": rect[1],
            "right": rect[2],
            "bottom": rect[3],
            "max_width": 1600,
        }),
        25.0,
    );
    if !truthy(v.get("ok")) {
        let msg = py_or_empty(v.get("error"));
        return Err(if msg.is_empty() { "No screenshot backend available.".to_string() } else { msg });
    }
    let b64 = py_or_empty(v.get("b64"));
    if b64.is_empty() {
        return Err("Region capture returned no image bytes.".to_string());
    }
    crate::audio::bytes_from_base64(&b64).map_err(|e| e.to_string())
}

pub(super) fn normalize_ocr_rect(rect: [i64; 4]) -> Result<[i64; 4], Value> {
    let left = rect[0].min(rect[2]);
    let right = rect[0].max(rect[2]);
    let top = rect[1].min(rect[3]);
    let bottom = rect[1].max(rect[3]);
    if (right - left) < 16 || (bottom - top) < 16 {
        return Err(json!({"error": "Selected region is too small (minimum 16x16 pixels)."}));
    }
    Ok([left.max(0), top.max(0), right, bottom])
}

pub(super) fn region_ocr_core<C, L>(rect: [i64; 4], question: &str, mut capture: C, mut llm: L) -> Value
where
    C: FnMut([i64; 4]) -> Result<Vec<u8>, String>,
    L: FnMut(&str, &str) -> Value,
{
    let clamped = match normalize_ocr_rect(rect) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let raw = match capture(clamped) {
        Ok(b) => b,
        Err(e) => return json!({"error": format!("Region capture failed: {e}")}),
    };
    let b64 = crate::audio::base64_from_bytes(&raw);
    let prompt = if question.trim().is_empty() {
        "Extract all visible text from this screen region accurately, preserving layout. Return ONLY the extracted text.".to_string()
    } else {
        question.trim().to_string()
    };
    let out = llm(&b64, &prompt);
    if out.get("error").is_some() {
        let err = py_or_empty(out.get("error"));
        return json!({"error": if err.is_empty() { "Region OCR failed.".to_string() } else { err }});
    }
    let text = py_or_empty(out.get("text")).trim().to_string();
    json!({
        "status": "ok",
        "op": "region_ocr",
        "rect": clamped.to_vec(),
        "text": text,
        "bytes": raw.len(),
    })
}

pub(super) fn region_ocr_result(rect: [i64; 4], question: &str) -> Value {
    region_ocr_core(
        rect,
        question,
        |rect| capture_region_jpeg(&rect),
        |b64, prompt| {
            super::vision_grounding::generate_multimodal(
                vec![
                    json!({"inlineData": {"mimeType": "image/jpeg", "data": b64}}),
                    json!({"text": prompt}),
                ],
                0.2,
                256,
                "",
                20,
            )
        },
    )
}

/// Parse `'x1,y1,x2,y2|optional question'` the way win_system.region_ocr does.
pub(super) fn parse_ocr_spec(spec: &str) -> Result<([i64; 4], String), Value> {
    let (rect_part, q_part) = match spec.split_once('|') {
        Some((r, q)) => (r, q),
        None => (spec, ""),
    };
    let mut nums: Vec<i64> = Vec::new();
    for chunk in rect_part.split(',') {
        let t = chunk.trim();
        let digits = t.strip_prefix('-').unwrap_or(t);
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(n) = t.parse::<i64>() {
                nums.push(n);
            }
        }
    }
    if nums.len() != 4 {
        return Err(json!({"error": "region_ocr requires 'x1,y1,x2,y2' (optional '|question')."}));
    }
    Ok(([nums[0], nums[1], nums[2], nums[3]], q_part.trim().to_string()))
}

pub(super) fn region_ocr_with_copy(rect: [i64; 4], question: &str) -> Value {
    let mut res = region_ocr_result(rect, question);
    if res.get("status").and_then(|v| v.as_str()) == Some("ok") {
        let text = py_or_empty(res.get("text"));
        if !text.is_empty() && !is_secret_clip(&text) {
            if clipboard_set_raw(&text).is_ok() {
                let _ = super::screen::record_clipboard_at(
                    &super::screen::default_clip_history_path(),
                    &text,
                );
                res["copied"] = json!(true);
            }
        }
    }
    res
}

pub(super) fn clamp_duration(seconds: &Value) -> f64 {
    let val = match seconds {
        Value::Number(n) => n.as_f64().unwrap_or(8.0),
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(8.0),
        Value::Bool(b) => if *b { 1.0 } else { 0.0 },
        _ => 8.0,
    };
    let v = if val.is_nan() { 8.0 } else { val };
    v.clamp(1.0, 60.0)
}

pub(super) fn capture_system_audio(seconds: &Value, target: &Path) -> Value {
    let dur = clamp_duration(seconds);
    if !cfg!(windows) {
        return json!({"error": "System audio loopback is only supported on Windows."});
    }
    for dev_name in ["virtual-audio-capturer", "Stereo Mix (Realtek(R) Audio)"] {
        let _ = std::fs::remove_file(target);
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-y",
            "-f",
            "dshow",
            "-i",
            &format!("audio={dev_name}"),
            "-t",
            &format!("{dur:.1}"),
            "-ar",
            "16000",
            "-ac",
            "1",
        ])
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => continue,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs_f64(dur + 10.0);
        let mut timed_out = false;
        let mut status_ok = false;
        loop {
            match child.try_wait() {
                Ok(Some(st)) => {
                    status_ok = st.success();
                    break;
                }
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        timed_out = true;
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
        if timed_out {
            continue;
        }
        let size = std::fs::metadata(target).map(|m| m.len()).unwrap_or(0);
        if status_ok && size > 100 {
            return json!({
                "status": "ok",
                "path": target.display().to_string(),
                "seconds": dur,
                "backend": format!("ffmpeg:{dev_name}"),
                "bytes": size,
            });
        }
    }
    json!({
        "error": "No Windows WASAPI loopback backend available.",
        "hint": "Install 'pip install sounddevice numpy' (WASAPI loopback) or enable Stereo Mix with ffmpeg.",
    })
}

pub(super) fn summarize_system_audio(wav_path: &str, prompt: &str) -> Value {
    let p = Path::new(wav_path);
    if !p.is_file() {
        return json!({"error": format!("Audio file not found: {}", p.display())});
    }
    let bytes = match std::fs::read(p) {
        Ok(b) => b,
        Err(e) => return json!({"error": format!("Could not read audio file: {e}")}),
    };
    let audio_b64 = crate::audio::base64_from_bytes(&bytes);
    let instruction = if prompt.trim().is_empty() {
        "Listen to this computer audio clip and summarize what is being said concisely in Thai.".to_string()
    } else {
        prompt.trim().to_string()
    };
    let out = super::vision_grounding::generate_multimodal(
        vec![
            json!({"inlineData": {"mimeType": "audio/wav", "data": audio_b64}}),
            json!({"text": instruction}),
        ],
        0.2,
        512,
        "",
        25,
    );
    if let Some(e) = out.get("error") {
        return json!({"error": py_or_empty(Some(e))});
    }
    json!({
        "status": "ok",
        "model": py_or_empty(out.get("model")),
        "summary": py_or_empty(out.get("text")).trim().to_string(),
    })
}

pub(super) fn listen_and_summarize_core<C, S>(seconds: &Value, prompt: &str, mut capture: C, mut summarize: S) -> Value
where
    C: FnMut(&Value) -> Value,
    S: FnMut(&str, &str) -> Value,
{
    let cap = capture(seconds);
    if cap.get("error").is_some() {
        return cap;
    }
    let wav_path = py_or_empty(cap.get("path"));
    let res = summarize(&wav_path, prompt);
    if res.get("error").is_some() {
        return res;
    }
    json!({
        "status": "ok",
        "op": "listen_audio",
        "seconds": cap.get("seconds").cloned().unwrap_or(Value::Null),
        "backend": py_or_empty(cap.get("backend")),
        "summary": py_or_empty(res.get("summary")),
        "model": py_or_empty(res.get("model")),
    })
}

pub(super) fn listen_audio_result(seconds: &Value, prompt: &str) -> Value {
    let target = std::env::temp_dir().join(format!("hark_sys_audio_{}.wav", std::process::id()));
    let target_c = target.clone();
    let res = listen_and_summarize_core(
        seconds,
        prompt,
        |sec| capture_system_audio(sec, &target_c),
        |path, p| summarize_system_audio(path, p),
    );
    let _ = std::fs::remove_file(&target);
    res
}

pub(super) const JPEG_FROM_PNG_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
Add-Type -AssemblyName System.Drawing
try {
  $img = [System.Drawing.Image]::FromFile([string]$cfg.src)
  try {
    $codec = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' } | Select-Object -First 1
    $ep = [System.Drawing.Imaging.EncoderParameters]::new(1)
    $ep.Param[0] = [System.Drawing.Imaging.EncoderParameter]::new([System.Drawing.Imaging.Encoder]::Quality, [long]$cfg.quality)
    $img.Save([string]$cfg.out, $codec, $ep)
    @{ ok = $true } | ConvertTo-Json -Compress
  } finally {
    $img.Dispose()
  }
} catch {
  @{ error = $_.Exception.Message } | ConvertTo-Json -Compress
}
"#;

pub(super) fn screenshot_mode(raw: &str) -> &'static str {
    match raw.trim().to_lowercase().as_str() {
        "window" => "window",
        "cursor" => "cursor",
        _ => "desktop",
    }
}

pub(super) fn screenshot_save_result(mode: &str, out_dir: &Path) -> Value {
    let norm_mode = screenshot_mode(mode);
    let cap = super::look::screen_capture_result(norm_mode, 1280);
    if let Some(err) = cap.get("error") {
        let msg = err.as_str().map(|s| s.to_string()).unwrap_or_else(|| err.to_string());
        return json!({"error": msg});
    }
    let src = py_or_empty(cap.get("path"));
    if src.is_empty() || !Path::new(&src).is_file() {
        return json!({"error": "Screenshot capture failed."});
    }
    let stamp: String = super::screen::local_stamp(true)
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    let name = if stamp.len() >= 14 {
        format!("hark-{}-{}.jpg", &stamp[..8], &stamp[8..14])
    } else {
        format!("hark-{stamp}.jpg")
    };
    if let Err(e) = std::fs::create_dir_all(out_dir) {
        let _ = std::fs::remove_file(&src);
        return json!({"error": format!("Could not create screenshot folder: {e}")});
    }
    let dest = out_dir.join(name);
    let converted = ps_file(
        JPEG_FROM_PNG_PS,
        &json!({
            "src": src,
            "out": dest.to_string_lossy(),
            "quality": 75,
        }),
        20.0,
    );
    let _ = std::fs::remove_file(&src);
    if converted.get("ok").is_none() {
        let detail = if converted.get("error").is_some() {
            py_or_empty(converted.get("error"))
        } else {
            "no result from JPEG encoder".to_string()
        };
        return json!({"error": format!("Could not encode screenshot JPEG: {detail}")});
    }
    let bytes = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    json!({
        "status": "ok",
        "op": "screenshot_save",
        "path": dest.to_string_lossy(),
        "bytes": bytes,
        "mode": norm_mode,
    })
}

pub(super) fn system_action(args: &Value) -> Result<Value, String> {
    let op_original = first_truthy_str(args, &["op", "kind", "media_action"]);
    let raw = op_original.trim().to_lowercase();
    if matches!(raw.as_str(), "volume_down" | "volume_up") && args.get("value").map(|v| v.is_null()).unwrap_or(true) {
        let mut m = json!({ "media_action": raw });
        if let Some(steps) = args.get("steps").or_else(|| args.get("amount")) {
            m["steps"] = steps.clone();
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

// ---------------------------------------------------------------------------
// chain
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// visual grounding (hark.tools.visual_grounding)
// ---------------------------------------------------------------------------

