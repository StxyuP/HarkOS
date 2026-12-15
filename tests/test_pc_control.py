"""Focused unit tests for the Lean PC Control Pack (window, tab, system, downloads, watchers)."""

from __future__ import annotations

import json
import os
import subprocess
import time
from pathlib import Path
from types import SimpleNamespace

import hark_core
from hark.tools import files as files_mod, win_system, win_windows
from hark.tools.desktop_local import set_timer
from hark.tools.tool_dispatch import _act_mutating


def test_compute_window_rect_primary_and_secondary():
    assert win_windows.compute_window_rect("snap_left", (0, 0, 1920, 1040)) == (0, 0, 960, 1040)
    assert win_windows.compute_window_rect("snap_right", (0, 0, 1920, 1040)) == (960, 0, 960, 1040)
    assert win_windows.compute_window_rect("snap_top", (1920, 0, 3840, 1040)) == (1920, 0, 1920, 520)
    assert win_windows.compute_window_rect("snap_bottom", (1920, 0, 3840, 1040)) == (1920, 520, 1920, 520)
    cx, cy, cw, ch = win_windows.compute_window_rect("center", (0, 0, 1920, 1040))
    assert (cw, ch) == (1440, 832)
    assert (cx, cy) == (240, 104)
    assert win_windows.compute_window_rect("unknown", (0, 0, 100, 100)) is None


def test_manage_window_mocked(monkeypatch):
    calls: list[tuple] = []

    class FakeUser32:
        def ShowWindow(self, hwnd, cmd):
            calls.append(("show", hwnd, cmd))
            return True

        def MoveWindow(self, hwnd, x, y, w, h, repaint):
            calls.append(("move", hwnd, x, y, w, h, repaint))
            return True

        def SetWindowPos(self, hwnd, insert_after, x, y, cx, cy, flags):
            calls.append(("pos", hwnd, insert_after, flags))
            return True

        def PostMessageW(self, hwnd, msg, wp, lp):
            calls.append(("post", hwnd, msg))
            return True

    monkeypatch.setattr(win_windows, "_IS_WIN", True)
    monkeypatch.setattr(win_windows, "_user32", FakeUser32())
    monkeypatch.setattr(
        win_windows,
        "list_monitors",
        lambda: [
            {"index": 1, "primary": True, "bounds": [0, 0, 1920, 1080], "work": [0, 0, 1920, 1040]},
            {"index": 2, "primary": False, "bounds": [1920, 0, 3840, 1080], "work": [1920, 0, 3840, 1040]},
        ],
    )
    monkeypatch.setattr(
        win_windows,
        "_resolve_target_window",
        lambda target: ({"hwnd": 101, "title": "Code", "process": "Code.exe", "rect": [100, 100, 900, 700]}, None),
    )

    res = win_windows.manage_window("snap_left", "Code")
    assert res["status"] == "ok" and res["rect"] == [0, 0, 960, 1040]
    assert ("show", 101, 9) in calls and ("move", 101, 0, 0, 960, 1040, True) in calls

    assert win_windows.manage_window("pin", "Code")["op"] == "pin"
    assert ("pos", 101, -1, 3) in calls
    assert win_windows.manage_window("unpin", "Code")["op"] == "unpin"
    assert ("pos", 101, -2, 3) in calls

    moved = win_windows.manage_window("move_monitor", "Code")
    assert moved["status"] == "ok" and moved["monitor"] == 2
    assert moved["rect"][0] >= 1920

    assert win_windows.manage_window("close", "Code")["op"] == "close"
    assert ("post", 101, 0x0010) in calls
    assert "error" in win_windows.manage_window("bad_op", "Code")


def test_real_browser_tab_mocked(monkeypatch):
    monkeypatch.setattr(win_windows, "_IS_WIN", True)
    monkeypatch.setattr(win_windows, "_focus_hwnd", lambda _h: True)
    monkeypatch.setattr(
        win_windows,
        "find_browser_window",
        lambda _b="": {"hwnd": 77, "title": "Brave", "process": "brave.exe"},
    )
    sample_tabs = [
        {"index": 1, "name": "GitHub", "selected": True, "rect": [100, 10, 160, 34]},
        {"index": 2, "name": "YouTube Music", "selected": False, "rect": [260, 10, 160, 34]},
    ]
    monkeypatch.setattr(win_windows.desktop, "uia_list_tabs", lambda _h: {"ok": True, "tabs": sample_tabs})
    monkeypatch.setattr(
        win_windows.desktop,
        "uia_select_tab",
        lambda _h, query="", index=None: (
            {"ok": True, "index": 2, "name": "YouTube Music", "rect": [260, 10, 160, 34]}
            if "youtube" in str(query).lower() or index == 2
            else {"ok": False, "error": "tab not found", "tabs": ["GitHub", "YouTube Music"]}
        ),
    )
    actions: list[tuple] = []
    monkeypatch.setattr(win_windows.desktop, "desktop_hotkey", lambda k: actions.append(("hk", k)) or {"status": "ok"})
    monkeypatch.setattr(win_windows.desktop, "desktop_type", lambda t: actions.append(("type", t)) or {"status": "ok"})
    monkeypatch.setattr(win_windows.desktop, "desktop_drag", lambda x1, y1, x2, y2: actions.append(("drag", x1, y1, x2, y2)) or {"status": "ok"})

    listed = win_windows.real_browser_tab("list")
    assert listed["status"] == "ok" and listed["count"] == 2

    switched = win_windows.real_browser_tab("switch", query="youtube")
    assert switched["status"] == "ok" and switched["tab"] == "YouTube Music"

    # Closing by non-matching query must NOT fire Ctrl+W
    miss_close = win_windows.real_browser_tab("close", query="nonexistent")
    assert "error" in miss_close and actions == []

    ok_close = win_windows.real_browser_tab("close", query="youtube")
    assert ok_close["status"] == "ok" and ("hk", "ctrl+w") in actions

    actions.clear()
    new_tab = win_windows.real_browser_tab("new", query="https://example.com")
    assert new_tab["status"] == "ok"
    assert ("hk", "ctrl+t") in actions and ("type", "https://example.com") in actions and ("hk", "enter") in actions

    actions.clear()
    det = win_windows.real_browser_tab("detach")
    assert det["status"] == "ok" and actions == [("drag", 180, 27, 180, 177)]


def test_os_control_guards_mutating_and_clipboard(monkeypatch):
    def boom(*_a, **_kw):
        raise AssertionError("taskkill must never run for protected processes")

    monkeypatch.setattr(subprocess, "run", boom)
    for pname in ("explorer", "explorer.exe", "csrss", "svchost", "lsass", "dwm", str(os.getpid())):
        res = win_system.os_control("kill", target=pname)
        assert "error" in res

    # Mutating classification contract
    assert _act_mutating({"action": "window", "op": "snap_left"}, {}) is False
    assert _act_mutating({"action": "window", "op": "pin"}, {}) is False
    assert _act_mutating({"action": "window", "op": "close"}, {}) is True
    assert _act_mutating({"action": "tab", "op": "switch"}, {}) is False
    assert _act_mutating({"action": "tab", "op": "close"}, {}) is True
    assert _act_mutating({"action": "system", "op": "volume", "value": "50"}, {}) is False
    assert _act_mutating({"action": "system", "op": "dark_mode"}, {}) is False
    assert _act_mutating({"action": "system", "op": "lock"}, {}) is False
    assert _act_mutating({"action": "system", "op": "kill", "target": "notepad"}, {}) is True
    assert _act_mutating({"action": "system", "op": "sleep"}, {}) is True

    # Clipboard ring buffer skips secrets & deduplicates
    win_system._CLIP_HISTORY.clear()
    assert win_system.record_clipboard("sk-abc12345678901234567890") is False
    assert win_system.record_clipboard("hello hark") is True
    assert win_system.record_clipboard("hello hark") is False
    assert win_system.record_clipboard("second item") is True
    hist = win_system.get_clip_history(5)
    assert hist["count"] == 2
    assert hist["items"][0]["text"] == "second item"
    assert hist["items"][1]["text"] == "hello hark"


def test_recent_downloads_sorts_and_flags_partial(tmp_path: Path):
    old_f = tmp_path / "report-old.pdf"
    new_f = tmp_path / "installer-new.exe.crdownload"
    other = tmp_path / "readme.txt"
    old_f.write_bytes(b"a" * 10)
    new_f.write_bytes(b"b" * 20)
    other.write_bytes(b"c" * 5)
    now = time.time()
    os.utime(old_f, (now - 300, now - 300))
    os.utime(other, (now - 100, now - 100))
    os.utime(new_f, (now - 5, now - 5))

    res = win_system.recent_downloads(limit=5, downloads_dir=tmp_path)
    assert res["status"] == "ok" and res["count"] == 3
    assert res["files"][0]["name"] == "installer-new.exe.crdownload"
    assert res["files"][0]["in_progress"] is True
    assert res["files"][1]["in_progress"] is False

    filtered = win_system.recent_downloads(limit=5, query="report", downloads_dir=tmp_path)
    assert [f["name"] for f in filtered["files"]] == ["report-old.pdf"]


def test_watch_target_and_set_timer_integration():
    # Process not running -> immediate friendly status
    local_store: dict = {}
    miss = win_system.watch_target("process", "fake.exe", watchers=local_store, check_fn=lambda: False)
    assert miss["status"] == "not_running"

    # Process running -> exits -> on_done fires
    checks = iter([True, True, False])
    fired: list[str] = []
    done = win_system.watch_target(
        "process",
        "ffmpeg.exe",
        label="ffmpeg done",
        poll_sec=0.02,
        on_done=fired.append,
        watchers=local_store,
        check_fn=lambda: next(checks, False),
    )
    assert done["status"] == "watching" and done["id"].startswith("w-")
    deadline = time.time() + 1.5
    while not fired and time.time() < deadline:
        time.sleep(0.02)
    assert fired == ["ffmpeg done"]

    # set_timer(action="list") returns watchers list safely alongside timers
    listed = set_timer({"action": "list"}, timers={})
    assert listed["status"] == "ok" and isinstance(listed.get("watchers"), list)


def test_capture_clipboard_and_everything_safety(monkeypatch, tmp_path: Path):
    monkeypatch.setattr(win_system, "capture_clipboard_image", lambda max_width=1280: {"image": "abc", "mime": "image/jpeg", "mode": "clipboard"})
    out = hark_core.capture_screen(mode="clipboard")
    assert out["mode"] == "clipboard" and out["image"] == "abc"

    # screen_look=False still gates clipboard image capture
    orig_load = hark_core.load_settings
    monkeypatch.setattr(hark_core, "load_settings", lambda: {**orig_load(), "screen_look": False})
    blocked = hark_core.capture_screen(mode="clipboard")
    assert "error" in blocked
    monkeypatch.setattr(hark_core, "load_settings", orig_load)

    # everything_find returns None gracefully when es.exe unavailable
    monkeypatch.setattr(win_system.shutil, "which", lambda _n: None)
    assert win_system.everything_find("foo", str(tmp_path)) is None

    # When es.exe returns secret + outside-root + valid files, only safe inside-root matches survive
    (tmp_path / "safe.py").write_text("ok", encoding="utf-8")
    (tmp_path / ".env").write_text("SECRET=1", encoding="utf-8")
    outside = tmp_path.parent / "outside_pc_test.py"
    outside.write_text("x", encoding="utf-8")
    try:
        monkeypatch.setattr(win_system, "_IS_WIN", True)
        monkeypatch.setattr(win_system.shutil, "which", lambda n: "es.exe" if "es" in n else None)
        monkeypatch.setattr(
            win_system.subprocess,
            "run",
            lambda *a, **kw: SimpleNamespace(
                returncode=0,
                stdout=f"{tmp_path / '.env'}\n{outside}\n{tmp_path / 'safe.py'}\n",
            ),
        )
        hits = win_system.everything_find("safe", str(tmp_path), limit=10)
        assert hits and [h["rel"] for h in hits] == ["safe.py"]
    finally:
        outside.unlink(missing_ok=True)


def test_tool_catalog_with_pc_control_within_cap():
    settings = {**hark_core.load_settings(), "browser_tools": True, "screen_look": True}
    cat = hark_core.tool_catalog(settings)
    assert len(cat) == 19
    by_name = {t["declaration"]["name"]: t["declaration"] for t in cat}
    assert {"window", "tab", "system"} <= set(by_name["act"]["parameters"]["properties"]["action"]["enum"])
    assert {"downloads", "system", "clip_history"} <= set(by_name["screen"]["parameters"]["properties"]["action"]["enum"])
    assert "clipboard" in by_name["screen"]["parameters"]["properties"]["mode"]["enum"]
    assert "watch" in by_name["set_timer"]["parameters"]["properties"]["action"]["enum"]
    assert "clipboard" in by_name["look"]["parameters"]["properties"]["mode"]["enum"]
    total_chars = sum(len(json.dumps(t["declaration"], ensure_ascii=False)) for t in cat)
    assert total_chars <= 10300, f"Schema chars {total_chars} exceeded unlocked 10,300-char cap"


def test_passive_context_fast_win32():
    import time
    from hark.tools.win_windows import get_passive_context

    t0 = time.perf_counter()
    ctx = get_passive_context()
    elapsed_ms = (time.perf_counter() - t0) * 1000
    assert isinstance(ctx, dict) and "process" in ctx and "title" in ctx
    assert elapsed_ms < 250, f"get_passive_context too slow: {elapsed_ms:.1f}ms"


def test_act_chain_batch_and_mutating_classification():
    from hark.tools.tool_dispatch import _act_mutating, v3_act

    calls = []

    def fake_open(args, _ctx):
        calls.append(("open", args.get("target")))
        if args.get("target") == "FAIL":
            return {"error": "boom"}
        return {"status": "opened", "target": args.get("target")}

    class DummyGuard:
        def resume(self):
            pass

    # 1. Multi-step success
    res = v3_act(
        {"action": "chain", "actions": [{"action": "open", "target": "A"}, {"action": "open", "target": "B"}]},
        {},
        desktop_open_fn=fake_open,
        desktop_click_fn=lambda a, c: {"status": "ok"},
        media_control_fn=lambda a, c: {"status": "ok"},
        mouse_guard=DummyGuard(),
    )
    assert res["status"] == "ok" and res["completed"] == 2 and res["total"] == 2
    assert calls == [("open", "A"), ("open", "B")]

    # 2. Stop on error
    res_err = v3_act(
        {"action": "chain", "actions": [{"action": "open", "target": "FAIL"}, {"action": "open", "target": "C"}]},
        {},
        desktop_open_fn=fake_open,
        desktop_click_fn=lambda a, c: {"status": "ok"},
        media_control_fn=lambda a, c: {"status": "ok"},
        mouse_guard=DummyGuard(),
    )
    assert res_err["status"] == "partial" and res_err["completed"] == 0 and len(res_err["results"]) == 1

    # 3. Nested chain rejected & max 10 cap
    res_nested = v3_act(
        {"action": "chain", "actions": [{"action": "chain", "actions": []}]},
        {},
        desktop_open_fn=fake_open,
        desktop_click_fn=lambda a, c: {"status": "ok"},
        media_control_fn=lambda a, c: {"status": "ok"},
        mouse_guard=DummyGuard(),
    )
    assert res_nested["status"] == "partial" and "nested" in res_nested["results"][0]["error"]

    res_cap = v3_act(
        {"action": "chain", "actions": [{"action": "open", "target": str(i)} for i in range(11)]},
        {},
        desktop_open_fn=fake_open,
        desktop_click_fn=lambda a, c: {"status": "ok"},
        media_control_fn=lambda a, c: {"status": "ok"},
        mouse_guard=DummyGuard(),
    )
    assert "error" in res_cap

    # 4. Mutating classification propagates from any mutating child step
    assert _act_mutating({"action": "chain", "actions": [{"action": "open", "target": "x"}]}, {}) is False
    assert _act_mutating({"action": "chain", "actions": [{"action": "open", "target": "x"}, {"action": "drag"}]}, {}) is True


def test_visual_grounding_bbox_math_and_click():
    from hark.tools.tool_dispatch import _act_mutating
    from hark.tools.visual_grounding import bbox_to_screen_point, parse_bbox_response, visual_click

    # 1. Parse JSON and fenced JSON
    parsed = parse_bbox_response('```json\n{"found": true, "box_2d": [200, 400, 400, 600], "label": "Send"}\n```')
    assert parsed == {"found": True, "box_2d": [200, 400, 400, 600], "label": "Send"}
    assert parse_bbox_response('{"found": false, "reason": "hidden"}') == {"found": False, "reason": "hidden"}

    # 2. Exact coordinate math: window [100, 200, 1100, 700] (w=1000, h=500), box [200, 400, 400, 600] -> center (500/1000, 300/1000) -> (600, 350)
    assert bbox_to_screen_point([200, 400, 400, 600], [100, 200, 1100, 700]) == (600, 350)

    # 3. End-to-end visual_click with mocked capture + locate + click + type
    clicked = []
    typed = []
    res = visual_click(
        "Send button",
        type_text="hello",
        capture_fn=lambda **kw: {"image": "AA==", "mime": "image/jpeg", "rect": [100, 200, 1100, 700], "window": "LINE"},
        locate_fn=lambda img, mime, tgt: {"found": True, "box_2d": [200, 400, 400, 600], "label": "Send"},
        click_fn=lambda x, y, **kw: (clicked.append((x, y)), {"status": "clicked"})[1],
        type_fn=lambda txt: (typed.append(txt), {"status": "typed"})[1],
    )
    assert res["status"] == "clicked" and res["x"] == 600 and res["y"] == 350 and res["typed"] == "hello"
    assert clicked == [(600, 350)] and typed == ["hello"]

    # 4. Not-found returns clean error without clicking
    res_miss = visual_click(
        "Missing icon",
        capture_fn=lambda **kw: {"image": "AA==", "mime": "image/jpeg", "rect": [0, 0, 1000, 1000], "window": "Discord"},
        locate_fn=lambda img, mime, tgt: {"found": False, "reason": "not visible"},
    )
    assert "error" in res_miss and "not visible" in res_miss["error"]

    # 5. Mutating classification
    assert _act_mutating({"action": "visual_click", "target": "Send"}, {}) is True


def test_hark_serve_native_app_flag_parses():
    import hark_serve

    args = hark_serve.build_arg_parser().parse_args(["--port", "7865", "--native-app"])
    assert args.port == 7865 and args.native_app is True


def test_native_win32_superpowers_battery_reveal_paste_notify():
    import time
    from hark.tools.tool_dispatch import _act_mutating
    from hark.tools.win_system import SYSTEM_OPS, os_control

    assert {"battery", "reveal", "paste", "notify"} <= SYSTEM_OPS

    # 1. Pure Win32 battery check (<50ms)
    t0 = time.perf_counter()
    bat = os_control("battery")
    dt_ms = (time.perf_counter() - t0) * 1000
    assert bat.get("status") == "ok" and "plugged_in" in bat and dt_ms < 250

    # 2. Reveal blocks secrets and missing paths
    assert "error" in os_control("reveal", target=".env")
    assert "error" in os_control("reveal", target="C:/definitely_missing_hark_path_999.txt")

    # 3. Paste blocks secret patterns and is classified as mutating
    assert "error" in os_control("paste", value="sk-1234567890abcdef123456")
    assert _act_mutating({"action": "system", "op": "paste", "value": "hi"}, {}) is True
    assert _act_mutating({"action": "system", "op": "battery"}, {}) is False


def test_system_audio_loopback_clamp_and_summary(tmp_path):
    from hark.tools.system_audio import clamp_duration, listen_and_summarize
    from hark.tools.win_system import SYSTEM_OPS

    assert "listen_audio" in SYSTEM_OPS
    assert clamp_duration(0) == 1.0
    assert clamp_duration(999) == 60.0
    assert clamp_duration("bad") == 8.0

    fake_wav = tmp_path / "clip.wav"
    fake_wav.write_bytes(b"RIFF....WAVE")
    out = listen_and_summarize(
        seconds=5,
        prompt="สรุป",
        capture_fn=lambda seconds=8.0: {"status": "ok", "path": str(fake_wav), "seconds": seconds, "backend": "mock"},
        summarize_fn=lambda p, prompt="": {"status": "ok", "summary": "สรุปเสียงจากคอมแล้ว", "model": "gemini-flash"},
    )
    assert out["status"] == "ok" and out["op"] == "listen_audio" and "สรุปเสียงจากคอมแล้ว" in out["summary"]


def test_win32_precision_pack_dpi_and_focus_safety():
    from hark.tools.vision import _ensure_dpi_aware
    from hark.tools.win_windows import _focus_hwnd

    assert _focus_hwnd(0) is False
    assert _ensure_dpi_aware() in (True, False)


def test_act_chain_auto_wait_retries_focus_after_open(monkeypatch):
    from hark.tools import desktop as desk_mod
    from hark.tools.tool_dispatch import v3_act

    attempts = {"n": 0}

    def flaky_focus(query):
        attempts["n"] += 1
        if attempts["n"] < 2:
            return {"error": f"Window '{query}' not ready yet"}
        return {"status": "focused", "title": query}

    monkeypatch.setattr(desk_mod, "focus_window", flaky_focus)

    class DummyGuard:
        def resume(self):
            pass

    res = v3_act(
        {
            "action": "chain",
            "actions": [
                {"action": "open", "target": "Brave"},
                {"action": "focus", "target": "Brave", "retry_wait_s": 0},
            ],
        },
        {},
        desktop_open_fn=lambda a, c: {"status": "opened", "target": "Brave"},
        desktop_click_fn=lambda a, c: {"status": "ok"},
        media_control_fn=lambda a, c: {"status": "ok"},
        mouse_guard=DummyGuard(),
    )
    assert res["status"] == "ok" and res["completed"] == 2 and attempts["n"] == 2


def test_act_validate_forgiving_aliases_and_op_verbs():
    """Lane B: 'n'->visual_click, {op:'map'}->window, unknown op/action self-corrects."""
    import hark_tools

    args = {"action": "n", "target": "Send button"}
    assert hark_tools._act_validate(args, {}) is None
    assert args["action"] == "visual_click"

    for raw, want_action in (
        ("visualclick", "visual_click"),
        ("click_visual", "visual_click"),
        ("point", "visual_point"),
        ("snap", "window"),
    ):
        a = {"action": raw, "target": "Send button"}
        assert hark_tools._act_validate(a, {}) is None
        assert a["action"] == want_action

    # 'see' must NOT become visual_point (it means capture, not point).
    see_args = {"action": "see", "target": "Send button"}
    see_err = hark_tools._act_validate(see_args, {})
    assert see_err and "Unknown act action 'see'" in see_err["error"]

    args = {"op": "map", "target": "Brave"}
    assert hark_tools._act_validate(args, {}) is None
    assert args["action"] == "window"
    assert args["op"] == "map"

    # window verb keeps its op for the dispatch branch; close stays window.
    args = {"op": "close", "target": "Brave"}
    assert hark_tools._act_validate(args, {}) is None
    assert args["action"] == "window" and args["op"] == "close"

    args = {"op": "bogusverb"}
    err = hark_tools._act_validate(args, {})
    assert err and "Unknown act op 'bogusverb'" in err["error"]
    assert "Accepted" in err["error"] or "accepted" in err["error"].lower()

    # Unknown non-empty action echoes the raw value plus the valid list.
    err = hark_tools._act_validate({"action": "frobnicate", "target": "x"}, {})
    assert err and "Unknown act action 'frobnicate'" in err["error"]
    assert "visual_click" in err["error"]


def test_registry_missing_required_includes_accepted_and_given_keys(home, core, monkeypatch):
    """registry: missing-arg error carries accepted_keys + given_keys; validate
    normalization of the {op:'map'} shape now reaches the handler."""
    tools = core._tools()
    pipe = tools.REGISTRY.pipeline()

    res = pipe.execute("act", {}, {"settings": {"desktop_tools": True, "approval_mode": "yolo"}})
    assert res.get("code") == "invalid_arg"
    assert "requires an action" in res["error"] or "Accepted keys" in res["error"]

    # Direct spec-level missing-required shape (validate-free spec): accepted/given keys.
    from hark.tools import registry as reg_mod

    spec = reg_mod.ToolSpec(
        name="act",
        description="test double mirroring the real act spec",
        handler=lambda a, c: {"status": "ok"},
        label="Act",
        properties={"action": {"type": "STRING"}, "target": {"type": "STRING"}},
        required=("action",),
        setting=None,
    )
    r2 = reg_mod.ToolRegistry()
    r2.register(spec)
    p2 = reg_mod.ToolPipeline(r2, settings_provider=lambda: {})
    res2 = p2.execute("act", {}, {})
    assert res2["code"] == "missing_arg"
    assert "action" in res2["accepted_keys"]
    assert res2["given_keys"] == []
    assert "Accepted keys" in res2["error"]


def test_focus_window_no_match_lists_available(monkeypatch):
    """Lane B: a focus miss returns code not_found + the open window titles."""
    from hark.tools import desktop as desk_mod

    wins = [
        {"hwnd": 11, "title": "Brave - Hark", "pid": 1, "rect": [0, 0, 100, 100]},
        {"hwnd": 12, "title": "Visual Studio Code", "pid": 2, "rect": [0, 0, 100, 100]},
    ]
    monkeypatch.setattr(desk_mod, "_IS_WIN", True)
    monkeypatch.setattr(desk_mod, "list_windows", lambda include_empty=False: {"windows": wins, "count": len(wins)})

    res = desk_mod.focus_window("NonexistentApp")
    assert res["code"] == "not_found"
    assert "No visible window matched" in res["error"]
    assert res["available_windows"] == ["Brave - Hark", "Visual Studio Code"]

    res_empty = desk_mod.focus_window("")
    assert res_empty["code"] == "missing_arg"


def test_manage_window_unknown_op_and_not_found_enriched(monkeypatch):
    """Lane B: unknown op -> invalid_arg + valid_ops; no-match -> not_found + titles."""
    from hark.tools import desktop as desk_mod

    monkeypatch.setattr(win_windows, "_IS_WIN", True)

    fake_wins = [
        {"hwnd": 21, "title": "Brave - Hark", "pid": 1, "rect": [0, 0, 100, 100]},
        {"hwnd": 22, "title": "Visual Studio Code", "pid": 2, "rect": [0, 0, 100, 100]},
    ]
    monkeypatch.setattr(
        desk_mod,
        "list_windows",
        lambda include_empty=False: {"windows": [dict(w) for w in fake_wins], "count": len(fake_wins)},
    )
    monkeypatch.setattr(win_windows, "_proc_name_by_pid", lambda pid: "")

    bad = win_windows.manage_window("bogusverb", "Brave")
    assert bad["code"] == "invalid_arg"
    assert bad["valid_ops"]
    assert "max" in bad["valid_ops"]

    miss = win_windows.manage_window("max", "NoSuchWindowXYZ")
    assert miss["code"] == "not_found"
    assert miss["available_windows"] == ["Brave - Hark", "Visual Studio Code"]


def test_v3_act_window_op_map_reaches_manage_window_as_max(monkeypatch):
    """Lane B: {'action':'window','op':'map'} is normalized to op 'max' in dispatch."""
    from hark.tools import win_windows as win_mod
    from hark.tools.tool_dispatch import v3_act

    captured: dict = {}

    def fake_manage(op, target="", monitor=None, value=None):
        captured.update(op=op, target=target, monitor=monitor, value=value)
        return {"status": "ok", "op": op, "title": target}

    monkeypatch.setattr(win_mod, "manage_window", fake_manage)

    class DummyGuard:
        def resume(self):
            pass

    res = v3_act(
        {"action": "window", "op": "map", "target": "Brave"},
        {},
        desktop_open_fn=lambda a, c: {"status": "ok"},
        desktop_click_fn=lambda a, c: {"status": "ok"},
        media_control_fn=lambda a, c: {"status": "ok"},
        mouse_guard=DummyGuard(),
    )
    assert res["status"] == "ok"
    assert captured["op"] == "max"
    assert captured["target"] == "Brave"

    # title fallback for the window target
    res2 = v3_act(
        {"action": "window", "op": "minimize", "title": "Brave"},
        {},
        desktop_open_fn=lambda a, c: {"status": "ok"},
        desktop_click_fn=lambda a, c: {"status": "ok"},
        media_control_fn=lambda a, c: {"status": "ok"},
        mouse_guard=DummyGuard(),
    )
    assert res2["status"] == "ok"
    assert captured["op"] == "min"
    assert captured["target"] == "Brave"


def test_visual_point_screen_lasso_and_non_mutating():
    from hark.tools.tool_dispatch import _act_mutating
    from hark.tools.visual_grounding import bbox_to_screen_rect, visual_point

    assert _act_mutating({"action": "visual_point", "target": "Settings"}, {}) is False
    rect = bbox_to_screen_rect([200, 400, 300, 600], [100, 200, 1100, 700])
    assert rect == {"x": 500, "y": 300, "w": 200, "h": 50, "cx": 600, "cy": 325}

    emitted = []
    res = visual_point(
        "Audio settings",
        note="กดตรงนี้เพื่อตั้งค่าเสียง",
        emit_fn=lambda kind, step, detail, **kw: emitted.append((kind, step, detail, kw.get("meta"))),
        capture_fn=lambda **kw: {"image": "AA==", "mime": "image/jpeg", "rect": [100, 200, 1100, 700], "window": "Discord"},
        locate_fn=lambda img, mime, tgt: {"found": True, "box_2d": [200, 400, 300, 600], "label": "Settings"},
    )
    assert res["status"] == "pointed" and res["rect"] == rect
    assert len(emitted) == 1 and emitted[0][0] == "lasso" and emitted[0][3]["cx"] == 600


def test_pool_generate_multimodal_shared_helper():
    from hark.llm import pool as pool_mod

    seen = []

    def fake_req(url, key, payload, timeout):
        seen.append((url, payload["generationConfig"]))
        return {"candidates": [{"content": {"parts": [{"text": '{"ok": true}'}]}}]}

    out = pool_mod.generate_multimodal(
        [{"text": "ping"}],
        scope="vision",
        response_mime_type="application/json",
        fallback_key="AIza-test-key-1234567890",
        requester=fake_req,
    )
    assert out["text"] == '{"ok": true}' and seen[0][1]["responseMimeType"] == "application/json"


def test_shared_secret_regex_and_winreg_toggle_validation():
    from hark.tools import desktop_local, win_system

    assert desktop_local._SECRET_CLIP_RE is win_system._SECRET_CLIP_RE
    ok, msg = win_system._registry_toggle(r"HKCU:\Software\HarkTest", ("Val",), "bogus")
    assert ok is False and "on, off, or toggle" in str(msg)


def test_manage_window_opacity_tile_pair_and_virtual_desktop(monkeypatch):
    calls: list[tuple] = []

    class FakeUser32:
        def ShowWindow(self, hwnd, cmd):
            calls.append(("show", hwnd, cmd))
            return True

        def MoveWindow(self, hwnd, x, y, w, h, repaint):
            calls.append(("move", hwnd, x, y, w, h))
            return True

        def GetWindowLongW(self, hwnd, idx):
            return 0x10

        def SetWindowLongW(self, hwnd, idx, val):
            calls.append(("style", hwnd, idx, val))
            return 0x10

        def SetLayeredWindowAttributes(self, hwnd, cr, alpha, flags):
            calls.append(("alpha", hwnd, alpha, flags))
            return True

    monkeypatch.setattr(win_windows, "_IS_WIN", True)
    monkeypatch.setattr(win_windows, "_user32", FakeUser32())
    monkeypatch.setattr(
        win_windows,
        "list_monitors",
        lambda: [{"index": 1, "primary": True, "bounds": [0, 0, 1920, 1080], "work": [0, 0, 1920, 1040]}],
    )
    win_map = {
        "brave": {"hwnd": 201, "title": "Brave", "process": "brave.exe", "rect": [0, 0, 800, 600]},
        "code": {"hwnd": 202, "title": "Code", "process": "Code.exe", "rect": [0, 0, 800, 600]},
    }
    monkeypatch.setattr(
        win_windows,
        "_resolve_target_window",
        lambda q: (win_map[q.lower()], None, []) if q.lower() in win_map else (None, f"miss {q}", []),
    )
    hotkeys: list[str] = []
    monkeypatch.setattr(win_windows.desktop, "desktop_hotkey", lambda k: hotkeys.append(k) or {"status": "ok"})

    # opacity clamping & default
    assert win_windows.manage_window("opacity", "Brave", value=5)["opacity"] == 20
    assert win_windows.manage_window("opacity", "Brave", value=150)["opacity"] == 100
    assert win_windows.manage_window("opacity", "Brave")["opacity"] == 80
    assert any(c[0] == "alpha" and c[1] == 201 and c[2] == 255 for c in calls)

    # tile_pair snaps left + right in one call
    calls.clear()
    tp = win_windows.manage_window("tile_pair", "Brave, Code")
    assert tp["status"] == "ok" and tp["left"]["rect"] == [0, 0, 960, 1040] and tp["right"]["rect"] == [960, 0, 960, 1040]
    assert ("move", 201, 0, 0, 960, 1040) in calls and ("move", 202, 960, 0, 960, 1040) in calls
    assert "error" in win_windows.manage_window("tile_pair", "OnlyOne")

    # virtual desktop switching
    assert win_windows.manage_window("desktop_left")["hotkey"] == "win+ctrl+left"
    assert win_windows.manage_window("desktop_right")["hotkey"] == "win+ctrl+right"
    assert win_windows.manage_window("desktop_new")["hotkey"] == "win+ctrl+d"
    assert hotkeys == ["win+ctrl+left", "win+ctrl+right", "win+ctrl+d"]


def test_os_control_network_screenshot_save_and_empty_trash(monkeypatch, tmp_path):
    assert _act_mutating({"action": "system", "op": "empty_trash"}, {}) is True
    assert _act_mutating({"action": "system", "op": "network"}, {}) is False
    assert _act_mutating({"action": "system", "op": "screenshot_save"}, {}) is False

    # network status mocked
    monkeypatch.setattr(
        subprocess,
        "run",
        lambda *a, **kw: SimpleNamespace(returncode=0, stdout="    SSID                   : HarkWiFi\n    Signal                 : 92%\n", stderr=""),
    )
    net = win_system.os_control("network")
    assert net["status"] == "ok" and net["op"] == "network" and isinstance(net["online"], bool)
    if win_system._IS_WIN:
        assert net["ssid"] == "HarkWiFi" and net["signal"] == "92%"

    # screenshot_save into tmp_path
    import base64
    from hark.tools import vision as vis_mod

    monkeypatch.setattr(
        vis_mod,
        "capture_smart",
        lambda mode="desktop": {"image": base64.b64encode(b"fakejpeg").decode("ascii"), "mime": "image/jpeg"},
    )
    saved = win_system._screenshot_save(mode="window", out_dir=tmp_path)
    assert saved["status"] == "ok" and saved["mode"] == "window" and saved["bytes"] == 8
    assert Path(saved["path"]).read_bytes() == b"fakejpeg"

    # empty_trash mocked
    monkeypatch.setattr(win_system, "_IS_WIN", True)
    monkeypatch.setattr(win_system, "_empty_trash", lambda: {"status": "ok", "op": "empty_trash", "already_empty": False})
    tr = win_system.os_control("empty_trash")
    assert tr["status"] == "ok" and tr["already_empty"] is False


def test_transform_selection_capture_and_brief(tmp_path):
    assert _act_mutating({"action": "system", "op": "transform_selection"}, {}) is True
    assert _act_mutating({"action": "system", "op": "capture", "value": "buy milk"}, {}) is False
    assert _act_mutating({"action": "system", "op": "brief"}, {}) is False

    # transform_selection: preserves original clipboard, pastes transformed text, refuses secrets
    clip_state = {"val": "original-clip"}
    typed: list[str] = []
    restored: list[str] = []

    def fake_hotkey(k):
        assert k == "ctrl+c"
        clip_state["val"] = "helo wrld"
        return {"status": "ok"}

    res = win_system._transform_selection(
        "fix_grammar",
        clipboard_read_fn=lambda: clip_state["val"],
        clipboard_write_fn=lambda s: restored.append(s) or clip_state.update(val=s),
        hotkey_fn=fake_hotkey,
        type_fn=lambda s: typed.append(s) or {"status": "ok"},
        llm_fn=lambda parts, scope="": {"text": "Hello world"},
    )
    assert res["status"] == "ok" and typed == ["Hello world"] and restored == ["original-clip"]

    # secret refusal before LLM call
    llm_called = []
    refused = win_system._transform_selection(
        "translate_en",
        clipboard_read_fn=lambda: "sk-secret12345678901234567890",
        clipboard_write_fn=lambda s: None,
        hotkey_fn=lambda k: {"status": "ok"},
        type_fn=lambda s: {"status": "ok"},
        llm_fn=lambda *a, **kw: llm_called.append(True) or {"text": "x"},
    )
    assert refused.get("refused") is True and llm_called == []

    # quick_capture save, list, secret guard, and daily_brief
    cap_file = tmp_path / "captures.md"
    c1 = win_system._quick_capture("Ship HarkOS v0.3", capture_file=cap_file, ctx_fn=lambda: {"process": "Code.exe", "title": "hark"})
    assert c1["status"] == "ok" and c1["context"] == "Code: hark"
    c_secret = win_system._quick_capture("sk-secret12345678901234567890", capture_file=cap_file)
    assert c_secret.get("refused") is True
    listed = win_system._quick_capture("list", capture_file=cap_file)
    assert listed["status"] == "ok" and listed["count"] == 1 and "Ship HarkOS v0.3" in listed["items"][0]

    brief = win_system._daily_brief(capture_file=cap_file)
    assert brief["status"] == "ok" and brief["op"] == "brief" and len(brief["recent_captures"]) == 1


def test_quick_command_offline_thai_and_english():
    from hark.tools.quick_command import parse_quick_command

    assert parse_quick_command("snap left") == {"action": "window", "op": "snap_left", "target": ""}
    assert parse_quick_command("จัดขวา brave") == {"action": "window", "op": "snap_right", "target": "brave"}
    assert parse_quick_command("แบ่งจอ Brave, Code") == {"action": "window", "op": "tile_pair", "target": "Brave, Code"}
    assert parse_quick_command("โปร่งใส 75") == {"action": "window", "op": "opacity", "value": 75, "target": ""}
    assert parse_quick_command("desktop right") == {"action": "window", "op": "desktop_right"}
    assert parse_quick_command("ปรับเสียง 45%") == {"action": "system", "op": "volume", "value": 45}
    assert parse_quick_command("ปิดเสียง") == {"action": "system", "op": "mute"}
    assert parse_quick_command("โหมดมืด") == {"action": "system", "op": "dark_mode", "value": "toggle"}
    assert parse_quick_command("แบตเท่าไหร่") == {"action": "system", "op": "battery"}
    assert parse_quick_command("เน็ต") == {"action": "system", "op": "network"}
    assert parse_quick_command("สรุปสถานะ") == {"action": "system", "op": "brief"}
    assert parse_quick_command("จด ประชุมบ่ายสาม") == {"action": "system", "op": "capture", "value": "ประชุมบ่ายสาม"}
    assert parse_quick_command("แปลอังกฤษ") == {"action": "system", "op": "transform_selection", "value": "translate_en"}
    assert parse_quick_command("หยุดเพลง") == {"action": "media", "target": "pause"}
    assert parse_quick_command("ช่วยวิเคราะห์แผนการตลาดปีหน้าให้หน่อย") is None
    assert parse_quick_command("จำหน้าจอ coding") == {"action": "window", "op": "save_workspace", "target": "coding"}
    assert parse_quick_command("เปิดโหมด coding") == {"action": "window", "op": "load_workspace", "target": "coding"}


def test_workspace_snapshot_and_restore(monkeypatch, tmp_path):
    moves: list[tuple] = []

    class FakeUser32:
        def ShowWindow(self, hwnd, cmd):
            return True

        def MoveWindow(self, hwnd, x, y, w, h, repaint):
            moves.append((hwnd, x, y, w, h))
            return True

    monkeypatch.setattr(win_windows, "_IS_WIN", True)
    monkeypatch.setattr(win_windows, "_user32", FakeUser32())
    monkeypatch.setattr(
        win_windows.desktop,
        "list_windows",
        lambda: {
            "windows": [
                {"hwnd": 301, "title": "hark - VS Code", "process": "Code.exe", "rect": [0, 0, 960, 1040]},
                {"hwnd": 302, "title": "Brave", "process": "brave.exe", "rect": [960, 0, 1920, 1040]},
            ]
        },
    )
    store = tmp_path / "workspaces.json"
    saved = win_windows.save_workspace("coding", store_path=store)
    assert saved["status"] == "ok" and saved["count"] == 2
    listed = win_windows.list_workspaces(store_path=store)
    assert listed["workspaces"] == {"coding": 2}
    loaded = win_windows.load_workspace("CODING", store_path=store)
    assert loaded["status"] == "ok" and loaded["restored"] == 2 and loaded["missing"] == []
    assert moves == [(301, 0, 0, 960, 1040), (302, 960, 0, 960, 1040)]


def test_context_aware_auto_tone_for_dictate_and_transform(tmp_path):
    from hark.agent.dictate import DictateEngine

    assert "casual" in win_system.infer_app_tone("LINE - Chat")
    assert "professional" in win_system.infer_app_tone("Gmail - Compose")
    assert "technical" in win_system.infer_app_tone("Code.exe hark")
    assert win_system.infer_app_tone("Calculator") == ""

    seen_prompts: list[str] = []
    res = win_system._transform_selection(
        "fix_grammar",
        active_app="Discord - #general",
        clipboard_read_fn=lambda: "test msg",
        clipboard_write_fn=lambda s: None,
        hotkey_fn=lambda k: {"status": "ok"},
        type_fn=lambda s: {"status": "ok"},
        llm_fn=lambda parts, scope="": seen_prompts.append(parts[0]["text"]) or {"text": "test msg"},
    )
    assert res["status"] == "ok" and "casual" in res["tone"] and "casual" in seen_prompts[0]

    dic_prompts: list[str] = []
    eng = DictateEngine(base_dir=tmp_path, llm_fn=lambda sys_p, txt: dic_prompts.append(sys_p) or txt)
    eng.process_text("hello", mode="smart", active_window="Outlook - Inbox")
    assert len(dic_prompts) == 1 and "professional" in dic_prompts[0]


def test_clipboard_watcher_sequence_and_secret_filter():
    win_system._CLIP_HISTORY.clear()
    state = {"seq": 10, "text": "first note", "reads": 0}

    def fake_read():
        state["reads"] += 1
        return state["text"]

    watcher = win_system.ClipboardWatcher(seq_fn=lambda: state["seq"], read_fn=fake_read)
    assert watcher.poll_once() is True and state["reads"] == 1
    # Unchanged sequence must NOT read clipboard at all
    assert watcher.poll_once() is False and state["reads"] == 1
    # New sequence with secret must be filtered out
    state["seq"], state["text"] = 11, "sk-secret12345678901234567890"
    assert watcher.poll_once() is False and state["reads"] == 2
    assert win_system.get_clip_history(5)["count"] == 1


def test_region_ocr_crop_and_os_control(monkeypatch):
    from hark.tools import vision as vis_mod

    res = vis_mod.capture_region_ocr(
        (300, 200, 100, 50),
        question="read error",
        capture_fn=lambda rect: (b"jpegbytes", "image/jpeg"),
        llm_fn=lambda parts, scope="": {"text": "TypeError: x is None"},
    )
    assert res["status"] == "ok" and res["rect"] == [100, 50, 300, 200] and "TypeError" in res["text"]
    assert "error" in vis_mod.capture_region_ocr((0, 0, 5, 5))

    monkeypatch.setattr(
        vis_mod,
        "capture_region_ocr",
        lambda rect, question="": {"status": "ok", "op": "region_ocr", "rect": list(rect), "text": f"OCR:{question}", "bytes": 9},
    )
    out = win_system.os_control("region_ocr", value="10,20,310,220|read error")
    assert out["status"] == "ok" and out["text"] == "OCR:read error"
