"""Regression tests for HARK's MemCore adapter against the installed memcore CLI.

The installed CLI (memcore.cli) exposes only mcp/rebuild/doctor/graduate/
decay/read/save/forget. Hark must bind the brain with the global ``--brain``
flag before the subcommand, use ``read`` (JSON search/index modes) and
``save`` (JSON result), and never pass ``--db``/``--agent``/``search``/
``remember``/``project``/``member``.
"""

from __future__ import annotations

import hashlib
import json
import re
import subprocess
from pathlib import Path

import hark_memory


def _subcommand(args) -> str:
    """Index of the CLI subcommand in a recorded call (after --brain DIR)."""
    idx = list(args).index("--brain") + 2 if "--brain" in args else 0
    return args[idx] if idx < len(args) else ""


def _search_payload(rows) -> str:
    return json.dumps({
        "mode": "search", "query": "q", "count": len(rows), "results": rows,
    })


def _ok_json(*args):
    """Default fake CLI: index JSON for probes, empty search JSON, save JSON."""
    args = args[0] if len(args) == 1 and isinstance(args[0], tuple) else args
    sub = _subcommand(args)
    if sub == "save":
        slug = args[args.index("--slug") + 1] if "--slug" in args else "slug"
        ctype = args[args.index("--type") + 1] if "--type" in args else "fact"
        project = args[args.index("--project") + 1] if "--project" in args else "default"
        payload = {
            "action": "created",
            "rel_path": f"projects/{project}/{slug}.md",
            "slug": slug, "project": project, "type": ctype,
        }
        return subprocess.CompletedProcess(args, 0, json.dumps(payload), "")
    if "--query" in args:
        payload = {
            "mode": "search",
            "query": args[args.index("--query") + 1],
            "count": 0, "results": [],
        }
    else:
        payload = {"mode": "index", "loaded_scopes": [], "available_projects": [], "index": {}}
    return subprocess.CompletedProcess(args, 0, json.dumps(payload), "")


class FakeCore:
    def __init__(self, runner=None):
        self.calls = []
        self.runner = runner or _ok_json
        self.settings = {"memory_project": "default"}

    def load_settings(self):
        return dict(self.settings)

    def _memcore_cli(self, *args):
        self.calls.append(args)
        return self.runner(*args)

    def _home(self):
        return Path("/nonexistent-hark-test-home")

    def _host(self):
        return type("Host", (), {"is_standalone": lambda self: True})()

    def effective_memory_provider(self, _settings=None):
        return "memcore"

    def _clip(self, text, limit=240):
        return str(text or "")[:limit]


def setup_function():
    hark_memory._READY_PROJECTS.clear()
    hark_memory._MEMCORE_CACHE.clear()
    hark_memory._PROBE_CACHE.clear()


def test_memcore_search_cache_is_brain_scoped_not_agent_scoped(monkeypatch, tmp_path):
    brain_a = tmp_path / "brain-a"
    brain_b = tmp_path / "brain-b"

    def runner(*args):
        brain = args[args.index("--brain") + 1] if "--brain" in args else ""
        return subprocess.CompletedProcess(args, 0, _search_payload([
            {"type": "fact", "slug": "s", "content": f"from-{Path(brain).name}"},
        ]), "")

    core = FakeCore(runner)
    monkeypatch.setattr(hark_memory, "_core", lambda: core)
    monkeypatch.setenv("MEMCORE_BRAIN_DIR", str(brain_a))
    monkeypatch.setenv("MEMCORE_AGENT", "agent-a")

    first = hark_memory.memcore_search("same query", project="shared")
    # The installed CLI has no per-agent scoping: changing the legacy agent
    # identity must still hit the same cache entry.
    monkeypatch.setenv("MEMCORE_AGENT", "agent-b")
    again = hark_memory.memcore_search("same query", project="shared")
    monkeypatch.setenv("MEMCORE_BRAIN_DIR", str(brain_b))
    other_brain = hark_memory.memcore_search("same query", project="shared")

    assert first == ["[fact] from-brain-a"]
    assert again == ["[fact] from-brain-a"]
    assert other_brain == ["[fact] from-brain-b"]
    reads = [call for call in core.calls if _subcommand(call) == "read"]
    assert len(reads) == 2
    assert reads[0][:3] == ("--brain", str(brain_a.resolve()), "read")
    assert reads[1][:3] == ("--brain", str(brain_b.resolve()), "read")
    assert all("--agent" not in call and "--db" not in call for call in core.calls)


def test_memcore_search_scopes_cache_by_limit(monkeypatch):
    rows = [{"type": "fact", "slug": f"s{i}", "content": text}
            for i, text in enumerate(("one", "two", "three"))]
    core = FakeCore(lambda *args: subprocess.CompletedProcess(args, 0, _search_payload(rows), ""))
    monkeypatch.setattr(hark_memory, "_core", lambda: core)

    two = hark_memory.memcore_search("query", limit=2, project="p")
    two_again = hark_memory.memcore_search("query", limit=2, project="p")
    three = hark_memory.memcore_search("query", limit=3, project="p")

    assert two == ["[fact] one", "[fact] two"]
    assert two_again == two
    assert three == ["[fact] one", "[fact] two", "[fact] three"]
    reads = [call for call in core.calls if _subcommand(call) == "read" and "--query" in call]
    assert len(reads) == 2
    assert all("--agent" not in call and "--db" not in call for call in core.calls)


def test_memcore_search_clips_long_content_and_falls_back_to_title(monkeypatch):
    long_content = "x" * 900
    core = FakeCore(lambda *args: subprocess.CompletedProcess(args, 0, _search_payload([
        {"type": "fact", "slug": "a", "content": long_content},
        {"type": "lesson", "slug": "b", "title": "title only hit"},
    ]), ""))
    monkeypatch.setattr(hark_memory, "_core", lambda: core)

    out = hark_memory.memcore_search("query", project="p")

    assert out[0] == "[fact] " + "x" * 793
    assert len(out[0]) == 800
    assert out[1] == "[lesson] title only hit"


def test_memcore_search_returns_empty_when_cli_healthy_but_query_fails(monkeypatch):
    def runner(*args):
        if "--query" in args:
            return subprocess.CompletedProcess(args, 1, "", "error: query blew up\n")
        return _ok_json(args)

    core = FakeCore(runner)
    monkeypatch.setattr(hark_memory, "_core", lambda: core)

    assert hark_memory.memcore_search("query", project="p") == []


def test_memcore_search_returns_none_when_cli_broken(monkeypatch):
    core = FakeCore(lambda *args: subprocess.CompletedProcess(args, 1, "", "error: boom\n"))
    monkeypatch.setattr(hark_memory, "_core", lambda: core)

    assert hark_memory.memcore_search("query", project="p") is None
    # A probe read (index mode, no --query) decided the CLI is broken.
    assert any(_subcommand(call) == "read" and "--query" not in call for call in core.calls)
    assert all("--agent" not in call and "--db" not in call for call in core.calls)


def test_ensure_project_probes_once_and_caches(monkeypatch):
    core = FakeCore()
    monkeypatch.setattr(hark_memory, "_core", lambda: core)

    assert hark_memory.ensure_project("Workspace") is True
    assert hark_memory.ensure_project("Workspace") is True

    probes = [call for call in core.calls if _subcommand(call) == "read"]
    assert len(probes) == 1
    probe = probes[0]
    assert probe[probe.index("--project") + 1] == "workspace"  # normalized like the gate
    assert probe[probe.index("--limit") + 1] == "1"
    assert "--query" not in probe  # index mode, the cheap probe
    assert all(_subcommand(call) == "read" for call in core.calls)


def test_ensure_project_retries_after_probe_failure(monkeypatch):
    attempts = {"probe": 0}

    def runner(*args):
        if _subcommand(args) == "read" and "--query" not in args:
            attempts["probe"] += 1
            if attempts["probe"] == 1:
                return subprocess.CompletedProcess(args, 1, "", "error: brain unavailable\n")
        return _ok_json(args)

    core = FakeCore(runner)
    monkeypatch.setattr(hark_memory, "_core", lambda: core)

    assert hark_memory.ensure_project("workspace") is False
    assert hark_memory.ensure_project("workspace") is True
    assert attempts["probe"] == 2
    # Failure was not cached as ready, and no legacy provisioning ever ran.
    assert all(_subcommand(call) == "read" for call in core.calls)


def test_remember_saves_via_save_subcommand(monkeypatch, tmp_path):
    brain = tmp_path / "brain"
    core = FakeCore()
    core.settings["memory_project"] = "workspace"
    monkeypatch.setattr(hark_memory, "_core", lambda: core)
    monkeypatch.setenv("MEMCORE_BRAIN_DIR", str(brain))

    result = hark_memory.remember("A durable fact about widgets", "fact")

    assert result["status"] == "saved"
    assert result["provider"] == "memcore"
    assert result["id"] == "a-durable-fact-about-widgets"
    saves = [call for call in core.calls if _subcommand(call) == "save"]
    assert len(saves) == 1
    save = saves[0]
    assert save[:3] == ("--brain", str(brain.resolve()), "save")
    assert save[save.index("--project") + 1] == "workspace"
    assert save[save.index("--type") + 1] == "fact"
    assert save[save.index("--content") + 1] == "A durable fact about widgets"
    assert len(save[save.index("--when") + 1]) >= 5
    slug = save[save.index("--slug") + 1]
    assert re.fullmatch(r"[a-z0-9-]+", slug) and len(slug) >= 2
    assert "--agent" not in save and "--db" not in save
    # The capability probe ran before the save.
    assert _subcommand(core.calls[0]) == "read"


def test_remember_short_text_never_reaches_the_cli(monkeypatch):
    core = FakeCore()
    monkeypatch.setattr(hark_memory, "_core", lambda: core)

    result = hark_memory.remember("hi", "fact")

    assert result["code"] == "content_too_short"
    assert "12" in result["error"]
    assert core.calls == []


def test_remember_note_kind_maps_to_fact_type(monkeypatch):
    core = FakeCore()
    monkeypatch.setattr(hark_memory, "_core", lambda: core)

    result = hark_memory.remember("A durable note about widgets", "note")

    assert result["status"] == "saved"
    save = next(call for call in core.calls if _subcommand(call) == "save")
    assert save[save.index("--type") + 1] == "fact"  # 'note' is invalid in the new gate


def test_remember_thai_only_text_gets_hashed_slug(monkeypatch):
    core = FakeCore()
    monkeypatch.setattr(hark_memory, "_core", lambda: core)
    text = "ชอบกาแฟดำไม่ใส่น้ำตาลทุกเช้า"

    result = hark_memory.remember(text, "preference")

    assert result["status"] == "saved"
    save = next(call for call in core.calls if _subcommand(call) == "save")
    slug = save[save.index("--slug") + 1]
    assert re.fullmatch(r"[a-z0-9-]+", slug) and len(slug) >= 2
    expected = "hark-" + hashlib.sha1(text.encode("utf-8")).hexdigest()[:10]
    assert slug == expected
    assert save[save.index("--type") + 1] == "preference"


def test_memcore_search_uses_brain_env_binding(monkeypatch, tmp_path):
    brain = tmp_path / "isolated" / "brain"
    core = FakeCore(lambda *args: subprocess.CompletedProcess(args, 0, _search_payload([
        {"type": "fact", "slug": "s", "content": "result"},
    ]), ""))
    monkeypatch.setattr(hark_memory, "_core", lambda: core)
    monkeypatch.setenv("MEMCORE_BRAIN_DIR", str(brain))

    assert hark_memory.memcore_search("query", project="p") == ["[fact] result"]

    call = next(call for call in core.calls if _subcommand(call) == "read")
    assert call[:3] == ("--brain", str(brain.resolve()), "read")
    assert "--db" not in call and "--agent" not in call


def test_active_memory_provider_autodetects_memcore_binary(monkeypatch):
    monkeypatch.setattr(hark_memory.shutil, "which", lambda name: "/usr/local/bin/memcore" if name == "memcore" else None)
    assert hark_memory.active_memory_provider_name() == "memcore"
    monkeypatch.setattr(hark_memory.shutil, "which", lambda _name: None)
    assert hark_memory.active_memory_provider_name() == ""


def test_remember_falls_back_to_native_memory_file(tmp_path, monkeypatch):
    home = tmp_path / "profile"
    home.mkdir(parents=True)

    class NativeCore(FakeCore):
        def _home(self):
            return home

        def effective_memory_provider(self, _settings=None):
            return "native"

    core = NativeCore()
    monkeypatch.setattr(hark_memory, "_core", lambda: core)
    monkeypatch.setattr(hark_memory, "_CORE_REF", core)

    out = hark_memory.remember("ชอบกาแฟดำไม่ใส่น้ำตาล", "preference")
    assert out["status"] == "saved"
    assert out["provider"] == "native"
    hits = hark_memory.builtin_memory("กาแฟดำ")
    assert any("ชอบกาแฟดำไม่ใส่น้ำตาล" in h for h in hits)
