//! `dictate` — Search dictate history; dictionary_add teaches a term (kind=term, replaces the spoken form
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct Dictate;

impl Tool for Dictate {
    fn name(&self) -> &'static str {
        "dictate"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "dictate", "description": "Search dictate history; dictionary_add teaches a term (kind=term, replaces the spoken form in transcripts) or an alias (kind=alias, for path/app lookup); dictionary_list shows terms, dictionary_remove deletes one.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["history", "dictionary_add", "dictionary_list", "dictionary_remove"]}, "query": {"type": "STRING"}, "mode": {"type": "STRING", "enum": ["rewrite", "smart", "translate_en", "verbatim"]}, "spoken": {"type": "STRING"}, "canonical": {"type": "STRING"}, "kind": {"type": "STRING", "enum": ["term", "alias"]}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Search past dictations, or teach/show/remove dictionary terms by voice."
    }
}
