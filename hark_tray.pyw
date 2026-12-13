"""Silent Windows Tray entry point for HarkOS (launch via pythonw.exe hark_tray.pyw)."""

from __future__ import annotations

from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import hark_serve  # noqa: E402


if __name__ == "__main__":
    raise SystemExit(hark_serve.main(["--tray", "--hud", *sys.argv[1:]]))
