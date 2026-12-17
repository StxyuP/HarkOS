//! `look` — See screen or clipboard image (mode=window|cursor|desktop|clipboard)
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct Look;

impl Tool for Look {
    fn name(&self) -> &'static str {
        "look"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "look", "description": "See screen or clipboard image (mode=window|cursor|desktop|clipboard). Check screen(action='window') first if vision isn't needed.", "parameters": {"type": "OBJECT", "properties": {"mode": {"type": "STRING", "enum": ["window", "cursor", "desktop", "clipboard"]}}, "required": []}}"#).expect("static declaration")
    }
}
