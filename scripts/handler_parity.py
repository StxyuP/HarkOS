"""Differential quality gate: Python handlers vs Rust handlers, same inputs.

This is deliberately not byte-equality on everything: volatile fields (clock,
ids, absolute paths) are compared by shape/semantics. What must match exactly
are validation errors and the content of pure read operations.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from pathlib import Path
from typing import Callable

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / "native" / "hark-core" / "target" / "debug" / "hark-core.exe"

os.environ.setdefault("HARK_HOME", str(ROOT / "native" / "hark-core" / "target" / "tmp" / "parity-home"))
sys.path.insert(0, str(ROOT))
import hark_core  # noqa: E402
import hark_tools  # noqa: E402

hark_tools.register_core_tools(hark_core)

CASES: list[tuple[str, str, dict, Callable[[dict, dict], bool]]] = []


def case(name: str, tool: str, args: dict, expect: Callable[[dict, dict], bool]) -> None:
    CASES.append((name, tool, args, expect))


def py_call(tool: str, args: dict) -> dict:
    return hark_tools.REGISTRY.dispatch(tool, args, {}, {}) or {}


def rs_call(tool: str, args: dict) -> dict:
    proc = subprocess.run(
        [str(EXE), "--call", tool, json.dumps(args, ensure_ascii=False)],
        capture_output=True, text=True, encoding="utf-8", cwd=str(ROOT),
    )
    if proc.returncode == 2:
        return {"error": proc.stderr.strip()}
    if proc.returncode != 0:
        raise RuntimeError(f"rust {tool} exited {proc.returncode}: {proc.stderr}")
    return json.loads(proc.stdout)


# ---- fixtures -----------------------------------------------------------
tool_dir = ROOT / "native" / "hark-core" / "src" / "tools"

case("files.read text", "files",
     {"action": "read", "path": str(ROOT / "README.md"), "limit": 2},
     lambda p, r: p.get("text") == r.get("text") and p.get("lines") == r.get("lines"))

case("files.find ranking", "files",
     {"action": "find", "path": str(tool_dir), "pattern": "files", "limit": 3},
     lambda p, r: [m["rel"] for m in p.get("matches", [])] == [m["rel"] for m in r.get("matches", [])])

case("files.read missing arg", "files", {"action": "read"},
     lambda p, r: p.get("error") == r.get("error") and p.get("code") == "missing_arg")

case("screen.time shape", "screen", {"action": "time"},
     lambda p, r: p.get("status") == r.get("status") == "ok"
     and bool(re.match(r"\w+ \d+ \w+ \d{4}, \d{2}:\d{2}:\d{2}", r.get("time", ""))))

case("screen.invalid action", "screen", {"action": "bogus"},
     lambda p, r: p.get("error") == r.get("error") and p.get("code") == "invalid_arg")

case("remember.invalid type", "remember", {"text": "x", "type": "bogus"},
     lambda p, r: p.get("error") == r.get("error") and p.get("code") == "invalid_arg")

case("set_timer.invalid seconds", "set_timer", {"action": "set", "seconds": "abc"},
     lambda p, r: p.get("error") == r.get("error"))

case("shell.empty command", "shell", {"command": ""},
     lambda p, r: p.get("error") == r.get("error"))

case("files.list entries", "files",
     {"action": "list", "path": str(tool_dir), "depth": 1},
     lambda p, r: [(e["path"], e["type"]) for e in p.get("entries", [])] ==
                  [(e["path"], e["type"]) for e in r.get("entries", [])])

case("files.grep missing pattern", "files",
     {"action": "grep", "path": str(ROOT / "README.md")},
     lambda p, r: p.get("error") == r.get("error"))

case("set_timer.cancel missing", "set_timer",
     {"action": "cancel", "timer_id": "nope-xx"},
     lambda p, r: p.get("error") == r.get("error"))

case("dictate.invalid action", "dictate", {"action": "bogus"},
     lambda p, r: p.get("error") == r.get("error"))

case("read_aloud.invalid action", "read_aloud", {"action": "bogus"},
     lambda p, r: p.get("error") == r.get("error"))

case("screen.downloads shape", "screen", {"action": "downloads", "limit": 2},
     lambda p, r: p.get("status") == r.get("status") == "ok"
     and p.get("count") == r.get("count") == len(r.get("files", [])))

case("shell.secret guard", "shell", {"command": "type C:/Users/gugmn/.ssh/id_rsa"},
     lambda p, r: p.get("code") == r.get("code") == "secret_blocked")

case("browser.click without ref", "browser", {"action": "click"},
     lambda p, r: p.get("error") == r.get("error"))

case("act.invalid action", "act", {"action": "bogus"},
     lambda p, r: p.get("error") == r.get("error"))

case("shell.echo stdout", "shell", {"command": "echo parity-ok"},
     lambda p, r: "parity-ok" in p.get("stdout", "") and "parity-ok" in r.get("stdout", ""))

case("browser.press without ref", "browser", {"action": "press"},
     lambda p, r: p.get("error") == r.get("error"))

case("browser.open bad scheme", "browser", {"action": "open", "url": "ftp://x"},
     lambda p, r: p.get("error") == r.get("error"))

case("self_inspect.configure forbidden", "self_inspect",
     {"action": "configure", "key": "secret", "value": "x"},
     lambda p, r: p.get("error") == r.get("error"))

case("ask_web.missing arg", "ask_web", {},
     lambda p, r: p.get("error") == r.get("error"))

case("act.click without target", "act", {"action": "click"},
     lambda p, r: p.get("error") == r.get("error"))

case("files.write missing path", "files", {"action": "write"},
     lambda p, r: p.get("error") == r.get("error"))

case("dictate.dictionary_add missing", "dictate", {"action": "dictionary_add"},
     lambda p, r: p.get("error") == r.get("error"))

case("act.system region_ocr bad spec", "act",
     {"action": "system", "op": "region_ocr", "value": "1,2,3"},
     lambda p, r: p.get("error") == r.get("error"))

case("act.window list_workspaces", "act", {"action": "window", "op": "workspaces"},
     lambda p, r: p.get("status") == r.get("status") == "ok"
     and p.get("workspaces") == r.get("workspaces"))

case("act.workspace save empty name", "act",
     {"action": "window", "op": "save_workspace", "target": "   "},
     lambda p, r: p.get("error") == r.get("error"))

case("act.workspace load missing", "act",
     {"action": "window", "op": "load_workspace", "target": "no-such-workspace-xyz"},
     lambda p, r: p.get("error") == r.get("error")
     and p.get("available") == r.get("available"))


def main() -> int:
    if not EXE.exists():
        print(f"MISSING {EXE} — run: cd native/hark-core && cargo build --bin hark-core")
        return 2
    passed = 0
    for name, tool, args, expect in CASES:
        try:
            p, r = py_call(tool, args), rs_call(tool, args)
            ok = bool(expect(p, r))
        except Exception as exc:  # a crash is a failure, not a skip
            p = r = None
            ok = False
            print(f"FAIL {name}: raised {exc}")
            continue
        if ok:
            passed += 1
            print(f"PASS {name}")
        else:
            print(f"FAIL {name}\n  python={json.dumps(p, ensure_ascii=False)[:400]}"
                  f"\n  rust  ={json.dumps(r, ensure_ascii=False)[:400]}")
    print(f"\nhandler parity: {passed}/{len(CASES)} passed")
    return 0 if passed == len(CASES) else 1


if __name__ == "__main__":
    raise SystemExit(main())
