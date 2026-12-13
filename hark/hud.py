"""Frameless Native Presentation Mini System HUD (stdlib tkinter + Win32 ctypes, 0% CPU when hidden)."""

from __future__ import annotations

import queue
import sys
import threading
import time
from typing import Any, Optional

from hark.hud_state import PresentationState, run_hud_command

_BG_OUTER = "#0e1015"
_BG_CARD = "#171b24"
_BG_INPUT = "#12151d"
_BG_APPROVAL = "#2a1f10"
_BORDER = "#2a3142"
_FG_MAIN = "#f3f1ec"
_FG_MUTED = "#a49f96"
_FG_DIM = "#706c65"

_PHASE_STYLE: dict[str, tuple[str, str]] = {
    "idle": ("#706c65", "READY"),
    "working": ("#5ba8f7", "WORKING"),
    "approval": ("#e8a849", "CONFIRM"),
    "done": ("#3dd68c", "DONE"),
    "error": ("#f16a6a", "ERROR"),
}


class MiniSystemHud:
    """Lazy-spawned frameless Presentation HUD + GUI-CLI command bar."""

    def __init__(self, *, width: int = 560) -> None:
        self.width = max(420, int(width))
        self.state = PresentationState()
        self._lock = threading.RLock()
        self._core: Any = None
        self._sub: Any = None
        self._thread: Optional[threading.Thread] = None
        self._ready = threading.Event()
        self._stop_event = threading.Event()
        self._visible = False
        self._pinned = False
        self._compact = False
        self._pending_show = False
        self._focus_input = True
        self._root: Any = None
        self._history: list[str] = []
        self._hist_idx: int = -1
        self._sweep_pos: float = 0.0
        self._last_vitals_at: float = 0.0
        self._pos: Optional[tuple[int, int]] = None
        self._drag_origin: Optional[tuple[int, int, int, int]] = None

    def attach_core(self, core: Any) -> None:
        with self._lock:
            self._core = core
            if self._sub is not None:
                try:
                    self._sub.close()
                except Exception:
                    pass
                self._sub = None
            bus = getattr(core, "PROGRESS_BUS", None)
            if bus is not None and callable(getattr(bus, "subscribe", None)):
                self._sub = bus.subscribe()

    def _ensure_started(self) -> bool:
        with self._lock:
            if self._stop_event.is_set():
                self._stop_event.clear()
            if self._thread is not None and self._thread.is_alive():
                return True
            self._ready.clear()
            self._thread = threading.Thread(target=self._run_loop, name="hark-mini-hud", daemon=True)
            self._thread.start()
        return self._ready.wait(timeout=4.0)

    def show(self, *, focus_input: bool = True) -> bool:
        with self._lock:
            self._visible = True
            self._focus_input = bool(focus_input)
            self._pending_show = True
        return self._ensure_started()

    def hide(self) -> None:
        with self._lock:
            self._visible = False
            self._pending_show = False

    def toggle(self) -> bool:
        with self._lock:
            want = not self._visible
        if want:
            self.show(focus_input=True)
        else:
            self.hide()
        return want

    def is_visible(self) -> bool:
        with self._lock:
            return self._visible

    def stop(self) -> None:
        with self._lock:
            self._visible = False
            self._stop_event.set()
            if self._sub is not None:
                try:
                    self._sub.close()
                except Exception:
                    pass
                self._sub = None

    def _drain_events(self) -> None:
        sub = self._sub
        if sub is not None:
            for _ in range(40):
                try:
                    ev = sub.get(timeout=0)
                except queue.Empty:
                    break
                except Exception:
                    break
                self.state.ingest_event(ev)

        now = time.monotonic()
        if now - self._last_vitals_at < 1.5:
            return
        self._last_vitals_at = now
        core = self._core
        if core is not None and hasattr(core, "APPROVAL_QUEUE"):
            try:
                pending = core.APPROVAL_QUEUE.list_pending()
                if pending:
                    first = pending[0].to_dict() if hasattr(pending[0], "to_dict") else dict(pending[0])
                    self.state.set_pending_approval(first)
                else:
                    self.state.set_pending_approval(None)
            except Exception:
                pass
        try:
            from hark.tools.desktop import active_window
            from hark.tools.win_system import list_watchers

            win = active_window()
            title = str(win.get("title") or "").strip()
            if title and not title.lower().startswith("hark system hud"):
                self.state.set_vitals(window=title, watchers=len(list_watchers()))
            else:
                self.state.set_vitals(watchers=len(list_watchers()))
        except Exception:
            pass

    def _answer_approval(self, approve: bool) -> None:
        snap = self.state.snapshot()
        pending = snap.get("pending_approval") or {}
        aid = str(pending.get("id") or "")
        if not aid:
            return
        core = self._core
        queue_mod = getattr(core, "APPROVAL_QUEUE", None) or getattr(sys.modules.get("hark.core.approvals"), "APPROVAL_QUEUE", None)
        if queue_mod is None:
            return

        def _work() -> None:
            try:
                sid = "native_hud"
                issued = queue_mod.issue_proof(aid, session_id=sid, approve=approve)
                queue_mod.answer(aid, approve=approve, source="ui_click", proof=issued["proof"], session_id=sid)
                self.state.set_pending_approval(None)
            except Exception:
                pass

        threading.Thread(target=_work, daemon=True).start()

    def _run_loop(self) -> None:
        try:
            import tkinter as tk
        except Exception:
            self._ready.set()
            return

        try:
            root = tk.Tk()
            self._root = root
            root.title("Hark System HUD")
            root.overrideredirect(True)
            root.attributes("-topmost", True)
            try:
                root.attributes("-alpha", 0.96)
            except Exception:
                pass
            root.configure(bg=_BORDER)

            sw, sh = root.winfo_screenwidth(), root.winfo_screenheight()
            if self._pos is None:
                self._pos = (max(16, (sw - self.width) // 2), max(24, int(sh * 0.14)))

            shell = tk.Frame(root, bg=_BG_OUTER, bd=0)
            shell.pack(fill="both", expand=True, padx=1, pady=1)

            # Animated accent progress bar at very top
            bar_canvas = tk.Canvas(shell, height=4, bg="#182235", highlightthickness=0, bd=0)
            bar_canvas.pack(fill="x")

            # Header bar (draggable)
            head = tk.Frame(shell, bg=_BG_OUTER, padx=12, pady=8)
            head.pack(fill="x")
            brand = tk.Label(head, text="◆ HARK SYSTEM HUD", bg=_BG_OUTER, fg=_FG_MAIN, font=("Segoe UI", 9, "bold"))
            brand.pack(side="left")

            close_btn = tk.Button(head, text="×", command=self.hide, bg=_BG_OUTER, fg=_FG_MUTED,
                                  activebackground="#1e293b", activeforeground=_FG_MAIN, bd=0, padx=6, font=("Segoe UI", 11))
            close_btn.pack(side="right")

            mode_btn = tk.Button(head, text="Mini", bg="#172033", fg=_FG_MUTED, bd=0, padx=8, pady=2, font=("Segoe UI", 8))
            mode_btn.pack(side="right", padx=(0, 6))

            pin_btn = tk.Button(head, text="Pin", bg="#172033", fg=_FG_MUTED, bd=0, padx=8, pady=2, font=("Segoe UI", 8))
            pin_btn.pack(side="right", padx=(0, 6))

            phase_lbl = tk.Label(head, text="READY", bg="#1a2438", fg="#94a3b8", padx=8, pady=2, font=("Segoe UI", 8, "bold"))
            phase_lbl.pack(side="right", padx=(0, 8))

            # Presentation stage
            stage = tk.Frame(shell, bg=_BG_CARD, padx=14, pady=11)
            stage.pack(fill="x", padx=10, pady=(0, 8))

            headline_lbl = tk.Label(stage, text="HarkOS Ready", bg=_BG_CARD, fg=_FG_MAIN, font=("Segoe UI", 12, "bold"), anchor="w", justify="left")
            headline_lbl.pack(fill="x")
            subtitle_lbl = tk.Label(stage, text="", bg=_BG_CARD, fg=_FG_MUTED, font=("Segoe UI", 9), anchor="w", justify="left", wraplength=self.width - 52)
            subtitle_lbl.pack(fill="x", pady=(2, 0))

            summary_frame = tk.Frame(stage, bg="#0d1320", padx=10, pady=8)
            summary_head = tk.Frame(summary_frame, bg="#0d1320")
            summary_head.pack(fill="x")
            summary_title_lbl = tk.Label(summary_head, text="", bg="#0d1320", fg="#e2e8f0", font=("Segoe UI", 9, "bold"), anchor="w")
            summary_title_lbl.pack(side="left")
            summary_badge_lbl = tk.Label(summary_head, text="", bg="#16283f", fg="#38bdf8", padx=6, pady=1, font=("Segoe UI", 7, "bold"))
            summary_badge_lbl.pack(side="right")
            summary_body_lbl = tk.Label(summary_frame, text="", bg="#0d1320", fg="#cbd5e1", font=("Consolas", 9), anchor="w", justify="left", wraplength=self.width - 76)
            summary_body_lbl.pack(fill="x", pady=(5, 0))

            # Approval banner (visible when pending approval exists)
            approval_frame = tk.Frame(shell, bg=_BG_APPROVAL, padx=12, pady=8)
            approval_lbl = tk.Label(approval_frame, text="", bg=_BG_APPROVAL, fg="#fde68a", font=("Segoe UI", 9, "bold"), anchor="w", wraplength=self.width - 170)
            approval_lbl.pack(side="left", fill="x", expand=True)
            deny_btn = tk.Button(approval_frame, text="Deny (N)", command=lambda: self._answer_approval(False),
                                 bg="#4c1d24", fg="#fda4af", bd=0, padx=9, pady=3, font=("Segoe UI", 8, "bold"))
            deny_btn.pack(side="right", padx=(6, 0))
            approve_btn = tk.Button(approval_frame, text="Approve (Y)", command=lambda: self._answer_approval(True),
                                    bg="#14432f", fg="#6ee7b7", bd=0, padx=9, pady=3, font=("Segoe UI", 8, "bold"))
            approve_btn.pack(side="right")

            # Live step story timeline
            timeline_frame = tk.Frame(shell, bg=_BG_OUTER, padx=12, pady=2)
            timeline_lbl = tk.Label(timeline_frame, text="", bg=_BG_OUTER, fg=_FG_MUTED, font=("Consolas", 8), anchor="w", justify="left")
            timeline_lbl.pack(fill="x")

            # GUI-CLI input bar
            cmd_frame = tk.Frame(shell, bg=_BG_INPUT, padx=10, pady=7)
            cmd_frame.pack(fill="x", padx=10, pady=(4, 6))
            tk.Label(cmd_frame, text="❯", bg=_BG_INPUT, fg="#e8a849", font=("Consolas", 11, "bold")).pack(side="left", padx=(0, 6))
            cmd_var = tk.StringVar()
            entry = tk.Entry(cmd_frame, textvariable=cmd_var, bg=_BG_INPUT, fg=_FG_MAIN, insertbackground="#e8a849",
                             bd=0, relief="flat", font=("Segoe UI", 10))
            entry.pack(side="left", fill="x", expand=True)

            # Bottom vitals footer
            foot = tk.Frame(shell, bg=_BG_OUTER, padx=12, pady=5)
            foot.pack(fill="x")
            vitals_lbl = tk.Label(foot, text="Window: - · Esc hide · Tab Slide/Mini · Alt+Shift+Space",
                                  bg=_BG_OUTER, fg=_FG_DIM, font=("Segoe UI", 8), anchor="w")
            vitals_lbl.pack(fill="x")

            def _toggle_pin() -> None:
                self._pinned = not self._pinned
                pin_btn.config(text="Pinned" if self._pinned else "Pin",
                               bg="#16324f" if self._pinned else "#172033",
                               fg="#38bdf8" if self._pinned else _FG_MUTED)

            def _toggle_mode() -> None:
                self._compact = not self._compact
                mode_btn.config(text="Slide" if self._compact else "Mini")

            pin_btn.config(command=_toggle_pin)
            mode_btn.config(command=_toggle_mode)

            # Header dragging
            for widget in (head, brand):
                widget.bind("<ButtonPress-1>", lambda e: setattr(self, "_drag_origin", (e.x_root, e.y_root, self._pos[0], self._pos[1])))
                widget.bind("<B1-Motion>", lambda e: self._on_drag(e, sw, sh, root))

            def _submit(_ev=None) -> str:
                raw = cmd_var.get().strip()
                if not raw:
                    return "break"
                self._history.append(raw)
                if len(self._history) > 40:
                    self._history = self._history[-40:]
                self._hist_idx = -1
                cmd_var.set("")
                threading.Thread(target=run_hud_command, args=(raw,), kwargs={"core": self._core, "state": self.state}, daemon=True).start()
                return "break"

            def _hist(delta: int) -> str:
                if not self._history:
                    return "break"
                if self._hist_idx < 0:
                    self._hist_idx = len(self._history) - 1 if delta < 0 else 0
                else:
                    self._hist_idx = max(0, min(len(self._history) - 1, self._hist_idx + delta))
                cmd_var.set(self._history[self._hist_idx])
                entry.icursor("end")
                return "break"

            def _quick_key(approve: bool, ev: Any) -> Optional[str]:
                if self.state.snapshot().get("pending_approval") and not cmd_var.get().strip():
                    self._answer_approval(approve)
                    return "break"
                return None

            entry.bind("<Return>", _submit)
            entry.bind("<Up>", lambda _e: _hist(-1))
            entry.bind("<Down>", lambda _e: _hist(1))
            entry.bind("<Tab>", lambda _e: (_toggle_mode(), "break")[1])
            entry.bind("<Escape>", lambda _e: (self.hide(), "break")[1])
            entry.bind("<KeyPress-y>", lambda e: _quick_key(True, e))
            entry.bind("<KeyPress-n>", lambda e: _quick_key(False, e))
            root.bind("<Escape>", lambda _e: self.hide())
            root.bind("<Alt-y>", lambda _e: self._answer_approval(True))
            root.bind("<Alt-n>", lambda _e: self._answer_approval(False))

            self._ready.set()

            def _tick() -> None:
                if self._stop_event.is_set():
                    root.destroy()
                    return
                with self._lock:
                    visible = self._visible
                    need_show = self._pending_show
                    want_focus = self._focus_input
                    self._pending_show = False

                if not visible:
                    if root.state() != "withdrawn":
                        root.withdraw()
                    root.after(220, _tick)
                    return

                if root.state() == "withdrawn" or need_show:
                    px, py = self._pos or (max(16, (sw - self.width) // 2), 110)
                    root.geometry(f"{self.width}x1+{px}+{py}")
                    root.deiconify()
                    root.lift()
                    root.attributes("-topmost", True)
                    if want_focus:
                        try:
                            root.focus_force()
                            entry.focus_set()
                        except Exception:
                            pass

                self._drain_events()
                snap = self.state.snapshot()
                phase = snap["phase"]
                accent, badge_txt = _PHASE_STYLE.get(phase, _PHASE_STYLE["idle"])

                phase_lbl.config(text=badge_txt, fg=accent)
                headline_lbl.config(text=snap["headline"])
                subtitle_lbl.config(text=snap["subtitle"])

                # Progress sweep / bar
                bar_canvas.delete("all")
                cw = max(self.width - 2, bar_canvas.winfo_width())
                if phase == "working":
                    self._sweep_pos = (self._sweep_pos + 0.08) % 1.2
                    x0 = int((self._sweep_pos - 0.2) * cw)
                    bar_canvas.create_rectangle(max(0, x0), 0, min(cw, x0 + int(cw * 0.28)), 4, fill=accent, outline="")
                elif phase != "idle":
                    fill_w = int(cw * max(0.05, min(1.0, float(snap.get("pct") or 100) / 100.0)))
                    bar_canvas.create_rectangle(0, 0, fill_w, 4, fill=accent, outline="")

                # Summary & Story visibility (collapsed in compact Mini mode)
                card = snap.get("summary_card")
                if not self._compact and card:
                    summary_title_lbl.config(text=card["title"])
                    summary_badge_lbl.config(text=card["badge"], fg=accent)
                    summary_body_lbl.config(text="\n".join(f"• {b}" for b in card["bullets"]))
                    if not summary_frame.winfo_manager():
                        summary_frame.pack(fill="x", pady=(8, 0))
                elif summary_frame.winfo_manager():
                    summary_frame.pack_forget()

                pending = snap.get("pending_approval")
                if pending:
                    approval_lbl.config(text=f"Confirm {pending['tool']}: {pending['summary']}")
                    if not approval_frame.winfo_manager():
                        approval_frame.pack(fill="x", padx=10, pady=(0, 6), before=cmd_frame)
                elif approval_frame.winfo_manager():
                    approval_frame.pack_forget()

                rows = snap.get("timeline") or []
                if not self._compact and rows:
                    lines = []
                    for r in rows[:5]:
                        icon = "▶" if r["status"] == "working" else ("✕" if r["status"] == "error" else "✓")
                        dur = f" ({r['elapsed_s']:.1f}s)" if r.get("elapsed_s") is not None else ""
                        det = f" — {r['detail'][:52]}" if r.get("detail") else ""
                        lines.append(f"{icon} {r['title']}{det}{dur}")
                    timeline_lbl.config(text="\n".join(lines))
                    if not timeline_frame.winfo_manager():
                        timeline_frame.pack(fill="x", before=cmd_frame)
                elif timeline_frame.winfo_manager():
                    timeline_frame.pack_forget()

                vit = snap.get("vitals") or {}
                win_txt = (vit.get("window") or "-")[:34]
                w_cnt = vit.get("watchers", 0)
                vitals_lbl.config(text=f"Active: {win_txt}  |  Watchers: {w_cnt}  |  Tab: {'Slide' if self._compact else 'Mini'} · Esc: Hide")

                root.update_idletasks()
                req_h = max(92, min(root.winfo_reqheight(), sh - 80))
                px, py = self._pos or (max(16, (sw - self.width) // 2), 110)
                px = max(8, min(sw - self.width - 8, px))
                py = max(8, min(sh - req_h - 8, py))
                self._pos = (px, py)
                root.geometry(f"{self.width}x{req_h}+{px}+{py}")

                delay = 85 if phase in ("working", "approval") else 360
                root.after(delay, _tick)

            root.after(16, _tick)
            root.mainloop()
        except Exception:
            pass
        finally:
            self._ready.set()
            self._root = None

    def _on_drag(self, ev: Any, sw: int, sh: int, root: Any) -> None:
        if not self._drag_origin:
            return
        sx, sy, ox, oy = self._drag_origin
        nx = max(8, min(sw - self.width - 8, ox + (ev.x_root - sx)))
        ny = max(8, min(sh - 80, oy + (ev.y_root - sy)))
        self._pos = (nx, ny)
        root.geometry(f"+{nx}+{ny}")


HUD = MiniSystemHud()
__all__ = ["HUD", "MiniSystemHud"]
