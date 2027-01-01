"""Revalidate scoped projections without holding the personal state lock during inference."""

import json
import re
import time
from collections import defaultdict

import claims
import graph_store
import life_policy
import life_store
import reasoner
from life import digest

REQUIRED = {
    "index": {"index", "graph", "resolve"},
    "neighborhood": {"index", "graph", "resolve"},
    "reason": {"reason", "index", "graph", "resolve", "ask"},
    "consolidate": {"consolidate", "index", "graph", "resolve"},
    "interests": {"learn", "index", "graph", "resolve"},
    "reset_learning": {"learn"},
}


def _decay(entry, now):
    return entry["score"] * 0.5 ** (max(0, now - entry["at"]) / (30 * 86400))


def observe(state, scope, citation):
    signals = state.setdefault("interest", {}).setdefault(scope, {})
    key = digest(
        {k: citation.get(k) for k in ("id", "scope", "source", "version", "locator")}
    )
    now = int(time.time())
    prior = signals.get(key, {"at": now, "score": 0})
    if key not in signals and len(signals) >= 4096:
        del signals[min(signals, key=lambda k: signals[k]["at"])]
    signals[key] = {"at": now, "score": min(10, 1 + _decay(prior, now))}


def _policy(app, team, action):
    enabled = life_policy.enabled(app.config, team)
    if not REQUIRED[action] <= enabled:
        raise PermissionError("Advanced feature disabled")
    return enabled


def _weights(signals, edges, feedback, now, names=None, continued=False):
    weights = defaultdict(float)
    seen = set()
    for index, (edge, weight) in enumerate(zip(edges, feedback, strict=True)):
        key = digest(edge["citation"])
        if index == 0 and continued:
            seen.add((key, names[index]))
            continue
        prior = signals.get(key)
        score = weight * 12 if weight else _decay(prior, now) if prior else 0
        endpoints = (
            [names[index]]
            if names is not None
            else [edge["subject"].casefold(), edge["object"].casefold()]
        )
        for name in endpoints:
            if score and (key, name) not in seen:
                weights[name] += score
                seen.add((key, name))
    return dict(weights)


def _consolidate(edges):
    facts = {}
    for i, edge in enumerate(edges):
        triple = {k: edge[k] for k in ("subject", "predicate", "object")}
        key = tuple(v.casefold() for v in triple.values())
        record = facts.setdefault(key, {**triple, "evidence": [], "sources": {}})
        record["evidence"].append(i)
        citation = edge["citation"]
        record["sources"][digest(citation)] = citation
    for record in facts.values():
        record["sources"] = list(record["sources"].values())
        record["corroborated"] = len(record["sources"]) > 1
    return list(facts.values())


def _run(app, request, team, scope, action):
    enabled = _policy(app, team, action)
    if action == "reset_learning":
        with app.edit("learn", team) as state:
            state.get("interest", {}).pop(scope, None)
        return {"reset": True}
    ai = app.model_config(team)

    def fetch(state, offset=0, limit=0, proofs=()):
        if _policy(app, team, action) != enabled or app.model_config(team) != ai:
            raise PermissionError("Policy changed")
        response = app._host(
            state,
            "knowledge",
            team=team,
            denied=sorted(life_policy.KNOWLEDGE - enabled),
            request={
                "action": "corpus_page",
                "offset": offset,
                "limit": limit,
                "proofs": proofs,
            },
        )
        if "error" in response:
            raise ValueError("Evidence no longer valid")
        return response["ok"]["corpus_page"]

    with life_store.edit(app.config) as state:
        # Drop the old embedded projection on first use, including stale scopes.
        state.pop("graphs", None)
        manifest = fetch(state)
        signals = state.get("interest", {}).get(scope, {}) if "learn" in enabled else {}
    stamp = digest([manifest["stamp"], ai, 3])

    scored_at = int(time.time())

    def interest_token(generation, after):
        snapshot = digest([scope, generation, after, signals, scored_at])
        return f"{generation}:{scored_at}:{snapshot}"

    def checked(state, offset=0, limit=0, proofs=()):
        result = fetch(state, offset, limit, proofs)
        if result["stamp"] != manifest["stamp"]:
            raise ValueError("Inputs changed before publication")
        return result["documents"]

    def batches():
        previous = []
        for pos in range(0, manifest["total"], 200):
            with life_store.edit(app.config) as state:
                docs = checked(state, pos, 200, previous)
            previous = []
            for start in range(0, len(docs), 20):
                if _policy(app, team, action) != enabled:
                    raise PermissionError("Policy changed")
                if ai and start:
                    with life_store.edit(app.config) as state:
                        checked(state)
                chunk = docs[start : start + 20]
                edges = claims.extract(ai, chunk)
                previous.extend(edges)
                yield (
                    edges,
                    len(edges) >= 200
                    or any(len(d[k]) > 16000 for d in chunk for k in ("title", "text")),
                )
        with life_store.edit(app.config) as state:
            checked(state, proofs=previous)

    def lookup():
        if action == "neighborhood":
            if request.get("offset") and not request.get("generation"):
                raise ValueError("Continuation requires a generation")
            return graph_store.page(app.config, scope, stamp, request, versioned=True)
        if action == "reason" or (action == "consolidate" and "query" in request):
            return graph_store.reachable(
                app.config, scope, stamp, request["query"], request.get("hops", 4)
            )
        after = request.get("after")
        generation = request.get("generation")
        if after is not None and not generation:
            raise ValueError("Continuation requires a generation")
        options = {"generation": generation, "limit": request.get("limit", 200)}
        if action == "index":
            return graph_store.edge_page(
                app.config, scope, stamp, 0 if after is None else after, **options
            )
        if action == "consolidate":
            return graph_store.group_page(
                app.config, scope, stamp, "facts", after, **options
            )
        # Local observations can change without replacing the graph. Pin
        # both the observation set and the decay clock to this continuation.
        nonlocal scored_at
        if generation is not None:
            match = isinstance(generation, str) and re.fullmatch(
                r"([0-9a-f]{64}):([0-9]{1,19}):[0-9a-f]{64}", generation
            )
            if not match:
                raise ValueError("Invalid interest generation")
            options["generation"], scored_at = match[1], int(match[2])
            if generation != interest_token(options["generation"], after):
                raise FileExistsError("Interest snapshot changed")
        page = graph_store.group_page(
            app.config, scope, stamp, "names", after, **options
        )
        if page is not None:
            page["generation"] = interest_token(page["generation"], page["next_after"])
        return page

    projection = None if request.get("refresh") else lookup()
    cached = projection is not None
    if not cached:
        if request.get("generation") is not None:
            raise FileExistsError("Graph changed")
        graph_store.replace(app.config, scope, stamp, batches())
        projection = lookup()
        if projection is None:
            raise ValueError("Concurrent graph change")
    edges = projection["edges"]
    if action == "neighborhood":
        with app.edit("index", team) as state:
            checked(state, proofs=edges)
        return projection
    if action in ("reason", "interests"):
        with life_store.edit(app.config) as state:
            response = fetch(state, proofs=edges)
            if response["stamp"] != manifest["stamp"]:
                raise ValueError("Inputs changed before scoring")
        weights = _weights(
            signals,
            edges,
            response["proof_weights"],
            scored_at,
            projection.get("names"),
            projection.get("continued", False),
        )
    if action == "reason":
        query = request["query"]
        result = reasoner.reason(
            ai, edges, query, hops=request.get("hops", 4), weights=weights
        )
    elif action == "consolidate":
        memories = _consolidate(edges)
        if "groups" in projection:
            for memory in memories:
                group = projection["groups"][memory["evidence"][0]]
                memory["corroborated"] = group in projection["corroborated"]
        result = {"memories": memories, "evidence": edges}
    elif action == "interests":
        result = {"weights": weights}
    else:
        result = {"edges": edges, "cached": cached, "documents": manifest["total"]}
    with app.edit(action, team) as state:
        checked(state, proofs=edges)
        if (
            action == "interests"
            and state.get("interest", {}).get(scope, {}) != signals
        ):
            raise FileExistsError("Interest snapshot changed")
        result["truncated"] = projection["truncated"] or result.get("truncated", False)
        if "next_after" in projection:
            result.update(
                generation=projection["generation"],
                next_after=projection["next_after"],
                source_truncated=projection["truncated"],
            )
            result["truncated"] |= projection["next_after"] is not None
    return result


def execute(app, request, team):
    scope = app.scope(team)
    action = request.get("action")
    if action not in REQUIRED:
        raise ValueError("Unknown advanced action")
    try:
        return _run(app, request, team, scope, action)
    except (
        PermissionError,
        ValueError,
        KeyError,
        TypeError,
        OSError,
        RuntimeError,
    ) as error:
        with app.edit(
            action, team, "denied" if isinstance(error, PermissionError) else "failed"
        ) as state:
            state.get("graphs", {}).pop(scope, None)
        raise


def pages(app, action="index", *, team=None, limit=200):
    """Yield reauthorized batches. Discard the export if a continuation fails."""
    if action not in ("index", "consolidate", "interests"):
        raise ValueError("Not a paged graph action")
    request = {"action": action, "limit": limit}
    while True:
        page = app.advanced(request, team=team)
        yield page
        if page["next_after"] is None:
            return
        request.update(after=page["next_after"], generation=page["generation"])


def stream(app, action="index", *, team=None, limit=200):
    """Emit ordered records with one accumulator for the current group."""
    current = summary = last_source = None
    for page in pages(app, action, team=team, limit=limit):
        if action == "index":
            for edge in page["edges"]:
                yield {"type": "edge", "edge": edge}
        elif action == "interests":
            for name, weight in page["weights"].items():
                if current != name:
                    if summary is not None:
                        yield summary
                    current = name
                    summary = {"type": "interest", "name": name, "weight": 0}
                summary["weight"] += weight
        else:
            for fragment in page["memories"]:
                triple = {k: fragment[k] for k in ("subject", "predicate", "object")}
                key = tuple(value.casefold() for value in triple.values())
                if current != key:
                    if summary is not None:
                        yield summary
                    current, last_source = key, None
                    summary = {
                        "type": "memory",
                        **triple,
                        "source_count": 0,
                        "evidence_count": 0,
                        "corroborated": fragment["corroborated"],
                    }
                for index in fragment["evidence"]:
                    edge = page["evidence"][index]
                    source = edge["citation"]
                    new_source = source != last_source
                    summary["source_count"] += int(new_source)
                    summary["evidence_count"] += 1
                    last_source = source
                    yield {"type": "evidence", "edge": edge, "new_source": new_source}
    if summary is not None:
        yield summary
    yield {"type": "end", "source_truncated": page["source_truncated"]}


def ndjson(app, action="index", *, team=None, limit=200):
    """Encode each record separately so the consumer controls the read rate."""
    for record in stream(app, action, team=team, limit=limit):
        yield (json.dumps(record, ensure_ascii=False, allow_nan=False) + "\n").encode()
