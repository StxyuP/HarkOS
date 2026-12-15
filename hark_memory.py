"""Standalone memory, call journal, and continuity store for hark."""

from __future__ import annotations

import datetime as _dt
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time
from typing import Any, Optional

_CORE_REF: Any = None


def bind_core(core_module: Any) -> None:
    global _CORE_REF
    _CORE_REF = core_module


def _core() -> Any:
    if _CORE_REF is not None:
        return _CORE_REF
    return sys.modules.get("hark_core")


def active_memory_provider_name() -> str:
    return "memcore" if shutil.which("memcore") else ""


def native_memory_store():
    """Return HarkOS's own 100% local SQLite FTS5 NativeMemoryStore."""
    _ensure_pkg_path()
    from hark.core.memory import NativeMemoryStore
    core = _core()
    db_path = Path(core._home()) / "memory.db" if core is not None else None
    return NativeMemoryStore(db_path=db_path)


def builtin_memory(query: str) -> list[str]:
    hits: list[str] = []
    try:
        pmap = _personal_phonetic_map()
        for row in native_memory_store().search(query, limit=8, dictionary=pmap):
            hits.append(f"[{row['type']}] {row['content']}"[:800])
    except Exception:
        pass
    words = {w for w in re.findall(r"[\u0E00-\u0E7F]{2,}|[a-z0-9]{3,}", query.lower())}
    for fname in ("USER.md", "MEMORY.md"):
        path = _core()._home() / "memories" / fname
        try:
            entries = [e.strip() for e in path.read_text(encoding="utf-8").split("§") if e.strip()]
        except OSError:
            continue
        for entry in entries:
            low = entry.lower()
            if not words or any(w in low for w in words):
                hits.append(entry[:800])
    return hits[:12]


def _ensure_pkg_path() -> None:
    root = str(Path(__file__).resolve().parent)
    if root not in sys.path:
        sys.path.insert(0, root)


def _continuity_store_path() -> Path:
    core = _core()
    home = Path(core._home())
    if core._host().is_standalone():
        return home / "sessions.jsonl"
    return home / "hark" / "sessions.jsonl"


def continuity_store():
    """Return a CallContinuityStore scoped to the active profile/standalone home."""
    _ensure_pkg_path()
    from hark.agent.continuity import CallContinuityStore
    return CallContinuityStore(store_path=_continuity_store_path())


def recent_call_digests(limit: int = 3) -> list[dict[str, Any]]:
    try:
        return continuity_store().recent_digests(limit=limit)
    except Exception:
        return []


def build_continuity_context(limit: int = 3) -> str:
    try:
        core = _core()
        mode = core._host().mode()
        return continuity_store().build_call_context(limit=limit, mode=mode)
    except Exception:
        return ""


def _personal_phonetic_map() -> dict[str, str]:
    """Load personal Thai/English phonetic dictionary & aliases for MemCore query expansion."""
    try:
        core = _core()
        home = Path(core._home())
        candidates = [home / "dictionary.json", home / "hark" / "dictionary.json"]
        merged: dict[str, str] = {}
        for path in candidates:
            if not path.is_file():
                continue
            data = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                for bucket in ("phonetic_map", "aliases"):
                    sub = data.get(bucket)
                    if isinstance(sub, dict):
                        for k, v in sub.items():
                            ks, vs = str(k or "").strip(), str(v or "").strip()
                            if ks and vs:
                                merged[ks] = vs
        return merged
    except Exception:
        return {}


def expand_memory_query(query: str) -> str:
    """Expand Thai phonetic aliases before searching MemCore."""
    base = str(query or "").strip()
    if not base:
        return base
    pmap = _personal_phonetic_map()
    if not pmap:
        return base
    try:
        _ensure_pkg_path()
        from hark.core.memory import expand_phonetic_query
        return expand_phonetic_query(base, pmap)
    except Exception:
        return base


def effective_memory_provider() -> str:
    """What this voice reads and writes: the setting, or the profile's own provider when set to auto."""
    core = _core()
    choice = str(core.load_settings().get("memory_provider") or "auto").strip().lower()
    if choice not in core.MEMORY_PROVIDERS:
        choice = "auto"
    if choice == "auto":
        return (core._active_memory_provider_name() or "native").lower()
    return choice


def memory_state() -> dict[str, Any]:
    core = _core()
    settings = core.load_settings()
    return {
        "host": core._active_memory_provider_name() or "native",
        "effective": core.effective_memory_provider(),
        "choice": settings.get("memory_provider") or "auto",
        "options": list(core.MEMORY_PROVIDERS),
        "project": settings.get("memory_project") or "default",
        "writable": core.effective_memory_provider() in ("memcore", "native"),
    }


def _inventory_artifact(path: Path, label: str) -> dict[str, Any]:
    """Metadata only: never read local memory or continuity contents for the inventory."""
    item: dict[str, Any] = {"name": label, "present": False, "size_bytes": None}
    try:
        if path.is_symlink():
            item["blocked_symlink"] = True
            return item
        if path.is_file():
            item["present"] = True
            item["size_bytes"] = path.stat().st_size
    except OSError:
        item["unreadable"] = True
    return item


def _inventory_status(artifacts: list[dict[str, Any]]) -> str:
    if any(item.get("blocked_symlink") for item in artifacts):
        return "blocked_symlink"
    if any(item.get("unreadable") for item in artifacts):
        return "unreadable"
    return "present" if any(item["present"] for item in artifacts) else "not_found"


def memory_inventory() -> dict[str, Any]:
    """Read-only inventory of memory stores and only the capabilities HARK can verify."""
    core = _core()
    settings = core.load_settings()
    home = Path(core._home())
    provider = str(core.effective_memory_provider() or "native").strip().lower()
    call_journal = settings.get("call_journal", True) is not False
    _ensure_pkg_path()
    from hark.agent.continuity import DEFAULT_MAX_DIGESTS

    native_artifacts = [
        _inventory_artifact(home / "memories" / "MEMORY.md", "memories/MEMORY.md"),
        _inventory_artifact(home / "memories" / "USER.md", "memories/USER.md"),
    ]
    native_present = any(item["present"] for item in native_artifacts)
    native_writable = not any(item.get("blocked_symlink") or item.get("unreadable") for item in native_artifacts)
    stores: list[dict[str, Any]] = [{
        "id": "native-files",
        "name": "Native Memory Files",
        "provider": "native",
        "owner": "HARK profile",
        "status": _inventory_status(native_artifacts),
        "storage": "Profile memory files",
        "artifacts": native_artifacts,
        "role": "Additive profile memory; it may remain active alongside an external provider.",
        "provider_capabilities": ["add", "patch", "remove"],
        "hark_capabilities": {
            "read": native_present,
            "write": native_writable,
            "remove": False,
            "export": False,
            "delete": False,
        },
        "notes": "Native memory files support reading and appending new facts; patch/remove controls are not exposed yet.",
    }]

    continuity_path = _continuity_store_path()
    continuity_artifacts = [_inventory_artifact(continuity_path, "sessions.jsonl")]
    continuity_status = _inventory_status(continuity_artifacts)
    continuity_safe = continuity_status not in {"blocked_symlink", "unreadable"}
    stores.append({
        "id": "hark-continuity",
        "name": "HARK Call Continuity",
        "provider": "hark",
        "owner": "HARK profile",
        "status": continuity_status,
        "storage": "Profile-local sessions.jsonl",
        "artifacts": continuity_artifacts,
        "retention": {
            "policy": "max_items",
            "max_items": DEFAULT_MAX_DIGESTS,
            "expires_after_days": None,
        },
        "hark_capabilities": {
            "read": continuity_status == "present",
            "write": call_journal and continuity_safe,
            "export": continuity_safe,
            "delete": continuity_safe,
        },
        "notes": f"Count-bounded to {DEFAULT_MAX_DIGESTS} digests; no age-based expiration. Clearing local activity does not remove MemCore journal copies.",
    })

    events_path = home / "hark" / "events.jsonl"
    event_artifacts = [_inventory_artifact(events_path, "hark/events.jsonl")]
    event_status = _inventory_status(event_artifacts)
    events_safe = event_status not in {"blocked_symlink", "unreadable"}
    stores.append({
        "id": "hark-events",
        "name": "HARK Activity Metadata",
        "provider": "hark",
        "owner": "HARK profile",
        "status": event_status,
        "storage": "Profile-local hark/events.jsonl",
        "artifacts": event_artifacts,
        "hark_capabilities": {
            "read": event_status == "present",
            "write": events_safe,
            "export": events_safe,
            "delete": events_safe,
        },
        "notes": "Operational metadata only; event payloads and tool arguments are discarded.",
    })

    memcore_available = bool(shutil.which("memcore"))
    if provider == "memcore" or memcore_available or call_journal:
        stores.append({
            "id": "memcore",
            "name": "MemCore",
            "provider": "memcore",
            "owner": "MemCore store and project membership",
            "status": "cli_available" if memcore_available else "cli_missing",
            "storage": "MemCore-managed database",
            "namespaces": {
                "memory_project": str(settings.get("memory_project") or "default"),
                "journal_project": str(settings.get("journal_project") or "hark"),
            },
            "provider_capabilities": ["search", "remember", "supersede", "reject"],
            "engine_capabilities": ["disable", "restore", "maintenance_gc"],
            "hark_capabilities": {
                "search": memcore_available,
                "remember": memcore_available and provider == "memcore",
                "journal_write": memcore_available and call_journal,
                "export": False,
                "delete": False,
                "lifecycle_management": False,
            },
            "notes": "MemCore lifecycle operations are provider-governed. HARK does not yet expose them as management actions.",
        })

    if provider not in {"native", "builtin", "default", "none", "off", "memcore"}:
        stores.append({
            "id": f"external-provider:{provider}",
            "name": f"{provider} Memory Provider",
            "provider": provider,
            "owner": f"{provider} provider",
            "status": "configured",
            "storage": "Provider-managed; location not inspected",
            "artifacts": [],
            "provider_capabilities": "unknown",
            "hark_capabilities": {
                "read": "delegated",
                "write": False,
                "forget": False,
                "delete": False,
                "export": False,
            },
            "notes": "HARK delegates provider-specific memory work to the configured provider. Provider mutation capabilities have not been introspected.",
        })

    return {
        "schema_version": 1,
        "effective_provider": provider,
        "stores": stores,
        "notice": "Read-only inventory. Capabilities describe verified HARK access separately from provider capabilities; no data was changed.",
    }


def recall_memory(query: str) -> dict[str, Any]:
    core = _core()
    query = str(query or "").strip()[:500]
    if not query:
        return {"error": "query is required"}
    name = core.effective_memory_provider()
    if name == "off":
        return {"note": "Memory is off for this voice."}
    out: dict[str, Any] = {"builtin": core._builtin_memory(query)}
    # A5: local call-continuity digests are a recall source too (same home/store
    # the call-start context already reads). Read-only and fail-open: a missing
    # or unreadable store must never break builtin/external recall.
    try:
        digests = continuity_store().search_digests(query, limit=5)
    except Exception:
        digests = []
    if digests:
        out["continuity"] = digests
    external = bool(name) and name.lower() not in {"builtin", "default", "none", "built-in", "native"}
    if external:
        hits = core._memcore_search(query) if name.lower() == "memcore" else None
        journal_project = str(core.load_settings().get("journal_project") or "")
        if hits is not None and journal_project and journal_project != str(core.load_settings().get("memory_project") or "default"):
            notes = core._memcore_search(query, limit=3, project=journal_project) or []
            hits = hits + [note for note in notes if note not in hits]
        if hits:
            out["memcore"] = hits
        elif hits is None:
            out["provider"] = name
        if "memcore" not in out:
            out["provider"] = name
            out["note"] = f"No matching notes found in local or {name} memory."
    elif not out["builtin"] and "continuity" not in out:
        out["note"] = "No matching memories."
    return out


def _memcore_plugin_settings() -> dict[str, Any]:
    return {}


def memcore_agent_name() -> str:
    """Legacy identity kept for cache-key compat; the installed CLI has no per-agent scoping."""
    return os.environ.get("MEMCORE_AGENT", "").strip() or "hark"


def memcore_store_path() -> str:
    """Return the MemCore brain directory.

    The installed memcore CLI binds its brain with the global ``--brain``
    flag (``MEMCORE_BRAIN_DIR`` else ``~/.memcore/brain``). Hark always passes
    the resolved brain explicitly before the subcommand so the value is
    visible in the process args and stable across cache keys.
    """
    raw = os.environ.get("MEMCORE_BRAIN_DIR", "").strip()
    if raw:
        return str(Path(raw).expanduser().resolve())
    configured = str(_memcore_plugin_settings().get("brain_dir") or "").strip()
    if configured:
        return str(Path(configured).expanduser().resolve())
    return str(Path.home() / ".memcore" / "brain")


def _memcore_cli(*args: str) -> Optional[subprocess.CompletedProcess]:
    """Run MemCore against the selected brain, passed before the subcommand.

    The installed CLI accepts only the global ``--brain DIR`` flag before
    the subcommand; there is no ``--db`` and no ``--agent`` flag.
    """
    core = _core()
    brain_dir = memcore_store_path()
    prefix = ("--brain", brain_dir) if brain_dir else ()
    return core._memcore_cli(*prefix, *args)


_READY_PROJECTS: set[tuple[str, str]] = set()


def _normalize_project(name: str) -> str:
    """Mirror memcore's gate.normalize_project without importing memcore."""
    raw = str(name or "").strip().lower()
    if not raw:
        return "core"
    cleaned = re.sub(r"[^a-z0-9-]+", "-", raw).strip("-")
    cleaned = re.sub(r"-{2,}", "-", cleaned)
    if not cleaned:
        return "core"
    return cleaned[:48].rstrip("-") or "core"


def _normalize_slug(text: str) -> str:
    """Derive a memcore slug (ASCII [a-z0-9-], 2..48 chars) from memory text.

    Pure non-ASCII text (e.g. Thai) cleans to nothing; fall back to a
    deterministic ``hark-<sha1>`` slug so the same text always maps to the
    same card while different texts stay distinct.
    """
    cleaned = re.sub(r"[^a-z0-9]+", "-", str(text or "").strip().lower()).strip("-")
    cleaned = re.sub(r"-{2,}", "-", cleaned)
    if len(cleaned) >= 2:
        return cleaned[:48].rstrip("-") or cleaned
    digest = hashlib.sha1(str(text or "").strip().encode("utf-8")).hexdigest()[:10]
    return f"hark-{digest}"


def _memcore_type_for(kind: str) -> str:
    """Map a remember kind onto the installed gate's VALID_TYPES (no 'note')."""
    k = str(kind or "").strip().lower()
    if k in ("fact", "decision", "preference", "lesson", "rule"):
        return k
    return "fact"


_PROBE_CACHE: dict[tuple[str, str], float] = {}
_PROBE_TTL = 30.0


def _probe_ok(brain_dir: str, project: str) -> bool:
    """Cheap index-mode probe: True when ``read --project P --limit 1``
    exits 0 with parseable JSON. Result is cached for _PROBE_TTL so the
    failure path in memcore_search does not hammer a broken CLI."""
    key = (brain_dir, project)
    stamp = _PROBE_CACHE.get(key)
    if stamp is not None and time.time() - stamp < _PROBE_TTL:
        return True
    done = _memcore_cli("read", "--project", project, "--limit", "1")
    ok = _cli_json_ok(done)
    if ok:
        _PROBE_CACHE[key] = time.time()
    return ok


def _cli_json_ok(done: Optional[subprocess.CompletedProcess]) -> bool:
    """True when the CLI ran and its stdout parses as JSON."""
    if done is None or done.returncode != 0:
        return False
    out = (done.stdout or "").strip()
    if not out:
        return False
    try:
        json.loads(out)
    except (ValueError, TypeError):
        return False
    return True


def ensure_project(name: str) -> bool:
    """Capability probe: the installed CLI auto-creates scope dirs on save,
    so no provisioning exists. A successful index-mode read means the CLI
    and brain are healthy; cache that per (brain, normalized project)."""
    project = _normalize_project(name)
    brain_dir = memcore_store_path()
    key = (brain_dir, project)
    if key in _READY_PROJECTS:
        return True
    if _probe_ok(brain_dir, project):
        _READY_PROJECTS.add(key)
        return True
    return False


_MEMCORE_CACHE: dict[tuple[str, str, str, int], tuple[float, list[str]]] = {}
_MEMCORE_TTL = 30.0


def memcore_search(query: str, limit: int = 5, project: str = "") -> Optional[list[str]]:
    """Matching memories straight from the profile's MemCore store, or None when unavailable.

    None means the CLI itself is unavailable/broken (recall_memory uses it
    to flag the provider); a healthy CLI with no hits returns []. Results
    are cached 30s per (brain, project, expanded query, limit) — the
    installed CLI records recall but has no per-agent scoping, so the
    agent is not part of the key.
    """
    core = _core()
    project = project or str(core.load_settings().get("memory_project") or "default")
    expanded = expand_memory_query(query)
    brain_dir = memcore_store_path()
    safe_limit = max(1, int(limit))
    key = (brain_dir, project, expanded.strip().lower(), safe_limit)
    hit = _MEMCORE_CACHE.get(key)
    if hit and time.time() - hit[0] < _MEMCORE_TTL:
        return hit[1]
    done = _memcore_cli(
        "read", "--project", project, "--query", expanded, "--limit", str(safe_limit)
    )
    if done is None:
        return None
    if memcore_error(done):
        return [] if _probe_ok(brain_dir, _normalize_project(project)) else None
    try:
        payload = json.loads((done.stdout or "").strip())
    except (ValueError, TypeError):
        return [] if _probe_ok(brain_dir, _normalize_project(project)) else None
    if not isinstance(payload, dict):
        return [] if _probe_ok(brain_dir, _normalize_project(project)) else None
    results = payload.get("results")
    if not isinstance(results, list):
        return [] if _probe_ok(brain_dir, _normalize_project(project)) else None
    found: list[str] = []
    for row in results[:safe_limit]:
        if not isinstance(row, dict):
            continue
        content = str(row.get("content") or row.get("title") or "").strip()
        if not content:
            continue
        ctype = str(row.get("type") or "fact").strip().lower()
        found.append(f"[{ctype}] {content}"[:800])
    _MEMCORE_CACHE[key] = (time.time(), found)
    return found


def _remember_native(core: Any, text: str, kind: str) -> dict[str, Any]:
    mem_dir = Path(core._home()) / "memories"
    if mem_dir.is_symlink():
        return {"error": "Native memory directory is a symlink and cannot be written safely."}
    mem_dir.mkdir(parents=True, exist_ok=True)
    mem_path = mem_dir / "MEMORY.md"
    if mem_path.is_symlink():
        return {"error": "Native MEMORY.md is a symlink and cannot be written safely."}
    tag = f"[{kind}] " if kind in ("fact", "decision", "preference", "note", "lesson") else ""
    entry = f"{tag}{text}"
    existing = mem_path.read_text(encoding="utf-8", errors="replace") if mem_path.is_file() else ""
    sep = "\n§\n" if existing.strip() else ""
    with mem_path.open("a", encoding="utf-8") as fh:
        fh.write(f"{sep}{entry}\n")
    return {"status": "saved", "provider": "native", "path": str(mem_path)}


def remember(text: str, kind: str = "") -> dict[str, Any]:
    """Save one durable fact through MemCore or native MEMORY.md fallback."""
    core = _core()
    text = re.sub(r"\s+", " ", str(text or "")).strip()[:2000]
    if not text:
        return {"error": "text is required"}
    name = core.effective_memory_provider()
    kind = str(kind or "").strip().lower()
    if name == "native":
        return _remember_native(core, text, kind)
    if name != "memcore":
        return {"error": f"Memory is set to {name}; switch it to memcore or native to save memories."}
    if len(text) < 12:
        return {
            "error": "Memory text is too short to save (MemCore requires at least 12 characters).",
            "code": "content_too_short",
        }
    project = str(core.load_settings().get("memory_project") or "default")
    if not ensure_project(project):
        return {"error": "MemCore could not be reached; retry later."}
    ctype = _memcore_type_for(kind)
    slug = _normalize_slug(text)
    when = f"when recalling {kind or 'fact'} knowledge"
    done = _memcore_cli(
        "save", "--project", project, "--slug", slug, "--type", ctype,
        "--when", when, "--content", text,
    )
    failed = memcore_error(done)
    if failed:
        return {"error": core._clip(failed, 300)}
    clear_memcore_cache()
    saved_id = slug
    if done is not None:
        try:
            payload = json.loads((done.stdout or "").strip())
            if isinstance(payload, dict):
                saved_id = str(payload.get("slug") or payload.get("rel_path") or slug)
        except (ValueError, TypeError):
            pass
    return {"status": "saved", "id": saved_id, "provider": "memcore"}


def memcore_cli(*args: str) -> Optional[subprocess.CompletedProcess]:
    exe = shutil.which("memcore")
    if not exe:
        return None
    creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000) if os.name == "nt" else 0
    try:
        return subprocess.run([exe, *args], capture_output=True, text=True, timeout=20,
                              stdin=subprocess.DEVNULL, encoding="utf-8", errors="replace",
                              creationflags=creationflags)
    except (OSError, subprocess.SubprocessError):
        return None


def memcore_error(done: Optional[subprocess.CompletedProcess]) -> str:
    """MemCore may report an error on stdout and still exit zero."""
    if done is None:
        return "The memcore command is not available on this machine."
    output = ((done.stdout or "") + (done.stderr or "")).strip()
    if done.returncode != 0 or output.startswith("error:"):
        return output[:300] or "MemCore refused the operation."
    return ""


def clear_memcore_cache() -> None:
    """Clear process-local recall results after a durable write."""
    _MEMCORE_CACHE.clear()


def trim_event_log(path: Path, max_bytes: int = 2_000_000, keep: int = 5000) -> bool:
    """Keep the newest lines once the log passes max_bytes, so a long-lived profile stays cheap."""
    try:
        if path.stat().st_size <= max_bytes:
            return False
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()[-keep:]
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")
        return True
    except OSError:
        return False


def journal_state(limit: int = 6) -> dict[str, Any]:
    """What the last call left behind: jobs still running, and jobs that finished while away."""
    core = _core()
    settings = core.load_settings()
    window = int(settings.get("journal_window_minutes") or 10)
    if not settings.get("call_journal", True):
        return {"window_minutes": 0, "running": [], "finished": []}
    path = core._home() / "hark" / "events.jsonl"
    if path.is_symlink():
        return {"window_minutes": window, "running": [], "finished": []}
    from hark_privacy import sanitize_event_log
    try:
        sanitize_event_log(path)
    except OSError:
        pass
    if not path.exists():
        return {"window_minutes": window, "running": [], "finished": []}
    jobs: dict[str, dict[str, Any]] = {}
    try:
        raw_lines = path.read_text(encoding="utf-8", errors="replace").splitlines()[-500:]
    except OSError:
        return {"window_minutes": window, "running": [], "finished": []}
    for line in raw_lines:
        try:
            row = json.loads(line)
        except ValueError:
            continue
        job, event = str(row.get("job") or ""), row.get("event")
        if not job or event not in ("job.start", "job.end"):
            continue
        if event == "job.start":
            jobs[job] = {
                "job": job,
                "session": str(row.get("session") or ""),
                "request": "Task details are not stored in the activity log",
                "started": str(row.get("ts") or ""),
            }
        elif job in jobs:
            jobs[job]["status"] = str(row.get("status") or "complete")
    now = _dt.datetime.now().astimezone()
    running, finished = [], []
    for entry in jobs.values():
        try:
            minutes = (now - _dt.datetime.fromisoformat(entry["started"])).total_seconds() / 60
        except (ValueError, TypeError):
            continue
        if minutes > window:
            continue
        entry["minutes_ago"] = max(0, round(minutes))
        (finished if entry.get("status") else running).append(entry)
    newest = lambda rows: sorted(rows, key=lambda r: r["started"], reverse=True)[:limit]
    return {"window_minutes": window, "running": newest(running), "finished": newest(finished)}


def journal_note(payload: dict[str, Any]) -> dict[str, Any]:
    """One line into the journal project when a call ends, so the next call is not a blank start."""
    core = _core()
    settings = core.load_settings()
    if not settings.get("call_journal", True):
        return {"status": "off"}
    asked = [str(x)[:160] for x in (payload.get("asked") or []) if str(x).strip()][:5]
    running = [str(x)[:160] for x in (payload.get("running") or []) if str(x).strip()][:5]
    if not asked and not running:
        return {"status": "nothing to note"}
    bits = []
    if asked:
        bits.append("asked " + " | ".join(asked))
    if running:
        bits.append("still running " + " | ".join(running))
    text = f"hark call {_dt.datetime.now().astimezone():%Y-%m-%d %H:%M} — " + "; ".join(bits)
    # Persist a never-expiring Call Digest in CallContinuityStore alongside MemCore journal.
    try:
        continuity_store().record_digest(
            summary=str(payload.get("summary") or "; ".join(bits))[:1200],
            open_tasks=running,
            files_touched=[str(x)[:200] for x in (payload.get("files_touched") or []) if str(x).strip()][:12],
            tools_used=[str(x)[:80] for x in (payload.get("tools_used") or []) if str(x).strip()][:12],
            mode=core._host().mode(),
        )
    except Exception:
        pass
    project = str(settings.get("journal_project") or "hark")
    if not ensure_project(project):
        return {"status": "refused", "detail": "MemCore could not be reached."}
    done = _memcore_cli(
        "save", "--project", project, "--slug", _normalize_slug(text),
        "--type", "fact", "--when", "when recalling hark call knowledge",
        "--content", text,
    )
    failed = memcore_error(done)
    if failed:
        return {"status": "refused", "detail": core._clip(failed, 200)}
    clear_memcore_cache()
    return {"status": "saved"}


def condense_messages(msgs: list[dict[str, Any]], limit: int = 8) -> list[dict[str, str]]:
    out: list[dict[str, str]] = []
    for m in msgs:
        role = str(m.get("role") or "")
        if role == "tool":
            name = str(m.get("name") or m.get("tool_name") or "tool")
            out.append({"role": "tool", "text": f"[{name} finished]"})
            continue
        if role not in ("user", "assistant"):
            continue
        content = m.get("text") if m.get("text") is not None else m.get("content")
        if isinstance(content, list):
            content = " ".join(str(p.get("text") or "") for p in content if isinstance(p, dict))
        text = re.sub(r"\s+", " ", str(content or "")).strip()
        calls = m.get("tool_calls")
        if not text and calls:
            names = [str((c.get("function") or {}).get("name") or "") for c in calls if isinstance(c, dict)]
            text = "[calling " + ", ".join(n for n in names if n) + "]"
        if text:
            out.append({"role": role, "text": text[:900]})
    return out[-max(1, min(int(limit or 8), 30)):]
