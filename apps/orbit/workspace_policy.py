"""Per-person, per-scope restrictions controlled by the workspace user."""

import fcntl
import hashlib
import json
import os
import tempfile
from contextlib import contextmanager
from pathlib import Path


def _scope(config, team):
    person = config["person"]
    if not isinstance(person, str) or not person:
        raise ValueError("Invalid person")
    if team is not None:
        if not isinstance(team, str):
            raise ValueError("Invalid team")
        profile = config.get("teams", {}).get(team)
        if (
            not isinstance(profile, dict)
            or not isinstance(profile.get("members"), list)
            or person not in profile["members"]
        ):
            raise PermissionError("Team access denied")
    return person, team


def _read(path):
    try:
        raw = path.read_bytes()
    except FileNotFoundError:
        raw = b"{}"
    data = json.loads(raw)
    if not isinstance(data, dict):
        raise TypeError("Invalid workspace preferences")
    return data, hashlib.sha256(raw).hexdigest()


def _flags(data, person, team):
    import life_policy

    people = data.get("people", {})
    if not isinstance(people, dict):
        raise TypeError("Invalid workspace preferences")
    scopes = people.get(person, {})
    if not isinstance(scopes, dict):
        raise TypeError("Invalid workspace preferences")
    personal = scopes.get("personal", {})
    teams = scopes.get("teams", {})
    if not isinstance(teams, dict):
        raise TypeError("Invalid workspace preferences")
    flags = personal if team is None else teams.get(team, {})
    return life_policy._disabled(flags)


def disabled(config, team=None):
    path = config.get("workspace_preferences")
    if not path:
        return set()
    person, team = _scope(config, team)
    data, _ = _read(Path(path))
    return _flags(data, person, team)


def settings(app, team=None):
    import life_policy

    config = app.config
    person, team = _scope(config, team)
    path = config.get("workspace_preferences")
    data, revision = (
        _read(Path(path)) if path else ({}, hashlib.sha256(b"{}").hexdigest())
    )
    denied = _flags(data, person, team)
    base = dict(config)
    base.pop("workspace_preferences", None)
    available = life_policy.enabled(base, team)
    effective = life_policy.enabled(config, team)
    return {
        "features": sorted(life_policy.FEATURES),
        "enabled": sorted(effective),
        "editable": bool(path),
        "denied": sorted(denied),
        "locked": sorted(life_policy.FEATURES - available),
        "revision": revision,
    }


@contextmanager
def _locked(path):
    lock = path.with_name(path.name + ".lock")
    with lock.open("a+b") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        yield


def update(app, team, body):
    import life_policy

    person, team = _scope(app.config, team)
    if (
        not isinstance(body, dict)
        or set(body) != {"action", "team", "revision", "feature", "enabled"}
        or body["action"] != "policy"
        or body["team"] != team
        or not isinstance(body["revision"], str)
        or not isinstance(body["feature"], str)
        or body["feature"] not in life_policy.FEATURES
        or type(body["enabled"]) is not bool
    ):
        raise ValueError("Invalid workspace policy update")
    path_value = app.config.get("workspace_preferences")
    if not path_value:
        raise PermissionError("Workspace preferences are not editable")
    path = Path(path_value)
    central = app.config.get("policy_file")
    if central and path.resolve() == Path(central).resolve():
        raise PermissionError("Workspace preferences overlap operator policy")
    with _locked(path):
        data, revision = _read(path)
        _flags(data, person, team)
        if revision != body["revision"]:
            raise FileExistsError("Workspace preferences changed")
        base = dict(app.config)
        base.pop("workspace_preferences", None)
        if body["feature"] not in life_policy.enabled(base, team):
            raise PermissionError("Feature locked by operator policy")
        scopes = data.setdefault("people", {}).setdefault(person, {})
        flags = (
            scopes.setdefault("personal", {})
            if team is None
            else scopes.setdefault("teams", {}).setdefault(team, {})
        )
        if body["enabled"]:
            flags.pop(body["feature"], None)
        else:
            flags[body["feature"]] = False
        raw = json.dumps(data, sort_keys=True, separators=(",", ":")).encode()
        # Record the authorized intent before publishing it to the scheduler.
        with app.edit("policy", team):
            pass
        fd, name = tempfile.mkstemp(prefix="." + path.name + ".", dir=path.parent)
        try:
            with os.fdopen(fd, "wb") as handle:
                handle.write(raw)
                handle.flush()
                os.fsync(handle.fileno())
            os.replace(name, path)
        finally:
            if os.path.exists(name):
                os.unlink(name)
        return settings(app, team)
