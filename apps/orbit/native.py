"""Account-bound device enrollment and optimistic handoff for native Orbit clients."""

import hmac
import json
import os
import re
import secrets
import time
from pathlib import Path
from uuid import uuid4

import continuity
import life_store
import limits
import workspace_api
from life import Personal, digest, identifier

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


def manage(app, body):
    app.require("read")
    with app.edit("devices") as state:
        devices = state.setdefault("devices", {})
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
                {"id": key, "name": device["name"], "last_seen": device["last_seen"]}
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
        devices = state.setdefault("devices", {})
        if len(devices) >= MAX_DEVICES:
            raise FileExistsError("Device limit reached")
        key = uuid4().hex
        token = ".".join((app.person, key, secrets.token_urlsafe(32)))
        devices[key] = {
            "digest": digest(token),
            "name": name,
            "last_seen": int(time.time()),
        }
        state.pop("pairing")
        return {"device": key, "token": token, "person": app.person}


def _check(state, key, token):
    device = state.get("devices", {}).get(key)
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


def _sync(app, team, *, weekly=False):
    import life_policy
    from studio import _targets

    enabled = life_policy.enabled(app.config, team)
    if "read" not in enabled:
        raise PermissionError
    info = workspace_api.dispatch(app, {"action": "bootstrap", "team": team})
    pending, agenda, workflows = [], [], []
    draft = {"revision": "0", "draft": ""}
    if "goals" in enabled:
        workflows = workspace_api.dispatch(app, {"action": "goals", "team": team})[
            "items"
        ]
        with life_store.edit(app.config) as state:
            draft = state.get("handoff", {}).get(app.scope(team), draft)
    if team is None:
        # No summarizer or other network call during background refresh.
        with app.edit("report") as state:
            report = app._host(state, "report", weekly=weekly)
        agenda = [
            {"title": row["title"], "start": row["start"]} for row in report["agenda"]
        ]
        if weekly:
            if report["truncated"]:
                raise RuntimeError("Incomplete agenda cannot replace the offline cache")
            agenda = [
                {**row, "status": status}
                for status in ("agenda", "completed", "overdue")
                for row in report[status]
            ]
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
    return {
        "person": app.person,
        "teams": [
            name
            for name in info["teams"]
            if "read" in life_policy.enabled(app.config, name)
        ],
        "features": sorted(enabled),
        "admin": info["admin"] and team is None,
        "limits": limits.get(app.config),
        "goals": workflows,
        "pending": pending,
        "agenda": agenda,
        "targets": _targets(app, team),
        "revision": draft["revision"],
        "draft": draft["draft"],
    }


def _corpus(app, team, body):
    """Read a policy-filtered page from one immutable corpus generation."""
    import life_policy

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
    with app.edit("offline_index", team) as state:
        response = app._host(
            state,
            "knowledge",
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
                "id": digest(item["citation"]),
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


def dispatch(server, authorization, body):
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
    app.require("read")
    with life_store.edit(app.config) as state:
        device = _check(state, key, token)
        device["last_seen"] = int(time.time())
        if action == "fcm":
            import android_push

            app.require("notify")
            return android_push.register(device, body["token"])
        if action == "push":
            app.require("notify")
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
    app.guard("read", team)
    if action == "sync":
        result = _sync(app, team)
    elif action == "corpus_delta":
        rows = {doc["id"]: doc for doc in continuity.documents(app, team)}
        with life_store.edit(app.config) as state:
            result = continuity.changes(
                _check(state, key, token), app.scope(team), body["cursor"], rows
            )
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
    app.guard("read", team)
    return result
