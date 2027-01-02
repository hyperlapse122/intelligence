"""Trusted host dispatch for the local workspace.

The caller authenticates the person and restricts decision calls to human input.
"""

import re
import time
from uuid import uuid4

import continuity
import directory
import goals
import life_store
import limits
import workspace_policy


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
        teams = [
            name
            for name, profile in app.config.get("teams", {}).items()
            if isinstance(profile, dict) and app.person in profile.get("members", [])
        ]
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
            "directory_revision": directory.read(app.config)[1]
            if "directory_file" in app.config
            else None,
            "organization": directory.read(app.config)[0]["organization"]
            if "directory_file" in app.config
            else "",
            "teams": sorted(teams),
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
        return app.knowledge(
            {
                "action": "remember",
                "key": uuid4().hex,
                "value": body["key"].strip() + "\n" + body["value"],
                "expected": 0,
            }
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
        operation = uuid4().hex
        change = {body["operation"]: origin}
        app.propose(operation, change)
        return {"id": operation, "change": change}
    if action == "life":
        _personal(team)
        return app.report(weekly=body.get("weekly") is True)
    if action == "propose":
        _personal(team)
        operation = uuid4().hex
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
            app.require("local")
            with app.edit("decide") as state:
                pending = app._host(state, "pending")
                if operation not in pending or pending[operation] != expected:
                    raise FileExistsError("Proposal changed")
                if body["approve"]:
                    return app._host(state, "approve", id=operation, change=expected)
                return app._host(state, "reject", id=operation)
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
            write = body.get("write")
            if write is not None:
                _personal(team)
                import life_writes

                if (
                    not isinstance(write, dict)
                    or not isinstance(write.get("name"), str)
                    or not isinstance(write.get("action"), dict)
                ):
                    raise ValueError("Invalid target")
                life_writes.validate(app._target(write["name"]), write["action"])
        result = goals.submit(
            app, goal_id, body["query"], team=team, title=title, **options
        )
        return dict(result, title=title.strip() if title is not None else goal_id[:8])
    if action in {"run", "cancel"}:
        operation = body["id"]
        if goals._team(app, goals._identifier(operation)) != team:
            raise PermissionError("Goal scope mismatch")
        return (goals.run if action == "run" else goals.cancel)(app, operation)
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
            proposals = (
                state["snapshot"]
                .get(app.person, {})
                .get("life", {})
                .get("proposals", {})
            )
            approvals = sum(p["decision"] == "Pending" for p in proposals.values())
            if "external" in enabled:
                approvals += sum(
                    v["status"] == "pending"
                    for k, v in state["jobs"].items()
                    if k.startswith("write:")
                )
    return {
        "revision": directory.read(app.config)[1]
        if "directory_file" in app.config
        else None,
        "goals": updates,
        "research": research,
        "approvals": approvals,
        "notify": "notify" in enabled,
        "permissions": enabled,
    }
