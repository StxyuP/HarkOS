"""HarkOS Native SQLite FTS5 Memory Store (zero external CLI, bitemporal supersede-first)."""

from __future__ import annotations

from contextlib import closing
import sqlite3
import threading
import uuid
from pathlib import Path
from typing import Any, Optional

from hark.agent.continuity import score_unicode_match
from hark.core.paths import now_iso, resolve_user_paths

MEMORY_TYPES = frozenset({"fact", "preference", "decision", "lesson"})


def expand_phonetic_query(query: str, dictionary: Optional[dict[str, str]] = None) -> str:
    """Expand Thai/English phonetic aliases from personal dictionary before memory search."""
    base = str(query or "").strip()
    if not base or not dictionary:
        return base
    extras: list[str] = []
    low = base.lower()
    for spoken, canonical in dictionary.items():
        s, c = str(spoken or "").strip(), str(canonical or "").strip()
        if s and c and s.lower() in low and c.lower() not in low and c not in extras:
            extras.append(c)
    return f"{base} {' '.join(extras)}".strip() if extras else base


class NativeMemoryStore:
    """100% local SQLite FTS5 memory store with typed facts, supersede-first, and secret guard."""

    def __init__(self, db_path: Optional[Path] = None) -> None:
        self.db_path = Path(db_path) if db_path is not None else (resolve_user_paths().root / "memory.db")
        self._lock = threading.Lock()
        self._fts_ready = False
        self._init_db()

    def _connect(self) -> sqlite3.Connection:
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        conn = sqlite3.connect(str(self.db_path), timeout=5.0)
        conn.row_factory = sqlite3.Row
        return conn

    def _init_db(self) -> None:
        with self._lock, closing(self._connect()) as conn, conn:
            conn.execute(
                """
                CREATE TABLE IF NOT EXISTS memories (
                    id TEXT PRIMARY KEY,
                    type TEXT NOT NULL,
                    content TEXT NOT NULL,
                    tags TEXT NOT NULL DEFAULT '',
                    source TEXT NOT NULL DEFAULT 'user',
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    superseded_by TEXT NOT NULL DEFAULT ''
                )
                """
            )
            try:
                conn.execute("CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(id UNINDEXED, content, tags)")
                self._fts_ready = True
            except sqlite3.OperationalError:
                self._fts_ready = False

    def remember(
        self,
        content: str,
        *,
        mem_type: str = "fact",
        tags: str = "",
        source: str = "user",
        supersede_id: Optional[str] = None,
    ) -> dict[str, Any]:
        """Store a typed memory record; refuse secrets, deduplicate active rows, or supersede old ID."""
        from hark.tools.win_system import _SECRET_CLIP_RE

        clean = " ".join(str(content or "").split()).strip()
        if not clean:
            return {"error": "Memory content is required."}
        if _SECRET_CLIP_RE.search(clean):
            return {"refused": True, "layer": "secrets", "reason": "Memory looks like a secret/credential; refused to save."}
        norm_type = str(mem_type or "fact").strip().lower()
        if norm_type not in MEMORY_TYPES:
            norm_type = "fact"
        clean_tags = ", ".join(t.strip() for t in str(tags or "").split(",") if t.strip())
        sup = str(supersede_id or "").strip()
        ts = now_iso()

        with self._lock, closing(self._connect()) as conn, conn:
            if not sup:
                dup = conn.execute(
                    "SELECT id, type, content, tags, created_at FROM memories WHERE content = ? AND superseded_by = '' LIMIT 1",
                    (clean,),
                ).fetchone()
                if dup is not None:
                    return {
                        "status": "ok",
                        "duplicate": True,
                        "id": str(dup["id"]),
                        "type": str(dup["type"]),
                        "content": str(dup["content"]),
                        "tags": str(dup["tags"]),
                    }
            new_id = f"mem-{uuid.uuid4().hex[:10]}"
            conn.execute(
                "INSERT INTO memories (id, type, content, tags, source, created_at, updated_at, superseded_by) VALUES (?, ?, ?, ?, ?, ?, ?, '')",
                (new_id, norm_type, clean, clean_tags, str(source or "user"), ts, ts),
            )
            if self._fts_ready:
                conn.execute("INSERT INTO memories_fts (id, content, tags) VALUES (?, ?, ?)", (new_id, clean, clean_tags))
            if sup:
                conn.execute(
                    "UPDATE memories SET superseded_by = ?, updated_at = ? WHERE id = ?",
                    (new_id, ts, sup),
                )
        return {
            "status": "ok",
            "id": new_id,
            "type": norm_type,
            "content": clean,
            "tags": clean_tags,
            **({"superseded_id": sup} if sup else {}),
        }

    def search(
        self,
        query: str = "",
        *,
        mem_type: str = "",
        limit: int = 20,
        include_superseded: bool = False,
        dictionary: Optional[dict[str, str]] = None,
    ) -> list[dict[str, Any]]:
        """Search active memories with Thai/English Unicode + phonetic alias scoring."""
        lim = max(1, min(int(limit or 20), 200))
        norm_type = str(mem_type or "").strip().lower()
        expanded = expand_phonetic_query(query, dictionary)

        sql = "SELECT id, type, content, tags, source, created_at, updated_at, superseded_by FROM memories"
        clauses: list[str] = []
        params: list[Any] = []
        if not include_superseded:
            clauses.append("superseded_by = ''")
        if norm_type and norm_type in MEMORY_TYPES:
            clauses.append("type = ?")
            params.append(norm_type)
        if clauses:
            sql += " WHERE " + " AND ".join(clauses)
        sql += " ORDER BY updated_at DESC LIMIT 500"

        with self._lock, closing(self._connect()) as conn:
            rows = [dict(r) for r in conn.execute(sql, params).fetchall()]

        if not expanded:
            return rows[:lim]

        scored: list[tuple[int, int, dict[str, Any]]] = []
        for idx, row in enumerate(rows):
            hay = f"{row.get('content', '')} {row.get('tags', '')} {row.get('type', '')}"
            sc = score_unicode_match(hay, expanded)
            if sc > 0:
                scored.append((sc, -idx, row))
        scored.sort(key=lambda x: (x[0], x[1]), reverse=True)
        return [r for _, _, r in scored[:lim]]

    def forget(self, mem_id: str) -> bool:
        """Permanently delete a memory record by ID."""
        mid = str(mem_id or "").strip()
        if not mid:
            return False
        with self._lock, closing(self._connect()) as conn, conn:
            cur = conn.execute("DELETE FROM memories WHERE id = ?", (mid,))
            if self._fts_ready:
                conn.execute("DELETE FROM memories_fts WHERE id = ?", (mid,))
            return cur.rowcount > 0

    def stats(self) -> dict[str, Any]:
        """Return active/superseded counts and per-type breakdown."""
        by_type = {t: 0 for t in sorted(MEMORY_TYPES)}
        total = active = superseded = 0
        with self._lock, closing(self._connect()) as conn:
            for row in conn.execute(
                "SELECT type, (superseded_by != '') AS is_sup, COUNT(*) AS c FROM memories GROUP BY type, is_sup"
            ):
                c = int(row["c"])
                total += c
                if row["is_sup"]:
                    superseded += c
                else:
                    active += c
                    t = str(row["type"])
                    if t in by_type:
                        by_type[t] += c
        return {
            "total": total,
            "active": active,
            "superseded": superseded,
            "by_type": by_type,
            "db_path": str(self.db_path),
        }


_DEFAULT_STORE: Optional[NativeMemoryStore] = None
_DEFAULT_STORE_LOCK = threading.Lock()


def get_native_memory(db_path: Optional[Path] = None) -> NativeMemoryStore:
    """Return the process-wide NativeMemoryStore (or a custom-path instance)."""
    global _DEFAULT_STORE
    if db_path is not None:
        return NativeMemoryStore(db_path=db_path)
    if _DEFAULT_STORE is None:
        with _DEFAULT_STORE_LOCK:
            if _DEFAULT_STORE is None:
                _DEFAULT_STORE = NativeMemoryStore()
    return _DEFAULT_STORE
