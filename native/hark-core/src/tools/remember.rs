//! `remember` — Save one durable fact, preference, decision, or rule to long-term memory
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct Remember;

impl Tool for Remember {
    fn name(&self) -> &'static str {
        "remember"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "remember", "description": "Save one durable fact, preference, decision, or rule to long-term memory.", "parameters": {"type": "OBJECT", "properties": {"text": {"type": "STRING", "description": "Self-contained fact."}, "type": {"type": "STRING", "enum": ["fact", "decision", "preference", "note", "lesson"]}}, "required": ["text"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Save one durable preference, decision, rule, or standing fact."
    }
}
