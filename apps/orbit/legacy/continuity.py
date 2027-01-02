"""Scoped offline projections, hybrid retrieval and conservative three-way merges."""

import hashlib
import math
import re
from collections import Counter

from life import digest


def merge(base, local, remote):
    if local == remote or local == base:
        return remote
    if remote == base:
        return local
    lines = [text.splitlines(keepends=True) for text in (base, local, remote)]
    if len({len(row) for row in lines}) != 1:
        raise FileExistsError("Line structure changed")
    result = []
    for old, ours, theirs in zip(*lines, strict=True):
        if ours != old and theirs != old and ours != theirs:
            raise FileExistsError("Overlapping changes")
        result.append(theirs if ours == old else ours)
    text = "".join(result)
    if len(text) > 4096:
        raise FileExistsError("Merged draft too long")
    return text


def tokens(text):
    return re.findall(r"\w+", text.casefold())


def embedding(text, aliases, vocabulary):
    # Random indexing gives each term a stable sparse basis shared by all devices.
    if vocabulary:
        weights = Counter(aliases.get(t, t) for t in tokens(text))
        vectors = [
            (vocabulary[t], min(n, 4)) for t, n in weights.items() if t in vocabulary
        ]
        return normalize(
            [
                sum(v[i] * n for v, n in vectors)
                for i in range(len(next(iter(vocabulary.values()))))
            ]
        )
    vector = [0] * 128
    for word, count in Counter(tokens(text)).items():
        key = aliases.get(word, word)
        raw = hashlib.sha256(key.encode()).digest()
        for i in range(0, 8, 2):
            vector[raw[i] % 128] += (1 if raw[i + 1] & 1 else -1) * min(count, 4)
    return normalize(vector)


def normalize(values):
    norm = math.hypot(*values) or 1
    return [round(value / norm, 6) for value in values]


def model(cfg):
    from pathlib import Path

    if "embedding_file" not in cfg:
        return {}
    vectors = {}
    with Path(cfg["embedding_file"]).open(encoding="utf-8") as stream:
        count, dimensions = map(int, next(stream, "").split())
        if not 1 <= dimensions <= 2048 or count < 1:
            raise ValueError("Invalid vector dimensions")
        for line in stream:
            word, *raw = line.split()
            values = list(map(float, raw))
            if (
                word in vectors
                or len(values) != dimensions
                or not 0 < math.hypot(*values) < math.inf
            ):
                raise ValueError("Invalid vocabulary")
            vectors[word] = normalize(values)
    if len(vectors) != count:
        raise ValueError("Incomplete vocabulary")
    return vectors


def documents(app, team, vocabulary=None, *, projection_feeds=None):
    from native import _corpus

    cfg = app.config if team is None else app.config["teams"][team]
    if vocabulary is None:
        vocabulary = model(cfg)
    aliases = cfg.get("search_aliases", {})
    offset, stamp = 0, ""
    while True:
        page = _corpus(
            app,
            team,
            {"offset": offset, "stamp": stamp},
            projection_feeds=projection_feeds,
        )
        stamp = page["stamp"]
        for doc in page["documents"]:
            doc["vector"] = embedding(
                doc["title"] + " " + doc["text"], aliases, vocabulary
            )
            yield doc
        offset = page["next"]
        if offset is None:
            return


def search(app, team, query):
    if not isinstance(query, str) or not query.strip() or len(query) > 4096:
        raise ValueError("Invalid query")
    cfg = app.config if team is None else app.config["teams"][team]
    terms = set(tokens(query))
    if not terms:
        return {"items": []}
    vocabulary = model(cfg)
    docs = list(documents(app, team, vocabulary))
    base = embedding(query, cfg.get("search_aliases", {}), vocabulary)

    def lexical(doc):
        words = set(tokens(doc["title"] + " " + doc["text"]))
        return len(terms & words) / len(terms)

    matches = [doc["vector"] for doc in docs if lexical(doc) == 1]
    context = (
        normalize([sum(axis) for axis in zip(*matches, strict=True)])
        if matches
        else [0] * len(base)
    )
    vector = normalize([x + y for x, y in zip(base, context, strict=True)])
    ranked = []
    for doc in docs:
        similarity = sum(x * y for x, y in zip(vector, doc.pop("vector"), strict=True))
        score = lexical(doc) + similarity
        if score >= 0.25:
            ranked.append({**doc, "score": round(score, 5)})
    return {"items": sorted(ranked, key=lambda r: (-r["score"], r["id"]))[:20]}


def changes(device, scope, cursor, rows):
    if not isinstance(cursor, str) or len(cursor) > 64:
        raise ValueError("Invalid cursor")
    manifests = device.setdefault("corpora", {})
    previous = manifests.pop(scope, None)
    reset = not previous or previous["cursor"] != cursor
    before = {} if reset else previous["hashes"]
    hashes = {k: digest(v) for k, v in rows.items()}
    version = digest([device["digest"], scope, hashes])
    if len(manifests) >= 16:
        del manifests[next(iter(manifests))]
    manifests[scope] = {"cursor": version, "hashes": hashes}
    return {
        "reset": reset,
        "cursor": version,
        "deleted": sorted(before.keys() - hashes.keys()),
        "upserts": [v for k, v in rows.items() if hashes[k] != before.get(k)],
    }
