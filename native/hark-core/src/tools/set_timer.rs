//! `set_timer` — Timer or watch(process/download)
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct SetTimer;

impl Tool for SetTimer {
    fn name(&self) -> &'static str {
        "set_timer"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "set_timer", "description": "Timer or watch(process/download).", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["set", "list", "cancel", "watch"]}, "watch": {"type": "STRING", "enum": ["process", "download"]}, "target": {"type": "STRING"}, "minutes": {"type": "INTEGER"}, "seconds": {"type": "INTEGER"}, "label": {"type": "STRING"}, "timer_id": {"type": "STRING"}}}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Timers: set (minutes/seconds), list, cancel (ยกเลิก/ยกเลิกการเตือน removes a timer — not list), watch a process or download."
    }
}
