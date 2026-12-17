//! `recall_memory` — Search long-term memory (memcore or local) for user preferences, decisions, or context
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct RecallMemory;

impl Tool for RecallMemory {
    fn name(&self) -> &'static str {
        "recall_memory"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "recall_memory", "description": "Search long-term memory (memcore or local) for user preferences, decisions, or context.", "parameters": {"type": "OBJECT", "properties": {"query": {"type": "STRING", "description": "Search keywords."}}, "required": ["query"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Search long-term memory for preferences, decisions, or past facts."
    }
}
