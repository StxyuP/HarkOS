"""Universal Visual Grounding Click for HarkOS (zero per-app connectors).

Captures the active (or targeted) Windows window via ``hark.tools.vision.capture_smart``,
asks Gemini Vision for the normalized bounding box ``[ymin, xmin, ymax, xmax]`` (0..1000)
of any visible UI target, converts to absolute screen coordinates, and clicks (plus optional typing).
Works identically on Brave, Chrome, Edge, LINE, Discord, Telegram, Electron, games, or any future app.
"""

from __future__ import annotations

import json
import re
from typing import Any, Callable, Optional

_BBOX_PROMPT = (
    "Locate the UI element described as: {target!r}.\n"
    "Return ONLY a JSON object with keys: "
    '{{"found": true, "box_2d": [ymin, xmin, ymax, xmax], "label": "short label"}} '
    "where coordinates are integers normalized to 0..1000 relative to the image.\n"
    'If the element is not visible in the image, return {{"found": false, "reason": "not visible"}}.'
)


def parse_bbox_response(text: str) -> Optional[dict[str, Any]]:
    """Extract {found, box_2d, label, reason} from a Gemini JSON/markdown response."""
    raw = str(text or "").strip()
    if not raw:
        return None
    fenced = re.search(r"```(?:json)?\s*(\{.*?\})\s*```", raw, re.DOTALL)
    candidate = fenced.group(1) if fenced else raw
    if not candidate.startswith("{"):
        m = re.search(r"\{.*\}", candidate, re.DOTALL)
        if not m:
            return None
        candidate = m.group(0)
    try:
        data = json.loads(candidate)
    except Exception:
        return None
    if not isinstance(data, dict):
        return None
    if not data.get("found"):
        return {"found": False, "reason": str(data.get("reason") or "target not visible")}
    box = data.get("box_2d")
    if not isinstance(box, list) or len(box) != 4:
        return None
    try:
        ymin, xmin, ymax, xmax = [max(0, min(1000, int(round(float(v))))) for v in box]
    except (TypeError, ValueError):
        return None
    if ymax < ymin:
        ymin, ymax = ymax, ymin
    if xmax < xmin:
        xmin, xmax = xmax, xmin
    return {
        "found": True,
        "box_2d": [ymin, xmin, ymax, xmax],
        "label": str(data.get("label") or "")[:80],
    }


def bbox_to_screen_point(box_2d: list[int], rect: list[int]) -> tuple[int, int]:
    """Convert normalized [ymin, xmin, ymax, xmax] (0..1000) + window [left, top, right, bottom] to (x, y)."""
    ymin, xmin, ymax, xmax = box_2d
    left, top, right, bottom = [int(v) for v in rect]
    width = max(1, right - left)
    height = max(1, bottom - top)
    abs_x = int(round(left + ((xmin + xmax) / 2000.0) * width))
    abs_y = int(round(top + ((ymin + ymax) / 2000.0) * height))
    return abs_x, abs_y


def locate_target_bbox(
    image_b64: str,
    mime: str,
    target: str,
    *,
    timeout: int = 18,
    requester: Optional[Callable[[str, str, dict[str, Any], int], dict[str, Any]]] = None,
) -> dict[str, Any]:
    """Ask Gemini Vision via Hark KeyPool for normalized [ymin, xmin, ymax, xmax] of ``target``."""
    from hark.llm import pool as pool_mod

    payload: dict[str, Any] = {
        "contents": [{
            "role": "user",
            "parts": [
                {"inlineData": {"mimeType": mime or "image/jpeg", "data": image_b64}},
                {"text": _BBOX_PROMPT.format(target=target)},
            ],
        }],
        "generationConfig": {
            "temperature": 0.0,
            "maxOutputTokens": 128,
            "responseMimeType": "application/json",
        },
    }

    def _call(key: str, model: str) -> dict[str, Any]:
        url = f"{pool_mod.API_ROOT}/v1beta/models/{model}:generateContent"
        if requester is not None:
            return requester(url, key, payload, timeout)
        return pool_mod._post_json(url, key, payload, timeout=timeout)

    used_model, raw = pool_mod.POOL.call_with_fallback(pool_mod.FAST_TEXT_LADDER, _call, scope="vision")
    text, _ = pool_mod._extract_text_and_sources(raw)
    parsed = parse_bbox_response(text)
    if parsed is None:
        return {"error": f"Could not parse visual bounding box from {used_model}: {text[:120]}"}
    return {"model": used_model, **parsed}


def visual_click(
    target: str,
    *,
    window: str = "",
    mode: str = "window",
    button: str = "left",
    clicks: int = 1,
    type_text: str = "",
    guard: Any = None,
    capture_fn: Optional[Callable[..., dict[str, Any]]] = None,
    locate_fn: Optional[Callable[..., dict[str, Any]]] = None,
    click_fn: Optional[Callable[..., dict[str, Any]]] = None,
    type_fn: Optional[Callable[[str], dict[str, Any]]] = None,
) -> dict[str, Any]:
    """Capture window/desktop, ground ``target`` visually via Gemini bbox, and click (+ optional type)."""
    clean_target = str(target or "").strip()
    if not clean_target:
        return {"error": "visual_click requires target (description of what to click on screen)."}

    from hark.tools import desktop as desk_mod, vision as vis_mod

    if window and capture_fn is None:
        try:
            desk_mod.focus_window(window)
        except Exception:
            pass

    cap = (capture_fn or vis_mod.capture_smart)(mode=mode, max_width=1280)
    image_b64 = str(cap.get("image") or "")
    rect = cap.get("rect")
    if not image_b64 or not isinstance(rect, list) or len(rect) != 4:
        return {"error": "visual_click could not capture the screen."}

    located = (locate_fn or locate_target_bbox)(image_b64, str(cap.get("mime") or "image/jpeg"), clean_target)
    if "error" in located:
        return {"error": located["error"], "window": cap.get("window", "")}
    if not located.get("found"):
        return {
            "error": f"Visual target '{clean_target}' was not found on screen ({located.get('reason', 'not visible')}).",
            "window": cap.get("window", ""),
        }

    box_2d = located["box_2d"]
    abs_x, abs_y = bbox_to_screen_point(box_2d, rect)
    if guard is not None and hasattr(guard, "resume"):
        guard.resume()
    do_click = click_fn or desk_mod.desktop_click_point
    click_res = do_click(abs_x, abs_y, button=button, clicks=clicks, guard=guard)
    if isinstance(click_res, dict) and "error" in click_res:
        return click_res

    result: dict[str, Any] = {
        "status": "clicked",
        "target": clean_target,
        "label": located.get("label") or clean_target,
        "x": abs_x,
        "y": abs_y,
        "bbox": box_2d,
        "window": cap.get("window", ""),
    }
    if type_text:
        do_type = type_fn or desk_mod.desktop_type
        type_res = do_type(str(type_text))
        result["typed"] = str(type_text)
        if isinstance(type_res, dict) and "error" in type_res:
            result["type_error"] = type_res["error"]
    return result
