//! `read_aloud` — Read aloud: start (file/URL/clipboard), stop, next, previous, status, list
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct ReadAloud;

impl Tool for ReadAloud {
    fn name(&self) -> &'static str {
        "read_aloud"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "read_aloud", "description": "Read aloud: start (file/URL/clipboard), stop, next, previous, status, list. อ่านไฟล์ … ให้ฟัง = read_aloud start, not files(read) which only shows text.", "parameters": {"type": "OBJECT", "properties": {"source": {"type": "STRING", "description": "File path, URL, or 'clipboard'."}, "action": {"type": "STRING", "enum": ["start", "resume", "next", "previous", "status", "list", "stop"]}, "mode": {"type": "STRING", "enum": ["verbatim", "summary"]}, "speak": {"type": "STRING", "enum": ["voice", "local"]}, "chars": {"type": "INTEGER"}}}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Speak text ALOUD — อ่านไฟล์ … ให้ฟัง, อ่านให้ฟัง, อ่านออกเสียง, read it to me, next/stop/previous. Any object (file name, URL, clipboard) spoken aloud is read_aloud start, never files."
    }
}
