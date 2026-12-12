"""Round 22: forge gate — validator bound, bad shapes fail before parking."""

from __future__ import annotations

import pytest

import hark_tools


def test_forge_validate_is_wired():
    """The forge spec must carry the validator (Round 21 left it at None)."""
    spec = hark_tools.REGISTRY.get("forge")
    assert spec is not None
    assert spec.validate is hark_tools._forge_validate


def test_forge_validator_rejects_bad_shapes_before_parking():
    """Malformed calls fail at the gate instead of parking for approval."""
    cases = [
        ({"action": "explode"}, "forge action must be one of"),
        ({"action": "run"}, "run requires id or query"),
        ({"action": "create", "params": "{}"}, "create requires spec in params or an instruction"),
        ({"action": "create", "params": "not-json"}, "params must be a JSON object string"),
        ({"action": "create", "params": "[1,2]"}, "params must be a JSON object string"),
        ({"action": "merge", "id": "x"}, "merge requires id and at least one target_ids entry"),
        ({"action": "prune"}, "prune requires id"),
        ({"action": "rollback"}, "rollback requires id"),
        ({"action": "rollback", "id": "x", "params": '{"version": "abc"}'}, "version must be an integer"),
    ]
    for args, needle in cases:
        err = hark_tools._forge_validate(dict(args), {})
        assert err is not None, args
        assert needle in err["error"], (args, err)


def test_forge_mutating_classifier_matches_side_effects():
    """watch_stop saves a routine (mutating); prune without id only lists."""
    assert hark_tools._forge_mutating({"action": "watch_stop"}, {}) is True
    assert hark_tools._forge_mutating({"action": "watch_start"}, {}) is False
    assert hark_tools._forge_mutating({"action": "prune"}, {}) is False
    assert hark_tools._forge_mutating({"action": "prune", "id": "x"}, {}) is True


def test_forge_create_gate_parks_shape_valid_script_only(tmp_path, core):
    """Pipeline: shape-invalid create fails at the gate; shape-valid parks."""
    from hark.forge.store import ForgeStore

    store = ForgeStore(base_dir=tmp_path / "forge")
    ctx = {"forge_store": store}

    bad = core.run_server_tool(
        "forge", {"action": "create", "kind": "script", "params": "{}"}, ctx
    )
    assert bad.get("code") == "invalid_arg", bad

    good = core.run_server_tool(
        "forge",
        {
            "action": "create",
            "kind": "script",
            "params": '{"id":"sc_gate","kind":"script","name":"Gate",'
                      '"spec":{"source":"def run(p): return 1"}}',
        },
        ctx,
    )
    assert good.get("status") == "needs_approval", good


@pytest.mark.parametrize(
    "args",
    [
        {"action": "list"},
        {"action": "health"},
        {"action": "show", "id": "nope"},
    ],
)
def test_forge_readonly_actions_pass_validation(args):
    assert hark_tools._forge_validate(dict(args), {}) is None
