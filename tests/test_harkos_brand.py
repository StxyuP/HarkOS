"""HarkOS display-brand contract: shipped UI shows HarkOS, never bare 'Hark'.

Code identifiers, data dirs and package names stay 'hark' on purpose.
This test pins only what a user reads on screen in the shipped desktop UI.
"""
from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SHIPPED_UI = ROOT / "desktop" / "dist"


def _read(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8")


def test_html_titles_say_harkos():
    orb = _read("desktop/dist/orb.html")
    assert "<title>HarkOS Companion Orb</title>" in orb
    for path in sorted(SHIPPED_UI.glob("*.html")):
        title = re.search(r"<title>(.*?)</title>", path.read_text(encoding="utf-8"))
        assert title and title.group(1).startswith("HarkOS"), path.name


def test_no_bare_brand_name_in_shipped_ui_text():
    offenders = []
    for path in sorted(SHIPPED_UI.glob("*.html")):
        for lineno, line in enumerate(path.read_text(encoding="utf-8", errors="ignore").splitlines(), 1):
            for m in re.finditer(r"\bHark\b", line):
                ctx = line[max(0, m.start() - 20):m.end() + 20]
                if re.search(r"(hark|Hark)(Notice|Phase|Symbol|Sample|Task|Settings|Tool|Event|Write|Plain|Promised|Create)", ctx):
                    continue
                if "X-Hark-" in ctx or "harkNotice" in ctx or "harkPhase" in ctx or "__TAURI" in ctx:
                    continue
                offenders.append(f"{path.relative_to(ROOT)}:{lineno}: {line.strip()[:120]}")
    assert not offenders, offenders[:10]


def test_agent_name_fallback_is_harkos(core):
    assert core.agent_name() == "HarkOS"


def test_persona_styles_say_harkos(core):
    for slug in ("concise", "coach", "briefing"):
        assert "HarkOS" in core.PERSONAS[slug]["style"], slug
        assert not re.search(r"\bHark\b(?!OS)", core.PERSONAS[slug]["style"]), slug
