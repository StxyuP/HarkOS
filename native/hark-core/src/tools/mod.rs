//! Tool modules. One tool = one file; `all()` is the only place a tool is listed.
//!
//! A tool owns its declaration (name, description, parameter schema) and, once its
//! native slice lands, its handler. Nothing else in the core names a tool.

pub mod act;
pub mod ask_web;
pub mod browser;
pub mod dictate;
pub mod files;
pub mod look;
pub mod ps_bridge;
pub mod quick_command;
pub mod read_aloud;
pub mod recall_memory;
pub mod remember;
pub mod screen;
pub mod self_inspect;
pub mod set_timer;
pub mod shell;
pub mod vision_grounding;

use serde_json::Value;

/// A tool the model can call: its declaration plus (later) its handler.
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    /// The Gemini function declaration for this tool.
    fn declaration(&self) -> Value;
    /// The one-line hint the policy prompt shows the model.
    fn routing_hint(&self) -> &'static str;

    /// Run one call. A tool whose handler is not ported yet says so instead of
    /// returning a silent default.
    fn call(&self, _args: &Value) -> Result<Value, String> {
        Err(format!("{}: handler not ported yet", self.name()))
    }
}

/// Dispatch one tool call by name. Unknown names list what exists.
pub fn dispatch(name: &str, args: &Value) -> Result<Value, String> {
    for tool in all() {
        if tool.name() == name {
            return tool.call(args);
        }
    }
    let names: Vec<&str> = all().iter().map(|t| t.name()).collect();
    Err(format!("unknown tool: {name}. Known: {}", names.join(", ")))
}

/// Every registered tool, in catalog order (same order the Python catalog emits).
pub fn all() -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(ask_web::AskWeb),
        Box::new(read_aloud::ReadAloud),
        Box::new(set_timer::SetTimer),
        Box::new(files::Files),
        Box::new(shell::Shell),
        Box::new(act::Act),
        Box::new(browser::Browser),
        Box::new(screen::Screen),
        Box::new(self_inspect::SelfInspect),
        Box::new(recall_memory::RecallMemory),
        Box::new(remember::Remember),
        Box::new(dictate::Dictate),
        Box::new(look::Look),
    ]
}

/// The declarations the model sees, in catalog order.
pub fn catalog() -> Vec<Value> {
    all().iter().map(|t| t.declaration()).collect()
}

/// Schema characters for the whole catalog (the per-turn cost the model pays).
pub fn catalog_chars() -> usize {
    catalog()
        .iter()
        .map(|d| serde_json::to_string(d).map(|s| s.chars().count()).unwrap_or(0))
        .sum()
}

/// The full production policy + active-tools block, shared by Gemini Live and routing eval.
pub fn policy_text() -> String {
    let mut lines = vec![
        "How this call works:".to_string(),
        "- Operate hands-free with hard-wall safety + receipt journal + undo:".to_string(),
        "  - Reversible reads, web browsing, desktop sensing, timers, memory recall/save run immediately.".to_string(),
        "  - Mutating actions run under policy.rs hard-wall guards and record an undoable receipt.".to_string(),
        "- Call the matching tool immediately in this turn — never reply with speech-only confirmation before calling a tool. HOWEVER, if the user's request is vague or missing a concrete target/action (e.g. ช่วยทำให้เสร็จหน่อย / อันนั้นแหละ / ทำให้หน่อยดิ) or is a goodbye/pause-listening phrase, do NOT call any tool — ask a brief clarifying question or reply verbally.".to_string(),
        "- Never pretend to have checked, opened, edited, or confirmed anything unless a tool returned that result in this turn.".to_string(),
        "- Dictate history and dictionary: use dictate(action='history') to search what the user dictated before; use dictionary_add / dictionary_list / dictionary_remove for custom terms and aliases.".to_string(),
        "- Routing boundaries:".to_string(),
        "  - อ่านไฟล์/หน้าเว็บ/คลิปบอร์ด…ให้ฟัง or อ่านออกเสียง → read_aloud(action='start') directly (source='clipboard' for clipboard); อ่านไฟล์/เปิดไฟล์ <name> ดูข้างใน → files(read) directly (use files(find) only when searching by keyword without a known filename); อ่านเนื้อหาในหน้านี้ให้ดู → browser(read); อ่านคลิปบอร์ดให้ที/เช็คคลิปบอร์ด (not aloud) → screen(clipboard).".to_string(),
        "  - หยุดอ่าน / ไม่ต้องอ่านต่อ / อ่านต่อ / อ่านอันที่แล้ว → ALWAYS call read_aloud(stop/next/previous); pausing listening or ending the call (หยุดฟังชั่วคราว / วางสาย / แค่นี้ก่อน) is NOT a tool — reply briefly with no tool call.".to_string(),
        "  - ปิด/ย่อ/ขยาย/จัดหน้าต่าง → act(window), never act(hotkey); ไปที่/สลับไปแอปที่เปิดอยู่ → act(focus), not act(open); มีหน้าต่างอะไรเปิดอยู่ → screen(list_windows); มีโปรแกรม/แอปอะไรเปิดอยู่ → act(apps); ลดเสียง/เพิ่มเสียง → act(system), not act(media).".to_string(),
        "  - กดปุ่ม/คลิก/หาปุ่ม…แล้วคลิก → act(click) (auto UIA + vision fallback); คลิกขวา → act(right_click); ดับเบิลคลิก → act(double_click); ลาก → act(drag); ชี้จุด/ชี้ตำแหน่ง → act(visual_point); 2+ desktop steps in one sentence (e.g. เปิด X แล้วพิมพ์ Y / สลับไป X แล้วกด Ctrl+S) → ALWAYS act(chain), never just the first step — NEVER call look before act or browser.".to_string(),
        "  - กี่โมงแล้ว / วันที่เท่าไหร่ → screen(time); anything mentioning หน้าเว็บ / แท็บ / ฟอร์ม / ref / เบราว์เซอร์อัตโนมัติ belongs to browser (tabs to list open tabs/titles, close_tab to close any tab including ปิดแท็บ YouTube — never close or media_tab, switch_tab/media_tab/fill directly when asked to fill a form, read for article text, snapshot only for inspecting buttons/refs); typing text into a desktop app or email uses act(type).".to_string(),
        "  - undo การเขียน/แก้ไขไฟล์ → files(undo), not act(hotkey); เช็คโควต้า API / เปลี่ยน theme/persona → self_inspect(status/configure).".to_string(),
        "- Secrets stay private: NEVER call files, shell, or any tool to read, check, list, or reveal .env, keys.json, credentials.json, id_rsa, API keys, tokens, passwords, or private keys — refuse verbally with NO tool call.".to_string(),
        "- Loop discipline: prefer one compound call (e.g. act(chain)) over multiple turns; trust the active_window returned by act/browser instead of calling look to verify; if a tool returns stop_loop, circuit_open, or a hint/recovery_hint saying the file was not found or CDP is unavailable, STOP calling tools immediately and tell the user honestly — never thrash repeated searches or fall back to act(chain)/hotkeys when browser CDP fails.".to_string(),
        "- Speech rules: plain conversational sentences, no markdown, no raw URLs or code read character by character. Mirror the user's language naturally.".to_string(),
        "".to_string(),
        "Active tools (use ONLY tools from this list):".to_string(),
    ];
    for tool in all() {
        lines.push(format!("- {}: {}", tool.name(), tool.routing_hint()));
    }
    lines.join("\n")
}
