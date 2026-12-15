"""Canonical v3 tool dispatchers: files, shell, act, screen, mission."""

from __future__ import annotations

import hashlib
from pathlib import Path
import sys
from typing import Any, Callable, Optional

from hark.tools.registry import noop_emit as _noop_emit


def _resolve_core(core_resolver: Optional[Callable[[], Any]]) -> Any:
    return core_resolver() if callable(core_resolver) else sys.modules.get("hark_core")


def _safe_int(val: Any, default: int) -> int:
    if val is None or isinstance(val, bool) or val == "":
        return default
    try:
        return int(val)
    except (TypeError, ValueError):
        return default


def _is_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool)


def _verify_written(_args: dict[str, Any], result: dict[str, Any], _ctx: dict[str, Any]) -> Optional[dict[str, Any]]:
    if result.get("status") != "applied" or not result.get("digest"):
        return None
    try:
        actual = hashlib.sha256(Path(str(result.get("path") or "")).read_text(
            encoding="utf-8", errors="replace").encode("utf-8")).hexdigest()
    except OSError as exc:
        return {"ok": False, "error": f"could not re-read the file: {exc}"}
    return {"ok": actual == result["digest"], "digest_matches": actual == result["digest"]}


def _files_mutating(args: dict[str, Any], _context: dict[str, Any]) -> bool:
    action = str(args.get("action") or "list").strip().lower()
    if action not in {"list", "find", "read", "grep", "write", "undo", "edit", "mkdir", "move"}:
        return False
    if action == "mkdir":
        return bool(str(args.get("path") or "").strip())
    if action == "move":
        return bool(str(args.get("path") or "").strip() and str(args.get("dst") or "").strip())
    if action in {"write", "undo", "edit"} and not str(args.get("path") or "").strip():
        return False
    if action in {"write", "edit"}:
        mode = str(args.get("mode") or "edit").strip().lower()
        if mode not in {"edit", "create", "append"}:
            return False
        if mode != "edit":
            return True
        try:
            from hark.tools.files import _apply_hunks, resolve_scoped_path

            target = resolve_scoped_path(str(args.get("path") or ""), _context, for_write=True)
        except Exception:
            return True
        if mode == "edit":
            if not target.is_file():
                return False
            try:
                original = target.read_text(encoding="utf-8", errors="replace")
            except OSError:
                return False
            edits = args.get("edits") if isinstance(args.get("edits"), list) else None
            _updated, err = _apply_hunks(
                original, mode,
                str(args.get("old") or ""), str(args.get("new") or ""), edits,
            )
            if err:
                return False
    return action not in {"list", "find", "read", "grep"}


def _heal_into_project(raw_path: str, ctx: dict[str, Any]) -> tuple[str, list[str]]:
    root = str(ctx.get("project_root") or "").strip()
    if not root or Path(raw_path).is_absolute():
        return "", []
    base = Path(root)
    try:
        if not base.is_dir():
            return "", []
    except OSError:
        return "", []
    hits: list[str] = []
    for child in sorted(base.iterdir()):
        try:
            if not child.is_dir() or child.is_symlink():
                continue
            cand = child / raw_path
            if cand.exists():
                hits.append(str(cand))
        except OSError:
            continue
    if not hits:
        return "", []

    def _mtime(p: str) -> float:
        try:
            return Path(p).stat().st_mtime
        except OSError:
            return 0.0

    hits.sort(key=_mtime, reverse=True)
    return hits[0], hits[1:5]


def v3_files(
    args: dict[str, Any],
    context: Optional[dict[str, Any]] = None,
    *,
    core_resolver: Optional[Callable[[], Any]] = None,
    emit_progress_fn: Optional[Callable[..., None]] = None,
) -> dict[str, Any]:
    """Canonical v3 multi-root file tool backed by hark.tools.files."""
    from hark.tools import files as fs_mod

    core = _resolve_core(core_resolver)
    emit = emit_progress_fn if callable(emit_progress_fn) else _noop_emit
    settings = core.load_settings() if core is not None else {}
    ctx = dict(context or {})
    if core is not None and not ctx.get("project_root"):
        pr = core._project_root()
        if pr is not None:
            ctx["project_root"] = str(pr)
    ctx.setdefault("fs_access_mode", str(settings.get("fs_access_mode") or "user_home"))
    action = str(args.get("action") or "list").strip().lower()
    if action == "edit":
        action = "write"
        args = {**args, "mode": str(args.get("mode") or "edit").strip().lower() or "edit"}
    raw_path = str(args.get("path") or "").strip()
    if action in {"read", "write", "undo", "mkdir"} and not raw_path:
        return {"error": f"files action='{action}' requires path.", "code": "missing_arg"}
    if action == "move" and (not raw_path or not str(args.get("dst") or "").strip()):
        return {"error": "files action='move' requires path and dst.", "code": "missing_arg"}
    healed_from: Optional[str] = None
    fuzzy_suggestions: list[str] = []
    if raw_path and action in {"list", "find", "read", "grep"} and ctx.get("project_root"):
        pr_path = Path(str(ctx["project_root"]))
        cand = Path(raw_path)
        if not cand.is_absolute() and not (pr_path / cand).exists():
            from hark.tools.self_inspect import resolve_fuzzy_workspace_path
            dct = core.get_evolution_engine().load_dictionary() if core is not None else {}
            resolved, fuzzy_suggestions = resolve_fuzzy_workspace_path(raw_path, pr_path, dictionary=dct)
            if resolved is not None:
                healed_from = raw_path
                raw_path = str(resolved)
            else:
                healed, options = _heal_into_project(raw_path, ctx)
                if healed:
                    healed_from = raw_path
                    raw_path = healed
                    fuzzy_suggestions = options
    emit("files", f"files.{action}", str(raw_path or args.get("pattern") or ""), pct=30)

    if action == "list":
        res = fs_mod.fs_list(
            path=raw_path,
            depth=_safe_int(args.get("depth"), 2),
            include_hidden=bool(args.get("include_hidden", False)),
            ctx=ctx,
            offset=_safe_int(args.get("offset"), 0),
        )
    elif action == "find":
        pat = str(args.get("pattern") or args.get("glob") or "")
        res = fs_mod.fs_find(
            pattern=pat,
            root=str(raw_path or args.get("root") or ""),
            limit=_safe_int(args.get("limit"), 40),
            ctx=ctx,
            content=bool(args.get("content", True)),
        )
    elif action == "read":
        res = fs_mod.fs_read(
            path=raw_path,
            offset=_safe_int(args.get("offset"), 1),
            limit=_safe_int(args.get("limit"), 400),
            ctx=ctx,
        )
    elif action == "grep":
        res = fs_mod.fs_grep(
            pattern=str(args.get("pattern") or ""),
            root=str(raw_path or args.get("root") or ""),
            glob=str(args.get("glob") or "*"),
            ignore_case=bool(args.get("ignore_case", True)),
            limit=_safe_int(args.get("limit"), 30),
            ctx=ctx,
        )
    elif action == "write":
        mode = str(args.get("mode") or "edit").strip().lower()
        old_txt = str(args.get("old") or "")
        new_txt = str(args.get("new") or "")
        edits = args.get("edits") if isinstance(args.get("edits"), list) else None
        res = fs_mod.fs_write(
            path=str(args.get("path") or ""),
            mode=mode,
            old=old_txt,
            new=new_txt,
            edits=edits,
            ctx=ctx,
        )
        if res.get("status") == "needs_approval":
            res = {
                **res,
                "summary": f"Write {Path(str(res.get('path') or args.get('path') or '')).name} ({mode})",
                "detail": str(res.get("diff") or ""),
                "approval_ctx": {"expected_digest": res.get("digest")},
            }
    elif action == "undo":
        res = fs_mod.fs_undo(path=str(args.get("path") or ""), ctx=ctx)
    elif action == "mkdir":
        res = fs_mod.fs_mkdir(path=str(args.get("path") or ""), ctx=ctx)
        if res.get("status") == "needs_approval":
            res = {**res, "summary": f"Create folder {Path(str(res.get('path') or args.get('path') or '')).name}",
                   "detail": f"Create directory: {res.get('path')}"}
    elif action == "move":
        res = fs_mod.fs_move(str(args.get("path") or ""), str(args.get("dst") or ""), ctx=ctx)
        if res.get("status") == "needs_approval":
            res = {**res, "summary": f"Move {Path(str(res.get('path') or '')).name} -> {Path(str(res.get('dst') or '')).name}",
                   "detail": f"Move {res.get('path')} to {res.get('dst')}"}
    else:
        return {"error": "files action must be list, find, read, grep, write, undo, mkdir, or move (edit is accepted as write with mode=edit)."}

    if isinstance(res, dict):
        if healed_from and "error" not in res:
            res = {**res, "resolved_from": healed_from}
            if fuzzy_suggestions:
                res["other_matches"] = fuzzy_suggestions
        elif "error" in res and fuzzy_suggestions:
            res = {**res, "suggestions": fuzzy_suggestions, "error": f"{res['error']} Did you mean: {', '.join(fuzzy_suggestions)}?"}

    emit("files", f"files.{action}", "done", pct=100, status="error" if "error" in res else "done")
    return res


def _shell_mutating(args: dict[str, Any], _ctx: dict[str, Any]) -> bool:
    from hark.core.policy import classify_shell_command

    return bool(classify_shell_command(str(args.get("command") or ""))["mutating"])


def v3_shell(
    args: dict[str, Any],
    context: Optional[dict[str, Any]] = None,
    *,
    core_resolver: Optional[Callable[[], Any]] = None,
    emit_progress_fn: Optional[Callable[..., None]] = None,
) -> dict[str, Any]:
    """Canonical Windows shell runner backed by hark.tools.shell.win_run."""
    from hark.tools import shell as shell_mod

    core = _resolve_core(core_resolver)
    emit = emit_progress_fn if callable(emit_progress_fn) else _noop_emit
    ctx = dict(context or {})
    if core is not None and not ctx.get("project_root"):
        pr = core._project_root()
        if pr is not None:
            ctx["project_root"] = str(pr)
    ctx.setdefault("enforce_approval_gate", False)

    cmd = str(args.get("command") or "").strip()
    cwd = str(args.get("cwd") or "").strip() or None
    sh_name = str(args.get("shell") or "powershell").strip()
    try:
        timeout = float(str(args.get("timeout") or shell_mod.DEFAULT_TIMEOUT_S).strip().rstrip("s"))
    except (TypeError, ValueError):
        return {"error": "timeout must be a number of seconds, for example 30.", "code": "invalid_arg"}
    emit("shell", "shell.run", cmd[:100], pct=25)

    res = shell_mod.win_run(cmd, cwd=cwd, shell=sh_name, timeout=timeout, ctx=ctx)

    if res.get("output"):
        try:
            from hark.core.compactor import compact_output
            folded = compact_output(str(res["output"]), kind="terminal")
            if folded.get("compressed"):
                res["output"] = folded["text"]
                res["compacted"] = True
        except Exception:
            pass

    emit("shell", "shell.done", cmd[:80], pct=100, status="done" if res.get("ok") else "error")
    return res


def _act_has_point(args: dict[str, Any]) -> bool | str:
    """True = usable numeric point, 'bad' = x/y present but unusable, False = absent."""
    if "x" not in args and "y" not in args:
        return False
    x, y = args.get("x"), args.get("y")
    if isinstance(x, bool) or isinstance(y, bool):
        return "bad"
    if isinstance(x, (int, float)) and isinstance(y, (int, float)):
        return True
    return "bad"


def _act_mutating(args: dict[str, Any], _ctx: dict[str, Any]) -> bool:
    action = str(args.get("action") or "").strip().lower()
    label = str(args.get("name") or args.get("target") or args.get("id") or "").strip()
    from hark.core import policy as policy_mod

    if action in ("open", "apps", "focus", "scroll", "media"):
        return False
    if action == "window":
        op = str(args.get("op") or args.get("direction") or args.get("kind") or "").strip().lower()
        return op == "close"
    if action == "tab":
        op = str(args.get("op") or "list").strip().lower()
        return op == "close"
    if action == "system":
        op = str(args.get("op") or args.get("kind") or "").strip().lower()
        return op in ("kill", "sleep", "paste", "empty_trash", "transform_selection")
    if action == "type":
        return bool(str(args.get("text") or "").strip())
    if action in ("click", "double_click", "right_click"):
        has_point = _act_has_point(args)
        if has_point and not label:
            return True
        if has_point == "bad":
            return True
        return bool(policy_mod.classify_desktop_action(action, label)["mutating"])
    if action == "hotkey":
        keys = str(args.get("keys") or args.get("target") or "").lower()
        if policy_mod.classify_desktop_action("hotkey", keys)["mutating"] or any(
                k in keys for k in ("enter", "return", "f4", "delete")):
            return True
        return False
    if action in ("drag", "visual_click"):
        return True
    if action == "chain":
        raw_steps = args.get("actions") if isinstance(args.get("actions"), list) else args.get("steps")
        if isinstance(raw_steps, list):
            return any(
                isinstance(st, dict) and str(st.get("action") or "").strip().lower() != "chain"
                and _act_mutating(st, _ctx)
                for st in raw_steps[:10]
            )
        return False
    return False


def v3_act(
    args: dict[str, Any],
    context: Optional[dict[str, Any]] = None,
    *,
    desktop_open_fn: Callable[[dict[str, Any], Optional[dict[str, Any]]], dict[str, Any]],
    desktop_click_fn: Callable[[dict[str, Any], Optional[dict[str, Any]]], dict[str, Any]],
    media_control_fn: Callable[[dict[str, Any], Optional[dict[str, Any]]], dict[str, Any]],
    mouse_guard: Any,
    emit_progress_fn: Optional[Callable[..., None]] = None,
) -> dict[str, Any]:
    """Canonical v3 desktop action tool: open, focus, click, double_click, right_click, drag, scroll, type, hotkey, media."""
    from hark.tools import desktop as desk_mod

    emit = emit_progress_fn if callable(emit_progress_fn) else _noop_emit
    action = str(args.get("action") or "").strip().lower()
    emit("act", f"act.{action}", str(args.get("target") or args.get("name") or args.get("keys") or "")[:80], pct=35)

    if action == "open":
        res = desktop_open_fn(args, context)
    elif action == "media":
        res = media_control_fn(
            {"action": args.get("media_action") or args.get("command") or args.get("target") or "",
             "steps": args.get("steps", 1)},
            context,
        )
    elif action == "apps":
        from hark.tools.app_discovery import APP_CATALOG
        query = str(args.get("target") or args.get("name") or "").strip()
        try:
            limit = int(args.get("amount") or 40)
        except (TypeError, ValueError):
            limit = 40
        apps = APP_CATALOG.search(query=query, limit=limit, refresh=bool(args.get("refresh", False)))
        res = {"status": "ok", "count": len(apps), "apps": apps}
    elif action == "focus":
        query = str(args.get("target") or args.get("title") or args.get("name") or "").strip()
        if not query:
            return {"error": "focus needs target=<part of the window title>. "
                             "Call screen(action='list_windows') to list open windows, then pass the title."}
        res = desk_mod.focus_window(query)
    elif action in ("click", "double_click", "right_click"):
        x, y = args.get("x"), args.get("y")
        if _is_number(x) and _is_number(y):
            btn = "right" if action == "right_click" else "left"
            clicks = 2 if action == "double_click" else 1
            mouse_guard.resume()
            res = desk_mod.desktop_click_point(int(x), int(y), button=btn, clicks=clicks, guard=mouse_guard)
        else:
            res = desktop_click_fn(args, context)
    elif action == "drag":
        try:
            mouse_guard.resume()
            res = desk_mod.desktop_drag(
                int(args["x1"]), int(args["y1"]), int(args["x2"]), int(args["y2"]),
                guard=mouse_guard,
            )
        except (KeyError, TypeError, ValueError):
            res = {"error": "drag requires integer x1, y1, x2, y2."}
    elif action == "scroll":
        x = int(args["x"]) if _is_number(args.get("x")) else None
        y = int(args["y"]) if _is_number(args.get("y")) else None
        try:
            amount = int(float(args.get("amount") or 3))
        except (TypeError, ValueError):
            return {"error": "scroll amount must be a number of wheel steps, for example 3."}
        res = desk_mod.desktop_scroll(
            direction=str(args.get("direction") or "down"),
            amount=amount,
            x=x, y=y,
        )
    elif action == "type":
        res = desk_mod.desktop_type(str(args.get("text") or ""))
    elif action == "hotkey":
        res = desk_mod.desktop_hotkey(str(args.get("keys") or args.get("target") or ""))
    elif action == "windows":
        res = {"status": "ok", **desk_mod.list_windows(include_empty=False)}
    elif action == "window":
        from hark.tools.win_windows import manage_window
        op = str(args.get("op") or args.get("direction") or args.get("kind") or "center").strip().lower()
        # Forgiving aliases: speech/window verbs the model plausibly sends.
        op = {"map": "max", "maximize": "max", "minimise": "min", "minimize": "min",
              "unmaximize": "restore", "un_maximize": "restore",
              "fullscreen": "max"}.get(op, op)
        res = manage_window(
            op=op,
            target=str(args.get("target") or args.get("name") or args.get("title") or ""),
            monitor=args.get("monitor"),
            value=args["value"] if "value" in args else args.get("amount"),
        )
    elif action == "tab":
        from hark.tools.win_windows import real_browser_tab
        op = str(args.get("op") or "list")
        idx = int(args["amount"]) if _is_number(args.get("amount")) else None
        res = real_browser_tab(
            op=op,
            query=str(args.get("target") or args.get("name") or args.get("text") or ""),
            browser=str(args.get("browser") or ""),
            index=idx,
        )
    elif action == "system":
        from hark.tools.win_system import os_control
        op = str(args.get("op") or args.get("kind") or "")
        val = args["value"] if "value" in args else (args["amount"] if "amount" in args else args.get("text"))
        res = os_control(op=op, value=val, target=str(args.get("target") or args.get("name") or ""))
    elif action == "visual_click":
        from hark.tools.visual_grounding import visual_click
        target = str(args.get("target") or args.get("name") or "").strip()
        btn = "right" if str(args.get("op") or "").lower() == "right" else "left"
        clicks = 2 if str(args.get("op") or "").lower() == "double" else 1
        res = visual_click(
            target,
            window=str(args.get("browser") or ""),
            button=btn,
            clicks=clicks,
            type_text=str(args.get("text") or ""),
            guard=mouse_guard,
            emit_fn=emit,
        )
    elif action == "visual_point":
        from hark.tools.visual_grounding import visual_point
        target = str(args.get("target") or args.get("name") or "").strip()
        res = visual_point(
            target,
            note=str(args.get("text") or args.get("value") or ""),
            window=str(args.get("browser") or ""),
            emit_fn=emit,
        )
    elif action == "chain":
        import time as _time
        raw_steps = args.get("actions") if isinstance(args.get("actions"), list) else args.get("steps")
        if not isinstance(raw_steps, list) or not raw_steps:
            return {"error": "chain requires a non-empty actions list of act step dicts."}
        if len(raw_steps) > 10:
            return {"error": f"chain supports at most 10 steps (got {len(raw_steps)})."}
        continue_on_error = bool(args.get("continue_on_error", False))
        results: list[dict[str, Any]] = []
        completed = 0
        saw_open = False
        for idx, step in enumerate(raw_steps):
            if not isinstance(step, dict):
                results.append({"step": idx, "error": "each chain step must be a dict"})
                if not continue_on_error:
                    break
                continue
            sub_action = str(step.get("action") or "").strip().lower()
            if sub_action == "chain":
                results.append({"step": idx, "error": "nested chain is not allowed"})
                if not continue_on_error:
                    break
                continue
            delay_ms = step.get("delay_ms")
            if isinstance(delay_ms, (int, float)) and delay_ms > 0:
                _time.sleep(min(float(delay_ms), 1500.0) / 1000.0)
            sub_res = v3_act(
                step,
                context,
                desktop_open_fn=desktop_open_fn,
                desktop_click_fn=desktop_click_fn,
                media_control_fn=media_control_fn,
                mouse_guard=mouse_guard,
                emit_progress_fn=emit_progress_fn,
            )
            # Auto-wait retry when a window/focus/tab step follows an open step
            if (
                saw_open
                and sub_action in ("focus", "window", "tab")
                and isinstance(sub_res, dict)
                and "error" in sub_res
            ):
                try:
                    wait_s = float(step.get("retry_wait_s", 0.25))
                except (TypeError, ValueError):
                    wait_s = 0.25
                for _ in range(8):
                    if wait_s > 0:
                        _time.sleep(min(wait_s, 0.5))
                    sub_res = v3_act(
                        step,
                        context,
                        desktop_open_fn=desktop_open_fn,
                        desktop_click_fn=desktop_click_fn,
                        media_control_fn=media_control_fn,
                        mouse_guard=mouse_guard,
                        emit_progress_fn=emit_progress_fn,
                    )
                    if not (isinstance(sub_res, dict) and "error" in sub_res):
                        break
            if sub_action == "open":
                saw_open = True
            results.append({"step": idx, "action": sub_action, "result": sub_res})
            if isinstance(sub_res, dict) and "error" in sub_res:
                if not continue_on_error:
                    break
            else:
                completed += 1
        status = "ok" if completed == len(raw_steps) else "partial"
        res = {"status": status, "completed": completed, "total": len(raw_steps), "results": results}
    else:
        return {"error": "act action must be open, apps, focus, click, double_click, right_click, drag, scroll, type, hotkey, media, windows, window, tab, system, visual_click, visual_point, or chain."}

    emit("act", f"act.{action}", "done", pct=100, status="error" if "error" in res else "done")
    return res


def v3_screen(
    args: dict[str, Any],
    context: Optional[dict[str, Any]] = None,
    *,
    desktop_context_fn: Callable[[dict[str, Any], Optional[dict[str, Any]]], dict[str, Any]],
    read_clipboard_fn: Callable[[dict[str, Any], Optional[dict[str, Any]]], dict[str, Any]],
    core_resolver: Optional[Callable[[], Any]] = None,
) -> dict[str, Any]:
    """Canonical v3 sensing tool: window, list_windows, ui, clipboard, time, capture."""
    from hark.tools import desktop as desk_mod, vision as vis_mod

    action = str(args.get("action") or "window").strip().lower()
    action = {"look": "capture", "screenshot": "capture", "see": "capture", "snap": "capture"}.get(action, action)
    if action == "window":
        info = vis_mod.get_active_window_info()
        return {"status": "ok", "window": info.get("title") or "(none)", **info}
    if action in ("list_windows", "windows"):
        return {"status": "ok", **desk_mod.list_windows(include_empty=bool(args.get("include_empty", False)))}
    if action == "ui":
        return desktop_context_fn({"what": "ui", "limit": args.get("limit", 40)}, context)
    if action == "clipboard":
        return read_clipboard_fn({}, context)
    if action == "time":
        return desktop_context_fn({"what": "time"}, context)
    if action == "downloads":
        from hark.tools.win_system import recent_downloads
        return recent_downloads(limit=_safe_int(args.get("limit"), 10), query=str(args.get("query") or ""))
    if action == "system":
        from hark.tools.win_system import system_doctor
        return system_doctor(limit=_safe_int(args.get("limit"), 8))
    if action == "clip_history":
        from hark.tools.win_system import get_clip_history
        return get_clip_history(limit=_safe_int(args.get("limit"), 10))
    if action == "capture":
        core = _resolve_core(core_resolver)
        settings = core.load_settings() if core is not None else {}
        mode = str(args.get("mode") or settings.get("vision_crop") or "window").strip().lower()
        return core.capture_screen(mode=mode) if core is not None else {"error": "core unavailable"}
    return {"error": "screen action must be window, list_windows, ui, clipboard, clip_history, downloads, system, time, or capture."}


def v3_mission(
    args: dict[str, Any],
    _context: Optional[dict[str, Any]] = None,
    *,
    core_resolver: Optional[Callable[[], Any]] = None,
) -> dict[str, Any]:
    """Canonical v3 autonomous mission tool: start, status, steer, cancel, rollback."""
    core = _resolve_core(core_resolver)
    if core is None:
        return {"error": "core unavailable"}
    action = str(args.get("action") or "status").strip().lower()
    mid = str(args.get("mission_id") or "").strip()
    if action == "start":
        goal = str(args.get("goal") or "").strip()
        if not goal:
            return {"error": "goal is required to start a mission."}
        try:
            max_steps = max(1, min(int(args.get("max_steps") or 20), 50))
        except (TypeError, ValueError):
            return {"error": "max_steps must be a number of steps (1-50), for example 20."}
        agent_id = str(args.get("agent_id") or "").strip() or None
        try:
            new_id = core.start_mission(goal, max_steps=max_steps, agent_id=agent_id)
        except ValueError as exc:
            return {"error": str(exc)}
        rec = core.MISSION_RUNNER.get_mission(new_id)
        return {"status": "started", "mission_id": new_id, "mission": rec.to_dict() if rec else {"id": new_id}}
    if action == "status":
        if mid:
            rec = core.MISSION_RUNNER.get_mission(mid)
            return rec.to_dict() if rec else {"error": f"Unknown mission '{mid}'."}
        return {"status": "ok", "missions": core.MISSION_RUNNER.list_missions()}
    if action == "steer":
        instruction = str(args.get("instruction") or "").strip()
        if not mid or not instruction:
            return {"error": "mission_id and instruction are required to steer."}
        ok = core.MISSION_RUNNER.steer(mid, instruction)
        return {"status": "steered" if ok else "not_running", "ok": ok, "mission_id": mid}
    if action == "cancel":
        if not mid:
            return {"error": "mission_id is required to cancel."}
        ok = core.MISSION_RUNNER.cancel(mid)
        return {"status": "cancelled" if ok else "not_running", "ok": ok, "mission_id": mid}
    if action == "rollback":
        if not mid:
            return {"error": "mission_id is required to rollback."}
        return core.MISSION_RUNNER.rollback(mid)
    return {"error": "mission action must be start, status, steer, cancel, or rollback."}
