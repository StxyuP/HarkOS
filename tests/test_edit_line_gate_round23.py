"""Round 23: edit_line / undo_edit / read_file — gate before the park.

Pipeline order is required -> mutating -> validate -> park -> handler.
With no validator the legacy file-edit aliases parked every call in
confirm mode (bogus op, empty old, missing file, old-not-in-file,
no backup to undo) and only failed after approval. These locks pin the
content-aware gate: shape-invalid calls die as invalid_arg; a valid
edit still parks, and read_file offset abuse dies at the gate instead
of crashing the handler.
"""

from __future__ import annotations

from pathlib import Path

import hark_core as core_mod
import hark_tools


def _project(home, monkeypatch, tmp_path: Path) -> Path:
    proj = tmp_path / "proj"
    proj.mkdir(exist_ok=True)
    (proj / "note.txt").write_text("alpha\nbeta\nalpha\n", encoding="utf-8")

    def _settings():
        return {
            **core_mod.DEFAULT_SETTINGS,
            "file_edits": True,
            "file_tools": True,
            "project_root": str(proj),
            "approval_mode": "confirm",
        }

    monkeypatch.setattr(core_mod, "load_settings", _settings)
    return proj


def _call(core, tool: str, args: dict) -> dict:
    return core.run_server_tool(tool, args, {})


def test_edit_line_bogus_op_gates_instead_of_parking(home, core, monkeypatch, tmp_path):
    """Round 23: op='bogus' must die at the gate, not park."""
    _project(home, monkeypatch, tmp_path)
    out = _call(core, "edit_line", {"path": "note.txt", "op": "bogus", "new": "x"})
    assert out.get("code") == "invalid_arg", out


def test_edit_line_empty_old_gates_instead_of_parking(home, core, monkeypatch, tmp_path):
    """Round 23: replace with empty old is a shape error, not an approval."""
    _project(home, monkeypatch, tmp_path)
    out = _call(core, "edit_line", {"path": "note.txt", "old": "", "new": "x"})
    assert out.get("code") == "invalid_arg", out


def test_edit_line_missing_file_gates_instead_of_parking(home, core, monkeypatch, tmp_path):
    """Round 23: a nonexistent target never reaches the approval queue."""
    _project(home, monkeypatch, tmp_path)
    out = _call(core, "edit_line", {"path": "nope.txt", "old": "alpha", "new": "ALPHA"})
    assert out.get("code") == "invalid_arg", out


def test_edit_line_old_not_in_file_gates_instead_of_parking(home, core, monkeypatch, tmp_path):
    """Round 23: old text absent from the file is caught by the gate."""
    _project(home, monkeypatch, tmp_path)
    out = _call(core, "edit_line", {"path": "note.txt", "old": "zzz", "new": "ALPHA"})
    assert out.get("code") == "invalid_arg", out


def test_edit_line_old_appearing_twice_gates(home, core, monkeypatch, tmp_path):
    """Round 23: non-unique old text is ambiguous; the gate says so early."""
    _project(home, monkeypatch, tmp_path)
    out = _call(core, "edit_line", {"path": "note.txt", "old": "alpha", "new": "ALPHA"})
    assert out.get("code") == "invalid_arg", out


def test_edit_line_valid_replace_still_parks(home, core, monkeypatch, tmp_path):
    """Round 23: a shape-valid edit keeps the double-gate (pipeline parks)."""
    proj = _project(home, monkeypatch, tmp_path)
    (proj / "note.txt").write_text("alpha\nbeta\ngamma\n", encoding="utf-8")
    out = _call(core, "edit_line", {"path": "note.txt", "old": "beta", "new": "BETA"})
    assert out.get("status") == "needs_approval", out
    assert (proj / "note.txt").read_text(encoding="utf-8") == "alpha\nbeta\ngamma\n"


def test_undo_edit_missing_file_gates(home, core, monkeypatch, tmp_path):
    """Round 23: undo on a missing file dies at the gate."""
    _project(home, monkeypatch, tmp_path)
    out = _call(core, "undo_edit", {"path": "nope.txt"})
    assert out.get("code") == "invalid_arg", out


def test_undo_edit_no_backup_gates(home, core, monkeypatch, tmp_path):
    """Round 23: undo without a backup is a shape error, not an approval."""
    _project(home, monkeypatch, tmp_path)
    out = _call(core, "undo_edit", {"path": "note.txt"})
    assert out.get("code") == "invalid_arg", out


def test_read_file_offset_string_gates_instead_of_crashing(home, core, monkeypatch, tmp_path):
    """Round 23: offset='abc' must be invalid_arg, never handler_exception."""
    _project(home, monkeypatch, tmp_path)
    out = _call(core, "read_file", {"path": "note.txt", "offset": "abc"})
    assert out.get("code") == "invalid_arg", out


def test_files_read_offset_string_gates_instead_of_crashing(home, core, monkeypatch, tmp_path):
    """Round 23: the canonical files(read) gets the same numeric gate."""
    _project(home, monkeypatch, tmp_path)
    out = _call(core, "files", {"action": "read", "path": "note.txt", "offset": "abc"})
    assert out.get("code") == "invalid_arg", out


def test_edit_line_validator_is_bound(home, core):
    """Round 23: the two legacy aliases now carry validators."""
    reg = core._tools().REGISTRY
    assert reg.get("edit_line").validate is hark_tools._edit_line_validate
    assert reg.get("undo_edit").validate is hark_tools._undo_edit_validate
    assert reg.get("read_file").validate is not None
