"""Deny overrides across operator, account and team feature settings."""

import json
from pathlib import Path

KNOWLEDGE = {"ask", "graph", "recommend", "feedback", "resolve", "memory", "audit"}
ADVANCED = {"index", "reason", "consolidate", "learn", "goals"}
FEATURES = (
    KNOWLEDGE
    | ADVANCED
    | {"read", "local", "extract", "ai", "analyze", "notify", "external", "schedule"}
)


def _disabled(flags):
    if (
        not isinstance(flags, dict)
        or flags.keys() - FEATURES
        or any(type(v) is not bool for v in flags.values())
    ):
        raise ValueError("Unknown feature or invalid permission")
    return {name for name, enabled in flags.items() if not enabled}


def member_teams(config):
    """Only evaluate workspace preferences for the current person's teams."""
    return sorted(
        name
        for name, profile in config.get("teams", {}).items()
        if isinstance(profile, dict) and config["person"] in profile.get("members", [])
    )


def enabled(config, team=None):
    person = config["person"]
    if "directory_file" in config:
        import directory

        if not directory.member(directory.read(config)[0], person, team):
            raise PermissionError
    denied = _disabled(config.get("permissions", {}))
    if "workspace_preferences" in config:
        from workspace_policy import disabled

        denied |= disabled(config, team)
    if "policy_file" in config:
        policy = json.loads(Path(config["policy_file"]).read_bytes())
        if not isinstance(policy, dict) or policy.keys() - {
            "defaults",
            "people",
            "teams",
        }:
            raise ValueError("Invalid central policy")
        denied |= _disabled(policy.get("defaults", {}))
        for group, key in (("people", person), ("teams", team)):
            entries = policy.get(group, {})
            if not isinstance(entries, dict):
                raise TypeError("Invalid central policy group")
            if key is not None:
                denied |= _disabled(entries.get(key, {}))
    if team is not None:
        profile = config.get("teams", {}).get(team)
        if (
            not isinstance(profile, dict)
            or not isinstance(profile.get("members"), list)
            or person not in profile["members"]
        ):
            return set()
        denied |= _disabled(profile.get("permissions", {})) | {"memory", "external"}
    if "read" in denied:
        denied |= KNOWLEDGE | ADVANCED
    if "local" in denied:
        denied.add("memory")
    if "feedback" in denied:
        denied.add("learn")
    return FEATURES - denied
