//! `browser` — Web browser: real tabs (tabs/switch_tab/close_tab/new_tab) and the automation page (open/r
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct Browser;

impl Tool for Browser {
    fn name(&self) -> &'static str {
        "browser"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "browser", "description": "Web browser: real tabs (tabs/switch_tab/close_tab/new_tab) and the automation page (open/read/snapshot/click/fill).", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["back", "check", "click", "close", "close_tab", "drag", "fill", "forward", "hover", "media_tab", "new_tab", "open", "press", "read", "reload", "scroll", "select", "snapshot", "switch_tab", "tabs", "type", "upload"]}, "url": {"type": "STRING"}, "tab": {"type": "STRING"}, "browser": {"type": "STRING"}, "ref": {"type": "INTEGER"}, "target_ref": {"type": "INTEGER"}, "key": {"type": "STRING"}, "text": {"type": "STRING"}, "direction": {"type": "STRING", "enum": ["up", "down", "top", "bottom"]}, "amount": {"type": "INTEGER"}, "media_action": {"type": "STRING", "enum": ["list_tracks", "mute", "next", "pause", "pick_track", "play", "previous", "search_in_tab", "seek", "status", "toggle", "unmute", "volume_down", "volume_up"]}, "seek": {"type": "STRING"}, "query": {"type": "STRING"}, "index": {"type": "INTEGER"}, "site": {"type": "STRING", "enum": ["youtube", "spotify", "auto"]}, "limit": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "The browser: the user's real Brave/Chrome/Edge tabs (tabs, switch_tab, close_tab, new_tab) and the automation page (open, read, click, fill, snapshot). NOT for launching apps (act open) and NOT for speaking text aloud (read_aloud)."
    }
}
