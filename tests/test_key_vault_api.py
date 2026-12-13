"""Focused tests for Hot-Swappable Key Vault, Multi-Language Translate, HUD/Tray API & UI contracts."""

from __future__ import annotations

import json
from pathlib import Path
import subprocess

import pytest

import hark_api
import hark_core
from hark.agent.dictate import DictateEngine, resolve_target_language
from hark.llm import pool as pool_mod

ROOT = Path(__file__).resolve().parent.parent


@pytest.fixture
def client(serve_router):
    return serve_router(hark_api)


def test_pool_key_vault_crud_masks_and_atomically_writes(tmp_path: Path):
    kfile = tmp_path / "keys.json"
    pool = pool_mod.KeyPool(keys_loader=lambda: pool_mod.load_pool_keys(pool_path=kfile))

    assert pool_mod.mask_key("AIzaSyDummyKey1234567890ABCD") == "AIza…ABCD"
    with pytest.raises(ValueError):
        pool_mod.add_pool_key("short", pool_path=kfile, pool=pool)
    with pytest.raises(ValueError):
        pool_mod.add_pool_key("AIzaSyInvalid SpaceKey123", pool_path=kfile, pool=pool)

    k1 = "AIzaSyFirstSecretKey1111AAAA"
    k2 = "AIzaSySecondSecretKey2222BBBB"
    e1 = pool_mod.add_pool_key(k1, label="Personal", pool_path=kfile, pool=pool)
    e2 = pool_mod.add_pool_key(k2, label="Work", pool_path=kfile, pool=pool)
    assert e1["primary"] is True and e2["primary"] is False

    listed = pool_mod.list_pool_entries(pool, pool_path=kfile)
    dumped = json.dumps(listed)
    assert k1 not in dumped and k2 not in dumped
    assert len(listed) == 2 and listed[0]["id"] == e1["id"]

    assert pool_mod.promote_pool_key(e2["id"], pool_path=kfile, pool=pool) is True
    listed_after_promote = pool_mod.list_pool_entries(pool, pool_path=kfile)
    assert listed_after_promote[0]["id"] == e2["id"] and listed_after_promote[0]["primary"] is True

    assert pool_mod.remove_pool_key(e1["id"], pool_path=kfile, pool=pool) is True
    listed_after_del = pool_mod.list_pool_entries(pool, pool_path=kfile)
    assert [r["id"] for r in listed_after_del] == [e2["id"]]


def test_key_vault_and_desktop_rest_endpoints(tmp_path: Path, monkeypatch, client):
    kfile = tmp_path / "keys.json"
    monkeypatch.setattr(pool_mod, "_default_pool_path", lambda: kfile)

    secret = "AIzaSyEndpointSecret9999ZZZZ"
    evil = client.post(
        "/api/plugins/hark/keys/pool",
        json={"api_key": secret, "label": "Evil"},
        headers={"Origin": "https://evil.example"},
    )
    assert evil.status_code == 403

    add_res = client.post(
        "/api/plugins/hark/keys/pool",
        json={"api_key": secret, "label": "Studio"},
        headers={"Origin": "http://127.0.0.1:8787"},
    )
    assert add_res.status_code == 200
    assert secret not in add_res.text
    kid = add_res.json()["entry"]["id"]

    get_res = client.get("/api/plugins/hark/keys")
    assert get_res.status_code == 200
    assert secret not in get_res.text
    body = get_res.json()
    assert any(row["id"] == kid for row in body["pool"])

    prom_res = client.post(
        f"/api/plugins/hark/keys/pool/{kid}/promote",
        headers={"Origin": "http://127.0.0.1:8787"},
    )
    assert prom_res.status_code == 200 and prom_res.json()["promoted"] is True

    del_res = client.delete(
        f"/api/plugins/hark/keys/pool/{kid}",
        headers={"Origin": "http://127.0.0.1:8787"},
    )
    assert del_res.status_code == 200 and del_res.json()["removed"] is True

    # Mock HUD & Tray so host GUI / Registry are never touched
    import hark.hud as hud_mod
    import hark.tray as tray_mod

    hud_state = {"visible": False}
    fake_hud = type("FakeHud", (), {
        "attach_core": staticmethod(lambda _c: None),
        "show": staticmethod(lambda **_kw: hud_state.__setitem__("visible", True)),
        "hide": staticmethod(lambda: hud_state.__setitem__("visible", False)),
        "toggle": staticmethod(lambda: hud_state.__setitem__("visible", not hud_state["visible"])),
        "is_visible": staticmethod(lambda: hud_state["visible"]),
    })()
    monkeypatch.setattr(hud_mod, "HUD", fake_hud)
    hud_r = client.post("/api/plugins/hark/hud/toggle", json={})
    assert hud_r.status_code == 200 and hud_r.json()["visible"] is True

    auto_state = {"enabled": False}
    monkeypatch.setattr(tray_mod, "get_autostart", lambda: auto_state["enabled"])
    monkeypatch.setattr(
        tray_mod,
        "set_autostart",
        lambda en: auto_state.__setitem__("enabled", bool(en)) or {"status": "ok", "enabled": auto_state["enabled"]},
    )
    auto_get = client.get("/api/plugins/hark/desktop/autostart")
    assert auto_get.status_code == 200 and auto_get.json()["enabled"] is False
    auto_post = client.post(
        "/api/plugins/hark/desktop/autostart",
        json={"enabled": True},
        headers={"Origin": "http://127.0.0.1:8787"},
    )
    assert auto_post.status_code == 200 and auto_post.json()["enabled"] is True


def test_multilanguage_translate_setting_and_prompt(tmp_path: Path):
    assert hark_core.DEFAULT_SETTINGS["translate_target_lang"] == "English"
    assert resolve_target_language("ญี่ปุ่น") == ("ja", "Japanese")
    assert resolve_target_language("ko") == ("ko", "Korean")
    assert resolve_target_language("Esperanto") == ("Esperanto", "Esperanto")

    prompts: list[str] = []
    eng = DictateEngine(
        base_dir=tmp_path,
        llm_fn=lambda sys_prompt, txt: prompts.append(sys_prompt) or f"[JP]{txt}",
    )
    entry = eng.process_text("สวัสดี", mode="translate_en", target_language="Japanese")
    assert entry["target_language"] == "Japanese"
    assert "Japanese" in prompts[0]


def test_redesign_ui_palette_and_contracts():
    html = (ROOT / "src/standalone/index.html").read_text(encoding="utf-8")
    css = (ROOT / "src/standalone/app.css").read_text(encoding="utf-8")
    settings_js = (ROOT / "src/standalone/js/views/settings.js").read_text(encoding="utf-8")
    hud_py = (ROOT / "hark/hud.py").read_text(encoding="utf-8")

    assert "safety tiers" not in html.lower()
    assert 'id="keyVaultSection"' in html
    assert 'id="dictateTargetLang"' in html
    assert 'id="watchersList"' in html
    assert "hotkey_hud" in settings_js
    assert "translate_target_lang" in settings_js
    assert "settingsAutostartSwitch" in settings_js
    assert "--bg-surface: #fbf9f4;" in css  # Warm-Paper light theme, non-#ffffff
    assert "--bg-canvas: #0e1015;" in css
    assert '"#0e1015"' in hud_py and '"#e8a849"' in hud_py  # Cross-surface parity
