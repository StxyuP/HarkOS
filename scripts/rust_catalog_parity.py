"""Cross-language catalog parity: Rust --emit-catalog vs the Python catalog.

Compares every tool the Rust core already declares (name, description, parameters)
against hark_core.tool_catalog(). Exit 1 on the first mismatch.
"""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))


def main() -> int:
    import hark_core

    settings = {**hark_core.load_settings(), "browser_tools": True, "screen_look": True}
    py = {t["declaration"]["name"]: t["declaration"] for t in hark_core.tool_catalog(settings)}
    out = subprocess.run(
        ["cargo", "run", "--quiet", "--bin", "hark-core", "--", "--emit-catalog"],
        cwd=str(ROOT / "native" / "hark-core"), capture_output=True, text=True, timeout=600,
    )
    if out.returncode != 0:
        print("cargo run failed:", out.stderr[-500:])
        return 1
    start = out.stdout.index("[")
    rust = {d["name"]: d for d in json.loads(out.stdout[start:])}
    bad = 0
    for name, decl in rust.items():
        if name not in py:
            print(f"EXTRA  {name}: in Rust, not in the Python catalog")
            bad += 1
            continue
        if json.dumps(decl, sort_keys=True) != json.dumps(py[name], sort_keys=True):
            print(f"DIFF   {name}")
            print("  rust:", json.dumps(decl, ensure_ascii=False)[:300])
            print("  py  :", json.dumps(py[name], ensure_ascii=False)[:300])
            bad += 1
        else:
            print(f"same   {name}")
    print(f"{len(rust) - bad}/{len(rust)} ported tools match the Python catalog")
    return 0 if bad == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
