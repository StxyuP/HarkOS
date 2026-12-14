"""Zero-hardcode dynamic Windows application discovery, resolution, and safe launcher."""

from __future__ import annotations

from dataclasses import dataclass
import difflib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import threading
import time
from typing import Any, Callable, Optional, Sequence

_CREATE_NO_WINDOW = 0x08000000

BLOCKED_APP_TOKENS: frozenset[str] = frozenset({
    "powershell", "pwsh", "cmd", "command prompt", "windows powershell",
    "wscript", "cscript", "mshta", "rundll32", "regsvr32", "regedit",
    "msiexec", "certutil", "bitsadmin", "schtasks", "taskkill", "diskpart",
    "format", "bcdedit", "netsh", "sc", "wmic", "bash", "sh", "wsl",
    "python", "pythonw", "node", "perl", "ruby", "control panel", "registry editor",
})

_BLOCKED_SUBSTRINGS: tuple[str, ...] = ("powershell", "command prompt", "registry editor")

_SKIP_NAME_TOKENS: tuple[str, ...] = (
    "uninstall", "readme", "help", "manual", "website", "license",
    "release notes", "changelog", "check for updates", "documentation", "faqs",
)
_SKIP_WORD_RE = re.compile(r"\bupdate\b", re.IGNORECASE)

_THAI_APP_HINTS: dict[str, tuple[str, ...]] = {
    "สปอติฟาย": ("spotify",),
    "เพลง": ("spotify",),
    "โครม": ("chrome", "google chrome"),
    "กูเกิลโครม": ("google chrome", "chrome"),
    "เอดจ์": ("microsoft edge", "edge", "msedge"),
    "ไฟร์ฟอกซ์": ("firefox", "mozilla firefox"),
    "วีเอสโค้ด": ("visual studio code", "vscode", "code"),
    "ออบซิเดียน": ("obsidian",),
    "โน้ตแพด": ("notepad",),
    "โน๊ตแพด": ("notepad",),
    "เครื่องคิดเลข": ("calculator", "calc"),
    "ไฟล์": ("explorer", "file explorer"),
    "โฟลเดอร์": ("explorer", "file explorer"),
    "เทอร์มินัล": ("windows terminal", "terminal", "wt"),
    "ดิสคอร์ด": ("discord",),
    "ไลน์": ("line",),
    "โนชั่น": ("notion",),
    "สตีม": ("steam",),
    "เคอร์เซอร์": ("cursor",),
    "โอเอสบี": ("obs studio", "obs"),
    "โอบีเอส": ("obs studio", "obs"),
    "เทเลแกรม": ("telegram", "telegram desktop"),
    "โฟโต้ชอป": ("photoshop", "adobe photoshop"),
    "เอ็กซ์เซล": ("excel", "microsoft excel"),
    "เวิร์ด": ("word", "microsoft word"),
    "พาวเวอร์พอยท์": ("powerpoint", "microsoft powerpoint"),
    "เบรฟ": ("brave",),
    "แคนวา": ("canva",),
    "แคปคัท": ("capcut",),
    "เบลนเดอร์": ("blender",),
    "สแลค": ("slack",),
    "ซูม": ("zoom", "zoom workplace"),
}

_ENGLISH_APP_HINTS: dict[str, tuple[str, ...]] = {
    "code": ("visual studio code", "vscode"),
    "vscode": ("visual studio code", "code"),
    "edge": ("microsoft edge", "msedge"),
    "chrome": ("google chrome", "chrome"),
    "brave": ("brave", "brave browser"),
    "terminal": ("windows terminal", "wt"),
    "calc": ("calculator", "calc"),
    "explorer": ("file explorer", "explorer"),
    "notepad": ("notepad",),
}

_BUILTIN_PATH_APPS: tuple[tuple[str, str, tuple[str, ...]], ...] = (
    ("notepad", "Notepad", ("notepad",)),
    ("calc", "Calculator", ("calc", "calculator")),
    ("mspaint", "Paint", ("paint", "mspaint")),
    ("explorer", "File Explorer", ("explorer", "file explorer")),
    ("wt", "Windows Terminal", ("wt", "terminal", "windows terminal")),
    ("msedge", "Microsoft Edge", ("edge", "msedge", "microsoft edge")),
    ("chrome", "Google Chrome", ("chrome", "google chrome")),
    ("brave", "Brave", ("brave", "brave browser")),
    ("code", "Visual Studio Code", ("code", "vscode", "visual studio code")),
)


def scan_path_builtins() -> list[AppEntry]:
    """Fast PATH/built-in executable discovery via shutil.which (<5ms)."""
    if os.name != "nt":
        return []
    entries: list[AppEntry] = []
    for exe_name, display, extra_aliases in _BUILTIN_PATH_APPS:
        found = shutil.which(exe_name) or shutil.which(f"{exe_name}.exe")
        if not found:
            continue
        if is_blocked_app(display, found):
            continue
        entries.append(AppEntry(
            id=_slug(display),
            name=display,
            launch_kind="exe",
            target=found,
            source="builtin",
            aliases=_build_aliases(display, extra=(exe_name, *extra_aliases)),
        ))
    return entries


_SOURCE_PRIORITY: dict[str, int] = {
    "start_menu": 3,
    "registry": 2,
    "uwp": 1,
    "builtin": 0,
}


@dataclass(frozen=True)
class AppEntry:
    """Normalized metadata for a discovered desktop application."""

    id: str
    name: str
    launch_kind: str
    target: str
    source: str
    aliases: tuple[str, ...] = ()


def _norm(text: str) -> str:
    return re.sub(r"\s+", " ", str(text or "").strip()).casefold()


def _slug(text: str) -> str:
    cleaned = re.sub(r"[^a-z0-9]+", "_", _norm(text)).strip("_")
    return cleaned or "app"


def _build_aliases(name: str, extra: Sequence[str] = ()) -> tuple[str, ...]:
    seen: list[str] = []
    candidates = [name, _slug(name), _norm(name).replace(" ", ""), *extra]
    norm_name = _norm(name)
    if norm_name:
        parts = [p for p in re.split(r"[\s\-_]+", norm_name) if p]
        if len(parts) > 1:
            candidates.append(parts[0])
            candidates.append("".join(parts))
            for ch_prefix in ("adobe ", "microsoft ", "mozilla ", "google "):
                if norm_name.startswith(ch_prefix):
                    candidates.append(norm_name[len(ch_prefix):].strip())
    for item in candidates:
        n = _norm(item)
        if n and n not in seen:
            seen.append(n)
    return tuple(seen)


def is_blocked_app(text: str, target: str = "") -> bool:
    """Return True when query, app name, or target refers to a shell or admin binary."""
    for raw in (text, target):
        norm = _norm(raw)
        if not norm:
            continue
        if any(sub in norm for sub in _BLOCKED_SUBSTRINGS):
            return True
        if norm in BLOCKED_APP_TOKENS:
            return True
        stem = Path(norm.strip("\"'")).stem
        if stem in BLOCKED_APP_TOKENS:
            return True
        tokens = set(re.split(r"[\s\\/:._\-]+", norm))
        if any(tok in BLOCKED_APP_TOKENS for tok in tokens if len(tok) >= 3):
            if any(tok in {"powershell", "pwsh", "wscript", "cscript", "mshta",
                           "rundll32", "regsvr32", "regedit", "msiexec",
                           "certutil", "bitsadmin", "schtasks", "taskkill",
                           "diskpart", "bcdedit", "netsh", "wmic", "bash", "wsl",
                           "python", "pythonw"} for tok in tokens):
                return True
    return False


def _should_skip_shortcut(stem: str) -> bool:
    low = _norm(stem)
    if not low:
        return True
    if any(tok in low for tok in _SKIP_NAME_TOKENS):
        return True
    if _SKIP_WORD_RE.search(low):
        return True
    return is_blocked_app(stem)


def default_start_menu_roots() -> list[Path]:
    """Return existing Windows Start Menu Programs directories."""
    roots: list[Path] = []
    for env_key, sub in (
        ("ProgramData", Path("Microsoft") / "Windows" / "Start Menu" / "Programs"),
        ("APPDATA", Path("Microsoft") / "Windows" / "Start Menu" / "Programs"),
    ):
        base = str(os.environ.get(env_key) or "").strip()
        if not base:
            continue
        cand = Path(base) / sub
        if cand.is_dir():
            roots.append(cand)
    return roots


def scan_start_menu(roots: Optional[Sequence[Path]] = None) -> list[AppEntry]:
    """Scan Windows Start Menu .lnk shortcuts into normalized AppEntry items."""
    scan_roots = list(roots) if roots is not None else default_start_menu_roots()
    entries: list[AppEntry] = []
    for root in scan_roots:
        if not root.is_dir():
            continue
        for dirpath, _dirnames, filenames in os.walk(root):
            for fname in filenames:
                if not fname.lower().endswith(".lnk"):
                    continue
                path = Path(dirpath) / fname
                stem = path.stem.strip()
                if _should_skip_shortcut(stem):
                    continue
                entries.append(AppEntry(
                    id=_slug(stem),
                    name=stem,
                    launch_kind="lnk",
                    target=str(path),
                    source="start_menu",
                    aliases=_build_aliases(stem),
                ))
    return entries


def scan_registry_app_paths() -> list[AppEntry]:
    """Scan Windows Registry App Paths (HKLM & HKCU) for registered .exe apps."""
    if os.name != "nt":
        return []
    try:
        import winreg
    except ImportError:
        return []
    subkey_path = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths"
    entries: list[AppEntry] = []
    for hive in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
        try:
            with winreg.OpenKey(hive, subkey_path) as parent:
                count = winreg.QueryInfoKey(parent)[0]
                for idx in range(count):
                    try:
                        subname = winreg.EnumKey(parent, idx)
                        with winreg.OpenKey(parent, subname) as sub:
                            raw_val, _ = winreg.QueryValueEx(sub, "")
                    except OSError:
                        continue
                    exe_str = os.path.expandvars(str(raw_val or "").strip().strip("\"'"))
                    if not exe_str:
                        continue
                    exe_path = Path(exe_str)
                    if not exe_path.is_file():
                        continue
                    display = Path(subname).stem.strip() or exe_path.stem.strip()
                    if _should_skip_shortcut(display) or is_blocked_app(display, exe_str):
                        continue
                    aliases = _build_aliases(display, extra=(subname, exe_path.stem))
                    entries.append(AppEntry(
                        id=_slug(display),
                        name=display,
                        launch_kind="exe",
                        target=str(exe_path),
                        source="registry",
                        aliases=aliases,
                    ))
        except OSError:
            continue
    return entries


def scan_uwp_apps(*, timeout_s: float = 3.5, allow_in_test: bool = False) -> list[AppEntry]:
    """Discover Microsoft Store / UWP apps via Get-StartApps (Windows-only, fail-open)."""
    if os.name != "nt":
        return []
    if os.environ.get("PYTEST_CURRENT_TEST") and not allow_in_test:
        return []
    try:
        proc = subprocess.run(
            [
                "powershell", "-NoProfile", "-Command",
                "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Get-StartApps | ConvertTo-Json -Compress",
            ],
            capture_output=True,
            text=True,
            timeout=timeout_s,
            stdin=subprocess.DEVNULL,
            encoding="utf-8",
            errors="replace",
            creationflags=_CREATE_NO_WINDOW,
        )
        if proc.returncode != 0 or not (proc.stdout or "").strip():
            return []
        raw = json.loads(proc.stdout)
    except (OSError, subprocess.SubprocessError, ValueError):
        return []
    rows = [raw] if isinstance(raw, dict) else (raw if isinstance(raw, list) else [])
    entries: list[AppEntry] = []
    for row in rows:
        if not isinstance(row, dict):
            continue
        name = str(row.get("Name") or "").strip()
        appid = str(row.get("AppID") or "").strip()
        if not name or not appid or _should_skip_shortcut(name) or is_blocked_app(name, appid):
            continue
        entries.append(AppEntry(
            id=_slug(name),
            name=name,
            launch_kind="uwp",
            target=f"shell:AppsFolder\\{appid}",
            source="uwp",
            aliases=_build_aliases(name),
        ))
    return entries


def _default_dictionary_load() -> dict[str, Any]:
    try:
        from hark.agent.incidents import IncidentStore
        return IncidentStore().load_dictionary()
    except Exception:
        return {}


class AppCatalog:
    """Thread-safe auto-refreshing installed Windows application catalog."""

    def __init__(
        self,
        *,
        start_menu_fn: Optional[Callable[[], list[AppEntry]]] = None,
        registry_fn: Optional[Callable[[], list[AppEntry]]] = None,
        uwp_fn: Optional[Callable[[], list[AppEntry]]] = None,
        start_menu_roots_fn: Optional[Callable[[], list[Path]]] = None,
        dictionary_fn: Optional[Callable[[], dict[str, Any]]] = None,
        ttl_s: float = 60.0,
    ) -> None:
        self._start_menu_fn = start_menu_fn or scan_start_menu
        self._registry_fn = registry_fn or scan_registry_app_paths
        self._uwp_fn = uwp_fn or scan_uwp_apps
        self._roots_fn = start_menu_roots_fn or default_start_menu_roots
        self._dictionary_fn = dictionary_fn or _default_dictionary_load
        self._ttl_s = max(1.0, float(ttl_s))
        self._lock = threading.Lock()
        self._entries: list[AppEntry] = []
        self._by_id: dict[str, AppEntry] = {}
        self._loaded_at = 0.0
        self._last_mtime = 0.0

    def _current_dir_mtime(self) -> float:
        latest = 0.0
        try:
            roots = self._roots_fn()
        except Exception:
            return 0.0
        for root in roots:
            try:
                latest = max(latest, root.stat().st_mtime)
                for dirpath, _dn, _fn in os.walk(root):
                    try:
                        latest = max(latest, Path(dirpath).stat().st_mtime)
                    except OSError:
                        pass
            except OSError:
                pass
        return latest

    @staticmethod
    def _merge_entries(raw_entries: list[AppEntry]) -> list[AppEntry]:
        by_key: dict[str, AppEntry] = {}
        for item in sorted(raw_entries, key=lambda e: _SOURCE_PRIORITY.get(e.source, 0), reverse=True):
            if is_blocked_app(item.name, item.target):
                continue
            key = item.id
            existing = by_key.get(key)
            if existing is None:
                by_key[key] = item
                continue
            merged_aliases = tuple(dict.fromkeys([*existing.aliases, *item.aliases]))
            by_key[key] = AppEntry(
                id=existing.id,
                name=existing.name,
                launch_kind=existing.launch_kind,
                target=existing.target,
                source=existing.source,
                aliases=merged_aliases,
            )
        return sorted(by_key.values(), key=lambda e: e.name.casefold())

    def _warm_uwp_async(self) -> None:
        def _worker() -> None:
            try:
                uwp = self._uwp_fn() or []
            except Exception:
                return
            if not uwp:
                return
            with self._lock:
                merged = self._merge_entries([*self._entries, *uwp])
                self._entries = merged
                self._by_id = {e.id: e for e in merged}

        threading.Thread(target=_worker, name="hark-uwp-scan", daemon=True).start()

    def refresh(self) -> list[AppEntry]:
        """Rescan fast native sources synchronously (<25ms) and warm UWP apps in background."""
        collected: list[AppEntry] = []
        for fn in (self._start_menu_fn, self._registry_fn, scan_path_builtins):
            try:
                collected.extend(fn() or [])
            except Exception:
                continue
        merged = self._merge_entries(collected)
        now = time.monotonic()
        mtime = self._current_dir_mtime()
        with self._lock:
            self._entries = merged
            self._by_id = {e.id: e for e in merged}
            self._loaded_at = now
            self._last_mtime = mtime
            result = list(self._entries)
        self._warm_uwp_async()
        return result

    def _ensure_loaded(self) -> list[AppEntry]:
        now = time.monotonic()
        with self._lock:
            loaded = bool(self._loaded_at)
            expired = (now - self._loaded_at) > self._ttl_s
            entries = list(self._entries)
            last_mtime = self._last_mtime
        if not loaded or expired:
            return self.refresh()
        cur_mtime = self._current_dir_mtime()
        if cur_mtime > last_mtime:
            return self.refresh()
        return entries

    def _expand_query(self, raw: str) -> list[str]:
        q = _norm(raw)
        if not q:
            return []
        candidates: list[str] = [q]
        if q in _THAI_APP_HINTS:
            candidates.extend(_THAI_APP_HINTS[q])
        if q in _ENGLISH_APP_HINTS:
            candidates.extend(_ENGLISH_APP_HINTS[q])
        try:
            dct = self._dictionary_fn() or {}
        except Exception:
            dct = {}
        for bucket in (dct.get("aliases") or {}, dct.get("phonetic_map") or {}):
            if not isinstance(bucket, dict):
                continue
            for spoken, mapped in bucket.items():
                if _norm(spoken) == q and _norm(mapped):
                    candidates.append(_norm(mapped))
        out: list[str] = []
        for c in candidates:
            if c and c not in out:
                out.append(c)
        return out

    def _match_entries(
        self, queries: list[str], entries: list[AppEntry], *, allow_fuzzy: bool,
    ) -> Optional[AppEntry]:
        # 1. Exact ID / display name / alias match
        for q in queries:
            q_slug = _slug(q)
            for entry in entries:
                if q == entry.id or q_slug == entry.id or q == _norm(entry.name) or q in entry.aliases:
                    return entry

        if not allow_fuzzy:
            return None

        # 2. Clean prefix / whole-word match (e.g. "obs" -> "OBS Studio", "vs code" -> "Visual Studio Code")
        prefix_hits: list[tuple[int, AppEntry]] = []
        for q in queries:
            if len(q) < 2:
                continue
            pat = re.compile(r"(?<![a-z0-9])" + re.escape(q) + r"(?![a-z0-9])", re.IGNORECASE)
            for entry in entries:
                nname = _norm(entry.name)
                if nname.startswith(q + " ") or pat.search(nname):
                    prefix_hits.append((len(nname), entry))
                elif any(al.startswith(q + " ") or pat.search(al) for al in entry.aliases):
                    prefix_hits.append((len(nname) + 5, entry))
        if prefix_hits:
            prefix_hits.sort(key=lambda pair: pair[0])
            return prefix_hits[0][1]

        # 3. High-confidence fuzzy match
        scored: list[tuple[float, AppEntry]] = []
        for entry in entries:
            best_ratio = 0.0
            for q in queries:
                best_ratio = max(best_ratio, difflib.SequenceMatcher(None, q, _norm(entry.name)).ratio())
                for al in entry.aliases:
                    best_ratio = max(best_ratio, difflib.SequenceMatcher(None, q, al).ratio())
            scored.append((best_ratio, entry))
        if not scored:
            return None
        scored.sort(key=lambda item: item[0], reverse=True)
        top_score, top_entry = scored[0]
        second_score = scored[1][0] if len(scored) > 1 else 0.0
        if top_score >= 0.78 and (top_score - second_score >= 0.08 or top_score >= 0.88):
            return top_entry
        return None

    def resolve(
        self, raw: str, *, allow_fuzzy: bool = False, refresh_on_miss: bool = False,
    ) -> Optional[AppEntry]:
        """Resolve a user query to a safe installed AppEntry, or None."""
        if is_blocked_app(raw):
            return None
        queries = self._expand_query(raw)
        if not queries or any(is_blocked_app(q) for q in queries):
            return None
        entries = self._ensure_loaded()
        hit = self._match_entries(queries, entries, allow_fuzzy=allow_fuzzy)
        if hit is not None:
            return hit
        if refresh_on_miss:
            entries = self.refresh()
            return self._match_entries(queries, entries, allow_fuzzy=allow_fuzzy)
        return None

    def get_by_id(self, app_id: str) -> Optional[AppEntry]:
        """Return a cached or freshly scanned AppEntry by canonical slug ID."""
        if is_blocked_app(app_id):
            return None
        self._ensure_loaded()
        with self._lock:
            hit = self._by_id.get(_slug(app_id))
        if hit is not None:
            return hit
        self.refresh()
        with self._lock:
            return self._by_id.get(_slug(app_id))

    def search(self, query: str = "", *, limit: int = 40, refresh: bool = False) -> list[dict[str, Any]]:
        """List discovered installed apps, optionally filtered by query."""
        entries = self.refresh() if refresh else self._ensure_loaded()
        q = _norm(query)
        cap = max(1, min(int(limit or 40), 200))
        if not q:
            rows = entries[:cap]
        else:
            expanded = self._expand_query(q)
            matched: list[tuple[float, AppEntry]] = []
            for entry in entries:
                nname = _norm(entry.name)
                if any(cand in nname or any(cand in al for al in entry.aliases) for cand in expanded):
                    matched.append((1.0, entry))
                    continue
                ratio = max(difflib.SequenceMatcher(None, cand, nname).ratio() for cand in expanded)
                if ratio >= 0.62:
                    matched.append((ratio, entry))
            matched.sort(key=lambda item: (-item[0], item[1].name.casefold()))
            rows = [entry for _, entry in matched[:cap]]
        return [{"id": e.id, "name": e.name, "source": e.source} for e in rows]

    def suggest(self, raw: str, limit: int = 5) -> list[str]:
        """Return closest installed app names for helpful miss diagnostics."""
        entries = self._ensure_loaded()
        q = _norm(raw)
        if not q or not entries:
            return [e.name for e in entries[:limit]]
        scored = sorted(
            entries,
            key=lambda e: max(
                difflib.SequenceMatcher(None, q, _norm(e.name)).ratio(),
                *(difflib.SequenceMatcher(None, q, al).ratio() for al in e.aliases),
            ),
            reverse=True,
        )
        return [e.name for e in scored[:max(1, int(limit))]]

    def launch_entry(self, entry: AppEntry) -> str:
        """Launch a validated AppEntry safely (re-enforcing shell/admin blocklist)."""
        if is_blocked_app(entry.name, entry.target):
            raise PermissionError(f"App '{entry.name}' is blocked.")
        if entry.launch_kind == "exe":
            subprocess.Popen(
                [entry.target],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            return entry.target
        if os.name == "nt":
            os.startfile(entry.target)  # type: ignore[attr-defined]
            return entry.target
        raise RuntimeError(f"Cannot launch '{entry.name}' ({entry.launch_kind}) on {os.name}.")


APP_CATALOG = AppCatalog()
