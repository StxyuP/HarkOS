//! `self_inspect` — Check status or safe setting
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct SelfInspect;

impl Tool for SelfInspect {
    fn name(&self) -> &'static str {
        "self_inspect"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "self_inspect", "description": "Check status or safe setting.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["status", "configure"]}, "key": {"type": "STRING"}, "value": {"type": "STRING"}}, "required": ["action"]}}"#).expect("static declaration")
    }
}
