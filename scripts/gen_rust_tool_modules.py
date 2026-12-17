"""Emit one Rust module per tool from the Python catalog (byte-equal declarations).

Existing files are patched in place: only the declaration blob and the routing
hint are replaced, so a hand-written `fn call` handler in the same file survives
regeneration.

Usage: python scripts/gen_rust_tool_modules.py
"""
from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
OUT = ROOT / "native" / "hark-core" / "src" / "tools"

BLOB_RE = re.compile(r'from_str\(r#".*?"#\)', re.S)
HINT_RE = re.compile(r'(fn routing_hint\(&self\) -> &\'static str \{\s*")[^"]*(")')


def camel(name: str) -> str:
    return "".join(p.capitalize() for p in name.split("_"))


def main() -> int:
    import hark_core

    settings = {**hark_core.load_settings(), "browser_tools": True, "screen_look": True}
    catalog = hark_core.tool_catalog(settings)
    written = []
    for item in catalog:
        decl = item["declaration"]
        name = decl["name"]
        struct = camel(name)
        blob = json.dumps(decl, ensure_ascii=False)
        assert '"#' not in blob, name
        hint = str(item.get("routing_hint") or "").replace('"', '\\"')
        first = decl.get("description", "").split(".")[0][:90]
        src = f'''//! `{name}` — {first}
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;

pub struct {struct};

impl Tool for {struct} {{
    fn name(&self) -> &'static str {{
        "{name}"
    }}

    fn declaration(&self) -> Value {{
        serde_json::from_str(r#"{blob}"#).expect("static declaration")
    }}

    fn routing_hint(&self) -> &'static str {{
        "{hint}"
    }}
}}
'''
        target = OUT / f"{name}.rs"
        if target.exists():
            cur = target.read_text(encoding="utf-8")
            cur2 = BLOB_RE.sub(lambda _m: f'from_str(r#"{blob}"#)', cur, count=1)
            cur2 = HINT_RE.sub(lambda m: m.group(1) + hint + m.group(2), cur2, count=1)
            if cur2 != cur:
                target.write_text(cur2, encoding="utf-8")
        else:
            target.write_text(src, encoding="utf-8")
        written.append((name, struct))
    print("wrote", len(written), "modules")
    print("modules:", ", ".join(f"pub mod {n};" for n, _ in written))
    print("vec:", ", ".join(f"Box::new({n}::{s})" for n, s in written))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
