//! `files` — Files
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct Files;

impl Tool for Files {
    fn name(&self) -> &'static str {
        "files"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "files", "description": "Files. read = show a file's text · list = one folder · find = search file NAMES only · grep = search text inside files · write/undo/mkdir/move = edits.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["read", "list", "find", "grep", "write", "undo", "mkdir", "move"]}, "path": {"type": "STRING"}, "dst": {"type": "STRING"}, "pattern": {"type": "STRING"}, "mode": {"type": "STRING", "enum": ["edit", "create", "append"]}, "old": {"type": "STRING"}, "new": {"type": "STRING"}, "edits": {"type": "ARRAY", "items": {"type": "OBJECT", "properties": {"old": {"type": "STRING"}, "new": {"type": "STRING"}, "replace_all": {"type": "BOOLEAN"}}}}, "glob": {"type": "STRING"}, "offset": {"type": "INTEGER"}, "limit": {"type": "INTEGER"}, "depth": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Workspace files. read = show a file's text (path). list = one folder. find = search file NAMES only. grep = text inside files. write/undo/mkdir/move = edits. Never speaks text aloud (read_aloud does)."
    }
}
