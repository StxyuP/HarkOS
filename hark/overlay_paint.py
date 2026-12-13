"""Kinetic mini-posture painter for the native Desktop Floating Orb (pure stdlib)."""

from __future__ import annotations

import math
import re
from typing import Any, Optional

MOOD_COLORS: dict[str, tuple[str, str]] = {
    "idle": ("#e8ecf4", "#4a5680"),
    "listening": ("#f6ce80", "#e07e62"),
    "speaking": ("#6ae8b6", "#3da8b8"),
    "thinking": ("#9498fa", "#345cd4"),
    "dictate": ("#5eecd4", "#229490"),
    "confirm": ("#f8c456", "#ba7624"),
    "tier4": ("#f8c456", "#ba7624"),
    "muted": ("#d4ac62", "#6e604c"),
    "error": ("#f26c72", "#a62e3e"),
}

_LOOK_RE = re.compile(r"look|vision|screen|point_ask|drop|inspect|capture", re.IGNORECASE)
_SCAN_RE = re.compile(r"web|search|scan|read|file|grep|find|browser|recall|memory|aloud", re.IGNORECASE)
_TYPE_RE = re.compile(r"act|shell|terminal|bash|edit|write|patch|type|click|dictate|forge", re.IGNORECASE)


def infer_overlay_gesture(
    step: str = "",
    status: str = "",
    state: str = "idle",
    meta: Optional[dict[str, Any]] = None,
) -> str:
    """Resolve a semantic posture name for the desktop floating orb."""
    m = meta if isinstance(meta, dict) else {}
    explicit = str(m.get("gesture") or "").strip().lower()
    if explicit in {"looking", "scanning", "typing", "thinking", "waiting", "pass", "fail"}:
        return explicit
    st = str(status or "").strip().lower()
    norm_state = str(state or "").strip().lower()
    if norm_state in ("tier4", "confirm") or st == "waiting_approval":
        return "waiting"
    if st in {"done", "ok", "complete"}:
        return "pass"
    if st in {"error", "failed"} or norm_state == "error":
        return "fail"
    probe = f"{m.get('tool') or ''} {step or ''}".strip()
    if probe and _LOOK_RE.search(probe):
        return "looking"
    if probe and _SCAN_RE.search(probe):
        return "scanning"
    if probe and _TYPE_RE.search(probe) or norm_state == "dictate":
        return "typing"
    if st == "working" or norm_state == "thinking":
        return "thinking"
    return ""


def paint_floating_orb(
    canvas: Any,
    *,
    orb_size: int,
    orb_x: int,
    elapsed: float,
    state: str,
    gesture: str = "",
    expanded: bool = False,
    ripple_rem: float = 0.0,
    ripple_duration: float = 0.85,
    pending_tier4: Optional[dict[str, Any]] = None,
    last_step: str = "Ready",
    last_detail: str = "",
    pill_width: int = 256,
    pill_gap: int = 10,
) -> None:
    """Render 3D orbital dots, kinetic posture choreography, and hover/Tier-4 pill."""
    canvas.delete("all")
    s = orb_size
    shake_x = math.sin(elapsed * 44.0) * 2.4 if gesture == "fail" else 0.0
    bob_y = math.sin(elapsed * 2.4) * 2.2 if (gesture == "waiting" or pending_tier4 is not None) else 0.0
    cx = orb_x + s / 2.0 + shake_x
    cy = s / 2.0 + bob_y
    fg, bg = MOOD_COLORS.get(state, MOOD_COLORS["idle"])
    active = state not in ("", "idle", "ready", "muted", "sleeping")
    r = (s * 0.35) * (1.0 + 0.045 * math.sin(elapsed * (3.6 if active else 1.4)))

    if ripple_rem > 0 and ripple_duration > 0:
        rr = r + (1.0 - ripple_rem / ripple_duration) * (s * 0.16)
        canvas.create_oval(cx - rr, cy - rr, cx + rr, cy + rr, outline="#5eecd4", width=2)

    if pending_tier4 is not None or gesture == "waiting":
        tr = r + 5 + 2 * math.sin(elapsed * 4.0)
        canvas.create_oval(cx - tr, cy - tr, cx + tr, cy + tr, outline="#f8c456", width=2)
    elif gesture == "pass":
        pr = r + 4 + 2.5 * math.sin(elapsed * 7.0)
        canvas.create_oval(cx - pr, cy - pr, cx + pr, cy + pr, outline="#3dd68c", width=2)
    elif gesture == "fail":
        fr = r + 3
        canvas.create_oval(cx - fr, cy - fr, cx + fr, cy + fr, outline="#f16a6a", width=2)

    canvas.create_oval(cx - r - 3, cy - r - 3, cx + r + 3, cy + r + 3, fill="#111319", outline=bg, width=2)
    canvas.create_oval(cx - r * 0.56, cy - r * 0.56, cx + r * 0.56, cy + r * 0.56, fill=bg, outline="")

    # 16 depth-projected orbital particles around the floating orb core.
    spin = elapsed * (2.6 if active else 0.85)
    for i in range(16):
        ang = spin + (i * math.tau / 16.0)
        lat = 0.55 * math.sin(i * 1.7 + elapsed * 0.9)
        px = cx + math.cos(ang) * r * 0.72 * math.cos(lat)
        py = cy + math.sin(ang) * r * 0.48 + math.sin(lat) * r * 0.42
        depth = 0.5 + 0.5 * math.sin(ang)
        dot_r = 1.1 + depth * 1.4
        canvas.create_oval(px - dot_r, py - dot_r, px + dot_r, py + dot_r, fill=fg, outline="")

    # Posture-specific kinetic choreography inside/around the orb.
    if gesture == "looking":
        ir = r * (0.36 + 0.06 * math.sin(elapsed * 4.2))
        canvas.create_oval(cx - ir, cy - ir, cx + ir, cy + ir, outline="#84e2ff", width=2)
        b, tk = r * 0.85, 5.0
        for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1)):
            bx, by = cx + sx * b, cy + sy * b
            canvas.create_line(bx - sx * tk, by, bx, by, bx, by - sy * tk, fill="#84e2ff", width=1.5)
    elif gesture == "scanning":
        sy = cy + math.sin(elapsed * 2.8) * r * 0.72
        hw = r * 0.78
        canvas.create_line(cx - hw, sy, cx + hw, sy, fill="#6ee8f6", width=2)
    elif gesture == "typing":
        for idx, offset in enumerate((-8, -4, 0, 4, 8)):
            amp = 3.0 + 5.5 * (0.5 + 0.5 * math.sin(elapsed * 10.0 + idx * 1.25))
            canvas.create_line(cx + offset, cy - amp, cx + offset, cy + amp, fill=fg, width=2)
    elif gesture == "thinking":
        start_deg = (elapsed * 110.0) % 360.0
        canvas.create_arc(cx - r - 2, cy - r - 2, cx + r + 2, cy + r + 2,
                          start=start_deg, extent=95, style="arc", outline="#a89eff", width=2)

    if not expanded:
        return

    px0 = 4 if orb_x > 0 else (s + pill_gap)
    canvas.create_rectangle(px0, 8, px0 + pill_width - 4, s - 8, fill="#14161c", outline="#2d3240", width=1)
    title = pending_tier4.get("action", "Confirm Action") if pending_tier4 else last_step
    detail = pending_tier4.get("summary", "Click Approve or Deny") if pending_tier4 else last_detail
    canvas.create_text(px0 + 10, 22, text=str(title)[:28], fill="#f2f4f8", anchor="w", font=("Segoe UI", 9, "bold"))
    canvas.create_text(px0 + 10, 39, text=str(detail)[:34], fill="#9ba3b2", anchor="w", font=("Segoe UI", 8))
    if pending_tier4 is not None:
        for x0, x1, fill, out, label, tag in (
            (px0 + 10, px0 + 88, "#1b5e3c", "#3dd68c", "Approve", "btn_approve"),
            (px0 + 96, px0 + 160, "#5a1e24", "#f16a6a", "Deny", "btn_deny"),
        ):
            canvas.create_rectangle(x0, 48, x1, 63, fill=fill, outline=out, tags=(tag,))
            canvas.create_text((x0 + x1) // 2, 55, text=label, fill="#f2f4f8", font=("Segoe UI", 8, "bold"), tags=(tag,))
    else:
        canvas.create_text(px0 + 10, 55, text="Click orb: Start / Mute", fill="#6cb4ff", anchor="w", font=("Segoe UI", 8))
