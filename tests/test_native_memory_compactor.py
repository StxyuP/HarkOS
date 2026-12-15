"""Unit and live HTTP E2E tests for HarkOS Native MemoryStore and Compactor."""

from __future__ import annotations

import json
import threading
import urllib.request
from typing import Any

import pytest

import hark_api
import hark_core
import hark_serve
from hark.core.compactor import compact_output, extract_fault_lines
from hark.core.memory import NativeMemoryStore, expand_phonetic_query
from hark.http import Router


def test_native_memory_store_crud_supersede_thai_and_secrets(tmp_path):
    store = NativeMemoryStore(db_path=tmp_path / "memory.db")

    # Secret refusal
    sec = store.remember("sk-secret12345678901234567890")
    assert sec.get("refused") is True

    # Remember + dedup
    r1 = store.remember("ชอบให้ตอบสั้นๆ 3 ข้อ", mem_type="preference", tags="style, thai")
    assert r1["status"] == "ok" and r1["type"] == "preference"
    r1_dup = store.remember("ชอบให้ตอบสั้นๆ 3 ข้อ", mem_type="preference")
    assert r1_dup.get("duplicate") is True and r1_dup["id"] == r1["id"]

    # Supersede-first
    r2 = store.remember("ชอบให้ตอบกระชับ 2 ข้อ", mem_type="preference", supersede_id=r1["id"])
    assert r2["status"] == "ok" and r2["superseded_id"] == r1["id"]
    active = store.search("กระชับ")
    assert len(active) == 1 and active[0]["id"] == r2["id"]
    st = store.stats()
    assert st["active"] == 1 and st["superseded"] == 1 and st["by_type"]["preference"] == 1

    # Phonetic alias expansion
    store.remember("HarkOS uses Tauri v2 native desktop", mem_type="decision")
    q = expand_phonetic_query("ฮาร์กโอเอส", {"ฮาร์กโอเอส": "HarkOS"})
    assert "HarkOS" in q
    hits = store.search("ฮาร์กโอเอส", dictionary={"ฮาร์กโอเอส": "HarkOS"})
    assert len(hits) == 1 and "Tauri v2" in hits[0]["content"]

    # Forget
    assert store.forget(r2["id"]) is True
    assert store.forget("mem-nonexistent") is False


def test_native_compactor_folds_repeats_and_preserves_faults():
    short = "ok line\n" * 5
    assert compact_output(short)["compressed"] is False

    # Repeated lines + fault in the middle
    middle = ["noise progress tick" for _ in range(40)]
    middle.insert(20, "Traceback (most recent call last):")
    middle.insert(21, "  File 'app.py', line 9, in run")
    middle.insert(22, "AssertionError: boom")
    raw = "\n".join([f"head-{i}" for i in range(25)] + middle + [f"tail-{i}" for i in range(25)])
    res = compact_output(raw, min_chars=200, max_chars=800)
    assert res["compressed"] is True
    assert res["new_chars"] < res["orig_chars"]
    assert "AssertionError: boom" in res["text"]
    assert len(extract_fault_lines(raw)) >= 3


def test_e2e_native_memory_http_crud(tmp_path, monkeypatch):
    monkeypatch.setattr(hark_core._memory(), "native_memory_store", lambda: NativeMemoryStore(db_path=tmp_path / "e2e_mem.db"))
    ready = threading.Event()
    srv_box: list[Any] = []
    api_router = Router(prefix="/api/plugins/hark")
    api_router.include_router(hark_api.router)
    t = threading.Thread(
        target=hark_serve.serve_stdlib,
        args=([hark_serve.create_static_router(hark_core), api_router],),
        kwargs={"host": "127.0.0.1", "port": 0, "core": hark_core, "on_server": lambda s: (srv_box.append(s), ready.set())},
        daemon=True,
    )
    t.start()
    assert ready.wait(timeout=5.0)
    srv = srv_box[0]
    base = f"http://127.0.0.1:{srv.server_address[1]}"
    sid, tok, _ = hark_core.UI_SESSIONS.ensure_session(None)
    headers = {"Origin": base, "Cookie": f"hark_ui_session={sid}", "X-Hark-UI-Token": tok, "Content-Type": "application/json"}

    try:
        # POST /memory
        req = urllib.request.Request(f"{base}/api/plugins/hark/memory", data=json.dumps({"content": "ใช้ธีม Warm Midnight", "type": "preference"}).encode(), headers=headers, method="POST")
        with urllib.request.urlopen(req, timeout=5) as resp:
            created = json.loads(resp.read().decode())
        assert created["ok"] is True and created["id"].startswith("mem-")

        # GET /memory?q=...
        with urllib.request.urlopen(f"{base}/api/plugins/hark/memory?q=Warm", timeout=5) as resp:
            got = json.loads(resp.read().decode())
        assert got["ok"] is True and got["provider"] == "native" and len(got["items"]) == 1

        # DELETE /memory/{id}
        dreq = urllib.request.Request(f"{base}/api/plugins/hark/memory/{created['id']}", headers=headers, method="DELETE")
        with urllib.request.urlopen(dreq, timeout=5) as resp:
            deleted = json.loads(resp.read().decode())
        assert deleted["ok"] is True and deleted["deleted"] is True
    finally:
        srv.shutdown()
        srv.server_close()
