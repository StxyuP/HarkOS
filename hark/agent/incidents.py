"""Incident log and personal dictionary/alias store for hark."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import threading
from typing import Any, Optional
import uuid

from hark.core.paths import now_iso, resolve_user_paths




def _default_base_dir() -> Path:
    return resolve_user_paths().root


def _norm_key(text: str) -> str:
    return re.sub(r"\s+", " ", str(text or "").strip()).casefold()


_SECRET_FIELD_RE = re.compile(
    r"(?:api[_-]?key|access[_-]?token|refresh[_-]?token|token|auth(?:orization)?|"
    r"password|passwd|secret|credential|cookie|session[_-]?id|private[_-]?key)",
    re.IGNORECASE,
)
_SECRET_ASSIGNMENT_RE = re.compile(
    r"""(?i)\b([\w.-]*(?:api[_-]?key|access[_-]?token|refresh[_-]?token|token|authorization|password|passwd|secret|credential|cookie|session[_-]?id|private[_-]?key)[\w.-]*)\b(\s*[:=]\s*)(["'])(.*?)\3"""
)
_SECRET_BARE_ASSIGNMENT_RE = re.compile(
    r"(?i)\b([\w.-]*(?:api[_-]?key|access[_-]?token|refresh[_-]?token|token|authorization|password|passwd|secret|credential|cookie|session[_-]?id|private[_-]?key)[\w.-]*)\b(\s*[:=]\s*)[^\s,;&]+"
)


def _redact_text(value: Any, limit: int = 1000) -> str:
    text = str(value or "").strip()
    if not text:
        return ""
    text = re.sub(
        r"-----BEGIN [^-]*PRIVATE KEY-----.*?-----END [^-]*PRIVATE KEY-----",
        "[REDACTED PRIVATE KEY]", text, flags=re.IGNORECASE | re.DOTALL,
    )
    text = re.sub(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]+", "Bearer [REDACTED]", text)
    text = re.sub(
        r"(?i)([?&](?:api[_-]?key|access[_-]?token|refresh[_-]?token|token|password|secret)=)[^&\s]+",
        r"\1[REDACTED]", text,
    )
    text = _SECRET_ASSIGNMENT_RE.sub(lambda m: f"{m.group(1)}{m.group(2)}[REDACTED]", text)
    text = _SECRET_BARE_ASSIGNMENT_RE.sub(lambda m: f"{m.group(1)}{m.group(2)}[REDACTED]", text)
    text = re.sub(r"\bAIza[0-9A-Za-z_-]{20,}\b", "[REDACTED API KEY]", text)
    text = re.sub(r"\bsk-[A-Za-z0-9_-]{16,}\b", "[REDACTED API KEY]", text)
    text = re.sub(r"(?i)([A-Z]:\\Users\\)[^\\\s]+", r"\1<user>", text)
    text = re.sub(r"(?i)(/home/)[^/\s]+", r"\1<user>", text)
    return text[:max(1, int(limit))]


def _incident_signature(error: Any) -> str:
    text = _norm_key(error)
    text = re.sub(r"\(scheme '[^']+' is not allowed\)", "", text)
    text = re.sub(r"\s+([.!?])", r"\1", text)
    head = re.split(r"(?<=[.!?])\s+", text, maxsplit=1)[0].strip()
    return head or text


def _incident_fingerprint(tool: Any, error: Any) -> str:
    sig = _incident_signature(error)
    return hashlib.sha256(f"{_norm_key(tool)}\0{sig}".encode("utf-8", "replace")).hexdigest()


def _sanitize_context(value: Any, key: str = "", depth: int = 0) -> Any:
    if _SECRET_FIELD_RE.search(str(key or "")):
        return "[REDACTED]"
    if depth >= 4:
        return "[TRUNCATED]"
    if isinstance(value, dict):
        clean: dict[str, Any] = {}
        for raw_key, item in list(value.items())[:30]:
            safe_key = _redact_text(raw_key, 80)
            clean[safe_key] = _sanitize_context(item, safe_key, depth + 1)
        return clean
    if isinstance(value, (list, tuple)):
        return [_sanitize_context(item, key, depth + 1) for item in list(value)[:20]]
    if isinstance(value, str):
        return _redact_text(value, 500)
    if value is None or isinstance(value, (bool, int, float)):
        return value
    return _redact_text(type(value).__name__, 80)


def _append_jsonl(path: Path, row: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(row, ensure_ascii=False) + "\n")
        fh.flush()


def _read_jsonl(path: Path) -> list[dict[str, Any]]:
    if not path.is_file():
        return []
    out: list[dict[str, Any]] = []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            obj = json.loads(line)
        except ValueError:
            continue
        if isinstance(obj, dict):
            out.append(obj)
    return out


def _atomic_write_json(path: Path, data: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(f".{uuid.uuid4().hex[:8]}.tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    os.replace(tmp, path)


class IncidentStore:
    """Local tool-incident log and anti-junk personal dictionary/alias store."""

    def __init__(self, base_dir: Optional[Path] = None, repeat_threshold: int = 2) -> None:
        self.base_dir = Path(base_dir) if base_dir else _default_base_dir()
        self.evo_dir = self.base_dir / "evolution"
        self.incidents_path = self.evo_dir / "incidents.jsonl"
        self.ledger_path = self.evo_dir / "ledger.jsonl"
        self.snapshots_dir = self.evo_dir / "snapshots"
        self.candidates_path = self.evo_dir / "candidates.json"
        self.dictionary_path = self.base_dir / "dictionary.json"
        self.repeat_threshold = max(2, int(repeat_threshold))
        self._lock = threading.Lock()

    def log_incident(self, tool: str, error: str, context: Any = "", *, kind: str = "tool_error") -> dict[str, Any]:
        """Append a structured incident, redacting credential-like content before persistence."""
        tool_s = _redact_text(tool or "unknown", 120) or "unknown"
        err_s = _redact_text(error, 1000)
        sig = (_norm_key(tool_s), _norm_key(err_s))
        safe_context = _sanitize_context(context)
        with self._lock:
            prev = max(
                (int(r.get("count") or 1) for r in _read_jsonl(self.incidents_path)
                 if (_norm_key(r.get("tool", "")), _norm_key(r.get("error", ""))) == sig),
                default=0,
            )
            entry = {
                "id": f"inc-{uuid.uuid4().hex[:10]}", "ts": now_iso(), "tool": tool_s, "error": err_s,
                "context": safe_context, "count": prev + 1, "kind": str(kind or "tool_error"),
            }
            _append_jsonl(self.incidents_path, entry)
        return entry

    def capture_incident(
        self, tool: str, error: str, context: Any = "", *, kind: str = "auto_tool_error",
    ) -> dict[str, Any]:
        """Capture an automatically observed failure, grouping repeats without duplicating payloads."""
        tool_s = _redact_text(tool or "unknown", 120) or "unknown"
        err_s = _redact_text(error, 1000) or "Unknown error"
        safe_context = _sanitize_context(context)
        fingerprint = _incident_fingerprint(tool_s, err_s)
        now = now_iso()
        with self._lock:
            rows = _read_jsonl(self.incidents_path)
            aliases = {
                str(row.get("fingerprint") or "")
                for row in rows
                if row.get("fingerprint")
                and row.get("kind") != "occurrence"
                and _incident_fingerprint(row.get("tool", ""), row.get("error", "")) == fingerprint
            }
            if fingerprint not in aliases:
                aliases.add(fingerprint)
            first = next((row for row in reversed(rows)
                          if str(row.get("fingerprint") or "") in aliases and row.get("kind") != "occurrence"), None)
            if first is None:
                entry = {
                    "id": f"inc-{uuid.uuid4().hex[:10]}", "ts": now, "last_seen": now,
                    "tool": tool_s, "error": err_s, "context": safe_context,
                    "count": 1, "kind": str(kind or "auto_tool_error"), "fingerprint": fingerprint,
                }
                _append_jsonl(self.incidents_path, entry)
                return dict(entry, deduplicated=False)

            stored_fp = str(first.get("fingerprint") or fingerprint)
            prior_total = sum(
                1 for row in rows
                if str(row.get("fingerprint") or "") == stored_fp
            )
            if not prior_total:
                prior_total = int(first.get("count") or 1)
            count = prior_total + 1
            _append_jsonl(self.incidents_path, {
                "id": first.get("id"), "ts": now, "fingerprint": stored_fp,
                "kind": "occurrence", "count": count,
            })
            return {
                **first, "count": count, "last_seen": now, "deduplicated": True,
            }

    def list_incidents(self, limit: int = 50, tool: Optional[str] = None) -> list[dict[str, Any]]:
        """Return legacy incidents plus automatically captured incidents grouped by fingerprint.

        Counts are physical row counts per canonical fingerprint; stored
        per-row totals from merged aliases are never summed.
        """
        with self._lock:
            rows = _read_jsonl(self.incidents_path)
        legacy: list[dict[str, Any]] = []
        grouped: dict[str, dict[str, Any]] = {}
        event_counts: dict[str, int] = {}
        last_seen_by_key: dict[str, str] = {}
        base_key_by_fp: dict[str, str] = {}
        for row in rows:
            fp = str(row.get("fingerprint") or "")
            if fp and row.get("kind") != "occurrence" and fp not in base_key_by_fp:
                base_key_by_fp[fp] = _incident_fingerprint(row.get("tool", ""), row.get("error", ""))
        for row in rows:
            fingerprint = str(row.get("fingerprint") or "")
            if not fingerprint:
                legacy.append(row)
                continue
            if row.get("kind") == "occurrence":
                key = base_key_by_fp.get(fingerprint, "")
                if not key:
                    continue
            else:
                key = _incident_fingerprint(row.get("tool", ""), row.get("error", ""))
            event_counts[key] = event_counts.get(key, 0) + 1
            stamp = str(row.get("ts") or row.get("last_seen") or "")
            if stamp > last_seen_by_key.get(key, ""):
                last_seen_by_key[key] = stamp
            if row.get("kind") == "occurrence":
                continue
            current = grouped.get(key)
            if current is None:
                grouped[key] = dict(row)
            else:
                prev_stamp = str(current.get("last_seen") or current.get("ts") or "")
                if stamp > prev_stamp:
                    current["last_seen"] = stamp
        merged: dict[str, dict[str, Any]] = {}
        for key, row in grouped.items():
            merged[key] = {**row, "count": event_counts.get(key, int(row.get("count") or 1)),
                           "last_seen": last_seen_by_key.get(key) or row.get("last_seen") or row.get("ts") or ""}
        combined = legacy + list(merged.values())
        if tool:
            want = _norm_key(tool)
            combined = [row for row in combined if _norm_key(row.get("tool", "")) == want]
        combined.sort(key=lambda row: str(row.get("last_seen") or row.get("ts") or ""))
        return list(reversed(combined[-max(1, int(limit)):]))

    def _load_json(self, path: Path, default: dict[str, Any]) -> dict[str, Any]:
        merged = json.loads(json.dumps(default))
        if path.is_file():
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
                if isinstance(data, dict):
                    merged.update(data)
            except (OSError, ValueError):
                pass
        return merged

    def load_dictionary(self) -> dict[str, Any]:
        with self._lock:
            return self._load_json(self.dictionary_path, {"terms": [], "phonetic_map": {}, "aliases": {}})

    def _learn_mapping(self, bucket: str, spoken: str, target: str, explicit_fix: bool) -> dict[str, Any]:
        sp, tg = str(spoken or "").strip(), str(target or "").strip()
        if len(sp) < 2 or not tg or _norm_key(sp) == _norm_key(tg):
            return {"promoted": False, "count": 0, "reason": "invalid_or_junk"}
        cand_key = f"{bucket}:{_norm_key(sp)}->{tg}"
        with self._lock:
            cands = self._load_json(self.candidates_path, {"counts": {}})
            counts = cands.setdefault("counts", {})
            count = int(counts.get(cand_key, 0)) + 1
            counts[cand_key] = count
            _atomic_write_json(self.candidates_path, cands)
            if not explicit_fix and count < self.repeat_threshold:
                return {"promoted": False, "count": count, "reason": "threshold_not_met"}

            dct = self._load_json(self.dictionary_path, {"terms": [], "phonetic_map": {}, "aliases": {}})
            if bucket == "term":
                if tg not in dct["terms"]:
                    dct["terms"].append(tg)
                dct["phonetic_map"][sp] = tg
            else:
                dct["aliases"][sp] = tg
            _atomic_write_json(self.dictionary_path, dct)
            _append_jsonl(self.ledger_path, {
                "entry_id": f"evo-{uuid.uuid4().hex[:10]}", "ts": now_iso(), "kind": f"dictionary_{bucket}",
                "status": "applied", "spoken": sp, "target": tg, "explicit_fix": bool(explicit_fix), "count": count,
            })
        return {"promoted": True, "count": count, "spoken": sp, "target": tg, "bucket": bucket}

    def learn_dictionary_term(self, spoken: str, canonical: str, *, explicit_fix: bool = False) -> dict[str, Any]:
        """Promote spoken->canonical into dictionary.json on explicit fix or >=2x repetition."""
        res = self._learn_mapping("term", spoken, canonical, explicit_fix=explicit_fix)
        res["canonical"] = res.get("target", canonical)
        return res

    def learn_alias(self, spoken: str, target: str, *, explicit_fix: bool = False) -> dict[str, Any]:
        """Promote spoken->target alias into dictionary.json on explicit fix or >=2x repetition."""
        return self._learn_mapping("alias", spoken, target, explicit_fix=explicit_fix)

    def ledger_entries(self, limit: int = 100) -> list[dict[str, Any]]:
        with self._lock:
            return _read_jsonl(self.ledger_path)[-max(1, int(limit)) :]

    def get_entry(self, entry_id: str) -> Optional[dict[str, Any]]:
        """Return merged latest state for an entry_id from the append-only ledger."""
        with self._lock:
            matched = [r for r in _read_jsonl(self.ledger_path) if r.get("entry_id") == entry_id]
        if not matched:
            return None
        merged: dict[str, Any] = {}
        for r in matched:
            merged.update(r)
        return merged


EvolutionEngine = IncidentStore
