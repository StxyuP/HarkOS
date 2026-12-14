"""Tests for pure-Python Presentation HUD state & command runner (zero tkinter)."""

from __future__ import annotations

from hark.hud_state import PresentationState, run_hud_command


def test_presentation_state_tracks_live_phases_and_steps():
    st = PresentationState()
    assert st.phase == "idle"

    st.ingest_event({"kind": "act", "step": "act.open", "detail": "Opening Brave", "pct": 40, "status": "working"})
    assert st.phase == "working"

    st.ingest_event({"kind": "act", "step": "act.open", "detail": "done", "pct": 100, "status": "done"})
    assert st.phase == "done"


def test_run_hud_command_handles_empty_input():
    res = run_hud_command("   ", core=None)
    assert res.get("status") == "noop"
