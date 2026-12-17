//! `screen` — Screen/OS facts: window (active), list_windows, ui (elements), clipboard, clip_history, do
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct Screen;

impl Tool for Screen {
    fn name(&self) -> &'static str {
        "screen"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "screen", "description": "Screen/OS facts: window (active), list_windows, ui (elements), clipboard, clip_history, downloads, system, time. Screenshots are look.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["window", "list_windows", "ui", "clipboard", "clip_history", "downloads", "system", "time"]}, "mode": {"type": "STRING", "enum": ["window", "cursor", "desktop", "clipboard"]}, "query": {"type": "STRING"}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Screen and OS facts: window (active), list_windows, ui (element tree), clipboard, clip_history, downloads, system doctor, time (current clock/date — always call it, you have no clock). Screenshots are look."
    }
}
