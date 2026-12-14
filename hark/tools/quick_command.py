"""Zero-dependency (<1ms) offline Thai+English deterministic quick-command router."""

from __future__ import annotations

import re
from typing import Any, Optional


def parse_quick_command(text: str) -> Optional[dict[str, Any]]:
    """Map deterministic English/Thai desktop commands to act() args with 0 LLM tokens."""
    raw = " ".join(str(text or "").split()).strip()
    if not raw or len(raw) > 220:
        return None
    lo = raw.lower()

    # Window snap / layout
    m = re.match(r"^(?:snap\s+)?(left|right|top|bottom)(?:\s+(.+))?$", lo)
    if m:
        return {"action": "window", "op": f"snap_{m.group(1)}", "target": (m.group(2) or "").strip()}
    m = re.match(r"^จัด(ซ้าย|ขวา|บน|ล่าง)(?:\s+(.+))?$", raw)
    if m:
        side = {"ซ้าย": "left", "ขวา": "right", "บน": "top", "ล่าง": "bottom"}[m.group(1)]
        return {"action": "window", "op": f"snap_{side}", "target": (m.group(2) or "").strip()}
    m = re.match(r"^(center|max|maximize|min|minimize|restore|pin|unpin)(?:\s+(.+))?$", lo)
    if m:
        return {"action": "window", "op": m.group(1), "target": (m.group(2) or "").strip()}
    m = re.match(r"^(?:ปักหมุด)(?:\s+(.+))?$", raw)
    if m:
        return {"action": "window", "op": "pin", "target": (m.group(1) or "").strip()}
    m = re.match(r"^(?:opacity|alpha|transparent|โปร่งใส)\s+(\d{1,3})(?:\s+(.+))?$", raw, re.I)
    if m:
        return {"action": "window", "op": "opacity", "value": int(m.group(1)), "target": (m.group(2) or "").strip()}
    m = re.match(r"^(?:tile|split|แบ่งจอ)\s+(.+)$", raw, re.I)
    if m and re.search(r"[,+|]", m.group(1)):
        return {"action": "window", "op": "tile_pair", "target": m.group(1).strip()}
    m = re.match(r"^desktop\s+(left|right|new)$", lo)
    if m:
        return {"action": "window", "op": f"desktop_{m.group(1)}"}
    m = re.match(r"^(?:save\s+workspace|จำหน้าจอ)\s+(.+)$", raw, re.I)
    if m:
        return {"action": "window", "op": "save_workspace", "target": m.group(1).strip()}
    m = re.match(r"^(?:load\s+workspace|เปิดโหมด)\s+(.+)$", raw, re.I)
    if m:
        return {"action": "window", "op": "load_workspace", "target": m.group(1).strip()}
    if lo in ("workspaces", "โหมดหน้าจอ"):
        return {"action": "window", "op": "list_workspaces"}

    # System controls
    m = re.match(r"^(?:vol|volume|ปรับเสียง|เสียง)\s+(\d{1,3})%?$", raw, re.I)
    if m:
        return {"action": "system", "op": "volume", "value": int(m.group(1))}
    m = re.match(r"^(?:brightness|ปรับแสง|แสง)\s+(\d{1,3})%?$", raw, re.I)
    if m:
        return {"action": "system", "op": "brightness", "value": int(m.group(1))}
    if lo in ("mute", "ปิดเสียง"):
        return {"action": "system", "op": "mute"}
    if lo in ("unmute", "เปิดเสียง"):
        return {"action": "system", "op": "unmute"}
    if lo in ("dark mode", "darkmode", "dark", "โหมดมืด"):
        return {"action": "system", "op": "dark_mode", "value": "toggle"}
    if lo in ("dnd", "do not disturb", "ห้ามรบกวน"):
        return {"action": "system", "op": "dnd", "value": "toggle"}
    if lo in ("lock", "ล็อกหน้าจอ", "ล็อคหน้าจอ"):
        return {"action": "system", "op": "lock"}
    if lo in ("battery", "แบต", "แบตเตอรี่", "แบตเท่าไหร่"):
        return {"action": "system", "op": "battery"}
    if lo in ("network", "wifi", "เน็ต", "เช็กเน็ต"):
        return {"action": "system", "op": "network"}
    if lo in ("brief", "สรุปสถานะ"):
        return {"action": "system", "op": "brief"}
    m = re.match(r"^(?:screenshot|แคปจอ)(?:\s+(window|desktop|cursor))?$", lo)
    if m:
        return {"action": "system", "op": "screenshot_save", "value": m.group(1) or "desktop"}

    # Quick capture (Nus-style)
    m = re.match(r"^(?:capture|จด|บันทึก)\s+(.+)$", raw, re.I)
    if m:
        return {"action": "system", "op": "capture", "value": m.group(1).strip()}

    # Inline selected-text AI transform (Raycast-style)
    if lo in ("fix grammar", "แก้คำ", "แก้คำผิด"):
        return {"action": "system", "op": "transform_selection", "value": "fix_grammar"}
    if lo in ("translate en", "แปลอังกฤษ"):
        return {"action": "system", "op": "transform_selection", "value": "translate_en"}
    if lo in ("translate th", "แปลไทย"):
        return {"action": "system", "op": "transform_selection", "value": "translate_th"}
    if lo in ("summarize selection", "สรุปข้อความ"):
        return {"action": "system", "op": "transform_selection", "value": "summarize"}

    # Media controls
    if lo in ("play", "เล่นเพลง"):
        return {"action": "media", "target": "play"}
    if lo in ("pause", "หยุดเพลง"):
        return {"action": "media", "target": "pause"}
    if lo in ("next", "เพลงถัดไป"):
        return {"action": "media", "target": "next"}
    if lo in ("prev", "previous", "เพลงก่อนหน้า"):
        return {"action": "media", "target": "prev"}

    return None
