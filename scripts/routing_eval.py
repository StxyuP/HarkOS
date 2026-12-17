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


def rust_catalog() -> list[dict]:
    """The declarations the Rust core ships (cargo run -- --emit-catalog)."""
    import subprocess
    out = subprocess.run(
        ["cargo", "run", "--quiet", "--bin", "hark-core", "--", "--emit-catalog"],
        cwd=str(ROOT / "native" / "hark-core"), capture_output=True, text=True, timeout=600,
    )
    if out.returncode != 0:
        raise SystemExit("cargo --emit-catalog failed: " + out.stderr[-400:])
    return json.loads(out.stdout[out.stdout.index("["):])


def build_context(use_rust: bool = False):
    import hark_core
    import hark_tools
    from hark.core import prompts

    settings = {**hark_core.load_settings(), "browser_tools": True, "screen_look": True}
    catalog = hark_core.tool_catalog(settings)
    decls = rust_catalog() if use_rust else [item["declaration"] for item in catalog]
    policy = prompts.build_policy_text(
        settings, tool_catalog_fn=hark_core.tool_catalog, registry=hark_tools.REGISTRY
    )
    return decls, policy


def load_cases(split: str, path_arg: str = "") -> list[dict]:
    path = Path(path_arg) if path_arg else ROOT / "tests" / "routing" / "cases.jsonl"
    if not path.is_absolute():
        path = ROOT / path
    rows = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]
    if split != "all":
        rows = [r for r in rows if r["split"] == split]
    return rows


def api_key() -> str:
    keys = load_keys()
    if not keys:
        raise SystemExit("no Gemini API key: set GEMINI_LIVE_API_KEY or fill the hark key pool")
    return keys[0]


def load_keys() -> list[str]:
    """All usable keys: the hark key pool (keys.json) plus env fallbacks (comma lists allowed)."""
    found: list[str] = []
    seen: set[str] = set()

    def add(val: str) -> None:
        v = str(val or "").strip()
        if v and v not in seen:
            seen.add(v)
            found.append(v)

    try:
        from hark.llm.pool import load_pool_keys
        for k in load_pool_keys():
            add(k)
    except Exception:
        pass
    for name in ("GEMINI_LIVE_API_KEYS", "GEMINI_API_KEYS", "GEMINI_LIVE_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"):
        raw = os.environ.get(name, "")
        for part in raw.split(","):
            add(part)
    return found


class KeyRing:
    """Round-robin over keys; a key that reports quota is parked for a cooldown."""

    def __init__(self, keys: list[str], cooldown: float = 90.0) -> None:
        self.keys = list(keys)
        self.i = 0
        self.cooldown = cooldown
        self.parked: dict[str, float] = {}

    def next(self) -> str:
        now = time.time()
        for _ in range(len(self.keys)):
            k = self.keys[self.i % len(self.keys)]
            self.i += 1
            if self.parked.get(k, 0.0) <= now:
                return k
        k = min(self.keys, key=lambda x: self.parked.get(x, 0.0))
        self.i += 1
        return k

    def park(self, key: str) -> None:
        self.parked[key] = time.time() + self.cooldown

    def kill(self, key: str) -> None:
        """A dead key (deleted service account, invalid key) never comes back."""
        if key in self.keys and len(self.keys) > 1:
            self.keys.remove(key)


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
    decls, policy = build_context(args.catalog == "rust")
    cases = load_cases(args.split, args.cases)
    if args.sample:
        import random as _r
        rng = _r.Random(args.seed)
        cases = rng.sample(cases, min(args.sample, len(cases)))
    if args.limit:
        cases = cases[: args.limit]
    keys = load_keys()
    if not keys:
        raise SystemExit("no Gemini API key: set GEMINI_LIVE_API_KEY or fill the hark key pool")
    ring = KeyRing(keys)
    print(f"keys: {len(keys)} · workers={args.workers}", flush=True)
    t0 = time.time()
    sem = asyncio.Semaphore(max(1, args.workers))
    done = 0
    total = len(cases)

    async def run_one(case: dict) -> dict:
        nonlocal done
        async with sem:
            res = None
            for attempt in range(args.retries + 1):
                key = ring.next()
                try:
                    if args.mode == "live":
                        calls = await ask_live(f"{LIVE_URL}?key={key}", args.model, decls, policy, case["utterance"])
                    else:
                        calls = await asyncio.to_thread(ask_text, key, args.model, decls, policy, case["utterance"])
                    res = grade(case, calls)
                    res["error"] = None
                    break
                except Exception as exc:  # noqa: BLE001 - a failed call is a data point, not a crash
                    msg = f"{type(exc).__name__}: {exc}"
                    quota = ("quota" in msg or "1011" in msg or "429" in msg)
                    dead = ("deleted or disabled" in msg or "API key not valid" in msg
                            or "1008" in msg or "PERMISSION_DENIED" in msg)
                    if dead:
                        ring.kill(key)
                    elif quota:
                        ring.park(key)
                    if attempt < args.retries and (quota or dead):
                        if not dead:
                            await asyncio.sleep(1.5 * (attempt + 1))
                        continue
                    res = {"ok": False, "got_tool": None, "got_action": None, "error": msg}
                    break
            res.update({"id": case["id"], "split": case["split"], "cat": case["cat"],
                        "flavor": case.get("flavor", "plain"),
                        "utterance": case["utterance"], "expect": case["expect"]})
            done += 1
            if args.verbose or not res["ok"]:
                mark = "ok " if res["ok"] else "BAD"
                err = f"  ERROR {res['error']}" if res.get("error") else ""
                print(f"{mark} {case['id']:5s} [{case['cat']:12s}] exp={case['expect']} got={res.get('got_tool')}.{res.get('got_action')}{err} | {case['utterance']}", flush=True)
            if args.delay:
                await asyncio.sleep(args.delay)
            return res

    out = list(await asyncio.gather(*(run_one(c) for c in cases)))
    n = len(out)
    ok = sum(1 for r in out if r["ok"])
    errs = sum(1 for r in out if r.get("error"))
    call_rows = [r for r in out if r.get("kind") == "call" and not r.get("error")]
    tool_ok = sum(1 for r in call_rows if r.get("tool_ok"))
    clarify_rows = [r for r in out if r.get("kind") == "clarify" and not r.get("error")]
    print("\n=== summary ===")
    print(f"model={args.model} mode={args.mode} split={args.split} n={n} workers={args.workers} seconds={time.time()-t0:.1f}")
    print(f"overall ok: {ok}/{n} ({100*ok/n:.1f}%)  errors={errs}")
    if call_rows:
        print(f"tool top-1: {tool_ok}/{len(call_rows)} ({100*tool_ok/len(call_rows):.1f}%)")
    if clarify_rows:
        cok = sum(1 for r in clarify_rows if r["ok"])
        print(f"clarify handled: {cok}/{len(clarify_rows)}")
    from collections import defaultdict as _dd
    for label, keyname in (("by flavor", "flavor"), ("by tool", "cat")):
        bucket = _dd(lambda: [0, 0])
        for r in out:
            k = r.get(keyname, "plain")
            bucket[k][0] += 1
            bucket[k][1] += 1 if r["ok"] else 0
        print(label + ":")
        for k in sorted(bucket, key=lambda k: bucket[k][1] / bucket[k][0]):
            tot, good = bucket[k]
            print(f"  {k:14s} {good}/{tot} ({100*good/tot:.1f}%)")
    # confusion: for each expected tool, who steals the misses
    thief: dict[str, dict[str, int]] = {}
    for r in out:
        if r["ok"] or r.get("error") or "tool" not in r["expect"]:
            continue
        exp = r["expect"]["tool"]
        got = r.get("got_tool") or "no_call"
        if got == exp:
            continue
        thief.setdefault(exp, {}).setdefault(got, 0)
        thief[exp][got] += 1
    if thief:
        print("top thief per tool (misses):")
        for tool in sorted(thief, key=lambda k: -sum(thief[k].values())):
            top = sorted(thief[tool].items(), key=lambda kv: -kv[1])[:3]
            print(f"  {tool:14s} " + ", ".join(f"{g} x{n}" for g, n in top))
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
    ap.add_argument("--cases", default="", help="path to a cases jsonl (default tests/routing/cases.jsonl)")
    ap.add_argument("--workers", type=int, default=1)
    ap.add_argument("--sample", type=int, default=0, help="random subset size")
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--verbose", action="store_true")
    ap.add_argument("--retries", type=int, default=2)
    ap.add_argument("--catalog", choices=["python", "rust"], default="python")
    args = ap.parse_args()
    if not args.model:
        args.model = "gemini-4-live" if args.mode == "live" else "gemini-3.5-flash-lite"
    return asyncio.run(main_async(args))


if __name__ == "__main__":
    sys.exit(main())
