"""Round-by-round benchmark ledger for HarkOS (`bench/ledger.jsonl`).

Runs `hark-core --bench-tools` (real native tool latency + schema token cost),
optionally merges a `scripts/routing_eval.py` result JSON, appends a Round row
to `bench/ledger.jsonl`, and prints a comparison table with deltas vs R1.

Usage:
  python scripts/bench_ledger.py --round R1 --note "Baseline (before tuning)"
  python scripts/bench_ledger.py --round R2 --note "Schema diet" --routing-json bench/r2_routing.json
  python scripts/bench_ledger.py --show
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LEDGER_PATH = ROOT / "bench" / "ledger.jsonl"


def git_head_short() -> str:
    out = subprocess.run(
        ["git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"],
        capture_output=True,
        text=True,
    )
    return out.stdout.strip() if out.returncode == 0 else "unknown"


def run_rust_bench(runs: int) -> dict:
    env = os.environ.copy()
    cargo_bin = r"C:\Users\gugmn\.cargo\bin"
    if os.path.isdir(cargo_bin):
        env["PATH"] = f"{cargo_bin};{env.get('PATH', '')}"
        env.setdefault("RUSTUP_HOME", r"C:\Users\gugmn\.rustup")
        env.setdefault("CARGO_HOME", r"C:\Users\gugmn\.cargo")
    out = subprocess.run(
        ["cargo", "run", "--quiet", "--bin", "hark-core", "--", "--bench-tools", str(runs)],
        cwd=str(ROOT / "native" / "hark-core"),
        capture_output=True,
        text=True,
        env=env,
        timeout=300,
    )
    if out.returncode != 0:
        raise SystemExit(f"hark-core --bench-tools failed:\n{out.stderr[-600:]}")
    raw = out.stdout.strip()
    start = raw.find("{")
    if start < 0:
        raise SystemExit(f"unexpected --bench-tools output:\n{raw[-400:]}")
    return json.loads(raw[start:])


def load_ledger() -> list[dict]:
    if not LEDGER_PATH.is_file():
        return []
    rows = []
    for line in LEDGER_PATH.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line:
            rows.append(json.loads(line))
    return rows


def print_table(rows: list[dict]) -> None:
    if not rows:
        print("No rounds recorded in bench/ledger.jsonl yet.")
        return
    print(
        "| Round | Commit | Note | Schema+Policy Chars | Tool Pass | p50 / p95 / max (ms) | Routing Acc | KPI Pass (Bluff) |"
    )
    print(
        "| :--- | :--- | :--- | ---: | :---: | :---: | :---: | :---: |"
    )
    base = rows[0]
    for r in rows:
        schema_total = r.get("catalog_chars", 0) + r.get("policy_chars", 0)
        base_schema = base.get("catalog_chars", 0) + base.get("policy_chars", 0)
        delta_s = "" if r is base else f" ({schema_total - base_schema:+d})"
        route = r.get("routing_acc_pct")
        route_str = f"{route:.1f}%" if isinstance(route, (int, float)) else "—"
        kpi_pct = r.get("kpi_pass_pct")
        if isinstance(kpi_pct, (int, float)):
            kpi_str = f"{r.get('kpi_passed', 0)}/{r.get('kpi_total', 0)} ({kpi_pct:.1f}%, bluff={r.get('kpi_bluffs', 0)})"
        else:
            kpi_str = "—"
        print(
            f"| {r['round']} | `{r['commit']}` | {r['note']} | "
            f"{schema_total:,}{delta_s} | "
            f"{r['ok_calls']}/{r['total_calls']} | "
            f"{r['p50_ms']} / {r['p95_ms']} / {r['max_ms']} | "
            f"{route_str} | {kpi_str} |"
        )


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--round", help="Round label, e.g. R1, R2")
    ap.add_argument("--note", default="", help="Short description of what changed in this round")
    ap.add_argument("--runs", type=int, default=3, help="Iterations per tool case (default 3)")
    ap.add_argument("--routing-json", default="", help="Optional routing_eval.py JSON report to merge")
    ap.add_argument("--kpi-json", default="", help="Optional kpi_eval.py JSON report to merge")
    ap.add_argument("--show", action="store_true", help="Print existing ledger without running a new benchmark")
    args = ap.parse_args()

    if args.show:
        print_table(load_ledger())
        return
    if not args.round:
        raise SystemExit("Pass --round R1 (or --show to inspect existing rounds).")

    report = run_rust_bench(args.runs)
    summary = report["summary"]
    schema = report["schema"]
    by_tool = summary.get("by_tool") or []
    slowest = by_tool[0] if by_tool else {"tool": "-", "p95_ms": 0}

    routing_acc = None
    routing_passed = None
    routing_total = None
    if args.routing_json:
        rdata = json.loads(Path(args.routing_json).read_text(encoding="utf-8"))
        if isinstance(rdata, list):
            routing_total = len(rdata)
            routing_passed = sum(1 for r in rdata if r.get("ok"))
            routing_acc = round(100.0 * routing_passed / routing_total, 1) if routing_total else 0.0
        elif isinstance(rdata, dict):
            routing_acc = rdata.get("accuracy_pct")
            routing_passed = rdata.get("passed")
            routing_total = rdata.get("total")

    kpi_pass_pct = None
    kpi_passed = None
    kpi_total = None
    kpi_bluffs = None
    kpi_loops = None
    if args.kpi_json:
        kdata = json.loads(Path(args.kpi_json).read_text(encoding="utf-8"))
        kpi_pass_pct = kdata.get("pass_rate_pct")
        kpi_passed = kdata.get("passed")
        kpi_total = kdata.get("total")
        kpi_bluffs = kdata.get("bluffs")
        kpi_loops = kdata.get("loop_exhausted")

    entry = {
        "round": args.round,
        "ts": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "commit": git_head_short(),
        "note": args.note or args.round,
        "runs_per_case": args.runs,
        "tool_count": schema["tool_count"],
        "catalog_chars": schema["catalog_chars"],
        "policy_chars": schema["policy_chars"],
        "est_prompt_tokens": schema["est_prompt_tokens"],
        "total_calls": summary["total_calls"],
        "ok_calls": summary["ok_calls"],
        "error_calls": summary["error_calls"],
        "error_rate_pct": summary["error_rate_pct"],
        "p50_ms": summary["p50_ms"],
        "p95_ms": summary["p95_ms"],
        "max_ms": summary["max_ms"],
        "slowest_tool": slowest["tool"],
        "slowest_p95_ms": slowest["p95_ms"],
        "routing_acc_pct": routing_acc,
        "routing_passed": routing_passed,
        "routing_total": routing_total,
        "kpi_pass_pct": kpi_pass_pct,
        "kpi_passed": kpi_passed,
        "kpi_total": kpi_total,
        "kpi_bluffs": kpi_bluffs,
        "kpi_loop_exhausted": kpi_loops,
        "by_tool": by_tool,
    }
    LEDGER_PATH.parent.mkdir(parents=True, exist_ok=True)
    with LEDGER_PATH.open("a", encoding="utf-8") as f:
        f.write(json.dumps(entry, ensure_ascii=False) + "\n")

    print_table(load_ledger())
    print("\nPer-tool breakdown (slowest p95 first):")
    for t in by_tool:
        print(
            f"  - {t['tool']:22s} calls={t['calls']} errs={t['errors']} "
            f"p50={t['p50_ms']}ms p95={t['p95_ms']}ms avg={t['avg_ms']}ms "
            f"out={t['avg_output_chars']}ch"
        )


if __name__ == "__main__":
    main()
