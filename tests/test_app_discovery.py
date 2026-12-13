"""Unit tests for zero-hardcode Windows App Discovery & desktop_launcher wiring."""

from __future__ import annotations

import os
from pathlib import Path
import time

import pytest

from hark.tools.app_discovery import AppCatalog, AppEntry, is_blocked_app, scan_start_menu


def test_scan_start_menu_filters_uninstallers_docs_and_shells(tmp_path: Path) -> None:
    prog = tmp_path / "Programs"
    obs_dir = prog / "OBS Studio"
    obs_dir.mkdir(parents=True)
    (obs_dir / "OBS Studio (64bit).lnk").write_bytes(b"lnk")
    (obs_dir / "Uninstall OBS Studio.lnk").write_bytes(b"lnk")
    (obs_dir / "Readme.lnk").write_bytes(b"lnk")
    (obs_dir / "Check For Updates.lnk").write_bytes(b"lnk")

    sys_dir = prog / "Windows PowerShell"
    sys_dir.mkdir(parents=True)
    (sys_dir / "Windows PowerShell.lnk").write_bytes(b"lnk")
    (sys_dir / "Command Prompt.lnk").write_bytes(b"lnk")

    (prog / "Cursor.lnk").write_bytes(b"lnk")

    entries = scan_start_menu([prog])
    names = {e.name for e in entries}
    assert names == {"OBS Studio (64bit)", "Cursor"}


def test_is_blocked_app_rejects_shells_and_allows_normal_apps() -> None:
    for dangerous in (
        "powershell",
        "Windows PowerShell",
        "powershell.exe",
        "pwsh",
        "cmd",
        "Command Prompt",
        "regedit",
        "mshta",
        "python",
        "bash",
        "wmic",
    ):
        assert is_blocked_app(dangerous) is True, dangerous

    for safe in ("OBS Studio", "Photoshop", "Discord", "Slack", "Cursor", "Steam", "CapCut"):
        assert is_blocked_app(safe) is False, safe


def test_app_catalog_resolves_arbitrary_apps_thai_fuzzy_and_dictionary(tmp_path: Path) -> None:
    prog = tmp_path / "Programs"
    prog.mkdir()
    (prog / "OBS Studio.lnk").write_bytes(b"lnk")
    (prog / "Telegram Desktop.lnk").write_bytes(b"lnk")
    (prog / "CapCut.lnk").write_bytes(b"lnk")

    cat = AppCatalog(
        start_menu_fn=lambda: scan_start_menu([prog]),
        registry_fn=lambda: [
            AppEntry(
                id="steam", name="Steam", launch_kind="exe",
                target=r"C:\Program Files (x86)\Steam\steam.exe",
                source="registry", aliases=("steam",),
            )
        ],
        uwp_fn=lambda: [
            AppEntry(
                id="whatsapp", name="WhatsApp", launch_kind="uwp",
                target="shell:AppsFolder\\WhatsApp!App",
                source="uwp", aliases=("whatsapp",),
            )
        ],
        start_menu_roots_fn=lambda: [prog],
        dictionary_fn=lambda: {"aliases": {"ตัดต่อวิดีโอ": "CapCut"}, "phonetic_map": {}},
    )

    assert cat.resolve("OBS Studio").id == "obs_studio"
    assert cat.resolve("โอเอสบี", allow_fuzzy=True).id == "obs_studio"
    assert cat.resolve("obs", allow_fuzzy=True).id == "obs_studio"
    assert cat.resolve("telegram", allow_fuzzy=True).id == "telegram_desktop"
    assert cat.resolve("สตีม", allow_fuzzy=True).id == "steam"
    assert cat.resolve("ตัดต่อวิดีโอ", allow_fuzzy=True).id == "capcut"
    assert cat.resolve("whatsapp").source == "uwp"
    assert cat.resolve("powershell", allow_fuzzy=True) is None
    assert cat.resolve("best ramen bangkok", allow_fuzzy=False) is None


def test_app_catalog_detects_newly_installed_app_on_miss_or_mtime_change(tmp_path: Path) -> None:
    prog = tmp_path / "Programs"
    prog.mkdir()
    (prog / "Cursor.lnk").write_bytes(b"lnk")

    cat = AppCatalog(
        start_menu_fn=lambda: scan_start_menu([prog]),
        registry_fn=lambda: [],
        uwp_fn=lambda: [],
        start_menu_roots_fn=lambda: [prog],
        dictionary_fn=lambda: {},
        ttl_s=60.0,
    )
    assert cat.resolve("Cursor") is not None
    assert cat.resolve("Blender", allow_fuzzy=True) is None

    # Simulate installing Blender into Start Menu after catalog was cached.
    time.sleep(0.02)
    (prog / "Blender.lnk").write_bytes(b"lnk")
    found = cat.resolve("Blender", allow_fuzzy=True, refresh_on_miss=True)
    assert found is not None and found.name == "Blender"


def test_desktop_open_and_act_apps_use_dynamic_catalog(home, core, monkeypatch) -> None:
    from hark.tools import app_discovery, desktop_launcher

    prog = home.path / "Programs"
    prog.mkdir()
    (prog / "OBS Studio.lnk").write_bytes(b"lnk")

    fake_cat = AppCatalog(
        start_menu_fn=lambda: scan_start_menu([prog]),
        registry_fn=lambda: [],
        uwp_fn=lambda: [],
        start_menu_roots_fn=lambda: [prog],
        dictionary_fn=lambda: {},
    )
    monkeypatch.setattr(app_discovery, "APP_CATALOG", fake_cat)
    monkeypatch.setattr(desktop_launcher, "APP_CATALOG", fake_cat)

    launched: list[str] = []
    monkeypatch.setattr(fake_cat, "launch_entry", lambda entry: (launched.append(entry.name), entry.target)[1])
    monkeypatch.setattr(core, "load_settings", lambda: {**core.DEFAULT_SETTINGS, "desktop_tools": True})

    res_list = core.run_server_tool("act", {"action": "apps", "target": "obs"})
    assert res_list["status"] == "ok" and res_list["count"] == 1
    assert res_list["apps"][0]["name"] == "OBS Studio"

    if os.name == "nt":
        res_open = core.run_server_tool("act", {"action": "open", "kind": "app", "target": "obs"})
        assert res_open["status"] == "opened" and res_open["app"] == "obs_studio"
        assert launched == ["OBS Studio"]

    # Search queries with kind=auto must NOT hijack as apps.
    opened_urls: list[str] = []
    monkeypatch.setattr(core._tools(), "_open_browser_url", lambda url: (opened_urls.append(url), True)[1])
    res_search = core.run_server_tool("desktop_open", {"target": "best ramen bangkok"})
    assert res_search["kind"] == "search"

    # Shells remain blocked even with dynamic catalog.
    res_bad = core.run_server_tool("desktop_open", {"target": "powershell", "kind": "app"})
    assert "not in the safe desktop app list" in res_bad["error"]
