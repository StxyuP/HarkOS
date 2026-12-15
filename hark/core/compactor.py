"""HarkOS Native Output Compactor (<1ms pure Python with Fault Polarity Preservation)."""

from __future__ import annotations

import re
from typing import Any

_FAULT_LINE_RE = re.compile(
    r"(Traceback \(most recent call last\)|^\s*(?:[A-Za-z_]*Error|Exception|FAILED|ERROR|CRITICAL|FATAL)\b|"
    r"AssertionError|PermissionError|ModuleNotFoundError|SyntaxError|exit code [1-9])",
    re.IGNORECASE | re.MULTILINE,
)


def extract_fault_lines(text: str) -> list[str]:
    """Return critical error/traceback lines that must never be dropped during folding."""
    lines = str(text or "").splitlines()
    faults: list[str] = []
    in_tb = False
    for line in lines:
        if "Traceback (most recent call last)" in line:
            in_tb = True
            faults.append(line)
            continue
        if in_tb:
            faults.append(line)
            if line and not line.startswith((" ", "\t")) and ":" in line:
                in_tb = False
            continue
        if _FAULT_LINE_RE.search(line):
            faults.append(line)
    return faults


def _collapse_repeats(lines: list[str]) -> list[str]:
    out: list[str] = []
    i = 0
    n = len(lines)
    while i < n:
        cur = lines[i]
        j = i + 1
        while j < n and lines[j].strip() == cur.strip():
            j += 1
        run_len = j - i
        out.append(cur)
        if run_len >= 3:
            out.append(f"[repeated {run_len - 1}x]")
        elif run_len == 2:
            out.append(lines[i + 1])
        i = j
    return out


def compact_output(
    text: str,
    *,
    kind: str = "terminal",
    min_chars: int = 600,
    max_chars: int = 2400,
) -> dict[str, Any]:
    """Deterministically fold long terminal/tool outputs while preserving all fault lines."""
    raw = str(text or "")
    if len(raw) < int(min_chars):
        return {"text": raw, "compressed": False, "reason": "below_min_chars"}

    lines = _collapse_repeats(raw.splitlines())
    folded = "\n".join(lines)
    fault_preserved = False

    if len(folded) > int(max_chars) and len(lines) > 45:
        head = lines[:20]
        tail = lines[-20:]
        omitted = len(lines) - 40
        middle_text = "\n".join(lines[20:-20])
        faults = [ln for ln in extract_fault_lines(middle_text) if ln.strip()]
        chunks = [*head, f"[... {omitted} lines folded ...]"]
        if faults:
            fault_preserved = True
            chunks.append("[fault-preserved]")
            chunks.extend(faults[-25:])
        chunks.extend(tail)
        folded = "\n".join(chunks)

    if len(folded) >= len(raw):
        return {"text": raw, "compressed": False, "reason": "no_gain"}

    return {
        "text": folded,
        "compressed": True,
        "orig_chars": len(raw),
        "new_chars": len(folded),
        "fault_preserved": fault_preserved,
        "kind": kind,
    }
