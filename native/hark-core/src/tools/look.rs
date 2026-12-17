//! `look` — the perception funnel: see the screen or the clipboard image.
//!
//! Slice 1 of the Rust tool port: the declaration only (parity with the Python
//! catalog). The native handler (UIA tree + region capture + observation id) lands
//! behind the same `Tool` impl.

use super::{parameters, Tool};
use serde_json::{json, Value};

pub struct Look;

impl Tool for Look {
    fn name(&self) -> &'static str {
        "look"
    }

    fn declaration(&self) -> Value {
        json!({
            "name": "look",
            "description": "See screen or clipboard image (mode=window|cursor|desktop|clipboard). Check screen(action='window') first if vision isn't needed.",
            "parameters": parameters(
                json!({
                    "mode": {
                        "type": "STRING",
                        "enum": ["window", "cursor", "desktop", "clipboard"],
                    }
                }),
                &[],
            ),
        })
    }
}
