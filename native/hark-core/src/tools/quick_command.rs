//! Zero-token (<1ms) offline Thai+English deterministic quick-command router.
//!
//! Ported and upgraded from legacy `hark/tools/quick_command.py`. Maps unambiguous
//! desktop/window/system/media commands directly to `act` tool args without an LLM round-trip.

use serde_json::{json, Value};

/// Maps deterministic Thai or English desktop commands to `act` tool arguments in <1ms.
pub fn parse_quick_command(text: &str) -> Option<Value> {
    let raw: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if raw.is_empty() || raw.chars().count() > 220 {
        return None;
    }
    let lo = raw.to_lowercase();

    // --- Window snap / layout ---
    for side in ["left", "right", "top", "bottom"] {
        let snap_prefix = format!("snap {side}");
        if lo == snap_prefix || lo == side {
            return Some(json!({"action": "window", "op": format!("snap_{side}"), "target": ""}));
        }
        if let Some(rest) = strip_prefix_ci(&raw, &format!("{snap_prefix} ")) {
            return Some(json!({"action": "window", "op": format!("snap_{side}"), "target": rest.trim()}));
        }
        if let Some(rest) = strip_prefix_ci(&raw, &format!("{side} ")) {
            return Some(json!({"action": "window", "op": format!("snap_{side}"), "target": rest.trim()}));
        }
    }

    for (th, side) in [("ซ้าย", "left"), ("ขวา", "right"), ("บน", "top"), ("ล่าง", "bottom")] {
        let cmd = format!("จัด{th}");
        if raw == cmd {
            return Some(json!({"action": "window", "op": format!("snap_{side}"), "target": ""}));
        }
        if let Some(rest) = raw.strip_prefix(&format!("{cmd} ")) {
            return Some(json!({"action": "window", "op": format!("snap_{side}"), "target": rest.trim()}));
        }
    }

    for op in ["center", "max", "maximize", "min", "minimize", "restore", "pin", "unpin"] {
        if lo == op {
            return Some(json!({"action": "window", "op": op, "target": ""}));
        }
        if let Some(rest) = strip_prefix_ci(&raw, &format!("{op} ")) {
            return Some(json!({"action": "window", "op": op, "target": rest.trim()}));
        }
    }

    for (th, op) in [
        ("ปักหมุด", "pin"),
        ("เลิกปักหมุด", "unpin"),
        ("ขยายเต็มจอ", "max"),
        ("ย่อหน้าต่าง", "min"),
        ("ปิดหน้าต่าง", "close"),
    ] {
        if raw == th {
            return Some(json!({"action": "window", "op": op, "target": ""}));
        }
        if let Some(rest) = raw.strip_prefix(&format!("{th} ")) {
            return Some(json!({"action": "window", "op": op, "target": rest.trim()}));
        }
    }

    // Opacity: `opacity 80 [app]` / `โปร่งใส 80 [app]`
    for prefix in ["opacity ", "alpha ", "transparent ", "โปร่งใส "] {
        if let Some(rest) = strip_prefix_ci(&raw, prefix) {
            let mut parts = rest.splitn(2, ' ');
            if let Some(num_str) = parts.next() {
                if let Ok(val) = num_str.trim_end_matches('%').parse::<i64>() {
                    if (0..=100).contains(&val) {
                        let target = parts.next().unwrap_or("").trim();
                        return Some(json!({
                            "action": "window",
                            "op": "opacity",
                            "value": val,
                            "target": target
                        }));
                    }
                }
            }
        }
    }

    // Tile pair: `tile a, b` / `split a+b` / `แบ่งจอ a, b`
    for prefix in ["tile ", "split ", "แบ่งจอ "] {
        if let Some(rest) = strip_prefix_ci(&raw, prefix) {
            if rest.contains(',') || rest.contains('+') || rest.contains('|') {
                return Some(json!({"action": "window", "op": "tile_pair", "target": rest.trim()}));
            }
        }
    }

    // Virtual desktop
    match lo.as_str() {
        "desktop left" => return Some(json!({"action": "window", "op": "desktop_left"})),
        "desktop right" => return Some(json!({"action": "window", "op": "desktop_right"})),
        "desktop new" => return Some(json!({"action": "window", "op": "desktop_new"})),
        "workspaces" | "โหมดหน้าจอ" => {
            return Some(json!({"action": "window", "op": "list_workspaces"}))
        }
        _ => {}
    }
    for prefix in ["save workspace ", "จำหน้าจอ "] {
        if let Some(rest) = strip_prefix_ci(&raw, prefix) {
            if !rest.trim().is_empty() {
                return Some(json!({"action": "window", "op": "save_workspace", "target": rest.trim()}));
            }
        }
    }
    for prefix in ["load workspace ", "เปิดโหมด "] {
        if let Some(rest) = strip_prefix_ci(&raw, prefix) {
            if !rest.trim().is_empty() {
                return Some(json!({"action": "window", "op": "load_workspace", "target": rest.trim()}));
            }
        }
    }

    // --- System controls ---
    for prefix in ["vol ", "volume ", "ปรับเสียง ", "เสียง "] {
        if let Some(rest) = strip_prefix_ci(&raw, prefix) {
            if let Ok(val) = rest.trim().trim_end_matches('%').parse::<i64>() {
                if (0..=100).contains(&val) {
                    return Some(json!({"action": "system", "op": "volume", "value": val}));
                }
            }
        }
    }
    for prefix in ["brightness ", "ปรับแสง ", "แสง "] {
        if let Some(rest) = strip_prefix_ci(&raw, prefix) {
            if let Ok(val) = rest.trim().trim_end_matches('%').parse::<i64>() {
                if (0..=100).contains(&val) {
                    return Some(json!({"action": "system", "op": "brightness", "value": val}));
                }
            }
        }
    }

    match lo.as_str() {
        "mute" | "ปิดเสียง" => return Some(json!({"action": "system", "op": "mute"})),
        "unmute" | "เปิดเสียง" => return Some(json!({"action": "system", "op": "unmute"})),
        "dark mode" | "darkmode" | "dark" | "โหมดมืด" => {
            return Some(json!({"action": "system", "op": "dark_mode", "value": "toggle"}))
        }
        "dnd" | "do not disturb" | "ห้ามรบกวน" => {
            return Some(json!({"action": "system", "op": "dnd", "value": "toggle"}))
        }
        "lock" | "ล็อกหน้าจอ" | "ล็อคหน้าจอ" => {
            return Some(json!({"action": "system", "op": "lock"}))
        }
        "battery" | "แบต" | "แบตเตอรี่" | "แบตเท่าไหร่" => {
            return Some(json!({"action": "system", "op": "battery"}))
        }
        "network" | "wifi" | "เน็ต" | "เช็กเน็ต" => {
            return Some(json!({"action": "system", "op": "network"}))
        }
        "brief" | "สรุปสถานะ" => return Some(json!({"action": "system", "op": "brief"})),
        "screenshot" | "แคปจอ" => {
            return Some(json!({"action": "system", "op": "screenshot_save", "value": "desktop"}))
        }
        "screenshot window" | "แคปจอ window" => {
            return Some(json!({"action": "system", "op": "screenshot_save", "value": "window"}))
        }
        "screenshot desktop" | "แคปจอ desktop" => {
            return Some(json!({"action": "system", "op": "screenshot_save", "value": "desktop"}))
        }
        "screenshot cursor" | "แคปจอ cursor" => {
            return Some(json!({"action": "system", "op": "screenshot_save", "value": "cursor"}))
        }
        // --- Inline selected-text transform ---
        "fix grammar" | "แก้คำ" | "แก้คำผิด" => {
            return Some(json!({"action": "system", "op": "transform_selection", "value": "fix_grammar"}))
        }
        "translate en" | "แปลอังกฤษ" => {
            return Some(json!({"action": "system", "op": "transform_selection", "value": "translate_en"}))
        }
        "translate th" | "แปลไทย" => {
            return Some(json!({"action": "system", "op": "transform_selection", "value": "translate_th"}))
        }
        "summarize selection" | "สรุปข้อความ" => {
            return Some(json!({"action": "system", "op": "transform_selection", "value": "summarize"}))
        }
        // --- Media controls ---
        "play" | "เล่นเพลง" => return Some(json!({"action": "media", "target": "play"})),
        "pause" | "หยุดเพลง" => return Some(json!({"action": "media", "target": "pause"})),
        "play pause" | "หยุดชั่วคราว" => {
            return Some(json!({"action": "media", "media_action": "play_pause"}))
        }
        "next" | "เพลงถัดไป" => return Some(json!({"action": "media", "target": "next"})),
        "prev" | "previous" | "เพลงก่อนหน้า" => {
            return Some(json!({"action": "media", "target": "prev"}))
        }
        // --- Free-hand scrolling & navigation (Skydive/Freefall QoL, 0 tokens) ---
        "scroll down" | "เลื่อนลง" => {
            return Some(json!({"action": "scroll", "direction": "down", "amount": 5}))
        }
        "scroll up" | "เลื่อนขึ้น" => {
            return Some(json!({"action": "scroll", "direction": "up", "amount": 5}))
        }
        "page down" | "เลื่อนลงเยอะๆ" | "หน้าถัดไป" => {
            return Some(json!({"action": "hotkey", "keys": "pagedown"}))
        }
        "page up" | "เลื่อนขึ้นเยอะๆ" | "หน้าก่อนหน้า" => {
            return Some(json!({"action": "hotkey", "keys": "pageup"}))
        }
        "scroll top" | "เลื่อนสุดบน" | "ขึ้นบนสุด" => {
            return Some(json!({"action": "hotkey", "keys": "home"}))
        }
        "scroll bottom" | "เลื่อนสุดล่าง" | "ลงล่างสุด" => {
            return Some(json!({"action": "hotkey", "keys": "end"}))
        }
        // --- Free-hand YouTube / browser shortcuts ---
        "fullscreen" | "เต็มจอ" | "เปิดเต็มจอ" => {
            return Some(json!({"action": "hotkey", "keys": "f"}))
        }
        "exit fullscreen" | "ออกจากเต็มจอ" | "กด esc" => {
            return Some(json!({"action": "hotkey", "keys": "escape"}))
        }
        "skip 10" | "forward 10" | "ข้าม 10 วิ" | "ข้ามสิบวิ" => {
            return Some(json!({"action": "hotkey", "keys": "l"}))
        }
        "rewind 10" | "back 10" | "ย้อน 10 วิ" | "ย้อนสิบวิ" => {
            return Some(json!({"action": "hotkey", "keys": "j"}))
        }
        "new tab" | "แท็บใหม่" | "เปิดแท็บใหม่" => {
            return Some(json!({"action": "hotkey", "keys": "ctrl+t"}))
        }
        "close tab" | "ปิดแท็บ" => {
            return Some(json!({"action": "hotkey", "keys": "ctrl+w"}))
        }
        "next tab" | "สลับแท็บ" | "แท็บถัดไป" => {
            return Some(json!({"action": "hotkey", "keys": "ctrl+tab"}))
        }
        "prev tab" | "previous tab" | "แท็บก่อนหน้า" => {
            return Some(json!({"action": "hotkey", "keys": "ctrl+shift+tab"}))
        }
        "go back" | "ย้อนกลับหน้า" => {
            return Some(json!({"action": "hotkey", "keys": "alt+left"}))
        }
        "go forward" | "ไปหน้าถัดไป" => {
            return Some(json!({"action": "hotkey", "keys": "alt+right"}))
        }
        "refresh" | "reload" | "รีเฟรช" | "รีโหลด" => {
            return Some(json!({"action": "hotkey", "keys": "ctrl+r"}))
        }
        // --- Free-hand edit / zoom / confirm ---
        "copy" | "ก๊อปปี้" | "คัดลอก" => {
            return Some(json!({"action": "hotkey", "keys": "ctrl+c"}))
        }
        "paste" | "วาง" => return Some(json!({"action": "hotkey", "keys": "ctrl+v"})),
        "undo" | "ย้อนกลับคำสั่ง" => {
            return Some(json!({"action": "hotkey", "keys": "ctrl+z"}))
        }
        "press enter" | "กด enter" | "ส่งเลย" => {
            return Some(json!({"action": "hotkey", "keys": "enter"}))
        }
        "zoom in" | "ซูมเข้า" => return Some(json!({"action": "hotkey", "keys": "ctrl+="})),
        "zoom out" | "ซูมออก" => return Some(json!({"action": "hotkey", "keys": "ctrl+-"})),
        _ => {}
    }

    // --- Quick capture ---
    for prefix in ["capture ", "จด ", "บันทึก "] {
        if let Some(rest) = strip_prefix_ci(&raw, prefix) {
            if !rest.trim().is_empty() {
                return Some(json!({"action": "system", "op": "capture", "value": rest.trim()}));
            }
        }
    }

    None
}

/// Attempts to parse and immediately execute a deterministic quick command (0 LLM tokens).
/// Returns `None` if `text` is not a quick command (caller should route to LLM/Live).
pub fn try_execute_quick_command(text: &str) -> Option<Value> {
    let args = parse_quick_command(text)?;
    match super::dispatch("act", &args) {
        Ok(mut result) => {
            if let Some(entry) = crate::receipt::record("act", &args, &result) {
                if let Some(obj) = result.as_object_mut() {
                    obj.insert("_receipt".to_string(), entry);
                }
            }
            Some(json!({
                "matched": true,
                "zero_token": true,
                "args": args,
                "result": result,
            }))
        }
        Err(err) => Some(json!({
            "matched": true,
            "zero_token": true,
            "args": args,
            "error": err,
        })),
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let p_chars: Vec<char> = prefix.chars().collect();
    let s_chars: Vec<(usize, char)> = s.char_indices().collect();
    if s_chars.len() < p_chars.len() {
        return None;
    }
    for (i, pc) in p_chars.iter().enumerate() {
        let sc = s_chars[i].1;
        if sc.to_lowercase().to_string() != pc.to_lowercase().to_string() {
            return None;
        }
    }
    let byte_end = if s_chars.len() == p_chars.len() {
        s.len()
    } else {
        s_chars[p_chars.len()].0
    };
    Some(&s[byte_end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_thai_and_english_window_and_system_commands() {
        assert_eq!(
            parse_quick_command("จัดซ้าย Chrome"),
            Some(json!({"action": "window", "op": "snap_left", "target": "Chrome"}))
        );
        assert_eq!(
            parse_quick_command("snap right VS Code"),
            Some(json!({"action": "window", "op": "snap_right", "target": "VS Code"}))
        );
        assert_eq!(
            parse_quick_command("ปรับเสียง 50%"),
            Some(json!({"action": "system", "op": "volume", "value": 50}))
        );
        assert_eq!(
            parse_quick_command("ปิดเสียง"),
            Some(json!({"action": "system", "op": "mute"}))
        );
        assert_eq!(
            parse_quick_command("โหมดมืด"),
            Some(json!({"action": "system", "op": "dark_mode", "value": "toggle"}))
        );
        assert_eq!(
            parse_quick_command("เพลงถัดไป"),
            Some(json!({"action": "media", "target": "next"}))
        );
        assert_eq!(
            parse_quick_command("จด ซื้อกาแฟพรุ่งนี้"),
            Some(json!({"action": "system", "op": "capture", "value": "ซื้อกาแฟพรุ่งนี้"}))
        );
        assert_eq!(
            parse_quick_command("แบ่งจอ Chrome, Code"),
            Some(json!({"action": "window", "op": "tile_pair", "target": "Chrome, Code"}))
        );
        // Free-hand QoL commands
        assert_eq!(
            parse_quick_command("เลื่อนลง"),
            Some(json!({"action": "scroll", "direction": "down", "amount": 5}))
        );
        assert_eq!(
            parse_quick_command("เต็มจอ"),
            Some(json!({"action": "hotkey", "keys": "f"}))
        );
        assert_eq!(
            parse_quick_command("ข้าม 10 วิ"),
            Some(json!({"action": "hotkey", "keys": "l"}))
        );
        assert_eq!(
            parse_quick_command("ปิดแท็บ"),
            Some(json!({"action": "hotkey", "keys": "ctrl+w"}))
        );
        assert_eq!(
            parse_quick_command("ส่งเลย"),
            Some(json!({"action": "hotkey", "keys": "enter"}))
        );
    }

    #[test]
    fn rejects_open_ended_conversation_sentences() {
        assert_eq!(parse_quick_command("ช่วยสรุปข่าว AI วันนี้ให้หน่อย"), None);
        assert_eq!(parse_quick_command("เปิด YouTube แล้วค้นหาเพลงชิลๆ"), None);
        assert_eq!(parse_quick_command(""), None);
    }
}
