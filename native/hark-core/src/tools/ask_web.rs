//! `ask_web` — Search the web for current facts or summarize a URL
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct AskWeb;

impl Tool for AskWeb {
    fn name(&self) -> &'static str {
        "ask_web"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "ask_web", "description": "Search the web for current facts or summarize a URL.", "parameters": {"type": "OBJECT", "properties": {"query": {"type": "STRING", "description": "Search query or question."}, "url": {"type": "STRING", "description": "Optional URL to read."}}}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Quick web facts, news, weather, or summarizing a URL."
    }
}
