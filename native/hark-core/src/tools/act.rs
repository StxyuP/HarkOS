//! `act` — Desktop input: open/apps/focus/click/double_click/right_click/drag/scroll/type/hotkey/medi
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct Act;

impl Tool for Act {
    fn name(&self) -> &'static str {
        "act"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "act", "description": "Desktop input: open/apps/focus/click/double_click/right_click/drag/scroll/type/hotkey/media/window/system. click/double_click/right_click/drag resolve the named control themselves — no look and no screen(ui) first.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["open", "apps", "focus", "click", "double_click", "right_click", "drag", "scroll", "type", "hotkey", "media", "window", "system", "visual_click", "visual_point", "chain"]}, "actions": {"type": "ARRAY", "items": {"type": "OBJECT"}}, "op": {"type": "STRING"}, "target": {"type": "STRING"}, "value": {"type": "STRING"}, "monitor": {"type": "INTEGER"}, "browser": {"type": "STRING"}, "kind": {"type": "STRING", "enum": ["auto", "app", "music", "url", "search"]}, "site": {"type": "STRING", "enum": ["youtube", "spotify", "google", "web"]}, "media_action": {"type": "STRING", "enum": ["mute", "next", "play_pause", "previous", "stop", "volume_down", "volume_up"]}, "steps": {"type": "INTEGER"}, "name": {"type": "STRING"}, "id": {"type": "STRING"}, "text": {"type": "STRING"}, "keys": {"type": "STRING"}, "direction": {"type": "STRING", "enum": ["up", "down", "left", "right"]}, "amount": {"type": "INTEGER"}, "x": {"type": "INTEGER"}, "y": {"type": "INTEGER"}, "x1": {"type": "INTEGER"}, "y1": {"type": "INTEGER"}, "x2": {"type": "INTEGER"}, "y2": {"type": "INTEGER"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Apps, window snap/pin/monitor, OS (volume/brightness/dark_mode/dnd/lock/sleep/kill/copy), UI click/double_click/right_click/drag/scroll/type/hotkey by named control (finds the control itself — no look or screen first). Browser tabs are browser(tabs/switch_tab/close_tab/new_tab), not act."
    }
}
