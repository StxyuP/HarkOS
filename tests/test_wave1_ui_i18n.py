"""Wave 1 Task 8 tests: TH/EN UI language setting."""

import pathlib

import hark_core

ROOT = pathlib.Path(__file__).resolve().parent.parent


def test_ui_language_setting_supported():
    assert "ui_language" in hark_core.DEFAULT_SETTINGS
    assert hark_core.DEFAULT_SETTINGS["ui_language"] in ("th", "en")
    assert hark_core._ENUM_SETTINGS.get("ui_language") == ("th", "en")
