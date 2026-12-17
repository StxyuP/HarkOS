#!/usr/bin/env python3
"""Diagnose hark events.jsonl for known failure shapes.

Run: python scripts/diagnose_events.py [path/to/events.jsonl]
Defaults to ~/.hermes/hark/events.jsonl
"""
import json
import sys
import collections
import pathlib


def main(path):
    p = pathlib.Path(path)
    if not p.exists():
        print(f"not found: {p}")
        return 1
    rows = [json.loads(l) for l in p.read_text(encoding="utf-8", errors="replace").splitlines() if l.strip()]
    print(f"events: {len(rows)}  KB: {round(p.stat().st_size / 1024, 1)}")

    starts = collections.Counter()
    ends = collections.Counter()
    tool_errors = []
    for e in rows:
        ev = e.get("event")
        if ev == "job.start":
            starts[e.get("job")] += 1
        if ev == "job.end":
            ends[e.get("job")] += 1
        if ev == "tool.end" and e.get("status") == "error":
            tool_errors.append((e.get("tool"), e.get("ms"), e.get("detail")))

    dup_ends = {k: v for k, v in ends.items() if v > 1}
    no_end = sorted(set(starts) - set(ends))
    no_detail = [(t, m, d) for t, m, d in tool_errors if d is None]

    print(f"\nduplicate job.end: {dup_ends or '(none)'}")
    print(f"jobs started, never ended: {no_end or '(none)'}")
    print(f"tool errors with detail=None: {len(no_detail)}")
    for t, m, d in no_detail[:10]:
        print(f"   tool={t} ms={m}")

    return 0


if __name__ == "__main__":
    default = pathlib.Path.home() / ".hermes" / "hark" / "events.jsonl"
    sys.exit(main(sys.argv[1] if len(sys.argv) > 1 else str(default)))
