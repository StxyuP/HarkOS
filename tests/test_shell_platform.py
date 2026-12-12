"""The one behaviour every host must agree on: an unsupported host refuses, it never half-runs.

test_shell.py is skipped where the sandbox cannot work; this file is not, so the refusal itself
stays pinned on every platform.
"""

from __future__ import annotations

import importlib.util
import os
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent


@pytest.fixture
def shell():
    spec = importlib.util.spec_from_file_location("hark_shell_platform", ROOT / "hark_shell.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_a_plain_command_is_refused_off_posix_and_allowed_on_it(shell, tmp_path):
    argv, why = shell.check_command("ls", tmp_path, tmp_path)
    if os.name == "posix":
        assert argv == ["ls"] and why == ""
    else:
        assert argv is None and "POSIX" in why


def test_execute_refuses_rather_than_spawning_nothing(shell, tmp_path):
    out = shell.execute(["ls"], tmp_path)
    if os.name == "posix":
        assert "output" in out or "error" in out
    else:
        assert out.get("refused") is True and "POSIX" in str(out.get("reason", ""))


def test_a_timeout_stops_the_process_tree_instead_of_waiting_for_a_child(tmp_path):
    """subprocess.run(timeout=) waited for a grandchild holding the pipe: 3s became 107s."""
    import sys
    import time

    from hark.tools.shell import win_run

    import shutil

    if not shutil.which("python"):
        pytest.skip("python is not on PATH here")
    started = time.monotonic()
    out = win_run('python -c "import time; time.sleep(20)"', timeout=2,
                  ctx={"project_root": str(tmp_path)})
    elapsed = time.monotonic() - started
    assert "timed out" in str(out.get("error")), out
    assert elapsed < 12, f"the deadline must be a wall-clock bound, took {elapsed:.1f}s"


def test_build_argv_pwsh_actually_launches_pwsh():
    """_build_argv must not collapse pwsh onto Windows PowerShell 5.1."""
    import os

    from hark.tools.shell import _build_argv

    if os.name != "nt":
        pytest.skip("Windows shell selection only")
    assert _build_argv("Write-Output hi", "pwsh")[0] == "pwsh.exe"
    assert _build_argv("Write-Output hi", "powershell")[0] == "powershell.exe"
    assert _build_argv("Write-Output hi", "ps")[0] == "powershell.exe"


def test_pwsh_and_chain_runs(tmp_path):
    """Round 18: && chains gate as read-only; on pwsh they must actually run."""
    import shutil

    from hark.tools.shell import win_run

    if not shutil.which("pwsh"):
        pytest.skip("pwsh not on PATH here")
    out = win_run("Write-Output a && Write-Output b", cwd=str(tmp_path), shell="pwsh", timeout=15)
    assert out["ok"] is True, out
    assert out["stdout"].splitlines() == ["a", "b"]
