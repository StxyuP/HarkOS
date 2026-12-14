"""Bounded specialist profiles and deterministic mission routing for HARK.

Slimmed to OS & Desktop Runner (generalist) and Web Research Specialist (researcher) —
no coding-agent specialist bloat.
"""
from __future__ import annotations

from dataclasses import dataclass
import copy
import re
from types import MappingProxyType
from typing import Optional


@dataclass(frozen=True)
class AgentSpec:
    id: str
    name: str
    description: str
    instructions: str
    trigger_terms: tuple[str, ...]
    allowed_tools: Optional[frozenset[str]]
    allowed_tool_actions: tuple[tuple[str, frozenset[str]], ...] = ()
    approval_gated_tools: frozenset[str] = frozenset()

    def public_dict(self) -> dict[str, object]:
        """Return the discoverable contract without exposing internal prompts."""
        return {
            "id": self.id,
            "name": self.name,
            "description": self.description,
            "trigger_terms": list(self.trigger_terms),
            "allowed_tools": sorted(self.allowed_tools) if self.allowed_tools is not None else None,
            "allowed_tool_actions": {
                tool: sorted(actions) for tool, actions in self.allowed_tool_actions
            },
            "approval_gated_tools": sorted(self.approval_gated_tools),
        }


_READ_FILE_ACTIONS = frozenset({"list", "find", "read", "grep"})

_PROFILES = (
    AgentSpec(
        id="generalist",
        name="OS & Desktop Runner",
        description="Runs multi-step desktop, browser, and personal assistant tasks in the background.",
        instructions=(
            "Operate as an autonomous OS and browser assistant using an observe -> act -> verify loop. "
            "Break multi-step tasks into clear actions, verify outcomes on screen or web before reporting done, "
            "and report concise progress."
        ),
        trigger_terms=(),
        allowed_tools=None,
    ),
    AgentSpec(
        id="researcher",
        name="Research Specialist",
        description="Finds, compares, and synthesizes sourced information from the web and local files.",
        instructions=(
            "Research only. Prefer primary sources, record source dates and provenance, "
            "separate facts from inference, compare competing explanations, and identify "
            "what remains unknown. Do not modify files, settings, accounts, or external state."
        ),
        trigger_terms=(
            "research", "investigate", "benchmark", "compare", "find sources",
            "ค้นคว้า", "วิจัย", "เปรียบเทียบ", "หาข้อมูล", "สำรวจ",
        ),
        allowed_tools=frozenset({"ask_web", "recall_memory", "files"}),
        allowed_tool_actions=(("files", _READ_FILE_ACTIONS),),
    ),
)

AGENTS = MappingProxyType({profile.id: profile for profile in _PROFILES})


def restrict_tool_parameters(
    parameters: dict[str, object],
    allowed_actions: frozenset[str],
) -> dict[str, object]:
    """Copy a tool parameter schema and narrow its action enum without mutating the registry."""
    result = copy.deepcopy(parameters)
    properties = result.get("properties")
    action_schema = properties.get("action") if isinstance(properties, dict) else None
    if isinstance(action_schema, dict):
        declared = action_schema.get("enum")
        if isinstance(declared, list):
            action_schema["enum"] = [item for item in declared if item in allowed_actions]
        else:
            action_schema["enum"] = sorted(allowed_actions)
    return result


def get_agent(agent_id: str) -> Optional[AgentSpec]:
    """Return a specialist by stable ID, or None when it is not registered."""
    return AGENTS.get(str(agent_id or "").strip().casefold())


def list_agents() -> list[dict[str, object]]:
    """List public specialist contracts in deterministic order."""
    return [profile.public_dict() for profile in _PROFILES]


def route_agent(goal: str, requested_id: Optional[str] = None) -> AgentSpec:
    """Resolve an explicit specialist or choose a clear lexical match.

    Ambiguous, empty, or unmatched tasks stay with the existing generalist path.
    """
    explicit = str(requested_id or "").strip().casefold()
    if explicit:
        profile = get_agent(explicit)
        if profile is None:
            raise ValueError(f"Unknown specialist agent '{explicit}'.")
        return profile

    normalized = str(goal or "").casefold()

    def matches(term: str) -> bool:
        candidate = term.casefold()
        if any(ord(char) > 127 for char in candidate):
            return candidate in normalized
        pattern = r"(?<![a-z0-9_])" + re.escape(candidate) + r"(?![a-z0-9_])"
        return re.search(pattern, normalized) is not None

    scored = [
        (sum(1 for term in profile.trigger_terms if matches(term)), profile)
        for profile in _PROFILES
        if profile.id != "generalist"
    ]
    if not scored:
        return AGENTS["generalist"]
    best = max(score for score, _profile in scored)
    winners = [profile for score, profile in scored if score == best and score > 0]
    if len(winners) != 1:
        return AGENTS["generalist"]
    return winners[0]
