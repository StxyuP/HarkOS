//! `files` — Files
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::{json, Value};

mod mutate;
mod read_search;
mod scope;
#[cfg(test)]
mod tests;

use mutate::*;
use read_search::*;
use scope::*;

/// Read cap for one `read` call (lines), matching Python `_FILE_MAX_LINES`.
const FILE_MAX_LINES: i64 = 400;
/// Files larger than this are streamed line-numbered instead of split into a Vec.
const FILE_MAX_BYTES: u64 = 512_000;
/// Directory names never walked by list/find/grep.
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "__pycache__",
    ".venv",
    "venv",
    "dist",
    "build",
    "target",
    ".next",
    ".cache",
    ".cargo",
    ".rustup",
    ".gradle",
    ".npm",
    ".mypy_cache",
    ".pytest_cache",
    "AppData",
];

pub struct Files;

impl Tool for Files {
    fn name(&self) -> &'static str {
        "files"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "files", "description": "Workspace files: read (direct by path), list, find (by filename), grep (text in files), write (create/overwrite/edit/append), undo (last write), mkdir, move.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["read", "list", "find", "grep", "write", "undo", "mkdir", "move"]}, "path": {"type": "STRING"}, "dst": {"type": "STRING"}, "pattern": {"type": "STRING"}, "mode": {"type": "STRING", "enum": ["edit", "create", "overwrite", "append"]}, "old": {"type": "STRING"}, "new": {"type": "STRING"}, "edits": {"type": "ARRAY", "items": {"type": "OBJECT", "properties": {"old": {"type": "STRING"}, "new": {"type": "STRING"}, "replace_all": {"type": "BOOLEAN"}}}}, "glob": {"type": "STRING"}, "offset": {"type": "INTEGER"}, "limit": {"type": "INTEGER"}, "depth": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Workspace files (read, list, find, grep, write, undo, mkdir, move)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let raw_action = str_arg(args, "action").trim().to_lowercase();
        let action = if raw_action.is_empty() { "list".to_string() } else { raw_action };
        let action = if action == "edit" { "write".to_string() } else { action };
        let path = str_arg(args, "path").trim().to_string();
        match action.as_str() {
            "read" => {
                if path.is_empty() {
                    return Ok(json!({"error": "files action='read' requires path.", "code": "missing_arg"}));
                }
                let offset = int_arg(args, "offset", 1);
                let limit = int_arg(args, "limit", FILE_MAX_LINES);
                Ok(fs_read(&path, offset, limit))
            }
            "list" => {
                let depth = int_arg(args, "depth", 2);
                let offset = int_arg(args, "offset", 0);
                let include_hidden = bool_arg(args, "include_hidden", false);
                Ok(fs_list(&path, depth, include_hidden, offset))
            }
            "find" => {
                let pat = nonempty_arg(args, "pattern")
                    .or_else(|| nonempty_arg(args, "glob"))
                    .unwrap_or_default();
                let root = if !path.is_empty() { path.clone() } else { str_arg(args, "root").trim().to_string() };
                let limit = int_arg(args, "limit", 40);
                let content = bool_arg(args, "content", true);
                Ok(fs_find(&pat, &root, limit, content))
            }
            "grep" => {
                let pattern = nonempty_arg(args, "pattern")
                    .or_else(|| nonempty_arg(args, "word"))
                    .unwrap_or_default();
                let root = if !path.is_empty() { path.clone() } else { str_arg(args, "root").trim().to_string() };
                let glob = nonempty_arg(args, "glob").unwrap_or_else(|| "*".to_string());
                let ignore_case = bool_arg(args, "ignore_case", true);
                let limit = int_arg(args, "limit", 30);
                Ok(fs_grep(&pattern, &root, &glob, ignore_case, limit))
            }
            "write" => {
                if path.is_empty() {
                    return Ok(json!({"error": "files action='write' requires path.", "code": "missing_arg"}));
                }
                let raw_mode = str_arg(args, "mode");
                let mode = if raw_mode.is_empty() {
                    "edit".to_string()
                } else {
                    raw_mode.trim().to_lowercase()
                };
                let old = str_arg(args, "old");
                let new = nonempty_arg(args, "new")
                    .or_else(|| nonempty_arg(args, "content"))
                    .or_else(|| nonempty_arg(args, "text"))
                    .unwrap_or_default();
                let edits = args.get("edits").and_then(|v| v.as_array()).cloned();
                // Refuse create/append/overwrite without content so a missing arg never wipes a file.
                if (mode == "create" || mode == "append" || mode == "overwrite")
                    && new.is_empty()
                    && !edits.as_ref().map(|e| !e.is_empty()).unwrap_or(false)
                {
                    return Ok(json!({
                        "error": format!("files write mode='{mode}' requires new content."),
                        "code": "invalid_arg"
                    }));
                }
                let expected = args
                    .get("expected_digest")
                    .filter(|v| !v.is_null())
                    .map(|v| v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string()));
                Ok(fs_write(&path, &mode, &old, &new, edits.as_deref(), expected.as_deref()))
            }
            "undo" => {
                if path.is_empty() {
                    return Ok(json!({"error": "files action='undo' requires path.", "code": "missing_arg"}));
                }
                Ok(fs_undo(&path))
            }
            "mkdir" => {
                if path.is_empty() {
                    return Ok(json!({"error": "files action='mkdir' requires path.", "code": "missing_arg"}));
                }
                Ok(fs_mkdir(&path))
            }
            "move" => {
                let dst = str_arg(args, "dst").trim().to_string();
                if path.is_empty() || dst.is_empty() {
                    return Ok(json!({
                        "error": "files action='move' requires path and dst.",
                        "code": "missing_arg"
                    }));
                }
                Ok(fs_move(&path, &dst))
            }
            _ => Ok(json!({
                "error": "files action must be list, find, read, grep, write, undo, mkdir, or move (edit is accepted as write with mode=edit)."
            })),
        }
    }
}

