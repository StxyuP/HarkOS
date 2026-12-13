"""Focused tests for Mini System HUD presentation state, GUI-CLI, tray daemon, and wiring."""

from __future__ import annotations

import ctypes
from types import SimpleNamespace

import hark_core
import hark_serve
from hark import overlay as overlay_mod, tray as tray_mod
from hark.hud_state import PresentationState, run_hud_command
from hark.tools import hotkey as hotkey_mod, win_system, win_windows


def test_presentation_state_lifecycle_and_summary():
    st = PresentationState()
    st.ingest_event({"kind": "act", "step": "act.window", "detail": "Code", "status": "working", "pct": 30, "ts": 100.0})
    snap1 = st.snapshot()
    assert snap1["phase"] == "working"
    assert "window" in snap1["headline"].lower()
    assert len(snap1["timeline"]) == 1 and snap1["timeline"][0]["status"] == "working"

    st.ingest_event({"kind": "act", "step": "act.window", "detail": "Code", "status": "done", "pct": 100, "ts": 100.45})
    snap2 = st.snapshot()
    assert snap2["phase"] == "done"
    assert len(snap2["timeline"]) == 1
    assert snap2["timeline"][0]["status"] == "done"
    assert snap2["timeline"][0]["elapsed_s"] == 0.45

    st.ingest_event({"kind": "mission", "step": "done", "detail": "Built HUD\nVerified tests", "status": "done", "pct": 100, "ts": 102.0})
    snap3 = st.snapshot()
    assert snap3["summary_card"] is not None
    assert snap3["summary_card"]["badge"] == "DONE"
    assert snap3["summary_card"]["bullets"] == ["Built HUD", "Verified tests"]

    st.set_pending_approval({"id": "apr-1", "tool": "act", "summary": "Kill notepad.exe"})
    snap4 = st.snapshot()
    assert snap4["phase"] == "approval"
    assert snap4["pending_approval"]["id"] == "apr-1"
    st.set_pending_approval(None)
    assert st.snapshot()["pending_approval"] is None
    assert st.snapshot()["phase"] == "done"


def test_run_hud_command_dispatch_and_approval_safety(monkeypatch):
    st = PresentationState()

    help_res = run_hud_command("/help", state=st)
    assert help_res["status"] == "ok"
    assert st.snapshot()["summary_card"]["badge"] == "HELP"

    monkeypatch.setattr(win_windows, "manage_window", lambda op, target="", monitor=None: {"status": "ok", "op": op, "title": target or "Code", "monitor": 1})
    snap_res = run_hud_command("/snap left Code", state=st)
    assert snap_res["status"] == "ok" and snap_res["op"] == "snap_left"

    monkeypatch.setattr(
        win_windows,
        "real_browser_tab",
        lambda op, query="", browser="", index=None: (
            {"status": "ok", "browser": "brave.exe", "tabs": [{"index": 1, "name": "Docs", "selected": True}]}
            if op == "list"
            else {"status": "ok", "op": op, "browser": "brave.exe", "tab": query or "Docs"}
        ),
    )
    tab_list = run_hud_command("/tab", state=st)
    assert tab_list["status"] == "ok"
    assert any("Docs" in b for b in st.snapshot()["summary_card"]["bullets"])

    tab_sw = run_hud_command("/tab youtube", state=st)
    assert tab_sw["op"] == "switch" and tab_sw["tab"] == "youtube"

    monkeypatch.setattr(win_system, "os_control", lambda op, value=None, target="": {"status": "ok", "op": op, "volume": 45, "muted": False})
    vol_res = run_hud_command("/vol 45", state=st)
    assert vol_res["volume"] == 45

    monkeypatch.setattr(win_system, "recent_downloads", lambda limit=8, query="": {"status": "ok", "count": 1, "files": [{"name": "spec.pdf", "size_bytes": 2048, "in_progress": False}]})
    dl_res = run_hud_command("/dl", state=st)
    assert dl_res["count"] == 1
    assert any("spec.pdf" in b for b in st.snapshot()["summary_card"]["bullets"])

    monkeypatch.setattr(win_system, "system_doctor", lambda limit=5: {"status": "ok", "cpu_pct": 12.5, "ram_used_gb": 5.0, "ram_total_gb": 16.0, "top_ram": [{"name": "Code", "ram_mb": 420}], "listening_ports": [{"port": 7865}], "monitors": [{"index": 1}]})
    doc_res = run_hud_command("/doc", state=st)
    assert doc_res["cpu_pct"] == 12.5
    assert any("CPU: 12.5%" in b for b in st.snapshot()["summary_card"]["bullets"])

    # Destructive commands without core refuse cleanly
    assert "error" in run_hud_command("/kill notepad", core=None, state=st)
    assert "error" in run_hud_command("/win close notepad", core=None, state=st)

    # With core, destructive commands route through core.run_server_tool approval gate + !mission launches core.start_mission
    routed: list[tuple[str, dict]] = []
    fake_core = SimpleNamespace(
        run_server_tool=lambda name, args, ctx: routed.append((name, args)) or {"status": "needs_approval", "note": "Confirm kill"},
        start_mission=lambda goal: "m-123",
    )
    kill_res = run_hud_command("/kill notepad", core=fake_core, state=st)
    assert kill_res["status"] == "needs_approval"
    assert routed == [("act", {"action": "system", "op": "kill", "target": "notepad"})]

    m_res = run_hud_command("!check recent logs", core=fake_core, state=st)
    assert m_res["status"] == "started" and m_res["mission_id"] == "m-123"


def test_tray_single_instance_autostart_and_callbacks(monkeypatch):
    # Fake kernel32 for SingleInstanceLock
    state = {"err": 0, "closed": []}

    class FakeK32:
        class CreateMutexW:
            argtypes = []
            restype = None

            def __new__(cls, _sa, _own, _name):
                return 999

        class CloseHandle:
            argtypes = []

            def __new__(cls, h):
                state["closed"].append(h)

    monkeypatch.setattr(tray_mod, "_IS_WIN", True)
    monkeypatch.setattr(ctypes, "WinDLL", lambda *_a, **_kw: FakeK32)
    monkeypatch.setattr(ctypes, "get_last_error", lambda: state["err"])

    lock1 = tray_mod.SingleInstanceLock("Local\\TestLock")
    assert lock1.acquire() is True
    state["err"] = 183  # ERROR_ALREADY_EXISTS
    lock2 = tray_mod.SingleInstanceLock("Local\\TestLock")
    assert lock2.acquire() is False
    assert 999 in state["closed"]
    lock1.release()

    # Fake winreg (host Windows Registry is untouched)
    store: dict[str, str] = {}

    class FakeKey:
        def __enter__(self):
            return self

        def __exit__(self, *_a):
            return False

    class FakeWinreg:
        HKEY_CURRENT_USER = object()
        KEY_READ = 1
        KEY_SET_VALUE = 2
        REG_SZ = 1

        @staticmethod
        def OpenKey(_root, _path, _res, _acc):
            return FakeKey()

        @staticmethod
        def CreateKey(_root, _path):
            return FakeKey()

        @staticmethod
        def QueryValueEx(_key, name):
            if name not in store:
                raise FileNotFoundError(name)
            return store[name], 1

        @staticmethod
        def SetValueEx(_key, name, _res, _typ, val):
            store[name] = val

        @staticmethod
        def DeleteValue(_key, name):
            store.pop(name, None)

    assert tray_mod.get_autostart(reg_mod=FakeWinreg) is False
    set_res = tray_mod.set_autostart(True, command='"C:\\py\\pythonw.exe" "C:\\hark\\hark_tray.pyw"', reg_mod=FakeWinreg)
    assert set_res["enabled"] is True and tray_mod.get_autostart(reg_mod=FakeWinreg) is True
    off_res = tray_mod.set_autostart(False, reg_mod=FakeWinreg)
    assert off_res["enabled"] is False and tray_mod.get_autostart(reg_mod=FakeWinreg) is False
    assert "hark_tray.pyw" in tray_mod.default_autostart_command()

    # Menu command callbacks
    hits: list[str] = []
    icon = tray_mod.WindowsTrayIcon(
        on_toggle_hud=lambda: hits.append("hud"),
        on_open_console=lambda: hits.append("console"),
        on_toggle_orb=lambda: hits.append("orb"),
        on_quit=lambda: hits.append("quit"),
    )
    icon.handle_menu_command(tray_mod._ID_HUD)
    icon.handle_menu_command(tray_mod._ID_CONSOLE)
    icon.handle_menu_command(tray_mod._ID_ORB)
    icon.handle_menu_command(tray_mod._ID_QUIT)
    import time
    deadline = time.time() + 1.0
    while len(hits) < 4 and time.time() < deadline:
        time.sleep(0.01)
    assert set(hits) == {"hud", "console", "orb", "quit"}


def test_hotkey_cli_and_overlay_wiring():
    assert "toggle_hud" in hotkey_mod.VALID_COMMANDS
    settings = hark_core.load_settings()
    assert "hotkey_hud" in settings and settings["hotkey_hud"] == "alt+shift+space"
    bindings = hark_serve._hotkey_bindings_from_settings(settings)
    assert bindings["toggle_hud"] == settings["hotkey_hud"]
    args = hark_serve.build_arg_parser().parse_args(["--tray", "--hud", "--hud-hotkey", "ctrl+alt+space"])
    assert args.tray is True and args.hud is True and args.hud_hotkey == "ctrl+alt+space"
    ov = overlay_mod.FloatingOrbOverlay(on_toggle_hud=lambda: None)
    assert callable(ov.on_toggle_hud)
