"""Trusted host dispatch for the local workspace.

The caller authenticates the person and restricts decision calls to human input.
"""

import hashlib
import re
import time
from functools import lru_cache
from pathlib import Path
from queue import Empty, Queue
from threading import BoundedSemaphore, Thread
from uuid import uuid4

import continuity
import directory
import goals
import life_policy
import life_store
import limits
import sealed
import workspace_policy
from life import digest, native_projection_window, projection_remaining


def _scope(app, team):
    if team is not None:
        if not isinstance(team, str):
            raise ValueError("Invalid team")
        profile = app.config.get("teams", {}).get(team)
        if not isinstance(profile, dict) or app.person not in profile.get(
            "members", []
        ):
            raise PermissionError("Team access required")


def _personal(team):
    if team is not None:
        raise PermissionError("Personal scope required")


def _intent(body):
    key = body.get("request_id", uuid4().hex)
    if not isinstance(key, str) or not re.fullmatch("[a-f0-9]{32}", key):
        raise ValueError("Invalid request ID")
    return key


def dispatch(app, body):
    """Dispatch a request from the authenticated, trusted workspace host."""
    if not isinstance(body, dict) or "team" not in body:
        raise ValueError("Scope required")
    team = body["team"]
    _scope(app, team)
    action = body.get("action")
    if action in {"pair_code", "devices", "revoke_device"}:
        _personal(team)
        import native

        return native.manage(app, body)
    if action == "result":
        app.guard("goals", team)
        return goals.result(app, body["id"], team=team)
    if action == "admin":
        _personal(team)
        if not app.admin:
            raise PermissionError
        return directory.admin(app, body)
    if action == "bootstrap":
        restrictions = directory.restrictions(app.config, team)
        settings = workspace_policy.settings(app, team)
        scope = app.config if team is None else app.config["teams"][team]
        sources = (
            sorted(
                name
                for name, feed in scope.get("feeds", {}).items()
                if feed.get("knowledge", True)
                and not restrictions.get(name, {}).get("blocked")
            )
            if "read" in settings["enabled"]
            else []
        )
        return {
            "person": app.person,
            "admin": app.admin,
            "evidence_revision": _evidence_revision(app, team, settings["enabled"]),
            "directory_revision": directory.read(app.config)[1]
            if "directory_file" in app.config
            else None,
            "organization": directory.read(app.config)[0]["organization"]
            if "directory_file" in app.config
            else "",
            "teams": life_policy.member_teams(app.config),
            "limits": limits.get(app.config),
            "zone": app.zone,
            "sources": sources,
            **settings,
        }
    if action == "policy":
        return workspace_policy.update(app, team, body)
    if action in ["chat", "chat_history", "capture", "capture_get"]:
        import dialogue

        return dialogue.dispatch(app, team, body)
    if action == "autonomy":
        import autonomy

        return autonomy.dispatch(app, team, body)
    if action == "personal_insights":
        import personal_insights

        return personal_insights.dispatch(app, team, body)
    if action == "team_insights":
        import team_insights

        return team_insights.dispatch(app, team, body)
    if action == "hybrid":
        return continuity.search(app, team, body["query"])
    if action == "search":
        return app.knowledge(
            {"action": "ask", "query": body["query"], "limit": 10}, team=team
        )["answer"]
    if action == "resolve":
        return app.knowledge(
            {"action": "resolve", "citation": body["citation"]}, team=team
        )["document"]
    if action == "recommend":
        return app.knowledge({"action": "recommend", "limit": 5}, team=team)
    if action == "activity":
        return activity(app, team)
    if action == "neighborhood":
        return app.advanced(
            {
                k: body[k]
                for k in ("action", "node", "filter", "offset", "generation")
                if k in body
            },
            team=team,
        )
    if action in ("graph", "consolidate", "interests"):
        page = {k: body[k] for k in ("after", "generation", "limit") if k in body}
        return app.advanced(
            {"action": "index" if action == "graph" else action, **page}, team=team
        )
    if action == "reason":
        return app.advanced({"action": "reason", "query": body["query"]}, team=team)
    if action == "remember":
        _personal(team)
        key = _intent(body)
        return app.knowledge(
            {
                "action": "remember",
                "key": key,
                "value": body["key"].strip() + "\n" + body["value"],
                "expected": 0,
            },
            request_id=key,
        )
    if action == "occurrence":
        _personal(team)
        app.require("read", "local")
        origin = body["origin"]
        if (
            body["operation"] not in ("Cancel", "Complete")
            or not isinstance(origin, dict)
            or set(origin) != {"series", "index"}
        ):
            raise ValueError("Invalid occurrence")
        operation = _intent(body)
        change = {body["operation"]: origin}
        app.propose(operation, change)
        return {"id": operation, "change": change}
    if action == "life":
        _personal(team)
        with native_projection_window():
            return app.report(weekly=body.get("weekly") is True, allow_partial=True)
    if action == "propose":
        _personal(team)
        operation = _intent(body)
        change = {
            "Create": {
                "title": body["title"],
                "start": body["start"],
                "end": body["end"],
                "repeat": body["repeat"],
                "zone": app.zone,
            }
        }
        app.propose(operation, change)
        return {"id": operation, "change": change}
    if action == "pending":
        _personal(team)
        pending = app.pending()
        if body.get("with_revision") is True:
            pending["approval_revision"] = digest(pending)
        origins = {
            key: change.get("Complete") or change.get("Cancel")
            for key, change in pending["local"].items()
        }
        if any(origins.values()):
            with life_store.edit(app.config) as state:
                entries = state["snapshot"][app.person]["life"]["entries"]
                pending["titles"] = {
                    key: entries[origin["series"]]["title"]
                    for key, origin in origins.items()
                    if origin and origin["series"] in entries
                }
        return pending
    if action == "decide":
        _personal(team)
        app.require("read")
        if type(body.get("approve")) is not bool:
            raise ValueError("Explicit decision required")
        kind, operation, expected = body["kind"], body["id"], body["expected"]
        if kind == "local":
            return app.decide(operation, expected, approve=body["approve"])
        method = {"external": app.decide_write, "extracted": app.decide_extracted}.get(
            kind
        )
        if method is None:
            raise ValueError("Invalid decision kind")
        return method(operation, expected, approve=body["approve"])
    if action == "goals":
        app.guard("goals", team)
        with app.edit("goals", team) as state:
            items = []
            now = time.time()
            goals.prune_results(state, now, limits.get(app.config))
            for key, goal in state.get("goals", {}).items():
                if goal["team"] == team:
                    goals._refresh(goal, now)
                    items.append(
                        dict(
                            goals._view(key, goal),
                            title=goal.get("workspace_title", key[:8]),
                        )
                    )
            return {"items": sorted(items, key=lambda item: item["expires"])}
    if action == "draft":
        import studio

        return studio.draft(app, team, body)
    if action == "submit":
        title = body.get("title")
        goal_id = body.get("request_id", uuid4().hex)
        if not isinstance(goal_id, str) or not re.fullmatch("[a-f0-9]{32}", goal_id):
            raise ValueError("Invalid request ID")
        options = {
            k: body[k]
            for k in ("change", "write", "writes", "budget", "expires", "steps")
            if k in body
        }
        if "steps" in body:
            if body["steps"] is None:
                raise ValueError("Missing workflow steps")
            if body.get("write") is not None:
                _personal(team)
        result = goals.submit(
            app, goal_id, body["query"], team=team, title=title, **options
        )
        return dict(result, title=title.strip() if title is not None else goal_id[:8])
    if action in {"run", "cancel"}:
        operation = body["id"]
        if goals._team(app, goals._identifier(operation)) != team:
            raise PermissionError("Goal scope mismatch")
        if action == "cancel":
            return goals.cancel(app, operation)
        # Compute this while the same feed locks and state transaction
        # that validated the published answer are still held.
        enabled = workspace_policy.settings(app, team)["enabled"]
        return goals.run(
            app,
            operation,
            evidence_revision=lambda state: _evidence_revision(
                app, team, enabled, state
            ),
        )
    if action == "audit":
        return {"items": app.audit_log(team=team, after=body.get("after", 0))}
    raise ValueError("Unknown workspace action")


def neighborhood(result, body):
    edges = result["edges"]
    names = sorted({e[k] for e in edges for k in ("subject", "object")})
    query = body.get("filter", "").casefold()
    matches = [n for n in names if query in n.casefold()]
    node = body.get("node") or next(iter(matches), None)
    offset = body.get("offset", 0)
    if type(offset) is not int or offset < 0:
        raise ValueError
    links = [e for e in edges if node in (e["subject"], e["object"])]
    return {
        "count": len(names),
        "links": len(links),
        "node": node,
        "names": matches[:50],
        "matches": len(matches),
        "edges": links[offset : offset + 16],
        "truncated": result["truncated"],
    }


@lru_cache(maxsize=128)
def _feed_revision(path, key_env, fingerprint):
    # Replacement invalidates the cache. A lease renewal alone must not
    # discard one-shot answers. Include contents even if generation resets.
    payload = sealed.read_feed({"key_env": key_env}, path)
    revision = digest(
        {k: v for k, v in payload.items() if k not in {"cursor", "expires"}}
    )
    return payload["expires"], revision


# A stalled storage read cannot be interrupted from Python. Bound both the
# caller's wait and outstanding reads, without holding a database connection.
_revision_slots = BoundedSemaphore(4)


def _bounded_revision(app, team, enabled, remaining):
    if not _revision_slots.acquire(blocking=False):
        return ""
    try:
        with life_store.edit(app.config) as current:
            revisions = dict(current.get("scope_revisions", {}))
        result = Queue(maxsize=1)

        def read():
            try:
                result.put(
                    _evidence_revision(
                        app, team, enabled, {"scope_revisions": revisions}
                    )
                )
            except Exception as exc:
                result.put(exc)
            finally:
                _revision_slots.release()

        Thread(target=read, daemon=True).start()
    except BaseException:
        _revision_slots.release()
        raise
    try:
        value = result.get(timeout=min(2, remaining))
    except Empty:
        return ""
    if isinstance(value, Exception):
        raise value
    scope = app.scope(team)
    with life_store.edit(app.config) as current:
        if current.get("scope_revisions", {}).get(scope, 0) != revisions.get(scope, 0):
            return ""
    return value


def _evidence_revision(app, team, enabled, state=None):
    """Invalidate live results independently of graph and offline grants."""
    if "read" not in enabled:
        return None
    if state is None:
        remaining = projection_remaining()
        profile = app.config if team is None else app.config["teams"][team]
        if profile.get("feeds"):
            if remaining is not None:
                return _bounded_revision(app, team, enabled, remaining)
            # Repeated unknown versions must never compare equal in browser polls.
            return _bounded_revision(app, team, enabled, 2) or uuid4().hex
        with life_store.edit(app.config) as current:
            return _evidence_revision(app, team, enabled, current)
    profile = app.config if team is None else app.config["teams"][team]
    stamp = state.get("scope_revisions", {}).get(app.scope(team), 0)
    rules = directory.restrictions(app.config, team)
    sources = {}
    for name, feed in profile.get("feeds", {}).items():
        rule = rules.get(name, {})
        if rule.get("blocked") or not feed.get("knowledge", True):
            continue
        try:
            path = Path(feed["path"])
            stat = path.stat()
            version = (
                stat.st_dev,
                stat.st_ino,
                stat.st_size,
                stat.st_mtime_ns,
                stat.st_ctime_ns,
            )
            fingerprint = (version, hashlib.sha256(sealed.key(feed)).digest())
            expires, revision = _feed_revision(path, feed["key_env"], fingerprint)
            if expires > time.time():
                sources[name] = [revision, rule.get("documents", [])]
        except (KeyError, OSError, ValueError, TypeError):
            # Missing, unreadable and expired feeds invalidate prior views.
            continue
    return digest([app.person, app.scope(team), stamp, sources])


def activity(app, team):
    enabled = workspace_policy.settings(app, team)["enabled"]
    updates = {}
    research = {}
    with life_store.edit(app.config) as state:
        if "goals" in enabled:
            research = {
                key: [plan["revision"], plan["spent"], plan["status"]]
                for key, plan in state.get("autonomy", {})
                .get(app.scope(team), {})
                .items()
            }
            for key, goal in state.get("goals", {}).items():
                if goal["team"] == team:
                    updates[key] = [goal["state"], goal["spent"]]
    approvals = None
    if team is None and "read" in enabled:
        visible = app.pending(polling=True)
        approvals = sum(len(visible[k]) for k in ("local", "external", "extracted"))
    return {
        "revision": directory.read(app.config)[1]
        if "directory_file" in app.config
        else None,
        "evidence_revision": _evidence_revision(app, team, enabled),
        "goals": updates,
        "research": research,
        "approvals": approvals,
        "pending_incomplete": approvals is not None and visible.get("incomplete", False),
        "approval_revision": digest(visible) if approvals is not None else None,
        "notify": "notify" in enabled,
        "permissions": enabled,
    }
