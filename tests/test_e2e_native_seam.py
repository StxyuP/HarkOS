"""Real end-to-end integration tests: live stdlib HTTP server -> ToolPipeline -> real OS."""

from __future__ import annotations

import json
import threading
import urllib.request
from typing import Any

import pytest

import hark_api
import hark_core
import hark_serve
from hark.http import Router


def _http_json(
    url: str,
    method: str = "GET",
    payload: dict[str, Any] | None = None,
    ui_session: tuple[str, str] | None = None,
) -> tuple[int, dict[str, Any]]:
    from urllib.parse import urlsplit
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    parts = urlsplit(url)
    origin = f"{parts.scheme}://{parts.netloc}"
    headers = {"Origin": origin}
    if ui_session is not None:
        sid, tok = ui_session
        headers["Cookie"] = f"hark_ui_session={sid}"
        headers["X-Hark-UI-Token"] = tok
    if data is not None:
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=10) as resp:
        return resp.status, json.loads(resp.read().decode("utf-8"))


@pytest.fixture(scope="module")
def ui_session() -> tuple[str, str]:
    """Mint a real HarkOS loopback UI session (cookie + CSRF token)."""
    sid, tok, _ = hark_core.UI_SESSIONS.ensure_session(None)
    return str(sid), str(tok)


@pytest.fixture(scope="module")
def live_base_url():
    """Boot the real HarkOS stdlib HTTP server on an ephemeral loopback port."""
    ready = threading.Event()
    srv_box: list[Any] = []

    def _on_server(srv: Any) -> None:
        srv_box.append(srv)
        ready.set()

    api_router = Router(prefix="/api/plugins/hark")
    api_router.include_router(hark_api.router)
    t = threading.Thread(
        target=hark_serve.serve_stdlib,
        args=([hark_serve.create_static_router(hark_core), api_router],),
        kwargs={"host": "127.0.0.1", "port": 0, "core": hark_core, "on_server": _on_server},
        daemon=True,
    )
    t.start()
    assert ready.wait(timeout=5.0), "live HarkOS HTTP server did not start in time"
    srv = srv_box[0]
    port = srv.server_address[1]
    try:
        yield f"http://127.0.0.1:{port}"
    finally:
        srv.shutdown()
        srv.server_close()


def test_e2e_status_and_ambient(live_base_url: str):
    code, body = _http_json(f"{live_base_url}/api/plugins/hark/status")
    assert code == 200 and body.get("ok") is True

    code2, amb = _http_json(f"{live_base_url}/api/plugins/hark/ambient")
    assert code2 == 200 and amb.get("ok") is True


def test_e2e_quick_thai_and_english_offline_commands(live_base_url: str, ui_session: tuple[str, str]):
    for text, expected_op in (
        ("แบตเท่าไหร่", "battery"),
        ("เน็ต", "network"),
        ("สรุปสถานะ", "brief"),
        ("workspaces", "list_workspaces"),
    ):
        code, body = _http_json(
            f"{live_base_url}/api/plugins/hark/quick",
            method="POST",
            payload={"text": text, "fallback_open": False},
            ui_session=ui_session,
        )
        assert code == 200, f"failed on {text}"
        assert body["matched"] is True and body["parsed"]["op"] == expected_op
        assert body["result"].get("status") == "ok"


def test_e2e_tool_chain_windows_and_secret_guard(live_base_url: str, ui_session: tuple[str, str]):
    # Proves _act_validate allows `chain` end-to-end through real HTTP + ToolPipeline
    code, body = _http_json(
        f"{live_base_url}/api/plugins/hark/tool",
        method="POST",
        payload={
            "name": "act",
            "args": {
                "action": "chain",
                "actions": [
                    {"action": "system", "op": "battery"},
                    {"action": "system", "op": "network"},
                ],
            },
        },
        ui_session=ui_session,
    )
    res = body.get("result") or {}
    assert code == 200 and body.get("ok") is True and res.get("status") == "ok" and res.get("completed") == 2

    # Real visible windows enumeration over HTTP
    code_w, wins = _http_json(
        f"{live_base_url}/api/plugins/hark/tool",
        method="POST",
        payload={"name": "act", "args": {"action": "window", "op": "list"}},
        ui_session=ui_session,
    )
    wres = wins.get("result") or {}
    assert code_w == 200 and wres.get("status") == "ok" and isinstance(wres.get("windows"), list)

    # Secret guard refuses credentials end-to-end over HTTP
    code_s, sec = _http_json(
        f"{live_base_url}/api/plugins/hark/tool",
        method="POST",
        payload={"name": "act", "args": {"action": "system", "op": "capture", "value": "sk-secret12345678901234567890"}},
        ui_session=ui_session,
    )
    sres = sec.get("result") or {}
    assert code_s == 200 and sres.get("refused") is True


def test_e2e_tauri_native_token_and_cors(live_base_url: str, monkeypatch):
    import urllib.error
    monkeypatch.setenv("HARK_NATIVE_TOKEN", "test-native-secret-1234567890")
    url = f"{live_base_url}/api/plugins/hark/quick"

    # 1) CORS preflight from Tauri WebView2 origin
    opt_req = urllib.request.Request(url, headers={"Origin": "http://tauri.localhost"}, method="OPTIONS")
    with urllib.request.urlopen(opt_req, timeout=5) as resp:
        assert resp.status == 204
        assert resp.headers.get("Access-Control-Allow-Origin") == "http://tauri.localhost"

    # 2) POST from Tauri origin WITH valid X-Hark-Native-Token -> 200 OK + CORS header
    ok_req = urllib.request.Request(
        url,
        data=json.dumps({"text": "แบตเท่าไหร่", "fallback_open": False}).encode("utf-8"),
        headers={
            "Origin": "http://tauri.localhost",
            "Content-Type": "application/json",
            "X-Hark-Native-Token": "test-native-secret-1234567890",
        },
        method="POST",
    )
    with urllib.request.urlopen(ok_req, timeout=10) as resp:
        body = json.loads(resp.read().decode("utf-8"))
        assert resp.status == 200 and body["matched"] is True and body["result"]["status"] == "ok"
        assert resp.headers.get("Access-Control-Allow-Origin") == "http://tauri.localhost"

    # 3) POST from Tauri origin WITHOUT valid token -> 403 Forbidden
    bad_req = urllib.request.Request(
        url,
        data=json.dumps({"text": "แบตเท่าไหร่"}).encode("utf-8"),
        headers={"Origin": "http://tauri.localhost", "Content-Type": "application/json"},
        method="POST",
    )
    with pytest.raises(urllib.error.HTTPError) as exc_info:
        urllib.request.urlopen(bad_req, timeout=5)
    assert exc_info.value.code == 403
