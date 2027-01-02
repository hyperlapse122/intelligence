"""Account-bound device enrollment and optimistic handoff for native Orbit clients."""

import hmac
import json
import os
import re
import secrets
import time
from contextlib import nullcontext
from pathlib import Path
from uuid import uuid4

import continuity
import directory
import life_policy
import life_store
import limits
import workspace_api
from life import (
    HostRejected,
    Personal,
    digest,
    identifier,
    native_projection_window,
    probe_sources,
)

MAX_DEVICES = 20


def _nonempty(value, limit):
    if (
        not isinstance(value, str)
        or not value.strip()
        or len(value) > limit
        or not value.isprintable()
    ):
        raise ValueError("Invalid value")
    return value.strip()


def _devices(state):
    # A lost pairing response must not reserve a device slot forever.
    # Previously enrolled devices have no confirmation deadline.
    devices = state.setdefault("devices", {})
    now = time.time()
    for key, device in list(devices.items()):
        if "confirm_by" in device and now >= device["confirm_by"]:
            del devices[key]
    return devices


def manage(app, body):
    # An active owner must be able to disconnect devices without first
    # restoring their personal data access. New enrollment still needs read.
    if "read" not in app.enabled and body["action"] == "pair_code":
        raise PermissionError("Feature disabled")
    with app.edit("devices") as state:
        devices = _devices(state)
        if body["action"] == "pair_code":
            code = app.person + "." + secrets.token_urlsafe(18)
            expires = int(time.time()) + 300
            state["pairing"] = {"digest": digest(code), "expires": expires}
            return {"code": code, "expires": expires}
        if body["action"] == "revoke_device":
            devices.pop(identifier(body["id"]), None)
            state.pop("pairing", None)
            return {"ok": True}
        return {
            "devices": [
                {"id": key, "name": device["name"], "last_seen": device["last_seen"],
                 "confirm_by": device.get("confirm_by")}
                for key, device in devices.items()
            ]
        }


def _account(server, person):
    if not server.config:
        if server.app.person != person:
            raise PermissionError
        return server.app
    config = server.config
    if person not in config["accounts"]:
        raise PermissionError
    profile = json.loads(Path(config["accounts"][person]).read_bytes())
    if (
        profile.get("person") != person
        or profile.get("directory_file") != config["directory_file"]
    ):
        raise PermissionError
    # Personal reloads active membership and team grants from the directory.
    return Personal(profile, "Bearer " + os.environ[profile["token_env"]])


def _pair(app, code, name):
    name = _nonempty(name, 80)
    with app.edit("device_pair") as state:
        challenge = state.get("pairing")
        if (
            not challenge
            or challenge["expires"] <= time.time()
            or not hmac.compare_digest(challenge["digest"], digest(code))
        ):
            raise PermissionError
        devices = _devices(state)
        if len(devices) >= MAX_DEVICES:
            raise FileExistsError("Device limit reached")
        key = uuid4().hex
        token = ".".join((app.person, key, secrets.token_urlsafe(32)))
        devices[key] = {
            "digest": digest(token),
            "name": name,
            "last_seen": int(time.time()),
            "confirm_by": int(time.time()) + 300,
        }
        state.pop("pairing")
        return {"device": key, "token": token, "person": app.person}


def _check(state, key, token):
    device = _devices(state).get(key)
    if not device or not hmac.compare_digest(device["digest"], digest(token)):
        raise PermissionError
    return device


def _save(app, team, body, key, token):
    draft = body["draft"]
    request_id = body["request_id"]
    if (
        not isinstance(draft, str)
        or len(draft) > 4096
        or not isinstance(request_id, str)
        or not re.fullmatch("[0-9a-f]{32}", request_id)
    ):
        raise ValueError("Invalid draft")
    app.guard("goals", team)
    with app.edit("handoff", team) as state:
        _check(state, key, token)
        drafts = state.setdefault("handoff", {})
        current = drafts.get(app.scope(team), {"revision": "0"})
        base = body.get("base_draft")
        if base is not None and (not isinstance(base, str) or len(base) > 4096):
            raise ValueError("Invalid base")
        fields = [key, request_id, body["revision"], draft]
        intent = digest([*fields, base])
        # Receipts predating conflict resolution did not include a base draft.
        if current.get("intent") == intent or (
            base is None
            and current.get("request_id") == request_id
            and current.get("intent") == digest(fields)
        ):
            return {"revision": current["revision"], "draft": current["draft"]}
        if current.get("request_id") == request_id:
            raise FileExistsError("Request changed")
        accepted = current.get("accepted", [])
        if request_id in accepted:
            raise FileExistsError("Draft already superseded")
        history = current.get("history", {})
        if current["revision"] != body["revision"]:
            if base is None or history.get(body["revision"]) != digest(base):
                raise FileExistsError("Unknown draft base")
            draft = continuity.merge(base, draft, current["draft"])
        history[current["revision"]] = digest(current.get("draft", ""))
        if len(history) > 32:
            del history[next(iter(history))]
        revision = uuid4().hex
        drafts[app.scope(team)] = {
            "revision": revision,
            "draft": draft,
            "request_id": request_id,
            "intent": intent,
            "history": history,
            "accepted": [*accepted[-32:], request_id],
        }
        return {"revision": revision, "draft": draft}


def _readable_teams(app):
    teams = []
    for name in life_policy.member_teams(app.config):
        try:
            if "read" in life_policy.enabled(app.config, name):
                teams.append(name)
        except PermissionError:
            # The directory may have dropped this team since account load.
            continue
    return teams


def _sync(app, team, *, weekly=False):
    import team_insights
    from studio import _targets, target_groups

    enabled = life_policy.enabled(app.config, team)
    if "read" not in enabled:
        raise PermissionError
    info = workspace_api.dispatch(app, {"action": "bootstrap", "team": team})
    pending, agenda, workflows = [], [], []
    proposals = {}
    incomplete = False
    draft = {"revision": "0", "draft": ""}
    if "goals" in enabled:
        workflows = workspace_api.dispatch(app, {"action": "goals", "team": team})[
            "items"
        ]
        with life_store.edit(app.config) as state:
            draft = state.get("handoff", {}).get(app.scope(team), draft)
    if team is None:
        # No summarizer or other network call during background refresh.
        with app.read_projection("report", agenda=True) as state:
            by_origin = {}
            for report, failure in app.agenda_reports(state, weekly=weekly):
                incomplete |= bool(failure)
                if weekly and report["truncated"]:
                    raise RuntimeError(
                        "Incomplete agenda cannot replace the offline cache"
                    )
                for status in (
                    ("agenda", "completed", "overdue") if weekly else ("agenda",)
                ):
                    for row in report[status]:
                        by_origin[digest(row["origin"])] = (
                            {**row, "status": status}
                            if weekly
                            else {"title": row["title"], "start": row["start"]}
                        )
            agenda = list(by_origin.values())
        proposals = workspace_api.dispatch(app, {"action": "pending", "team": None})
        for kind in ("local", "external", "extracted"):
            if ("extract" if kind == "extracted" else kind) not in enabled:
                continue
            for operation, expected in proposals[kind].items():
                change = expected.get("change", expected)
                title = (
                    expected.get("action", {}).get("title")
                    or change.get("Create", {}).get("title")
                    or proposals.get("titles", {}).get(operation)
                    or operation
                )
                pending.append(
                    {
                        "id": operation,
                        "kind": kind,
                        "title": title,
                        "expected": expected,
                    }
                )
    targets = _targets(app, team)
    return {
        "person": app.person,
        "teams": _readable_teams(app),
        "evidence_revision": info["evidence_revision"],
        "features": sorted(enabled),
        "admin": info["admin"] and team is None,
        "limits": limits.get(app.config),
        "goals": workflows,
        "pending": pending,
        "pending_incomplete": proposals.get("incomplete", False),
        **(
            {"zone": app.zone}
            if team is None
            else {"reports": team_insights.available_reports(app, team)}
        ),
        "agenda": agenda,
        "agenda_incomplete": incomplete,
        "targets": targets,
        "target_groups": target_groups(app, targets),
        "revision": draft["revision"],
        "draft": draft["draft"],
    }


def _offline_id(item):
    citation = item["citation"]
    if citation["source"] is None:
        return digest(citation)
    # Feed generations fence pagination and evidence validation. A cache
    # row changes only when the visible document or its locator changes.
    return digest([dict(citation, version=None), item["title"], item["text"]])


def _corpus(
    app, team, body, *, projection_feeds=None, probe_timeout=None, snapshot=None
):
    """Read a policy-filtered page from one immutable corpus generation."""

    offset, prior = body["offset"], body["stamp"]
    if (
        type(offset) is not int
        or offset < 0
        or not isinstance(prior, str)
        or len(prior) > 64
    ):
        raise ValueError("Invalid offset or stamp")
    enabled = life_policy.enabled(app.config, team)
    required = {"read", "ask", "graph", "index", "resolve"}
    if not required <= enabled:
        raise PermissionError
    with (
        app.read_projection("offline_index", team)
        if snapshot is None
        else nullcontext(dict(snapshot))
    ) as state:
        response = app._host(
            state,
            "knowledge",
            projection_feeds=projection_feeds,
            probe_timeout=probe_timeout,
            team=team,
            denied=sorted(life_policy.KNOWLEDGE - enabled),
            request={
                "action": "corpus_page",
                "offset": offset,
                "limit": 64,
                "proofs": [],
            },
        )
        if "error" in response:
            raise PermissionError
        page = response["ok"]["corpus_page"]
    if not required <= life_policy.enabled(app.config, team):
        raise PermissionError
    stamp = digest([app.person, app.scope(team), page["stamp"]])
    if offset and (stamp != prior or offset >= page["total"]):
        raise FileExistsError("Corpus changed")
    unchanged = offset == 0 and stamp == prior
    docs = (
        []
        if unchanged
        else [
            {
                "id": _offline_id(item),
                "source": item["citation"]["source"] or "memory",
                "title": item["title"],
                "text": item["text"],
            }
            for item in page["documents"]
        ]
    )
    end = offset + len(docs)
    return {
        "stamp": stamp,
        "unchanged": unchanged,
        "documents": docs,
        "next": end if not unchanged and end < page["total"] else None,
    }


def _delta(app, team, body, key, token):
    """Only keep row fingerprints. A lost or cross-scope cursor forces a reset."""
    cursor = body["cursor"]
    if not isinstance(cursor, str) or len(cursor) > 64:
        raise ValueError("Invalid cursor")
    data = _sync(app, team, weekly=True)
    rows = {}
    for collection in ("agenda", "goals"):
        for value in data.pop(collection):
            identity = value["origin"] if collection == "agenda" else value["id"]
            row_key = digest([collection, identity])
            rows[row_key] = {"key": row_key, "collection": collection, "value": value}
    hashes = {k: digest(v) for k, v in rows.items()}
    scope = app.scope(team)
    with life_store.edit(app.config) as state:
        device = _check(state, key, token)
        manifests = device.setdefault("manifests", {})
        previous = manifests.pop(scope, None)
        reset = not previous or previous["cursor"] != cursor
        before = {} if reset else previous["rows"]
        # A cursor identifies content, so an unchanged poll is idempotent.
        version = digest([key, scope, hashes])
        if len(manifests) >= 16:
            del manifests[min(manifests, key=lambda k: manifests[k]["at"])]
        manifests[scope] = {"cursor": version, "rows": hashes, "at": time.time()}
    return {
        **data,
        "cursor": version,
        "reset": reset,
        "deleted": sorted(before.keys() - hashes.keys()),
        "upserts": [v for k, v in rows.items() if before.get(k) != hashes[k]],
    }


def _personal_reset(app):
    """Clear a denied personal replica without revoking independent team sessions."""
    teams = _readable_teams(app)
    if not teams:
        raise PermissionError
    return {
        "person": app.person,
        "teams": teams,
        "features": [],
        "admin": False,
        "reset": True,
        "cursor": "",
        "upserts": [],
        "deleted": [],
        "pending": [],
        "targets": [],
        "target_groups": {},
        "draft": "",
        "revision": "0",
        "limits": {**limits.get(app.config), "offline_seconds": 0},
    }


def dispatch(server, authorization, body):
    if body["action"] in {"delta", "sync", "corpus_delta", "corpus", "result", "team_insights"}:
        with native_projection_window():
            return _dispatch(server, authorization, body)
    return _dispatch(server, authorization, body)


def _projection_policy(app, team):
    revision = directory.read(app.config)[1] if "directory_file" in app.config else None
    return life_policy.enabled(app.config, team), revision


def _dispatch(server, authorization, body, *, retry=True):
    action = body["action"]
    if action == "pair":
        code = _nonempty(body["code"], 128)
        app = _account(server, identifier(code.partition(".")[0]))
        app.require("read")
        return _pair(app, code, body["name"])
    if not isinstance(authorization, str) or not authorization.startswith("Bearer "):
        raise PermissionError
    token = authorization[7:]
    if len(token) > 180 or token.count(".") != 2:
        raise PermissionError
    person, key, _ = token.split(".")
    app = _account(server, identifier(person))
    with life_store.edit(app.config) as state:
        device = _check(state, key, token)
        if action in {"sync", "delta"}:
            before = dict(state.get("scope_revisions", {}))
        device.pop("confirm_by", None)
        device["last_seen"] = int(time.time())
        if action == "fcm":
            import android_push

            app.require("read", "notify")
            return android_push.register(device, body["token"])
        if action == "push":
            app.require("read", "notify")
            platform = body["platform"]
            value = body["token"]
            if (
                platform not in ("ios", "macos")
                or not isinstance(value, str)
                or not re.fullmatch("[0-9a-fA-F]{32,512}", value)
                or len(value) % 2
            ):
                raise ValueError("Invalid notification registration")
            registration = {"platform": platform, "token": value.lower()}
            if device.get("push") != registration:
                device["push"] = registration
                device.pop("notified", None)
            return {"ok": True}
    team = body["team"]
    workspace_api._scope(app, team)
    if action == "delta" and team is None and "read" not in app.enabled:
        return _personal_reset(app)
    app.guard("read", team)
    projection = action in {"sync", "delta", "corpus", "corpus_delta"}
    if projection:
        policy = _projection_policy(app, team)
    if action == "sync":
        result = _sync(app, team)
    elif action == "corpus_delta":
        partial = False
        try:
            rows = {doc["id"]: doc for doc in continuity.documents(app, team)}
        except HostRejected:
            scope = app.config if team is None else app.config["teams"][team]
            if not scope.get("feeds"):
                raise
            # Probe individual sources, then paginate one consistent projection.
            # All pages still pass through the original permission checks.
            with app.edit("offline_index", team) as state:
                snapshot = {"snapshot": state["snapshot"] if team is None else {}}

            def available(name, timeout):
                try:
                    _corpus(
                        app,
                        team,
                        {"offset": 0, "stamp": ""},
                        projection_feeds={name},
                        probe_timeout=timeout,
                        snapshot=snapshot,
                    )
                    return True
                except HostRejected:
                    return False

            healthy = {
                name for name, ok in probe_sources(scope["feeds"], available) if ok
            }
            if len(healthy) == len(scope["feeds"]):
                raise
            partial = True
            rows = {
                doc["id"]: doc
                for doc in continuity.documents(app, team, projection_feeds=healthy)
            }
        with life_store.edit(app.config) as state:
            result = continuity.changes(
                _check(state, key, token), app.scope(team), body["cursor"], rows
            )
            if partial:
                result["partial"] = True
    elif action == "hybrid":
        result = continuity.search(app, team, body["query"])
    elif action == "corpus":
        result = _corpus(app, team, body)
    elif action == "delta":
        result = _delta(app, team, body, key, token)
    elif action == "save_draft":
        return _save(app, team, body, key, token)
    elif action in (
        "team_insights",
        "resolve",
        "personal_insights",
        "autonomy",
        "chat",
        "chat_history",
        "capture",
        "capture_get",
        "admin",
        "activity",
        "neighborhood",
        "submit",
        "run",
        "result",
        "search",
        "decide",
        "cancel",
        "draft",
    ):
        if action == "submit" and "request_id" not in body:
            raise ValueError("Stable request ID required")
        try:
            with life_store.request_guard(lambda state: _check(state, key, token)):
                result = workspace_api.dispatch(app, body)
        except (KeyError, ValueError) as exc:
            if action == "decide" or (action == "submit" and "already" in str(exc)):
                raise FileExistsError("Stale request") from exc
            raise
        if action == "decide":
            result = {"ok": True}
    else:
        raise ValueError("Unknown device operation")
    with life_store.edit(app.config) as state:
        _check(state, key, token)
        if action in {"sync", "delta"}:
            result["device"] = key
            scope = app.scope(team)
            if before.get(scope, 0) != state.get("scope_revisions", {}).get(scope, 0):
                result["evidence_revision"] = ""
    app.guard("read", team)
    if projection and policy != _projection_policy(app, team):
        # Rebuild once under the original deadline. A discarded cursor forces
        # a reset so rows omitted by the new grants disappear on the device.
        if retry:
            return _dispatch(server, authorization, body, retry=False)
        raise FileExistsError("Permissions changed during sync")
    return result
