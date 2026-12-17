//! `shell` — Run shell command (read-only auto; mutating confirms)
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct Shell;

impl Tool for Shell {
    fn name(&self) -> &'static str {
        "shell"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "shell", "description": "Run shell command (read-only auto; mutating confirms).", "parameters": {"type": "OBJECT", "properties": {"command": {"type": "STRING"}, "cwd": {"type": "STRING"}, "shell": {"type": "STRING", "enum": ["powershell", "pwsh", "cmd", "exec"]}, "timeout": {"type": "INTEGER"}}, "required": ["command"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Run read-only checks/tests immediately or mutating shell commands with approval."
    }
}
