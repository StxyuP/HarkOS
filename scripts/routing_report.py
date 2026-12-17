"""Routing KPI leaderboard: per-tool accuracy, top thief, flavor split, and deltas.

Usage:
  python scripts/routing_report.py results-a.json [results-b.json]
With two files the second is the baseline and the report shows deltas.
"""
from __future__ import annotations

import json
import sys
from collections import Counter, defaultdict
from pathlib import Path


def load(path: str) -> list[dict]:
    p = Path(path)
    if not p.is_absolute():
        p = Path("C:/Users/gugmn/Workspace/hark/tests/routing") / path
    return json.loads(p.read_text(encoding="utf-8"))


def stats(rows: list[dict]) -> dict:
    ok = sum(r["ok"] for r in rows)
    by_tool: dict[str, list[int]] = defaultdict(lambda: [0, 0])
    by_flavor: dict[str, list[int]] = defaultdict(lambda: [0, 0])
    thief: dict[str, Counter] = defaultdict(Counter)
    for r in rows:
        tool = r["expect"].get("tool", "clarify")
        by_tool[tool][0] += 1
        by_tool[tool][1] += 1 if r["ok"] else 0
        fl = r.get("flavor", "plain")
        by_flavor[fl][0] += 1
        by_flavor[fl][1] += 1 if r["ok"] else 0
        if not r["ok"] and "tool" in r["expect"]:
            got = r.get("got_tool") or "no_call"
            if got != tool:
                thief[tool][got] += 1
    return {"n": len(rows), "ok": ok, "tool": by_tool, "flavor": by_flavor, "thief": thief}


def show(name: str, s: dict, base: dict | None = None) -> None:
    print(f"=== {name}: {s['ok']}/{s['n']} = {100*s['ok']/s['n']:.1f}%")
    if base:
        d = 100 * (s["ok"] / s["n"] - base["ok"] / base["n"])
        print(f"    delta vs baseline: {d:+.1f} pts")
    print("tools (worst first):")
    for k, (tot, good) in sorted(s["tool"].items(), key=lambda kv: kv[1][1] / max(1, kv[1][0])):
        pct = 100 * good / max(1, tot)
        delta = ""
        if base and k in base["tool"]:
            bt, bg = base["tool"][k]
            delta = f"  ({100 * (good/tot - bg/max(1,bt)):+.1f})"
        top = ", ".join(f"{g}×{n}" for g, n in s["thief"][k].most_common(3))
        print(f"  {k:14s} {good:4d}/{tot:4d} {pct:5.1f}%{delta}  thief: {top}")
    print("flavors:")
    for k, (tot, good) in sorted(s["flavor"].items(), key=lambda kv: kv[1][1] / max(1, kv[1][0])):
        print(f"  {k:12s} {good:4d}/{tot:4d} {100*good/max(1,tot):5.1f}%")


def main() -> int:
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    cur = stats(load(sys.argv[1]))
    base = stats(load(sys.argv[2])) if len(sys.argv) > 2 else None
    show(sys.argv[1], cur, base)
    if base:
        show(sys.argv[2] + " (baseline)", base)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
