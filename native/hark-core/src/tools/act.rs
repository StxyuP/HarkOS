//! `act` — desktop input and app control (open/apps/focus/click/drag/scroll/type/
//! hotkey/media/window/system/visual_*/chain). Browser tabs live in `browser`.
//!
//! Slice 1: declaration only, byte-equal to the Python catalog.

use super::{parameters, Tool};
use serde_json::{json, Value};

pub struct Act;

impl Tool for Act {
    fn name(&self) -> &'static str {
        "act"
    }

    fn declaration(&self) -> Value {
        json!({
            "name": "act",
            "description": "Desktop input and apps: open/apps/focus/click/drag/scroll/type/hotkey/media/window/system.",
            "parameters": parameters(
                json!({
                    "action": {
                        "type": "STRING",
                        "enum": ["open", "apps", "focus", "click", "double_click", "right_click",
                                 "drag", "scroll", "type", "hotkey", "media", "window", "system",
                                 "visual_click", "visual_point", "chain"]
                    },
                    "actions": {"type": "ARRAY", "items": {"type": "OBJECT"}},
                    "op": {"type": "STRING"},
                    "target": {"type": "STRING"},
                    "value": {"type": "STRING"},
                    "monitor": {"type": "INTEGER"},
                    "browser": {"type": "STRING"},
                    "kind": {"type": "STRING", "enum": ["auto", "app", "music", "url", "search"]},
                    "site": {"type": "STRING", "enum": ["youtube", "spotify", "google", "web"]},
                    "media_action": {
                        "type": "STRING",
                        "enum": ["mute", "next", "play_pause", "previous", "stop", "volume_down", "volume_up"]
                    },
                    "steps": {"type": "INTEGER"},
                    "name": {"type": "STRING"},
                    "id": {"type": "STRING"},
                    "text": {"type": "STRING"},
                    "keys": {"type": "STRING"},
                    "direction": {"type": "STRING", "enum": ["up", "down", "left", "right"]},
                    "amount": {"type": "INTEGER"},
                    "x": {"type": "INTEGER"},
                    "y": {"type": "INTEGER"},
                    "x1": {"type": "INTEGER"},
                    "y1": {"type": "INTEGER"},
                    "x2": {"type": "INTEGER"},
                    "y2": {"type": "INTEGER"},
                }),
                &["action"],
            ),
        })
    }
}
