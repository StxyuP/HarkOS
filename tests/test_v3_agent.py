"""Comprehensive unit tests for hark/agent/ (Phase 2A + 3 + 4A)."""

from __future__ import annotations

import json
import sys
import threading
import time
from pathlib import Path
from typing import Any

import pytest

from hark.agent import (
    TRANSCRIBE_LADDER,
    CallContinuityStore,
    DictateEngine,
    WinMicRecorder,
    paste_at_cursor,
)
from hark.agent.dictate import VK_C, VK_CONTROL, VK_SHIFT, VK_V
from hark.core.approvals import ApprovalQueue


class FakeClipboard:
    def __init__(self, initial: str | None = "original-clip") -> None:
        self.value: str | None = initial
        self.history: list[str | None] = [initial]

    def get_text(self) -> str | None:
        return self.value

    def set_text(self, text: str | None) -> None:
        self.value = text
        self.history.append(text)


def test_continuity_unicode_thai_and_english_search(tmp_path: Path):
    store = CallContinuityStore(store_path=tmp_path / "sessions.jsonl")
    store.record_digest(
        "ปรับปรุงระบบค้นหาภาษาไทยใน MemCore",
        open_tasks=["แก้ regex ให้รองรับยูนิโค้ด"],
        files_touched=["hark/agent/continuity.py"],
        tools_used=["fs_write", "pytest"],
    )
    store.record_digest(
        "Deploy Cloudflare worker for webhook",
        open_tasks=["Check DNS"],
        files_touched=["worker.ts"],
        tools_used=["win_run"],
    )

    # Pure Thai substring inside unspaced Thai sentence
    thai_hits = store.search_digests("ภาษาไทย")
    assert len(thai_hits) == 1
    assert "MemCore" in thai_hits[0]["summary"]

    # Mixed Thai + English query
    mixed_hits = store.search_digests("memcore ยูนิโค้ด")
    assert len(mixed_hits) == 1
    assert mixed_hits[0]["files_touched"] == ["hark/agent/continuity.py"]

    # English case-insensitive query
    en_hits = store.search_digests("cloudflare")
    assert len(en_hits) == 1
    assert "worker.ts" in en_hits[0]["files_touched"]


def test_dictate_dictionary_learns_explicit_term_and_alias_immediately(tmp_path: Path):
    from hark.agent.dictate import DictateDictionary

    d = DictateDictionary(tmp_path / "dictionary.json")
    # Explicit teach promotes on the first call, both buckets.
    r = d.learn_term("เม็มคอร์", "MemCore", explicit_fix=True)
    assert r["promoted"] is True and r["count"] == 1
    data = d.load()
    assert data["phonetic_map"]["เม็มคอร์"] == "MemCore" and "MemCore" in data["terms"]
    assert d.apply("เช็ก เม็มคอร์ หน่อย") == "เช็ก MemCore หน่อย"

    a = d.learn_alias("เปิดโฟลเดอร์ฮาร์ค", r"C:\Users\dev\Workspace\hark", explicit_fix=True)
    assert a["promoted"] is True
    assert d.load()["aliases"]["เปิดโฟลเดอร์ฮาร์ค"] == r"C:\Users\dev\Workspace\hark"
    # Aliases must not rewrite transcript text (phonetic_map only).
    assert d.apply("เปิดโฟลเดอร์ฮาร์ค") == "เปิดโฟลเดอร์ฮาร์ค"


def test_dictate_dictionary_anti_junk_repeat_threshold(tmp_path: Path):
    from hark.agent.dictate import DictateDictionary

    d = DictateDictionary(tmp_path / "dictionary.json")
    # 1st implicit observation: candidate only, nothing promoted.
    r1 = d.learn_dictionary_term("เม็มคอร์", "MemCore")
    assert r1["promoted"] is False and r1["count"] == 1 and r1["reason"] == "threshold_not_met"
    assert "MemCore" not in d.load()["terms"]
    # Junk pairs never promote: 1-char spoken, empty target, spoken == target.
    assert d.learn_term("ก", "Kx")["reason"] == "invalid_or_junk"
    assert d.learn_term("เม็มคอร์", "")["reason"] == "invalid_or_junk"
    assert d.learn_term("memcore", "MemCore")["reason"] == "invalid_or_junk"
    assert d.learn_alias("x", "CapCut")["reason"] == "invalid_or_junk"
    # 2nd identical implicit observation promotes.
    r2 = d.learn_dictionary_term("เม็มคอร์", "MemCore")
    assert r2["promoted"] is True and r2["count"] == 2
    assert d.load()["phonetic_map"]["เม็มคอร์"] == "MemCore"
    # Removing works for both buckets and then reports absence.
    d.remove_term("เม็มคอร์")
    assert "เม็มคอร์" not in d.load()["phonetic_map"]
    try:
        d.remove_term("เม็มคอร์")
        raise AssertionError("expected KeyError")
    except KeyError:
        pass


def test_dictate_smart_correction_learns_single_word_pair(tmp_path: Path):
    engine = DictateEngine(
        base_dir=tmp_path / ".hark",
        transcribe_fn=lambda wav, ladder: "นัดบ่ายสอง เอ้ย ไม่ใช่ บ่ายสาม",
    )
    entry = engine.process_text("นัดบ่ายสอง เอ้ย ไม่ใช่ บ่ายสาม", mode="smart")
    assert entry["final_text"] == "บ่ายสาม"
    learned = engine.dictionary.load()["phonetic_map"]
    assert learned.get("นัดบ่ายสอง") == "บ่ายสาม"
    # And it applies to the next dictation.
    again = engine.process_text("นัดบ่ายสองนะ", mode="verbatim")
    assert again["final_text"] == "บ่ายสามนะ"
    # Multi-word rewrites are sentence edits, not vocabulary: the aligned
    # last/first word pair is still a single-word correction, but a tail that
    # does not appear in the cleaned text learns nothing.
    from hark.agent.dictate import DictateDictionary

    d2 = DictateDictionary(tmp_path / "d2.json")
    assert d2.learn_corrections_from_smart(
        "เจอกันพรุ่งนี้เช้า เอ้ย ไม่ใช่ วันมะรืนตอนเย็น", "ข้อความอื่นที่ไม่เกี่ยว"
    ) == []
    assert d2.load()["phonetic_map"] == {}


def test_dictate_dictionary_no_evolution_dependency(tmp_path: Path):
    """The learning store must work without the removed incidents module."""
    import importlib
    import sys

    assert "hark.agent.incidents" not in sys.modules
    mod = importlib.import_module("hark.agent.dictate")
    d = mod.DictateDictionary(tmp_path / "dictionary.json")
    assert d.learn_term("ทริมท็อก", "trimtok", explicit_fix=True)["promoted"] is True
    assert d.apply("ใช้ ทริมท็อก หน่อย") == "ใช้ trimtok หน่อย"


# =============================================================================
# 4. hark Dictate Engine
# =============================================================================

def test_win_mic_recorder_mci_commands(tmp_path: Path):
    sent: list[str] = []

    def fake_mci(cmd: str) -> tuple[int, str]:
        sent.append(cmd)
        return 0, ""

    rec = WinMicRecorder(alias="harkmic", mci_send=fake_mci)
    wav = tmp_path / "clip.wav"
    out = rec.start(output_path=wav)
    assert out == wav and rec.is_recording is True
    saved, dur_ms = rec.stop()
    assert saved == wav and rec.is_recording is False and dur_ms >= 0
    assert "open new type waveaudio alias harkmic" in sent
    assert "record harkmic" in sent
    assert "stop harkmic" in sent
    assert f'save harkmic "{wav}"' in sent
    assert sent[-1] == "close harkmic"


def test_paste_at_cursor_preserves_clipboard_and_terminal_shortcut():
    cb = FakeClipboard(initial="keep-my-clipboard")
    combos: list[tuple[int, ...]] = []

    # Standard app -> Ctrl+V
    res_std = paste_at_cursor("สวัสดีครับ", active_window="Visual Studio Code", delay_ms=0, clipboard=cb, sender=combos.append)
    assert res_std["combo"] == "ctrl+v"
    assert combos[-1] == (VK_CONTROL, VK_V)
    assert cb.get_text() == "keep-my-clipboard"

    # Terminal app -> Ctrl+Shift+V
    res_term = paste_at_cursor("pytest -q", active_window="Windows Terminal - PowerShell", delay_ms=0, clipboard=cb, sender=combos.append)
    assert res_term["combo"] == "ctrl+shift+v"
    assert combos[-1] == (VK_CONTROL, VK_SHIFT, VK_V)
    assert cb.get_text() == "keep-my-clipboard"

    # Clipboard restored even if SendInput fails
    def boom(_combo):
        raise RuntimeError("SendInput failed")

    with pytest.raises(RuntimeError):
        paste_at_cursor("oops", active_window="Notepad", delay_ms=0, clipboard=cb, sender=boom)
    assert cb.get_text() == "keep-my-clipboard"


def test_paste_at_cursor_can_keep_the_dictated_text_on_the_clipboard():
    cb = FakeClipboard(initial="old-clip")
    res = paste_at_cursor("dictated", active_window="Notepad", delay_ms=0,
                          clipboard=cb, sender=lambda _c: None, restore=False)
    assert res["clipboard_restored"] is False
    assert cb.get_text() == "dictated"


def test_dictate_engine_modes_dictionary_rewrite_and_history(tmp_path: Path):
    cb = FakeClipboard(initial="saved-user-clip")
    combos: list[tuple[int, ...]] = []

    def fake_sender(combo: tuple[int, ...]) -> None:
        combos.append(combo)
        if combo == (VK_CONTROL, VK_C):
            cb.value = "Draft email text"

    seen_ladders: list[tuple[str, ...]] = []

    def fake_transcribe(wav: Path, ladder: tuple[str, ...]) -> str:
        seen_ladders.append(ladder)
        return "เอ่อ นัดบ่ายสอง เอ้ย ไม่ใช่ บ่ายสามกับ เม็มคอร์"

    def fake_llm(sys_p: str, text: str) -> str:
        if "Translate" in sys_p:
            return "Meeting at 3pm with MemCore."
        if "Rewrite" in sys_p:
            return "Polished email: Draft email text!"
        return text

    engine = DictateEngine(
        base_dir=tmp_path / ".hark",
        transcribe_fn=fake_transcribe,
        llm_fn=fake_llm,
        clipboard=cb,
        sender=fake_sender,
    )
    engine.dictionary.add_term("เม็มคอร์", "MemCore")

    # 1) Smart mode via WAV -> verifies TRANSCRIBE_LADDER, filler removal, self-correction & dictionary
    dummy_wav = tmp_path / "sample.wav"
    dummy_wav.write_bytes(b"RIFF....WAVE")
    r_smart = engine.dictate_from_wav(dummy_wav, mode="smart", active_window="Slack", auto_paste=True, delay_ms=0)
    assert seen_ladders[0] == TRANSCRIBE_LADDER == ("gemini-3.5-transcribe", "gemini-3.5-flash-lite")
    assert r_smart["final_text"] == "บ่ายสามกับ MemCore"
    assert r_smart["pasted"] is True
    assert cb.get_text() == "saved-user-clip"

    # 2) Verbatim mode preserves fillers while normalizing dictionary term
    r_verb = engine.process_text("เอ่อ ทดสอบ เม็มคอร์", mode="verbatim")
    assert r_verb["final_text"] == "เอ่อ ทดสอบ MemCore"

    # 3) Translate English mode
    r_en = engine.process_text("ประชุมบ่ายสามกับ เม็มคอร์", mode="translate_en")
    assert r_en["final_text"] == "Meeting at 3pm with MemCore."

    # 4) Rewrite mode reads highlighted selection via Ctrl+C and pastes rewritten text back
    r_rw = engine.process_text("ทำให้สุภาพขึ้น", mode="rewrite", active_window="Outlook", auto_paste=True, delay_ms=0)
    assert r_rw["selection"] == "Draft email text"
    assert r_rw["final_text"] == "Polished email: Draft email text!"
    assert (VK_CONTROL, VK_C) in combos
    assert cb.get_text() == "saved-user-clip"

    # 5) Unicode Thai + English history search (verify Thai tone marks never cause false matches)
    hist_thai = engine.search_history("บ่ายสาม")
    assert {h["mode"] for h in hist_thai} == {"smart", "translate_en"}
    assert all(h["mode"] != "verbatim" for h in hist_thai)
    hist_en = engine.search_history("MemCore")
    assert len(hist_en) == 3


