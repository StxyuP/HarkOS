"""hark Dictate (OpenWhispr-Plus Speech-to-Text & Cursor Auto-Paste Engine).

Native Windows mic capture via winmm.mciSendStringW (zero pip deps, <30ms),
personal Thai/Eng dictionary, 4 modes (smart, verbatim, translate_en, rewrite),
clipboard-preserving SendInput paste (Ctrl+V / Ctrl+Shift+V for terminals),
and Unicode-searchable history.
"""

from __future__ import annotations

import base64, ctypes, json, os, queue, re, tempfile, threading, time, urllib.request, uuid
from ctypes import wintypes
from pathlib import Path
from typing import Any, Callable, Optional

from hark.core.paths import now_iso

from .continuity import score_unicode_match

TRANSCRIBE_LADDER: tuple[str, ...] = ("gemini-3.5-transcribe", "gemini-3.5-flash-lite")
VALID_MODES = frozenset({"smart", "verbatim", "translate_en", "rewrite"})

_LANG_TABLE: tuple[tuple[str, str, tuple[str, ...]], ...] = (
    ("en", "English", ("en", "english", "อังกฤษ")),
    ("th", "Thai", ("th", "thai", "ไทย")),
    ("ja", "Japanese", ("ja", "jp", "japanese", "ญี่ปุ่น")),
    ("ko", "Korean", ("ko", "kr", "korean", "เกาหลี")),
    ("zh", "Chinese (Simplified)", ("zh", "zh-cn", "cn", "chinese", "chinese (simplified)", "จีน")),
    ("zh-TW", "Chinese (Traditional)", ("zh-tw", "tw", "traditional chinese", "chinese (traditional)", "จีนตัวเต็ม")),
    ("fr", "French", ("fr", "french", "ฝรั่งเศส")),
    ("de", "German", ("de", "german", "เยอรมัน")),
    ("es", "Spanish", ("es", "spanish", "สเปน")),
    ("vi", "Vietnamese", ("vi", "vietnamese", "เวียดนาม")),
    ("id", "Indonesian", ("id", "indonesian", "อินโดนีเซีย")),
    ("ru", "Russian", ("ru", "russian", "รัสเซีย")),
    ("ar", "Arabic", ("ar", "arabic", "อาหรับ")),
)


def resolve_target_language(raw: str = "English") -> tuple[str, str]:
    """Map language name or BCP-47 code to ``(code, display_name)``."""
    text = str(raw or "").strip()
    if not text:
        return ("en", "English")
    low = text.lower()
    for code, name, aliases in _LANG_TABLE:
        if low == code.lower() or low in aliases:
            return (code, name)
    return (text[:20], text[:40])
_TERMINAL_HINTS = ("windows terminal", "powershell", "pwsh", "command prompt", "cmd.exe", "wt.exe", "wezterm", "alacritty", "kitty", "mintty", "wsl", "bash")
_THAI_FILLERS = re.compile(r"(?:^|\s)(?:เอ่อ+|อ่า+|อืม+|แบบว่า|คือแบบ|นะเอ่อ)(?=\s|$)", re.UNICODE)
_EN_FILLERS = re.compile(r"\b(?:um+|uh+|er+|ah+)\b[, ]*", re.IGNORECASE)
_CORRECTION_MARKERS = ("เอ้ย ไม่ใช่", "อ้าว ไม่ใช่", "ไม่ใช่สิ", "ไม่ๆ", "no wait", "actually no", "i mean")
CF_UNICODETEXT, GMEM_MOVEABLE, INPUT_KEYBOARD, KEYEVENTF_KEYUP = 13, 0x0002, 1, 0x0002
VK_CONTROL, VK_SHIFT, VK_C, VK_V = 0x11, 0x10, 0x43, 0x56
_now_iso = now_iso
def _default_base_dir() -> Path:
    from hark.core.paths import resolve_user_paths
    return resolve_user_paths().root
is_terminal_window = lambda active_window: any(h in str(active_window or "").casefold() for h in _TERMINAL_HINTS)  # noqa: E731


def _win32_mci_send(command: str) -> tuple[int, str]:
    if os.name != "nt":
        raise RuntimeError("WinMicRecorder requires Windows (winmm.mciSendStringW)")
    buf = ctypes.create_unicode_buffer(256)
    rc = int(ctypes.windll.winmm.mciSendStringW(command, buf, len(buf), 0))
    if rc != 0 and not buf.value:
        err_buf = ctypes.create_unicode_buffer(256)
        if ctypes.windll.winmm.mciGetErrorStringW(rc, err_buf, len(err_buf)):
            return rc, err_buf.value
    return rc, buf.value


class WinMicRecorder:
    """Zero-dependency Windows default mic recorder via winmm.mciSendStringW.

    Win32 MCI aliases are thread-affine: all MCI calls for an alias must run on
    the same OS thread. When using the real Win32 backend, commands are marshaled
    to one persistent daemon thread so hotkey threads and FastAPI worker threads
    never hit MCIERR_INVALID_DEVICE_NAME (rc=263).
    """

    def __init__(self, alias: str = "harkmic", mci_send: Optional[Callable[[str], tuple[int, str]]] = None) -> None:
        self.alias = re.sub(r"[^a-zA-Z0-9_]", "", alias) or "harkmic"
        self._custom_mci = mci_send is not None
        self._raw_mci = mci_send or _win32_mci_send
        self._mci_q: queue.Queue[tuple[str, queue.Queue[tuple[int, str]]]] = queue.Queue()
        self._mci_thread: Optional[threading.Thread] = None
        self._mci_lock = threading.Lock()
        self._recording, self._output_path, self._started_at = False, None, 0.0

    def _mci_worker(self) -> None:
        while True:
            cmd, reply_q = self._mci_q.get()
            try:
                res = self._raw_mci(cmd)
            except Exception as exc:
                res = (-1, str(exc))
            reply_q.put(res)

    def _mci(self, command: str) -> tuple[int, str]:
        if self._custom_mci:
            return self._raw_mci(command)
        with self._mci_lock:
            if self._mci_thread is None or not self._mci_thread.is_alive():
                self._mci_thread = threading.Thread(target=self._mci_worker, name="hark-mci-worker", daemon=True)
                self._mci_thread.start()
        reply_q: queue.Queue[tuple[int, str]] = queue.Queue(maxsize=1)
        self._mci_q.put((command, reply_q))
        return reply_q.get(timeout=15.0)

    @property
    def is_recording(self) -> bool:
        return self._recording

    def start(self, output_path: Optional[Path | str] = None) -> Path:
        if output_path:
            out = Path(output_path)
            out.parent.mkdir(parents=True, exist_ok=True)
        else:
            fd, raw = tempfile.mkstemp(prefix="hark_dictate_", suffix=".wav")
            os.close(fd)
            out = Path(raw)
        self._output_path = out
        self._mci(f"close {self.alias}")
        rc, msg = self._mci(f"open new type waveaudio alias {self.alias}")
        if rc != 0:
            raise RuntimeError(f"MCI open failed (rc={rc}): {msg}")
        self._mci(f"set {self.alias} time format ms bitspersample 16 channels 1 samplespersec 16000")
        rc, msg = self._mci(f"record {self.alias}")
        if rc != 0:
            self._mci(f"close {self.alias}")
            raise RuntimeError(f"MCI record failed (rc={rc}): {msg}")
        self._recording, self._started_at = True, time.monotonic()
        return out

    def stop(self) -> tuple[Path, int]:
        if not self._recording or self._output_path is None:
            raise RuntimeError("WinMicRecorder is not currently recording")
        dur_ms, out = int((time.monotonic() - self._started_at) * 1000), self._output_path
        try:
            self._mci(f"stop {self.alias}")
            rc, msg = self._mci(f'save {self.alias} "{out}"')
            if rc != 0:
                raise RuntimeError(f"MCI save failed (rc={rc}): {msg}")
        finally:
            self._mci(f"close {self.alias}")
            self._recording = False
        return out, dur_ms

    def cancel(self) -> None:
        try:
            self._mci(f"stop {self.alias}")
            self._mci(f"close {self.alias}")
        finally:
            self._recording = False
            if self._output_path and self._output_path.exists():
                self._output_path.unlink(missing_ok=True)


class _Win32Clipboard:
    """Safe CF_UNICODETEXT clipboard get/set with retry on transient lock."""

    def _open(self) -> bool:
        for _ in range(10):
            if ctypes.windll.user32.OpenClipboard(None):
                return True
            time.sleep(0.01)
        return False

    def get_text(self) -> Optional[str]:
        if os.name != "nt" or not self._open():
            return None
        u32, k32 = ctypes.windll.user32, ctypes.windll.kernel32
        try:
            h = u32.GetClipboardData(CF_UNICODETEXT) if u32.IsClipboardFormatAvailable(CF_UNICODETEXT) else None
            ptr = k32.GlobalLock(h) if h else None
            if not ptr:
                return None
            try:
                return ctypes.wstring_at(ptr)
            finally:
                k32.GlobalUnlock(h)
        finally:
            u32.CloseClipboard()

    def set_text(self, text: Optional[str]) -> None:
        if os.name != "nt":
            return
        u32, k32 = ctypes.windll.user32, ctypes.windll.kernel32
        if not self._open():
            raise RuntimeError("Could not open Windows clipboard")
        try:
            u32.EmptyClipboard()
            if text is None:
                return
            buf = ctypes.create_unicode_buffer(text)
            hmem = k32.GlobalAlloc(GMEM_MOVEABLE, ctypes.sizeof(buf))
            ptr = k32.GlobalLock(hmem) if hmem else None
            if not ptr:
                if hmem:
                    k32.GlobalFree(hmem)
                raise MemoryError("Clipboard GlobalAlloc/GlobalLock failed")
            ctypes.memmove(ptr, buf, ctypes.sizeof(buf))
            k32.GlobalUnlock(hmem)
            if not u32.SetClipboardData(CF_UNICODETEXT, hmem):
                k32.GlobalFree(hmem)
                raise RuntimeError("SetClipboardData failed")
        finally:
            u32.CloseClipboard()


def _win32_send_combo(vk_codes: tuple[int, ...]) -> None:
    if os.name != "nt":
        return

    class _KI(ctypes.Structure):
        _fields_ = [("wVk", wintypes.WORD), ("wScan", wintypes.WORD), ("dwFlags", wintypes.DWORD), ("time", wintypes.DWORD), ("dwExtraInfo", ctypes.c_size_t)]

    class _IU(ctypes.Union):
        _fields_ = [("ki", _KI), ("_pad", ctypes.c_byte * 32)]

    class _IN(ctypes.Structure):
        _fields_ = [("type", wintypes.DWORD), ("union", _IU)]

    evs = [_IN(type=INPUT_KEYBOARD, union=_IU(ki=_KI(wVk=v))) for v in vk_codes]
    evs += [_IN(type=INPUT_KEYBOARD, union=_IU(ki=_KI(wVk=v, dwFlags=KEYEVENTF_KEYUP))) for v in reversed(vk_codes)]
    arr = (_IN * len(evs))(*evs)
    ctypes.windll.user32.SendInput(len(evs), ctypes.byref(arr), ctypes.sizeof(_IN))


def paste_at_cursor(text: str, active_window: str = "", *, delay_ms: int = 120,
                    clipboard: Any = None, sender: Optional[Callable[[tuple[int, ...]], None]] = None,
                    restore: bool = True) -> dict[str, Any]:
    """Auto-paste: Ctrl+Shift+V for terminals, Ctrl+V otherwise. Restores the clipboard unless restore=False."""
    cb, send = clipboard or _Win32Clipboard(), sender or _win32_send_combo
    combo = (VK_CONTROL, VK_SHIFT, VK_V) if is_terminal_window(active_window) else (VK_CONTROL, VK_V)
    original = cb.get_text()
    try:
        cb.set_text(text)
        send(combo)
        if delay_ms > 0:
            time.sleep(delay_ms / 1000.0)
    finally:
        if restore:
            cb.set_text(original)
    return {"pasted": True, "combo": "ctrl+shift+v" if len(combo) == 3 else "ctrl+v", "chars": len(text), "clipboard_restored": bool(restore)}


def read_selection(*, delay_ms: int = 80, clipboard: Any = None,
                   sender: Optional[Callable[[tuple[int, ...]], None]] = None) -> str:
    """Read highlighted selection via Ctrl+C while preserving clipboard contents."""
    cb, send = clipboard or _Win32Clipboard(), sender or _win32_send_combo
    original = cb.get_text()
    try:
        cb.set_text("")
        send((VK_CONTROL, VK_C))
        if delay_ms > 0:
            time.sleep(delay_ms / 1000.0)
        return str(cb.get_text() or "")
    finally:
        cb.set_text(original)


def _dictate_norm_key(text: str) -> str:
    return re.sub(r"\s+", " ", str(text or "").strip()).casefold()


def _dictate_atomic_write_json(path: Path, data: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(f".{uuid.uuid4().hex[:8]}.tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    os.replace(tmp, path)


class DictateDictionary:
    """Personal dictate vocabulary: ``~/.hark/dictionary.json`` is the source of truth.

    This class owns its own learning policy so dictate never depends on the
    removed evolution/incident store:

    - ``add_term`` is an explicit teach and promotes immediately.
    - ``learn_term`` / ``learn_alias`` without ``explicit_fix`` only record a
      candidate count; the mapping promotes on the 2nd identical observation.
    - ``learn_correction`` is for a user-visible self-correction inside one
      dictation and promotes immediately, like an explicit fix.

    ``aliases`` are *not* applied to dictated text (they stay available for
    path/app/query expansion elsewhere); ``phonetic_map`` is what ``apply``
    replaces in the transcript. Both buckets share the same anti-junk gate:
    a spoken form shorter than 2 characters, an empty target, or a target
    equal to the spoken form is junk and never promotes.
    """

    def __init__(self, path: Optional[Path] = None, *, repeat_threshold: int = 2) -> None:
        self.path = Path(path) if path else (_default_base_dir() / "dictionary.json")
        self.candidates_path = self.path.with_name("dictate_candidates.json")
        self.ledger_path = self.path.with_name("dictate_ledger.jsonl")
        self.repeat_threshold = max(2, int(repeat_threshold))
        self._lock = threading.Lock()

    # -- storage -----------------------------------------------------------
    def _load_json(self, path: Path, default: dict[str, Any]) -> dict[str, Any]:
        merged: dict[str, Any] = json.loads(json.dumps(default))
        if path.is_file():
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
                if isinstance(data, dict):
                    merged.update(data)
            except (OSError, ValueError):
                pass
        return merged

    def load(self) -> dict[str, Any]:
        data = self._load_json(self.path, {"terms": [], "phonetic_map": {}, "aliases": {}})
        if not isinstance(data.get("terms"), list):
            data["terms"] = []
        if not isinstance(data.get("phonetic_map"), dict):
            data["phonetic_map"] = {}
        if not isinstance(data.get("aliases"), dict):
            data["aliases"] = {}
        return data

    def load_dictionary(self) -> dict[str, Any]:
        """Alias of :meth:`load`, kept for callers that used the old store API."""
        return self.load()

    def save(self, data: dict[str, Any]) -> None:
        _dictate_atomic_write_json(self.path, data)

    def _append_ledger(self, row: dict[str, Any]) -> None:
        self.ledger_path.parent.mkdir(parents=True, exist_ok=True)
        with self.ledger_path.open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(row, ensure_ascii=False) + "\n")
            fh.flush()

    # -- learning ----------------------------------------------------------
    def _learn_mapping(self, bucket: str, spoken: str, target: str, *, explicit_fix: bool = False) -> dict[str, Any]:
        sp, tg = str(spoken or "").strip(), str(target or "").strip()
        if len(sp) < 2 or not tg or _dictate_norm_key(sp) == _dictate_norm_key(tg):
            return {"promoted": False, "count": 0, "reason": "invalid_or_junk", "bucket": bucket}
        cand_key = f"{bucket}:{_dictate_norm_key(sp)}->{tg}"
        with self._lock:
            cands = self._load_json(self.candidates_path, {"counts": {}})
            counts = cands.setdefault("counts", {})
            if not isinstance(counts, dict):
                counts = cands["counts"] = {}
            try:
                count = int(counts.get(cand_key, 0)) + 1
            except (TypeError, ValueError):
                count = 1
            counts[cand_key] = count
            _dictate_atomic_write_json(self.candidates_path, cands)
            if not explicit_fix and count < self.repeat_threshold:
                return {"promoted": False, "count": count, "reason": "threshold_not_met",
                        "spoken": sp, "target": tg, "bucket": bucket}
            dct = self.load()
            if bucket == "term":
                if tg not in dct["terms"]:
                    dct["terms"].append(tg)
                dct["phonetic_map"][sp] = tg
            else:
                dct["aliases"][sp] = tg
            _dictate_atomic_write_json(self.path, dct)
            self._append_ledger({
                "entry_id": f"dict-{uuid.uuid4().hex[:10]}", "ts": _now_iso(), "kind": f"dictionary_{bucket}",
                "status": "applied", "spoken": sp, "target": tg, "explicit_fix": bool(explicit_fix), "count": count,
            })
        return {"promoted": True, "count": count, "spoken": sp, "target": tg, "bucket": bucket}

    def add_term(self, spoken: str, canonical: str) -> dict[str, Any]:
        """Explicit teach: promote spoken->canonical into phonetic_map immediately."""
        self._learn_mapping("term", spoken, canonical, explicit_fix=True)
        return self.load()

    def learn_term(self, spoken: str, canonical: str, *, explicit_fix: bool = False) -> dict[str, Any]:
        """Learn a spoken->canonical term; implicit observations need a repeat."""
        res = self._learn_mapping("term", spoken, canonical, explicit_fix=explicit_fix)
        res["canonical"] = res.get("target", str(canonical or "").strip())
        return res

    def learn_dictionary_term(self, spoken: str, canonical: str, *, explicit_fix: bool = False) -> dict[str, Any]:
        return self.learn_term(spoken, canonical, explicit_fix=explicit_fix)

    def learn_alias(self, spoken: str, target: str, *, explicit_fix: bool = False) -> dict[str, Any]:
        """Learn a spoken->target alias; implicit observations need a repeat."""
        return self._learn_mapping("alias", spoken, target, explicit_fix=explicit_fix)

    def remove_term(self, spoken: str) -> dict[str, Any]:
        """Remove one spoken form from phonetic_map and aliases. Raises KeyError if absent."""
        key = str(spoken or "").strip()
        with self._lock:
            data = self.load()
            pmap = data.get("phonetic_map") or {}
            aliases = data.get("aliases") or {}
            removed = key in pmap or key in aliases
            pmap.pop(key, None)
            aliases.pop(key, None)
            if not removed:
                raise KeyError(f"No dictionary entry for '{key}'")
            data["phonetic_map"], data["aliases"] = pmap, aliases
            self.save(data)
            return data

    def learn_correction(self, wrong: str, right: str) -> Optional[dict[str, str]]:
        """Promote a user self-correction (``wrong`` -> ``right``) immediately.

        Both forms must be single vocabulary items: at least 2 characters,
        no whitespace, and not equal after normalization. Returns the learned
        pair, or None when the pair is junk (the caller then just proceeds
        with the cleaned text and learns nothing).
        """
        w, r = str(wrong or "").strip(), str(right or "").strip()
        if len(w) < 2 or len(r) < 2 or any(ch.isspace() for ch in w) or any(ch.isspace() for ch in r):
            return None
        if _dictate_norm_key(w) == _dictate_norm_key(r):
            return None
        res = self.learn_term(w, r, explicit_fix=True)
        return {"spoken": w, "canonical": r} if res.get("promoted") else None

    def learn_corrections_from_smart(self, raw_text: str, cleaned_text: str) -> list[dict[str, str]]:
        """Learn vocabulary pairs from the correction tail smart-cleaning kept.

        ``clean_smart_text`` drops everything before a correction marker, so
        the tail after the last marker is the user's intended wording. When
        the dropped prefix and the kept tail differ by exactly one word, that
        word pair is a genuine self-correction and is learned immediately.
        Multi-word rewrites are sentence-level edits, not vocabulary, so
        they are deliberately not learned. Best-effort: never raises.
        """
        try:
            before = str(raw_text or "").strip()
            after = str(cleaned_text or "").strip()
            marker_at, marker_len = -1, 0
            low = before.casefold()
            for marker in _CORRECTION_MARKERS:
                idx = low.rfind(marker.casefold())
                if idx > marker_at:
                    marker_at, marker_len = idx, len(marker)
            if marker_at < 0:
                return []
            tail = before[marker_at + marker_len:].strip(" ,:-")
            tail_words = tail.split()
            head_words = before[:marker_at].strip().split()
            if not tail_words or not head_words:
                return []
            # The kept tail should still be recognizable inside the cleaned
            # text; this guards against LLM-cleaned variants we did not earn.
            if tail_words[0].casefold() not in after.casefold():
                return []
            learned: list[dict[str, str]] = []
            # Align from the end: the corrected word is usually the last word
            # of the dropped prefix ("นัดบ่ายสอง เอ้ย ไม่ใช่ บ่ายสาม").
            wrong, right = head_words[-1].strip(" ,:-"), tail_words[0].strip(" ,:-")
            pair = self.learn_correction(wrong, right)
            if pair:
                learned.append(pair)
            return learned
        except Exception:
            return []

    # -- application --------------------------------------------------------
    def apply(self, text: str) -> str:
        out, pmap = str(text or ""), self.load().get("phonetic_map") or {}
        for spoken in sorted(pmap.keys(), key=len, reverse=True):
            canon = str(pmap[spoken])
            if spoken and canon:
                out = re.sub(rf"(?i)\b{re.escape(spoken)}\b", canon, out) if spoken.isascii() else out.replace(spoken, canon)
        return out


def clean_smart_text(text: str, active_window: str = "") -> str:
    """Deterministic cleanup for Thai/English fillers and self-corrections."""
    out = str(text or "").strip()
    for marker in _CORRECTION_MARKERS:
        m = re.search(re.escape(marker), out, flags=re.IGNORECASE)
        if m and out[m.end() :].strip(" ,:-"):
            out = out[m.end() :].strip(" ,:-")
    return re.sub(r"\s{2,}", " ", _EN_FILLERS.sub("", _THAI_FILLERS.sub(" ", out))).strip()


class DictateEngine:
    """End-to-end Dictate engine: record -> transcribe -> transform -> paste -> history."""

    def __init__(
        self, base_dir: Optional[Path] = None, *, recorder: Optional[WinMicRecorder] = None,
        transcribe_fn: Optional[Callable[[Path, tuple[str, ...]], str]] = None,
        llm_fn: Optional[Callable[[str, str], str]] = None,
        clipboard: Any = None, sender: Optional[Callable[[tuple[int, ...]], None]] = None,
    ) -> None:
        self.base_dir = Path(base_dir) if base_dir else _default_base_dir()
        self.dictionary = DictateDictionary(self.base_dir / "dictionary.json")
        self.history_path = self.base_dir / "dictate_history.jsonl"
        self.recorder = recorder or WinMicRecorder()
        self._transcribe_fn, self._llm_fn, self._clipboard, self._sender = transcribe_fn, llm_fn, clipboard, sender
        self._lock = threading.Lock()

    def transcribe_audio(self, wav_path: Path, ladder: tuple[str, ...] = TRANSCRIBE_LADDER) -> str:
        if self._transcribe_fn is not None:
            return str(self._transcribe_fn(wav_path, ladder) or "").strip()
        audio_b64 = base64.b64encode(Path(wav_path).read_bytes()).decode("ascii")
        try:
            from ..llm import pool as _pool
            keys = _pool.load_pool_keys()
        except Exception:
            keys = [k for k in (os.environ.get("GEMINI_API_KEY", "").strip(),) if k]
        if not keys:
            raise RuntimeError("No Gemini API key available for audio transcription")
        last_err: Optional[Exception] = None
        try:
            from hark.llm.models import MODEL_REGISTRY
        except Exception:
            MODEL_REGISTRY = None
        if ladder == TRANSCRIBE_LADDER and MODEL_REGISTRY is not None:
            reg_ladder = MODEL_REGISTRY.ladder_for("dictate_batch")
            if reg_ladder:
                ladder = reg_ladder
        body = json.dumps({"contents": [{"parts": [{"text": "Transcribe audio accurately in original Thai/English."},
                                                   {"inline_data": {"mime_type": "audio/wav", "data": audio_b64}}]}]}).encode("utf-8")
        for model in ladder:
            for api_key in keys:
                url = f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={api_key}"
                req = urllib.request.Request(url, data=body, headers={"Content-Type": "application/json"}, method="POST")
                try:
                    with urllib.request.urlopen(req, timeout=25) as resp:
                        raw_resp = json.loads(resp.read().decode("utf-8"))
                    parts = raw_resp["candidates"][0]["content"]["parts"]
                    usage_meta = raw_resp.get("usageMetadata") or {}
                    tok = int(usage_meta.get("totalTokenCount") or 0)
                    if MODEL_REGISTRY is not None:
                        MODEL_REGISTRY.record_usage(model, subsystem="dictate_batch", ok=True, tokens=tok)
                    return "".join(str(p.get("text") or "") for p in parts).strip()
                except Exception as exc:
                    last_err = exc
                    if MODEL_REGISTRY is not None:
                        MODEL_REGISTRY.record_usage(
                            model, subsystem="dictate_batch", ok=False,
                            rate_limited=("429" in str(exc)),
                        )
        raise RuntimeError(f"Transcription failed across {ladder}: {last_err}")

    def process_text(self, raw_text: str, *, mode: str = "smart", active_window: str = "",
                     auto_paste: bool = False, delay_ms: int = 120, duration_ms: int = 0,
                     already_translated: bool = False, source_text: str = "",
                     restore_clipboard: bool = True, target_language: str = "English") -> dict[str, Any]:
        mode = str(mode or "smart").strip().lower()
        if mode not in VALID_MODES:
            raise ValueError(f"Unsupported dictate mode '{mode}'. Valid: {sorted(VALID_MODES)}")
        _, target_name = resolve_target_language(target_language)
        norm, selection = self.dictionary.apply(raw_text), ""
        if mode == "verbatim":
            final_text = norm.strip()
        elif mode == "smart":
            cleaned = clean_smart_text(norm, active_window=active_window)
            if cleaned != norm:
                self.dictionary.learn_corrections_from_smart(norm, cleaned)
            if self._llm_fn:
                from hark.tools.win_system import infer_app_tone
                tone = infer_app_tone(active_window)
                sys_p = f"Clean dictation for '{active_window}'." + (f" Use {tone}." if tone else "")
                final_text = self.dictionary.apply(self._llm_fn(sys_p, cleaned)).strip()
            else:
                final_text = cleaned
        elif mode == "translate_en":
            if already_translated:
                final_text = norm.strip()
            else:
                final_text = str(self._llm_fn(f"Translate naturally into clean {target_name}. Output only the translation.", norm)).strip() if self._llm_fn else norm.strip()
        else:
            selection = read_selection(clipboard=self._clipboard, sender=self._sender)
            final_text = str(self._llm_fn("Rewrite selection per instruction.", f"Selection:\n{selection}\n\nInstruction:\n{norm}")).strip() if self._llm_fn else (f"{selection} ({norm})".strip() if selection else norm.strip())
        paste_info = paste_at_cursor(final_text, active_window, delay_ms=delay_ms, clipboard=self._clipboard,
                                     sender=self._sender, restore=restore_clipboard) if (auto_paste and final_text) else None
        recorded_raw = str(source_text or raw_text or "")
        entry: dict[str, Any] = {
            "id": f"dic-{uuid.uuid4().hex[:10]}", "ts": _now_iso(), "mode": mode, "raw_text": recorded_raw,
            "final_text": final_text, "active_window": active_window, "duration_ms": int(duration_ms),
            "pasted": bool(paste_info and paste_info.get("pasted")),
        }
        if mode == "translate_en":
            entry["target_language"] = target_name
        with self._lock:
            self.history_path.parent.mkdir(parents=True, exist_ok=True)
            with self.history_path.open("a", encoding="utf-8") as fh:
                fh.write(json.dumps(entry, ensure_ascii=False) + "\n")
        if paste_info:
            entry["paste_info"] = paste_info
        if mode == "rewrite":
            entry["selection"] = selection
        return entry

    def dictate_from_wav(self, wav_path: Path, **kwargs: Any) -> dict[str, Any]:
        return self.process_text(self.transcribe_audio(wav_path, ladder=TRANSCRIBE_LADDER), **kwargs)

    def search_history(self, query: str = "", mode: Optional[str] = None, limit: int = 50) -> list[dict[str, Any]]:
        if not self.history_path.is_file():
            return []
        rows: list[dict[str, Any]] = []
        for line in self.history_path.read_text(encoding="utf-8", errors="replace").splitlines():
            try:
                obj = json.loads(line)
            except ValueError:
                continue
            if isinstance(obj, dict) and (not mode or obj.get("mode") == mode):
                rows.append(obj)
        q = str(query or "").strip()
        if not q:
            return list(reversed(rows[-max(1, int(limit)) :]))
        scored = sorted(
            ((pts, idx, r) for idx, r in enumerate(rows)
             if (pts := score_unicode_match(f"{r.get('final_text', '')} {r.get('raw_text', '')} {r.get('active_window', '')}", q)) > 0),
            key=lambda x: (x[0], x[1]), reverse=True,
        )
        return [x[2] for x in scored[: max(1, int(limit))]]
