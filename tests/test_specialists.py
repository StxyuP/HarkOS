from __future__ import annotations

import pytest

from hark.agent.specialists import get_agent, list_agents, route_agent, restrict_tool_parameters


def test_specialist_registry_slimmed_to_os_and_research_profiles():
    agents = list_agents()
    ids = [agent["id"] for agent in agents]

    assert ids == ["generalist", "researcher"]
    assert all(agent["name"] and agent["description"] for agent in agents)
    assert all("system_prompt" not in agent for agent in agents)
    assert get_agent("architect") is None
    assert get_agent("implementer") is None


@pytest.mark.parametrize(
    ("goal", "expected"),
    [
        ("Research and compare three memory frameworks", "researcher"),
        ("ช่วยค้นคว้าและเปรียบเทียบราคาการ์ดจอ", "researcher"),
        ("เปิด Brave ย้ายไปซ้ายแล้วเปิดเพลง lofi", "generalist"),
        ("ช่วยคิดเรื่องนี้หน่อย", "generalist"),
    ],
)
def test_router_selects_researcher_or_generalist(goal: str, expected: str):
    assert route_agent(goal).id == expected


def test_explicit_agent_selection_and_unknown_rejection():
    assert route_agent("Open YouTube", requested_id="researcher").id == "researcher"
    with pytest.raises(ValueError, match="Unknown specialist"):
        route_agent("Build something", requested_id="architect")


def test_tool_schema_action_filter_is_narrow_and_does_not_mutate_registry_schema():
    original = {
        "type": "OBJECT",
        "properties": {
            "action": {"type": "STRING", "enum": ["list", "read", "write", "undo"]},
        },
    }
    narrowed = restrict_tool_parameters(original, frozenset({"list", "read"}))
    assert narrowed["properties"]["action"]["enum"] == ["list", "read"]
    assert original["properties"]["action"]["enum"] == ["list", "read", "write", "undo"]
