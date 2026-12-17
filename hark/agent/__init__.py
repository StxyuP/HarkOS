"""hark v3 Agent package: Call Continuity and Dictate."""

from __future__ import annotations

from .continuity import (
    CallContinuityEngine,
    CallContinuityStore,
    CallDigest,
    build_call_context,
    recent_digests,
    record_digest,
    score_unicode_match,
    search_digests,
    sync_to_memcore,
)
from .dictate import (
    TRANSCRIBE_LADDER,
    VALID_MODES,
    DictateDictionary,
    DictateEngine,
    WinMicRecorder,
    clean_smart_text,
    is_terminal_window,
    paste_at_cursor,
    read_selection,
)

__all__ = [
    "CallContinuityEngine",
    "CallContinuityStore",
    "CallDigest",
    "build_call_context",
    "recent_digests",
    "record_digest",
    "score_unicode_match",
    "search_digests",
    "sync_to_memcore",
    "DictateDictionary",
    "DictateEngine",
    "WinMicRecorder",
    "TRANSCRIBE_LADDER",
    "VALID_MODES",
    "clean_smart_text",
    "is_terminal_window",
    "paste_at_cursor",
    "read_selection",
]
