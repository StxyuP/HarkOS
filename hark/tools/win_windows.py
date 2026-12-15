"""Lean multi-monitor window control and UIA real browser tab manager (Windows Win32 + UIA)."""

from __future__ import annotations

import ctypes
import os
import time
from ctypes import wintypes
from typing import Any, Optional

from hark.tools import desktop

_IS_WIN = os.name == "nt"
_SW_MAXIMIZE = 3
_SW_MINIMIZE = 6
_SW_RESTORE = 9
_HWND_TOPMOST = -1
_HWND_NOTOPMOST = -2
_SWP_NOSIZE = 0x0001
_SWP_NOMOVE = 0x0002
_WM_CLOSE = 0x0010
_MONITORINFOF_PRIMARY = 0x00000001
_GWL_EXSTYLE = -20
_WS_EX_LAYERED = 0x00080000
_LWA_ALPHA = 0x00000002

WINDOW_OPS = frozenset({
    "snap_left", "snap_right", "snap_top", "snap_bottom", "center",
    "max", "maximize", "min", "minimize", "restore",
    "pin", "unpin", "move_monitor", "close",
    "opacity", "tile_pair", "desktop_left", "desktop_right", "desktop_new",
    "save_workspace", "load_workspace", "list_workspaces",
})

BROWSER_PROCS = ("brave", "chrome", "msedge", "vivaldi", "opera", "arc", "firefox")
TAB_OPS = frozenset({"list", "switch", "close", "new", "detach"})


if _IS_WIN:
    _user32 = ctypes.windll.user32
    _kernel32 = ctypes.windll.kernel32
    _user32.GetForegroundWindow.restype = wintypes.HWND
    _kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    _kernel32.OpenProcess.restype = wintypes.HANDLE
    _kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    _kernel32.CloseHandle.restype = wintypes.BOOL
    _kernel32.QueryFullProcessImageNameW.argtypes = [
        wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD),
    ]
    _kernel32.QueryFullProcessImageNameW.restype = wintypes.BOOL

    class _MONITORINFO(ctypes.Structure):
        _fields_ = [
            ("cbSize", wintypes.DWORD),
            ("rcMonitor", wintypes.RECT),
            ("rcWork", wintypes.RECT),
            ("dwFlags", wintypes.DWORD),
        ]
else:  # pragma: no cover
    _user32 = None
    _kernel32 = None
    _MONITORINFO = None


def _proc_name_by_pid(pid: int) -> str:
    if not _IS_WIN or not pid or _kernel32 is None:
        return ""
    handle = _kernel32.OpenProcess(0x1000, False, int(pid))
    if not handle:
        return ""
    try:
        buf = ctypes.create_unicode_buffer(512)
        size = wintypes.DWORD(len(buf))
        if _kernel32.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(size)):
            return os.path.basename(buf.value)
    finally:
        _kernel32.CloseHandle(handle)
    return ""


def _win_rect(hwnd: int) -> Optional[list[int]]:
    if not _IS_WIN or _user32 is None or not hwnd:
        return None
    r = wintypes.RECT()
    if _user32.GetWindowRect(hwnd, ctypes.byref(r)):
        return [int(r.left), int(r.top), int(r.right), int(r.bottom)]
    return None


def _win_title(hwnd: int) -> str:
    if not _IS_WIN or _user32 is None or not hwnd:
        return ""
    n = int(_user32.GetWindowTextLengthW(hwnd) or 0)
    if n <= 0:
        return ""
    buf = ctypes.create_unicode_buffer(min(n + 1, 512))
    _user32.GetWindowTextW(hwnd, buf, len(buf))
    return buf.value.strip()


def get_passive_context() -> dict[str, str]:
    """Return foreground {process, title} in <5ms via pure Win32 (zero PowerShell)."""
    if not _IS_WIN or _user32 is None:
        return {"process": "", "title": ""}
    hwnd = int(_user32.GetForegroundWindow() or 0)
    if not hwnd:
        return {"process": "", "title": ""}
    pid = wintypes.DWORD(0)
    _user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    proc = _proc_name_by_pid(int(pid.value))
    title = _win_title(hwnd)
    return {"process": proc, "title": title}


def _focus_hwnd(hwnd: int) -> bool:
    """Bring a window to foreground reliably, bypassing Windows Foreground Lock."""
    if not _IS_WIN or _user32 is None or _kernel32 is None or not hwnd:
        return False
    if _user32.IsIconic(hwnd):
        _user32.ShowWindow(hwnd, _SW_RESTORE)
    else:
        _user32.ShowWindow(hwnd, 5)
    fg = int(_user32.GetForegroundWindow() or 0)
    cur_tid = int(_kernel32.GetCurrentThreadId())
    fg_tid = int(_user32.GetWindowThreadProcessId(fg, None)) if fg else 0
    attached = False
    if fg_tid and fg_tid != cur_tid:
        attached = bool(_user32.AttachThreadInput(cur_tid, fg_tid, True))
    try:
        try:
            _user32.AllowSetForegroundWindow(-1)
        except Exception:
            pass
        _user32.BringWindowToTop(hwnd)
        ok = bool(_user32.SetForegroundWindow(hwnd))
    finally:
        if attached:
            _user32.AttachThreadInput(cur_tid, fg_tid, False)
    return ok


def list_monitors() -> list[dict[str, Any]]:
    """Enumerate active display monitors sorted primary-first, then left-to-right."""
    if not _IS_WIN or _user32 is None or _MONITORINFO is None:
        return []
    raw: list[dict[str, Any]] = []
    cb_t = ctypes.WINFUNCTYPE(wintypes.BOOL, ctypes.c_void_p, ctypes.c_void_p, ctypes.POINTER(wintypes.RECT), wintypes.LPARAM)

    def _cb(hmon: int, _hdc: int, _lprect: Any, _lp: int) -> bool:
        mi = _MONITORINFO()
        mi.cbSize = ctypes.sizeof(_MONITORINFO)
        if _user32.GetMonitorInfoW(hmon, ctypes.byref(mi)):
            b = mi.rcMonitor
            w = mi.rcWork
            raw.append({
                "primary": bool(mi.dwFlags & _MONITORINFOF_PRIMARY),
                "bounds": [int(b.left), int(b.top), int(b.right), int(b.bottom)],
                "work": [int(w.left), int(w.top), int(w.right), int(w.bottom)],
                "width": int(b.right - b.left),
                "height": int(b.bottom - b.top),
            })
        return True

    _user32.EnumDisplayMonitors(0, 0, cb_t(_cb), 0)
    raw.sort(key=lambda m: (0 if m["primary"] else 1, m["bounds"][0], m["bounds"][1]))
    for idx, mon in enumerate(raw, 1):
        mon["index"] = idx
    return raw


def compute_window_rect(op: str, work: tuple[int, int, int, int]) -> Optional[tuple[int, int, int, int]]:
    """Compute target (x, y, w, h) inside a monitor work area [left, top, right, bottom]."""
    left, top, right, bottom = (int(v) for v in work)
    w = max(1, right - left)
    h = max(1, bottom - top)
    norm = str(op or "").strip().lower()
    if norm == "snap_left":
        return (left, top, w // 2, h)
    if norm == "snap_right":
        half = w // 2
        return (left + half, top, w - half, h)
    if norm == "snap_top":
        return (left, top, w, h // 2)
    if norm == "snap_bottom":
        half = h // 2
        return (left, top + half, w, h - half)
    if norm == "center":
        cw = max(200, int(round(w * 0.75)))
        ch = max(150, int(round(h * 0.80)))
        cx = left + (w - cw) // 2
        cy = top + (h - ch) // 2
        return (cx, cy, cw, ch)
    return None


_WIN_TARGET_ALIASES: dict[str, tuple[str, ...]] = {
    "เบรฟ": ("brave",),
    "โน้ตแพด": ("notepad", "แผ่นจดบันทึก"),
    "โน๊ตแพด": ("notepad", "แผ่นจดบันทึก"),
    "แผ่นจดบันทึก": ("notepad", "แผ่นจดบันทึก"),
    "เอดจ์": ("msedge", "edge"),
    "โครม": ("chrome",),
    "วีเอสโค้ด": ("code", "visual studio code"),
    "vscode": ("code", "visual studio code"),
    "เทอร์มินัล": ("windowsterminal", "terminal", "wt"),
    "แอนตี้กราวิตี้": ("antigravity",),
}

_WIN_OP_ALIASES: dict[str, str] = {
    "maximize": "max",
    "map": "max",
    "full": "max",
    "fullscreen": "max",
    "unmaximize": "restore",
    "un_maximize": "restore",
    "minimize": "min",
    "minimise": "min",
    "hide": "min",
    "left": "snap_left",
    "half_left": "snap_left",
    "right": "snap_right",
    "half_right": "snap_right",
    "top": "snap_top",
    "bottom": "snap_bottom",
    "always_on_top": "pin",
    "topmost": "pin",
    "transparent": "opacity",
    "alpha": "opacity",
    "split": "tile_pair",
    "side_by_side": "tile_pair",
    "prev_desktop": "desktop_left",
    "next_desktop": "desktop_right",
    "new_desktop": "desktop_new",
    "workspace_save": "save_workspace",
    "workspace_load": "load_workspace",
    "workspaces": "list_workspaces",
}


def _resolve_target_window(target: str) -> tuple[Optional[dict[str, Any]], Optional[str], list[dict[str, str]]]:
    q = str(target or "").strip().lower()
    if q:
        wins = desktop.list_windows().get("windows", [])
        for w in wins:
            w["process"] = _proc_name_by_pid(int(w.get("pid") or 0))
        queries = [q, *_WIN_TARGET_ALIASES.get(q, ())]
        hit = None
        for cand in queries:
            hit = next(
                (w for pred in (
                    lambda w, c=cand: w["title"].lower() == c or w["process"].lower().removesuffix(".exe") == c.removesuffix(".exe"),
                    lambda w, c=cand: w["title"].lower().startswith(c) or w["process"].lower().startswith(c),
                    lambda w, c=cand: c in w["title"].lower() or c in w["process"].lower(),
                ) for w in wins if pred(w)),
                None,
            )
            if hit:
                break
        if not hit:
            avail = [{"title": str(w.get("title") or "")[:60], "process": str(w.get("process") or "")} for w in wins[:30]]
            return None, f"No visible window matched '{target}'.", avail
        return hit, None, []
    fg = desktop.active_window()
    if not fg.get("hwnd"):
        return None, "No active window found.", []
    hwnd = int(fg["hwnd"])
    return {
        "hwnd": hwnd,
        "title": fg.get("title") or _win_title(hwnd),
        "process": fg.get("process") or "",
        "rect": _win_rect(hwnd) or [0, 0, 1280, 800],
    }, None, []


def _current_monitor_index(win_rect: Optional[list[int]], monitors: list[dict[str, Any]]) -> int:
    if not monitors:
        return 1
    if not win_rect or len(win_rect) < 4:
        return monitors[0]["index"]
    cx = (win_rect[0] + win_rect[2]) / 2.0
    cy = (win_rect[1] + win_rect[3]) / 2.0
    for mon in monitors:
        l, t, r, b = mon["bounds"]
        if l <= cx < r and t <= cy < b:
            return int(mon["index"])
    best = min(
        monitors,
        key=lambda m: abs(cx - (m["bounds"][0] + m["bounds"][2]) / 2.0)
        + abs(cy - (m["bounds"][1] + m["bounds"][3]) / 2.0),
    )
    return int(best["index"])


def _available_window_titles(limit: int = 30) -> list[str]:
    try:
        wins = desktop.list_windows().get("windows", [])
    except Exception:
        return []
    return [str(w.get("title") or "") for w in wins if str(w.get("title") or "").strip()][:limit]


def manage_window(op: str, target: str = "", monitor: Optional[int] = None, value: Any = None) -> dict[str, Any]:
    """Snap, tile_pair, opacity, virtual desktop, max/min/restore, pin/unpin, move_monitor, or close."""
    if not _IS_WIN:
        return {"error": "Window control is only available on Windows."}
    raw_op = str(op or "").strip().lower()
    if raw_op == "list":
        return {"status": "ok", **desktop.list_windows()}
    norm = _WIN_OP_ALIASES.get(raw_op, raw_op)
    if norm not in WINDOW_OPS:
        valid_ops = sorted(set(WINDOW_OPS) | set(_WIN_OP_ALIASES))[:40]
        return {
            "error": (
                f"Unknown window op '{op}'. Valid ops: {', '.join(valid_ops)}. "
                "To maximize a window use op='max' (or 'map')."
            ),
            "code": "invalid_arg",
            "valid_ops": valid_ops,
        }

    if norm in ("save_workspace", "load_workspace", "list_workspaces"):
        ws_name = str(target or value or "").strip()
        if norm == "list_workspaces":
            return list_workspaces()
        if norm == "save_workspace":
            return save_workspace(ws_name)
        return load_workspace(ws_name)

    if norm in ("desktop_left", "desktop_right", "desktop_new"):
        hk = {"desktop_left": "win+ctrl+left", "desktop_right": "win+ctrl+right", "desktop_new": "win+ctrl+d"}[norm]
        res = desktop.desktop_hotkey(hk)
        if isinstance(res, dict) and "error" in res:
            return res
        return {"status": "ok", "op": norm, "hotkey": hk}

    if norm == "tile_pair":
        import re as _re
        parts = [p.strip() for p in _re.split(r"[,+|]", str(target or "")) if p.strip()]
        if len(parts) < 2:
            return {"error": "tile_pair requires two window targets separated by a comma, e.g. 'Brave, Code'."}
        w_left, err_l, *_ = _resolve_target_window(parts[0])
        if err_l or w_left is None:
            return {"error": err_l or f"Left window '{parts[0]}' not found.", "code": "not_found",
                    "available_windows": _available_window_titles()}
        w_right, err_r, *_ = _resolve_target_window(parts[1])
        if err_r or w_right is None:
            return {"error": err_r or f"Right window '{parts[1]}' not found.", "code": "not_found",
                    "available_windows": _available_window_titles()}
        monitors = list_monitors() or [{"index": 1, "primary": True, "bounds": [0, 0, 1920, 1080], "work": [0, 0, 1920, 1040]}]
        target_mon_idx = 1
        if monitor is not None:
            try:
                idx = int(monitor)
                if idx < 1 or idx > len(monitors):
                    return {"error": f"Monitor {monitor} not found ({len(monitors)} active)."}
                target_mon_idx = idx
            except (TypeError, ValueError):
                return {"error": "monitor must be an integer monitor index (starting at 1)."}
        work = tuple(monitors[target_mon_idx - 1]["work"])
        l_rect = compute_window_rect("snap_left", work)  # type: ignore[arg-type]
        r_rect = compute_window_rect("snap_right", work)  # type: ignore[arg-type]
        if l_rect is None or r_rect is None:
            return {"error": "Cannot compute tile_pair rectangles."}
        lh, rh = int(w_left["hwnd"]), int(w_right["hwnd"])
        _user32.ShowWindow(lh, _SW_RESTORE)
        _user32.MoveWindow(lh, l_rect[0], l_rect[1], l_rect[2], l_rect[3], True)
        _user32.ShowWindow(rh, _SW_RESTORE)
        _user32.MoveWindow(rh, r_rect[0], r_rect[1], r_rect[2], r_rect[3], True)
        return {
            "status": "ok",
            "op": "tile_pair",
            "monitor": target_mon_idx,
            "left": {"hwnd": lh, "title": str(w_left.get("title") or ""), "rect": list(l_rect)},
            "right": {"hwnd": rh, "title": str(w_right.get("title") or ""), "rect": list(r_rect)},
        }

    resolved = _resolve_target_window(target)
    win = resolved[0]
    err = resolved[1]
    avail = resolved[2] if len(resolved) > 2 else []
    if err or win is None:
        out: dict[str, Any] = {"error": err or "Window not found.", "code": "not_found",
                               "available_windows": _available_window_titles()}
        return out

    hwnd = int(win["hwnd"])
    title = str(win.get("title") or "")
    monitors = list_monitors() or [{"index": 1, "primary": True, "bounds": [0, 0, 1920, 1080], "work": [0, 0, 1920, 1040]}]
    cur_idx = _current_monitor_index(win.get("rect"), monitors)

    target_mon_idx = cur_idx
    if monitor is not None:
        try:
            idx = int(monitor)
            if idx < 1 or idx > len(monitors):
                return {"error": f"Monitor {monitor} not found ({len(monitors)} active)."}
            target_mon_idx = idx
        except (TypeError, ValueError):
            return {"error": "monitor must be an integer monitor index (starting at 1)."}
    elif norm == "move_monitor":
        if len(monitors) < 2:
            return {"error": "Only 1 active monitor detected; cannot move to another monitor."}
        target_mon_idx = (cur_idx % len(monitors)) + 1

    target_mon = monitors[target_mon_idx - 1]
    work = tuple(target_mon["work"])
    out_rect: Optional[list[int]] = None

    if norm in ("snap_left", "snap_right", "snap_top", "snap_bottom", "center"):
        rect = compute_window_rect(norm, work)  # type: ignore[arg-type]
        if rect is None:
            return {"error": f"Cannot compute rect for '{norm}'."}
        _user32.ShowWindow(hwnd, _SW_RESTORE)
        _user32.MoveWindow(hwnd, rect[0], rect[1], rect[2], rect[3], True)
        out_rect = list(rect)
    elif norm == "max":
        _user32.ShowWindow(hwnd, _SW_MAXIMIZE)
    elif norm == "min":
        _user32.ShowWindow(hwnd, _SW_MINIMIZE)
    elif norm == "restore":
        _user32.ShowWindow(hwnd, _SW_RESTORE)
    elif norm == "pin":
        _user32.SetWindowPos(hwnd, _HWND_TOPMOST, 0, 0, 0, 0, _SWP_NOMOVE | _SWP_NOSIZE)
    elif norm == "unpin":
        _user32.SetWindowPos(hwnd, _HWND_NOTOPMOST, 0, 0, 0, 0, _SWP_NOMOVE | _SWP_NOSIZE)
    elif norm == "move_monitor":
        rect = compute_window_rect("center", work)  # type: ignore[arg-type]
        cur_r = win.get("rect")
        if cur_r and len(cur_r) == 4:
            ww = max(320, min(cur_r[2] - cur_r[0], work[2] - work[0]))
            hh = max(240, min(cur_r[3] - cur_r[1], work[3] - work[1]))
            x = work[0] + ((work[2] - work[0]) - ww) // 2
            y = work[1] + ((work[3] - work[1]) - hh) // 2
            rect = (x, y, ww, hh)
        if rect is not None:
            _user32.ShowWindow(hwnd, _SW_RESTORE)
            _user32.MoveWindow(hwnd, rect[0], rect[1], rect[2], rect[3], True)
            out_rect = list(rect)
    elif norm == "opacity":
        if value is None or str(value).strip() == "":
            pct = 80
        else:
            try:
                pct = max(20, min(100, int(round(float(value)))))
            except (TypeError, ValueError):
                return {"error": "opacity requires a percentage between 20 and 100."}
        alpha = int(round(pct * 255 / 100))
        ex = int(_user32.GetWindowLongW(hwnd, _GWL_EXSTYLE) or 0)
        _user32.SetWindowLongW(hwnd, _GWL_EXSTYLE, ex | _WS_EX_LAYERED)
        _user32.SetLayeredWindowAttributes(hwnd, 0, alpha, _LWA_ALPHA)
        return {
            "status": "ok",
            "op": "opacity",
            "hwnd": hwnd,
            "title": title,
            "opacity": pct,
            "monitor": target_mon_idx,
        }
    elif norm == "close":
        _user32.PostMessageW(hwnd, _WM_CLOSE, 0, 0)

    return {
        "status": "ok",
        "op": norm,
        "hwnd": hwnd,
        "title": title,
        "monitor": target_mon_idx,
        **({"rect": out_rect} if out_rect is not None else {}),
    }


def _matches_browser(proc_name: str, filter_browser: str = "") -> bool:
    stem = str(proc_name or "").strip().lower().removesuffix(".exe")
    if not stem:
        return False
    filt = str(filter_browser or "").strip().lower().removesuffix(".exe")
    if filt:
        return filt in stem
    return any(b in stem for b in BROWSER_PROCS)


def find_browser_window(browser: str = "") -> Optional[dict[str, Any]]:
    """Find active or open desktop browser window without Playwright/CDP."""
    fg = desktop.active_window()
    if fg.get("hwnd") and _matches_browser(str(fg.get("process") or ""), browser):
        return fg
    for w in desktop.list_windows().get("windows", []):
        proc = _proc_name_by_pid(int(w.get("pid") or 0))
        if _matches_browser(proc, browser):
            return {"hwnd": int(w["hwnd"]), "title": w.get("title") or "", "process": proc, "rect": w.get("rect")}
    return None


def real_browser_tab(
    op: str,
    query: str = "",
    browser: str = "",
    index: Optional[int] = None,
) -> dict[str, Any]:
    """List, switch, close, open, or detach tabs on the user's real browser via UIA."""
    if not _IS_WIN:
        return {"error": "Real browser tab control requires Windows."}
    norm = str(op or "list").strip().lower()
    if norm not in TAB_OPS:
        return {"error": f"Unknown tab op '{op}'. Use list, switch, close, new, or detach."}

    win = find_browser_window(browser)
    if not win or not win.get("hwnd"):
        return {"error": f"No open browser window found{f' for {browser}' if browser else ''}."}

    hwnd = int(win["hwnd"])
    proc = str(win.get("process") or "browser")

    if norm == "list":
        res = desktop.uia_list_tabs(hwnd)
        if not res.get("ok"):
            return {"error": res.get("error") or "Failed to read browser tabs.", "browser": proc, "hwnd": hwnd}
        tabs = res.get("tabs") or []
        return {"status": "ok", "browser": proc, "hwnd": hwnd, "count": len(tabs), "tabs": tabs}

    _focus_hwnd(hwnd)

    if norm == "switch":
        if not str(query or "").strip() and not index:
            return {"error": "switch needs a tab query (title substring) or index."}
        res = desktop.uia_select_tab(hwnd, query=query, index=index)
        if not res.get("ok"):
            return {"error": res.get("error") or "Tab not found.", "tabs": res.get("tabs") or [], "browser": proc}
        return {"status": "ok", "op": "switch", "browser": proc, "hwnd": hwnd, "tab": res.get("name"), "index": res.get("index")}

    if norm == "close":
        closed_tab = ""
        if str(query or "").strip() or index:
            sel = desktop.uia_select_tab(hwnd, query=query, index=index)
            if not sel.get("ok"):
                return {"error": sel.get("error") or "Matching tab not found; nothing closed.", "tabs": sel.get("tabs") or [], "browser": proc}
            closed_tab = str(sel.get("name") or "")
            time.sleep(0.08)
        hk = desktop.desktop_hotkey("ctrl+w")
        if isinstance(hk, dict) and "error" in hk:
            return hk
        return {"status": "ok", "op": "close", "browser": proc, "hwnd": hwnd, **({"tab": closed_tab} if closed_tab else {})}

    if norm == "new":
        hk = desktop.desktop_hotkey("ctrl+t")
        if isinstance(hk, dict) and "error" in hk:
            return hk
        q = str(query or "").strip()
        if q:
            time.sleep(0.15)
            tp = desktop.desktop_type(q)
            if isinstance(tp, dict) and "error" in tp:
                return tp
            time.sleep(0.05)
            desktop.desktop_hotkey("enter")
        return {"status": "ok", "op": "new", "browser": proc, "hwnd": hwnd, **({"query": q} if q else {})}

    # norm == "detach"
    target_tab: Optional[dict[str, Any]] = None
    if str(query or "").strip() or index:
        sel = desktop.uia_select_tab(hwnd, query=query, index=index)
        if not sel.get("ok"):
            return {"error": sel.get("error") or "Matching tab not found for detach.", "tabs": sel.get("tabs") or [], "browser": proc}
        target_tab = sel
    else:
        listed = desktop.uia_list_tabs(hwnd)
        if listed.get("ok"):
            tabs = listed.get("tabs") or []
            target_tab = next((t for t in tabs if t.get("selected")), tabs[0] if tabs else None)
    rect = (target_tab or {}).get("rect")
    if not isinstance(rect, list) or len(rect) != 4 or rect[2] <= 0 or rect[3] <= 0:
        return {"error": "Tab bounding rectangle unavailable; cannot drag tab out.", "browser": proc}
    sx = int(rect[0] + rect[2] // 2)
    sy = int(rect[1] + rect[3] // 2)
    drag_res = desktop.desktop_drag(sx, sy, sx, sy + 150)
    if isinstance(drag_res, dict) and "error" in drag_res:
        return drag_res
    return {"status": "ok", "op": "detach", "browser": proc, "hwnd": hwnd, "tab": (target_tab or {}).get("name") or ""}


def _workspace_store_path(store_path: Any = None):
    """Return path to ~/.hark/workspaces.json (or custom path for tests)."""
    from pathlib import Path
    if store_path is not None:
        return Path(store_path)
    from hark.core.paths import resolve_user_paths
    return resolve_user_paths().root / "workspaces.json"


def _load_workspace_store(path: Any) -> dict[str, Any]:
    import json
    if not path.is_file():
        return {}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except (OSError, ValueError):
        return {}


def save_workspace(name: str, *, store_path: Any = None) -> dict[str, Any]:
    """Snapshot all visible window rects into a named workspace profile."""
    import json
    clean = " ".join(str(name or "").split()).strip()
    if not clean:
        return {"error": "save_workspace requires a profile name, e.g. 'coding'."}
    wins = desktop.list_windows().get("windows", [])
    entries: list[dict[str, Any]] = []
    for w in wins:
        hwnd = int(w.get("hwnd") or 0)
        rect = w.get("rect") or (_win_rect(hwnd) if hwnd else None)
        if not isinstance(rect, list) or len(rect) != 4:
            continue
        if (rect[2] - rect[0]) < 80 or (rect[3] - rect[1]) < 60:
            continue
        proc = str(w.get("process") or _proc_name_by_pid(int(w.get("pid") or 0)) or "")
        entries.append({"process": proc, "title": str(w.get("title") or "")[:120], "rect": [int(v) for v in rect]})
    path = _workspace_store_path(store_path)
    data = _load_workspace_store(path)
    data[clean] = {"saved_at": time.strftime("%Y-%m-%d %H:%M:%S"), "windows": entries}
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    return {"status": "ok", "op": "save_workspace", "name": clean, "count": len(entries), "path": str(path)}


def list_workspaces(*, store_path: Any = None) -> dict[str, Any]:
    """List saved workspace layout profiles and their window counts."""
    path = _workspace_store_path(store_path)
    data = _load_workspace_store(path)
    summary = {k: len(v.get("windows") or []) for k, v in data.items() if isinstance(v, dict)}
    return {"status": "ok", "op": "list_workspaces", "count": len(summary), "workspaces": summary}


def load_workspace(name: str, *, store_path: Any = None) -> dict[str, Any]:
    """Restore open windows to their saved positions/sizes for a named workspace profile."""
    clean = " ".join(str(name or "").split()).strip()
    if not clean:
        return {"error": "load_workspace requires a profile name."}
    path = _workspace_store_path(store_path)
    data = _load_workspace_store(path)
    key = next((k for k in data if k.lower() == clean.lower()), None)
    if not key or not isinstance(data.get(key), dict):
        return {"error": f"Workspace '{clean}' not found.", "available": sorted(data.keys())}
    saved = data[key].get("windows") or []
    wins = desktop.list_windows().get("windows", [])
    for w in wins:
        if not w.get("process"):
            w["process"] = _proc_name_by_pid(int(w.get("pid") or 0))
    used_hwnds: set[int] = set()
    restored = 0
    missing: list[str] = []
    for item in saved:
        proc_q = str(item.get("process") or "").lower().removesuffix(".exe")
        title_q = str(item.get("title") or "").lower()
        hit = None
        for w in wins:
            h = int(w.get("hwnd") or 0)
            if not h or h in used_hwnds:
                continue
            wp = str(w.get("process") or "").lower().removesuffix(".exe")
            wt = str(w.get("title") or "").lower()
            if (proc_q and wp == proc_q) or (title_q and title_q[:24] in wt):
                hit = w
                break
        if hit is None:
            missing.append(str(item.get("process") or item.get("title") or "unknown"))
            continue
        raw_rect = item.get("rect")
        if not isinstance(raw_rect, list) or len(raw_rect) != 4:
            continue
        try:
            l, t, r, b = (int(v) for v in raw_rect)
        except (TypeError, ValueError):
            continue
        hwnd = int(hit["hwnd"])
        used_hwnds.add(hwnd)
        if _IS_WIN and _user32 is not None:
            _user32.ShowWindow(hwnd, _SW_RESTORE)
            _user32.MoveWindow(hwnd, l, t, max(200, r - l), max(150, b - t), True)
        restored += 1
    return {"status": "ok", "op": "load_workspace", "name": key, "restored": restored, "missing": missing}
