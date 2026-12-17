"""Shared fixtures: a throwaway standalone HARK_HOME per test (zero Hermes dependency)."""

from __future__ import annotations

import atexit
import importlib
import json
import os
import shutil
import sys
import tempfile
from pathlib import Path

import pytest

_PYTEST_HARK_HOME = tempfile.mkdtemp(prefix="hark-pytest-home-")
os.environ.setdefault("HARK_HOME", _PYTEST_HARK_HOME)
atexit.register(shutil.rmtree, _PYTEST_HARK_HOME, ignore_errors=True)

ROOT = Path(__file__).resolve().parent.parent
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

# Task 6 complete: every former TestClient/create_app user now talks to a
# real loopback stdlib server (serve_router / serve_app fixtures below), so
# the Task 5 include_router compat patch is gone -- it would otherwise mask
# regressions. hark_fastapi_compat itself stays until the Task 7 flip


@pytest.fixture
def home(tmp_path, monkeypatch):
    """An isolated standalone HARK_HOME directory with config.json and optional env keys."""
    for name in ("GEMINI_LIVE_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "HARK_KEYS_PATH"):
        monkeypatch.delenv(name, raising=False)
    h = tmp_path / "home"
    (h / "memories").mkdir(parents=True)
    monkeypatch.setenv("HARK_HOME", str(h))
    monkeypatch.setenv("HARK_STANDALONE", "1")
    monkeypatch.setattr(Path, "home", lambda: tmp_path)

    def write(config: str = "", env: str = "") -> Path:
        # Accept legacy YAML snippets or JSON in existing tests without breaking callers.
        cfg_obj = {}
        if config.strip().startswith("{"):
            try:
                cfg_obj = json.loads(config)
            except ValueError:
                cfg_obj = {}
        (h / "config.json").write_text(json.dumps(cfg_obj), encoding="utf-8")
        (h / ".env").write_text(env, encoding="utf-8")
        for name in ("GEMINI_LIVE_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"):
            monkeypatch.delenv(name, raising=False)
        for line in env.splitlines():
            raw = line.strip()
            if not raw or raw.startswith("#") or "=" not in raw:
                continue
            k, v = raw.split("=", 1)
            k = k.strip()
            v = v.strip().strip('"').strip("'")
            if k:
                monkeypatch.setenv(k, v)
        return h

    write()
    h_obj = type("Home", (), {"path": h, "write": staticmethod(write)})
    yield h_obj


@pytest.fixture
def core():
    import hark_core
    mod = importlib.reload(hark_core)
    # Scope grants are process-global singletons; clear them so a grant from
    # one test cannot silently approve a mutating tool in the next.
    try:
        mod.APPROVAL_SCOPES.clear()
    except Exception:
        pass
    try:
        mod.APPROVAL_QUEUE.clear()
    except Exception:
        pass
    return mod
