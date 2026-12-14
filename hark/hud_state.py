"""Pure Presentation State Machine & GUI-CLI Command Dispatcher for Hark Mini System HUD."""

from __future__ import annotations

from collections import deque
import threading
import time
from typing import Any, Callable, Optional

_IDLE_PHASES = frozenset({"idle", "done", "error", "approval"})
_IGNORED_KINDS = frozenset({"ambient", "command"})


def _humanize_event(ev: dict[str, Any]) -> tuple[str, str]:
    """Turn a ProgressEvent dict into a clean presentation-slide headline + subtitle."""
    kind = str(ev.get("kind") or "task").strip().lower()
    step = str(ev.get("step") or "").strip()
    detail = str(ev.get("detail") or "").strip()
    status = str(ev.get("status") or "working").strip().lower()

    if kind == "act":
        sub_step = step.removeprefix("act.")
        titles = {
            "window": "Arranging window layout",
            "tab": "Updating browser tab",
            "system": "Applying OS control",
            "open": "Launching application",
            "apps": "Searching installed apps",
            "focus": "Switching focus window",
            "media": "Controlling media playback",
            "click": "Clicking desktop element",
            "type": "Typing text",
            "hotkey": "Triggering shortcut",
            "scroll": "Scrolling view",
            "drag": "Dragging element",
        }
        title = titles.get(sub_step, f"Desktop action · {sub_step or 'act'}")
        return title, detail or sub_step
    if kind == "mission":
        if step == "done":
            return "Mission Complete", detail or "Background task finished."
        if step == "failed":
            return "Mission Stopped", detail or "Background task failed."
        return f"Mission · {step or 'running'}", detail or "Executing background steps"
    if kind == "dictate":
        labels = {
            "recording": "Listening for dictation",
            "transcribing": "Refining transcript",
            "done": "Dictation pasted",
            "error": "Dictation issue",
        }
        return labels.get(step, f"Dictation · {step or 'active'}"), detail
    if kind == "orb":
        return f"Orb · {step or 'file'}", detail
    if kind == "timer":
        return "Reminder / Watcher Fired", detail or step
    if kind == "approval":
        return f"Approval · {step or 'pending'}", detail
    if kind == "tool":
        return f"Running {step or 'tool'}", detail
    label = f"{kind.capitalize()} · {step}" if step else kind.capitalize()
    if status == "error" and not detail:
        detail = "Action reported an error."
    return label, detail


def _summary_from_detail(title: str, detail: str, *, badge: str, phase: str) -> dict[str, Any]:
    raw_lines = [ln.strip(" -*\t") for ln in str(detail or "").splitlines() if ln.strip()]
    if len(raw_lines) <= 1 and len(detail) > 120:
        parts = [p.strip() for p in detail.replace("; ", ". ").split(". ") if p.strip()]
        if len(parts) > 1:
            raw_lines = parts
    bullets = [ln[:160] for ln in (raw_lines or [detail or title])[:6]]
    return {"title": title[:80], "badge": badge[:20], "bullets": bullets, "phase": phase, "ts": time.time()}


class PresentationState:
    """Thread-safe presentation state tracking live action slides, step story, and summary card."""

    def __init__(self, *, max_steps: int = 12) -> None:
        self._lock = threading.RLock()
        self.phase: str = "idle"
        self.headline: str = "HarkOS Ready"
        self.subtitle: str = "Type /help, a quick OS command, or !mission"
        self.pct: float = 0.0
        self.timeline: deque[dict[str, Any]] = deque(maxlen=max(4, int(max_steps)))
        self.summary_card: Optional[dict[str, Any]] = None
        self.pending_approval: Optional[dict[str, Any]] = None
        self.vitals: dict[str, Any] = {"window": "", "timers": 0, "watchers": 0}
        self.updated_at: float = time.time()

    def ingest_event(self, ev: dict[str, Any]) -> None:
        if not isinstance(ev, dict):
            return
        kind = str(ev.get("kind") or "").strip().lower()
        if not kind or kind in _IGNORED_KINDS:
            return
        step = str(ev.get("step") or "").strip()
        detail = str(ev.get("detail") or "").strip()
        status = str(ev.get("status") or "working").strip().lower()
        raw_pct = ev.get("pct")
        now = float(ev.get("ts") or time.time())
        title, subtitle = _humanize_event(ev)

        with self._lock:
            self.updated_at = now
            if status in ("error", "failed"):
                self.phase = "error"
                self.pct = 100.0
            elif status in ("done", "ok", "pass"):
                self.phase = "done"
                self.pct = 100.0
            else:
                self.phase = "working"
                self.pct = float(raw_pct) if isinstance(raw_pct, (int, float)) else 35.0

            if self.pending_approval and self.phase not in ("working",):
                # Keep pending approval prominent until resolved/cleared.
                self.phase = "approval"
            else:
                self.headline = title[:90]
                self.subtitle = (subtitle or step)[:160]

            if kind == "mission" and step in ("done", "failed") and detail:
                self.summary_card = _summary_from_detail(
                    "Mission Summary" if step == "done" else "Mission Failed",
                    detail,
                    badge="DONE" if step == "done" else "FAILED",
                    phase="done" if step == "done" else "error",
                )
            elif kind == "timer" and step == "fired":
                self.summary_card = _summary_from_detail(
                    "Alert Triggered",
                    detail or "Timer or watcher finished.",
                    badge="DONE",
                    phase="done",
                )

            norm_status = "error" if status in ("error", "failed") else "done" if status in ("done", "ok", "pass") else "working"
            if self.timeline and self.timeline[0]["kind"] == kind and self.timeline[0]["status"] == "working":
                top = self.timeline[0]
                top["step"] = step or top["step"]
                top["title"] = title[:80]
                if detail:
                    top["detail"] = detail[:120]
                top["status"] = norm_status
                if norm_status != "working":
                    top["elapsed_s"] = round(max(0.0, now - float(top["ts"])), 2)
            else:
                self.timeline.appendleft({
                    "key": f"{kind}:{step}",
                    "kind": kind,
                    "step": step,
                    "title": title[:80],
                    "detail": detail[:120],
                    "status": norm_status,
                    "ts": now,
                    "elapsed_s": 0.0 if norm_status != "working" else None,
                })

    def set_summary(self, title: str, bullets: list[str], *, badge: str = "SUMMARY", phase: str = "done") -> None:
        clean_bullets = [str(b).strip()[:180] for b in (bullets or []) if str(b).strip()][:8]
        with self._lock:
            now = time.time()
            self.phase = phase if phase in ("idle", "working", "approval", "done", "error") else "done"
            self.pct = 100.0 if self.phase in ("done", "error") else self.pct
            self.headline = str(title or "Summary")[:90]
            if clean_bullets:
                self.subtitle = clean_bullets[0][:160]
            self.summary_card = {
                "title": str(title or "Summary")[:80],
                "badge": str(badge or "SUMMARY")[:20],
                "bullets": clean_bullets or [self.subtitle],
                "phase": self.phase,
                "ts": now,
            }
            self.updated_at = now

    def set_pending_approval(self, item: Optional[dict[str, Any]]) -> None:
        with self._lock:
            self.updated_at = time.time()
            if not item:
                if self.pending_approval is not None:
                    self.pending_approval = None
                    if self.phase == "approval":
                        self.phase = "done" if self.summary_card else "idle"
                return
            tool = str(item.get("tool") or item.get("action") or "action")
            summary = str(item.get("summary") or item.get("detail") or "Confirm mutating desktop action")
            self.pending_approval = {"id": str(item.get("id") or ""), "tool": tool, "summary": summary[:160]}
            self.phase = "approval"
            self.headline = f"Confirm · {tool}"
            self.subtitle = summary[:160]

    def set_vitals(self, *, window: Optional[str] = None, timers: Optional[int] = None, watchers: Optional[int] = None) -> None:
        with self._lock:
            if window is not None:
                self.vitals["window"] = str(window).strip()[:80]
            if timers is not None:
                self.vitals["timers"] = max(0, int(timers))
            if watchers is not None:
                self.vitals["watchers"] = max(0, int(watchers))

    def snapshot(self) -> dict[str, Any]:
        with self._lock:
            return {
                "phase": self.phase,
                "headline": self.headline,
                "subtitle": self.subtitle,
                "pct": self.pct,
                "timeline": [dict(row) for row in self.timeline],
                "summary_card": dict(self.summary_card, bullets=list(self.summary_card["bullets"])) if self.summary_card else None,
                "pending_approval": dict(self.pending_approval) if self.pending_approval else None,
                "vitals": dict(self.vitals),
                "updated_at": self.updated_at,
            }


# ── GUI-CLI Command Dispatcher ──────────────────────────────────────────────────────────────────

_SNAP_ALIASES = {
    "left": "snap_left",
    "right": "snap_right",
    "top": "snap_top",
    "bottom": "snap_bottom",
    "center": "center",
}


def _route_mutating_act(args: dict[str, Any], core: Any) -> dict[str, Any]:
    """Run destructive HUD commands through core's approval pipeline; fail-closed if no core."""
    if core is None or not callable(getattr(core, "run_server_tool", None)):
        return {"error": f"Refused destructive action '{args.get('op') or args.get('action')}' without active core approval gate."}
    return core.run_server_tool("act", args, {})


def _record_result(
    state: Optional[PresentationState],
    *,
    kind: str,
    step: str,
    headline: str,
    res: dict[str, Any],
    bullets: Optional[list[str]] = None,
    badge: str = "OK",
) -> dict[str, Any]:
    if state is None:
        return res
    if "error" in res or res.get("refused"):
        err = str(res.get("error") or res.get("reason") or "Action failed")
        state.ingest_event({"kind": kind, "step": step, "detail": err, "status": "error", "pct": 100})
        state.set_summary(f"{headline} · Issue", [err], badge="ERROR", phase="error")
        return res
    if res.get("status") == "needs_approval":
        state.ingest_event({"kind": "approval", "step": "pending", "detail": str(res.get("note") or headline), "status": "working"})
        state.set_summary("Waiting Approval", [str(res.get("note") or f"Approve '{headline}' with Y / Deny with N.")], badge="CONFIRM", phase="approval")
        return res
    state.ingest_event({"kind": kind, "step": step, "detail": headline, "status": "done", "pct": 100})
    if bullets is not None:
        state.set_summary(headline, bullets, badge=badge, phase="done")
    return res


def run_hud_command(raw: str, *, core: Any = None, state: Optional[PresentationState] = None) -> dict[str, Any]:
    """Execute a fast Mini System HUD command (/snap, /tab, /vol, /doc, /dl, !mission, or brain query)."""
    text = str(raw or "").strip()
    if not text:
        return {"status": "noop"}

    # Background mission trigger: !<goal>
    if text.startswith("!"):
        goal = text[1:].strip()
        if not goal:
            return {"error": "Provide a mission goal after '!', for example: !check disk space."}
        if core is None or not callable(getattr(core, "start_mission", None)):
            res = {"error": "Background missions require an active core runtime."}
            return _record_result(state, kind="mission", step="failed", headline="Mission", res=res)
        if state is not None:
            state.ingest_event({"kind": "mission", "step": "start", "detail": goal, "status": "working", "pct": 15})
        try:
            mid = core.start_mission(goal)
        except ValueError as exc:
            return _record_result(state, kind="mission", step="failed", headline="Mission", res={"error": str(exc)})
        res = {"status": "started", "mission_id": mid, "goal": goal}
        return _record_result(
            state,
            kind="mission",
            step="running",
            headline="Mission Started",
            res=res,
            bullets=[f"Goal: {goal}", f"ID: {mid}", "Live progress will update here as steps complete."],
            badge="RUNNING",
        )

    # Slash command (also accept bare 'help' / '?')
    if text.lower() in ("help", "?"):
        text = "/help"
    if text.startswith("/"):
        tokens = text[1:].strip().split()
        cmd = (tokens[0].lower() if tokens else "help")
        rest = text[1:].strip()[len(cmd):].strip()
        args_list = tokens[1:]

        if state is not None:
            state.ingest_event({"kind": "act", "step": f"act.{cmd}", "detail": text, "status": "working", "pct": 35})

        if cmd in ("help", "?"):
            bullets = [
                "/snap <left|right|top|bottom|center> [win] · /win <max|min|pin|unpin|move_monitor|close>",
                "/tab [list|switch|close|new|detach] [query] · real Chrome/Brave/Edge tabs",
                "/vol [0-100] [app] · /mute [app] · /bright [0-100] · /dark · /dnd · /lock",
                "/dl [query] · /doc (CPU/RAM/ports) · /clip [copy text] · /apps [q] · /open <app>",
                "/watch <process|download> [target] · !<goal> (background mission)",
            ]
            res = {"status": "ok", "command": "help"}
            return _record_result(state, kind="act", step="act.help", headline="HUD Command Reference", res=res, bullets=bullets, badge="HELP")

        if cmd == "snap":
            from hark.tools.win_windows import manage_window

            dir_tok = (args_list[0].lower() if args_list else "center")
            op = _SNAP_ALIASES.get(dir_tok, dir_tok)
            target = " ".join(args_list[1:]).strip()
            res = manage_window(op, target=target)
            title = str(res.get("title") or target or "active window")
            return _record_result(
                state, kind="act", step="act.window", headline=f"Window · {op}",
                res=res, bullets=[f"Window: {title}", f"Layout: {op}"],
            )

        if cmd == "win":
            from hark.tools.win_windows import manage_window

            op = (args_list[0].lower() if args_list else "center")
            target = " ".join(args_list[1:]).strip()
            if op == "close":
                res = _route_mutating_act({"action": "window", "op": "close", "target": target}, core)
            else:
                res = manage_window(op, target=target)
            return _record_result(
                state, kind="act", step="act.window", headline=f"Window · {op}",
                res=res, bullets=[f"Window: {res.get('title') or target or 'active'}", f"Monitor: #{res.get('monitor', 1)}"],
            )

        if cmd in ("tab", "tabs"):
            from hark.tools.win_windows import TAB_OPS, real_browser_tab

            if not args_list:
                op, query = "list", ""
            elif args_list[0].lower() in TAB_OPS:
                op, query = args_list[0].lower(), " ".join(args_list[1:]).strip()
            else:
                op, query = "switch", rest

            if op == "close":
                res = _route_mutating_act({"action": "tab", "op": "close", "target": query}, core)
            else:
                res = real_browser_tab(op, query=query)

            bullets = []
            if op == "list" and res.get("tabs"):
                for t in (res.get("tabs") or [])[:6]:
                    mark = "* " if t.get("selected") else ""
                    bullets.append(f"[{t.get('index')}] {mark}{t.get('name')}")
            elif res.get("tab"):
                bullets.append(f"Browser: {res.get('browser', 'browser')} · Tab: {res.get('tab')}")
            elif res.get("status") == "ok":
                bullets.append(f"Browser {res.get('browser', '')} · {op} OK")
            return _record_result(state, kind="act", step="act.tab", headline=f"Browser Tabs · {op}", res=res, bullets=bullets or None)

        if cmd in ("vol", "volume", "mute", "unmute", "toggle_mute", "bright", "brightness", "dark", "dark_mode", "dnd", "lock"):
            from hark.tools.win_system import os_control

            op_map = {"vol": "volume", "bright": "brightness", "dark": "dark_mode"}
            op = op_map.get(cmd, cmd)
            value: Any = None
            target = ""
            if op in ("volume", "brightness") and args_list:
                try:
                    float(args_list[0])
                    value = args_list[0]
                    target = " ".join(args_list[1:]).strip()
                except ValueError:
                    target = rest
            elif op in ("mute", "unmute", "toggle_mute") and args_list:
                target = rest
            elif op in ("dark_mode", "dnd") and args_list:
                value = args_list[0]

            res = os_control(op, value=value, target=target)
            bullets = []
            if "volume" in res:
                bullets.append(f"Volume: {res['volume']}% · Muted: {res.get('muted')}" + (f" ({res['target']})" if res.get("target") else ""))
            elif "brightness" in res:
                bullets.append(f"Brightness: {res['brightness']}%")
            elif "dark_mode" in res:
                bullets.append(f"Dark mode: {'ON' if res['dark_mode'] else 'OFF'}")
            elif "dnd" in res:
                bullets.append(f"Do Not Disturb: {'ON' if res['dnd'] else 'OFF'}")
            elif res.get("status") == "ok":
                bullets.append(f"OS action '{op}' completed")
            return _record_result(state, kind="act", step="act.system", headline=f"System · {op}", res=res, bullets=bullets or None)

        if cmd in ("kill", "sleep"):
            act_args: dict[str, Any] = {"action": "system", "op": cmd}
            if cmd == "kill" and rest:
                act_args["target"] = rest
            res = _route_mutating_act(act_args, core)
            return _record_result(state, kind="act", step="act.system", headline=f"System · {cmd}", res=res,
                                  bullets=[f"Completed {cmd} {rest}".strip()] if res.get("status") == "ok" else None)

        if cmd in ("dl", "downloads"):
            from hark.tools.win_system import recent_downloads

            res = recent_downloads(limit=8, query=rest)
            bullets = [
                f"{'[DL] ' if f.get('in_progress') else ''}{f['name']} ({max(1, round(f['size_bytes'] / 1024))} KB)"
                for f in (res.get("files") or [])[:6]
            ] or ["No matching files in Downloads."]
            return _record_result(state, kind="act", step="act.downloads", headline="Recent Downloads", res=res, bullets=bullets, badge=f"{res.get('count', 0)} FILES")

        if cmd in ("doc", "doctor", "sys"):
            from hark.tools.win_system import system_doctor

            res = system_doctor(limit=5)
            bullets: list[str] = []
            if "cpu_pct" in res:
                bullets.append(f"CPU: {res['cpu_pct']}% · RAM: {res.get('ram_used_gb')} / {res.get('ram_total_gb')} GB")
            top_ram = res.get("top_ram") or []
            if top_ram:
                top_str = ", ".join(f"{p['name']} ({p['ram_mb']} MB)" for p in top_ram[:3])
                bullets.append(f"Top RAM: {top_str}")
            ports = res.get("listening_ports") or []
            mons = res.get("monitors") or []
            bullets.append(f"Listening TCP ports: {len(ports)} · Active monitors: {len(mons)}")
            return _record_result(state, kind="act", step="act.system", headline="System Doctor", res=res, bullets=bullets, badge="HEALTH")

        if cmd == "clip":
            from hark.tools.win_system import get_clip_history, os_control

            if rest:
                res = os_control("copy", value=rest)
                return _record_result(state, kind="act", step="act.clip", headline="Copied to Clipboard", res=res, bullets=[f"Copied {res.get('chars', len(rest))} chars"])
            res = get_clip_history(limit=6)
            bullets = [f"[{i + 1}] {it['text'][:100]}" for i, it in enumerate(res.get("items") or [])] or ["Clipboard history is empty."]
            return _record_result(state, kind="act", step="act.clip", headline="Clipboard History", res=res, bullets=bullets, badge=f"{res.get('count', 0)} ITEMS")

        if cmd == "apps":
            from hark.tools.app_discovery import APP_CATALOG

            apps = APP_CATALOG.search(query=rest, limit=8)
            res = {"status": "ok", "count": len(apps), "apps": apps}
            bullets = [f"{a.get('name')} ({a.get('source', 'app')})" for a in apps[:6]] or ["No matching apps found."]
            return _record_result(state, kind="act", step="act.apps", headline=f"Apps{': ' + rest if rest else ''}", res=res, bullets=bullets, badge=f"{len(apps)} FOUND")

        if cmd == "open":
            from hark.tools.desktop_launcher import desktop_open

            res = desktop_open({"target": rest})
            return _record_result(state, kind="act", step="act.open", headline=f"Open · {rest}", res=res, bullets=[f"Launched {res.get('opened') or rest}"])

        if cmd == "watch":
            from hark.tools.win_system import watch_target

            w_kind = (args_list[0].lower() if args_list else "download")
            if w_kind not in ("process", "download"):
                w_target = rest
                w_kind = "process"
            else:
                w_target = " ".join(args_list[1:]).strip()
            cb: Optional[Callable[[str], None]] = None
            if core is not None and hasattr(core, "PROGRESS_BUS"):
                cb = lambda msg: core.PROGRESS_BUS.emit("timer", "fired", msg, pct=100, status="done")
            elif state is not None:
                cb = lambda msg: state.ingest_event({"kind": "timer", "step": "fired", "detail": msg, "status": "done", "pct": 100})
            res = watch_target(w_kind, w_target, on_done=cb)
            msg = res.get("note") or f"Watching {w_kind}: {w_target or 'Downloads'}"
            return _record_result(state, kind="timer", step="watch", headline="Watcher Active", res=res, bullets=[msg], badge=res.get("status", "WATCH").upper())

        err_res = {"error": f"Unknown HUD command '/{cmd}'. Type /help for available commands."}
        return _record_result(state, kind="act", step="act.unknown", headline="Unknown Command", res=err_res)

    # Plain natural text -> quick BrainClient response if available
    if core is not None and callable(getattr(core, "get_brain_client", None)):
        if state is not None:
            state.ingest_event({"kind": "tool", "step": "brain", "detail": text[:100], "status": "working", "pct": 30})
        try:
            brain = core.get_brain_client()
            out = brain.chat([
                {"role": "system", "content": "Reply concisely in 2-4 short bullet lines without filler."},
                {"role": "user", "content": text},
            ])
            reply = str(out.get("text") or out.get("content") or "").strip()
            if reply:
                lines = [ln.strip(" -*\t") for ln in reply.splitlines() if ln.strip()][:6]
                res = {"status": "ok", "reply": reply}
                return _record_result(state, kind="tool", step="brain", headline="Hark Response", res=res, bullets=lines, badge="ANSWER")
        except Exception as exc:
            return _record_result(state, kind="tool", step="brain", headline="Brain Query", res={"error": str(exc)})

    hint = {"status": "ok", "hint": "Use /help for commands or prefix with ! to launch a background mission."}
    if state is not None:
        state.set_summary("Quick Command Hint", ["Prefix with / (e.g. /snap left, /tab, /vol 50, /doc, /dl) or ! to start a mission."], badge="TIP", phase="idle")
    return hint
