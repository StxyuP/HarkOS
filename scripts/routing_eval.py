"""Routing eval: does the real model pick the right tool for real user utterances?

Anti-flattery rules (see tests/routing/README.md):
  * utterances are written in spoken Thai/English, not in tool language
  * the catalog and policy text are the production ones (hark_core.tool_catalog + build_policy_text)
  * the model is the real model (Gemini Live over BidiGenerateContent, or the text workhorse)
  * dev and test splits are fixed; never edit cases after seeing a result

Usage:
  python scripts/routing_eval.py --mode live --split test --limit 20
  python scripts/routing_eval.py --mode text --model gemini-3.5-flash-lite --split all
"""
from __future__ import annotations

import argparse
import asyncio
import json
import os
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

LIVE_URL = (
    "wss://generativelanguage.googleapis.com/ws/"
    "google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
)


def build_context():
    import hark_core
    import hark_tools
    from hark.core import prompts

    settings = {**hark_core.load_settings(), "browser_tools": True, "screen_look": True}
    catalog = hark_core.tool_catalog(settings)
    decls = [item["declaration"] for item in catalog]
    policy = prompts.build_policy_text(
        settings, tool_catalog_fn=hark_core.tool_catalog, registry=hark_tools.REGISTRY
    )
    return decls, policy


def load_cases(split: str) -> list[dict]:
    path = ROOT / "tests" / "routing" / "cases.jsonl"
    rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]
    if split != "all":
        rows = [r for r in rows if r["split"] == split]
    return rows


def api_key() -> str:
    for name in ("GEMINI_LIVE_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"):
        val = os.environ.get(name, "").strip()
        if val:
            return val
    raise SystemExit("no Gemini API key in the environment")


async def ask_live(url: str, model: str, decls: list, policy: str, utterance: str) -> list[dict]:
    import websockets

    setup = {
        "setup": {
            "model": f"models/{model}",
            "systemInstruction": {"parts": [{"text": policy}]},
            "tools": [{"functionDeclarations": decls}],
            "generationConfig": {"responseModalities": ["AUDIO"]},
        }
    }
    async with websockets.connect(url, max_size=16 * 1024 * 1024) as ws:
        await ws.send(json.dumps(setup))
        while True:
            msg = json.loads(await asyncio.wait_for(ws.recv(), timeout=30))
            if "setupComplete" in msg:
                break
        await ws.send(json.dumps({
            "clientContent": {
                "turns": [{"role": "user", "parts": [{"text": utterance}]}],
                "turnComplete": True,
            }
        }))
        calls: list[dict] = []
        while True:
            msg = json.loads(await asyncio.wait_for(ws.recv(), timeout=20))
            if "toolCall" in msg:
                calls = msg["toolCall"].get("functionCalls") or []
                break
            if (msg.get("serverContent") or {}).get("turnComplete"):
                break
        return calls


def ask_text(key: str, model: str, decls: list, policy: str, utterance: str) -> list[dict]:
    import urllib.request

    url = f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={key}"
    body = json.dumps({
        "systemInstruction": {"parts": [{"text": policy}]},
        "tools": [{"functionDeclarations": decls}],
        "contents": [{"role": "user", "parts": [{"text": utterance}]}],
    }).encode()
    req = urllib.request.Request(url, data=body, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as r:
        data = json.load(r)
    parts = data["candidates"][0]["content"].get("parts") or []
    return [p["functionCall"] for p in parts if "functionCall" in p]


def _match(exp: dict, first: dict | None) -> bool:
    if exp.get("clarify") or exp.get("no_tool"):
        return first is None
    if first is None:
        return False
    got_tool = first.get("name")
    got_action = (first.get("args") or {}).get("action")
    if got_tool != exp["tool"]:
        return False
    return ("action" not in exp) or (got_action == exp["action"])


def grade(case: dict, calls: list[dict]) -> dict:
    exp = case["expect"]
    first = calls[0] if calls else None
    got_tool = first.get("name") if first else None
    got_action = (first.get("args") or {}).get("action") if first else None
    kind = "clarify" if (exp.get("clarify") or exp.get("no_tool")) else "call"
    tool_ok = bool(first and exp.get("tool") and got_tool == exp["tool"])
    if "any_of" in exp:
        ok = any(_match(alt, first) for alt in exp["any_of"])
        return {"ok": ok, "tool_ok": tool_ok, "got_tool": got_tool, "got_action": got_action, "kind": "call"}
    return {"ok": _match(exp, first), "tool_ok": tool_ok, "got_tool": got_tool, "got_action": got_action, "kind": kind}


async def main_async(args) -> int:
    decls, policy = build_context()
    cases = load_cases(args.split)
    if args.limit:
        cases = cases[: args.limit]
    key = api_key()
    out = []
    t0 = time.time()
    for i, case in enumerate(cases, 1):
        try:
            if args.mode == "live":
                url = f"{LIVE_URL}?key={key}"
                calls = await ask_live(url, args.model, decls, policy, case["utterance"])
            else:
                calls = ask_text(key, args.model, decls, policy, case["utterance"])
            res = grade(case, calls)
            res["error"] = None
        except Exception as exc:  # noqa: BLE001 - a failed call is a data point, not a crash
            res = {"ok": False, "got_tool": None, "got_action": None, "error": f"{type(exc).__name__}: {exc}"}
        res.update({"id": case["id"], "split": case["split"], "cat": case["cat"],
                    "flavor": case.get("flavor", "plain"),
                    "utterance": case["utterance"], "expect": case["expect"]})
        out.append(res)
        mark = "ok " if res["ok"] else "BAD"
        err = f"  ERROR {res['error']}" if res.get("error") else ""
        print(f"{mark} {case['id']:4s} [{case['cat']:8s}] exp={case['expect']} got={res.get('got_tool')}.{res.get('got_action')}{err} | {case['utterance']}")
        if args.delay:
            await asyncio.sleep(args.delay)

    n = len(out)
    ok = sum(1 for r in out if r["ok"])
    errs = sum(1 for r in out if r.get("error"))
    call_rows = [r for r in out if r.get("kind") == "call" and not r.get("error")]
    tool_ok = sum(1 for r in call_rows if r.get("tool_ok"))
    clarify_rows = [r for r in out if r.get("kind") == "clarify" and not r.get("error")]
    print("\n=== summary ===")
    print(f"model={args.model} mode={args.mode} split={args.split} n={n} seconds={time.time()-t0:.1f}")
    print(f"overall ok: {ok}/{n} ({100*ok/n:.1f}%)  errors={errs}")
    if call_rows:
        print(f"tool top-1: {tool_ok}/{len(call_rows)} ({100*tool_ok/len(call_rows):.1f}%)")
    if clarify_rows:
        cok = sum(1 for r in clarify_rows if r["ok"])
        print(f"clarify handled: {cok}/{len(clarify_rows)}")
    from collections import defaultdict as _dd
    fl = _dd(lambda: [0, 0])
    for r in out:
        k = r.get("flavor", "plain")
        fl[k][0] += 1
        fl[k][1] += 1 if r["ok"] else 0
    print("by flavor:")
    for k in sorted(fl):
        tot, good = fl[k]
        print(f"  {k:11s} {good}/{tot} ({100*good/tot:.1f}%)")
    if args.out:
        Path(args.out).write_text(json.dumps(out, ensure_ascii=False, indent=2), encoding="utf-8")
        print("wrote", args.out)
    return 0 if ok == n else 1


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--mode", choices=["live", "text"], default="live")
    ap.add_argument("--model", default="")
    ap.add_argument("--split", choices=["dev", "test", "all"], default="dev")
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--delay", type=float, default=0.0)
    ap.add_argument("--out", default="")
    args = ap.parse_args()
    if not args.model:
        args.model = "gemini-4-live" if args.mode == "live" else "gemini-3.5-flash-lite"
    return asyncio.run(main_async(args))


if __name__ == "__main__":
    sys.exit(main())
