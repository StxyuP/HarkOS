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

    fn routing_hint(&self) -> &'static str {
        "Inspect hark's live tools, workspace projects, quota, Brain, latency, or update allowlisted settings (turn_detection, primary_language, screen_look, voice, deep_think_voice, visual_widgets_mode)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
        if action != "status" {
            return Err(format!("self_inspect {action}: handler not ported yet"));
        }
        Ok(serde_json::json!({
            "status": "ok",
            "core": "hark-core",
            "protocol": 1,
            "tools": super::all().len(),
            "catalog_chars": super::catalog_chars(),
        }))
    }
}
