"""Scoped encrypted graph projections. Authorization is the caller's responsibility."""

import bisect
import hashlib
import hmac
import json
import re
import threading
from collections import OrderedDict
from contextlib import nullcontext

import life_store
import psycopg
import reasoner
from sealed import seal, unseal


def _encode(value):
    return json.dumps(
        value, ensure_ascii=False, separators=(",", ":"), allow_nan=False
    ).encode()


def _token(secret, *parts):
    return hmac.digest(secret, _encode(["intelligence/graph/v1", *parts]), "sha256")


def _aad(person, scope, stamp, kind, identifier):
    return _encode(["intelligence/graph/v1", person, scope, stamp, kind, identifier])


def _context(config, scope, stamp):
    person, secret, dsn = life_store._context(config)
    if (
        not isinstance(scope, str)
        or not scope
        or not isinstance(stamp, str)
        or not stamp
    ):
        raise ValueError("Invalid graph scope or stamp")
    return (
        person,
        secret,
        dsn,
        _token(secret, person, scope),
        _token(secret, person, scope, stamp),
    )


def _initialize(db):
    with db.transaction():
        db.execute("SELECT pg_advisory_xact_lock(192874, 3)")
        db.execute("""CREATE TABLE IF NOT EXISTS intelligence_graph_heads (
            scope bytea PRIMARY KEY, stamp bytea NOT NULL, metadata bytea NOT NULL)""")
        db.execute("""CREATE TABLE IF NOT EXISTS intelligence_graph_names (
            scope bytea NOT NULL REFERENCES intelligence_graph_heads ON DELETE CASCADE,
            token bytea NOT NULL, record bytea NOT NULL, PRIMARY KEY(scope, token))""")
        db.execute("""CREATE TABLE IF NOT EXISTS intelligence_graph_edges (
            scope bytea NOT NULL REFERENCES intelligence_graph_heads ON DELETE CASCADE,
            ordinal bigint NOT NULL, record bytea NOT NULL, PRIMARY KEY(scope, ordinal))""")
        db.execute("""CREATE TABLE IF NOT EXISTS intelligence_graph_links (
            scope bytea NOT NULL, token bytea NOT NULL, ordinal bigint NOT NULL,
            PRIMARY KEY(scope, token, ordinal), FOREIGN KEY(scope, ordinal)
            REFERENCES intelligence_graph_edges ON DELETE CASCADE)""")
        db.execute("""CREATE TABLE IF NOT EXISTS intelligence_graph_groups_v2 (
            scope bytea NOT NULL, kind text NOT NULL, token bytea NOT NULL, citation bytea NOT NULL,
            ordinal bigint NOT NULL, PRIMARY KEY(scope, kind, token, citation, ordinal),
            FOREIGN KEY(scope, ordinal) REFERENCES intelligence_graph_edges ON DELETE CASCADE)""")


def replace(config, scope, stamp, batches):
    person, secret, dsn, tag, version = _context(config, scope, stamp)
    with psycopg.connect(dsn, autocommit=True) as db:
        _initialize(db)
        with db.transaction():
            db.execute(
                "SELECT pg_advisory_xact_lock(hashtextextended(%s, 0))",
                ("graph:" + tag.hex(),),
            )
            db.execute("DELETE FROM intelligence_graph_heads WHERE scope = %s", (tag,))
            db.execute(
                "INSERT INTO intelligence_graph_heads VALUES (%s, %s, %s)",
                (
                    tag,
                    version,
                    seal(
                        _encode(False),
                        secret,
                        _aad(person, scope, stamp, "metadata", 0),
                    ),
                ),
            )
            ordinal = 0
            truncated = False
            # Bound queued statements independently of input batch size.
            # Sync drains replies without committing the replacement.
            with (
                db.pipeline() if psycopg.Pipeline.is_supported() else nullcontext()
            ) as pipeline:
                for edges, batch_truncated in batches:
                    truncated |= bool(batch_truncated)
                    for edge in edges:
                        ordinal += 1
                        db.execute(
                            "INSERT INTO intelligence_graph_edges VALUES (%s, %s, %s)",
                            (
                                tag,
                                ordinal,
                                seal(
                                    _encode(edge),
                                    secret,
                                    _aad(person, scope, stamp, "edge", ordinal),
                                ),
                            ),
                        )
                        fact = [
                            edge[k].casefold()
                            for k in ("subject", "predicate", "object")
                        ]
                        groups = [("facts", fact)] + [
                            ("names", name)
                            for name in {
                                edge["subject"].casefold(),
                                edge["object"].casefold(),
                            }
                        ]
                        for kind, value in groups:
                            db.execute(
                                "INSERT INTO intelligence_graph_groups_v2 VALUES (%s, %s, %s, %s, %s)",
                                (
                                    tag,
                                    kind,
                                    _token(secret, person, scope, "group", kind, value),
                                    _token(
                                        secret,
                                        person,
                                        scope,
                                        "citation",
                                        edge.get("citation"),
                                    ),
                                    ordinal,
                                ),
                            )
                        for name in {edge["subject"], edge["object"]}:
                            token = _token(secret, person, scope, "name", name)
                            db.execute(
                                "INSERT INTO intelligence_graph_names VALUES (%s, %s, %s) ON CONFLICT DO NOTHING",
                                (
                                    tag,
                                    token,
                                    seal(
                                        _encode(name),
                                        secret,
                                        _aad(person, scope, stamp, "name", token.hex()),
                                    ),
                                ),
                            )
                            db.execute(
                                "INSERT INTO intelligence_graph_links VALUES (%s, %s, %s)",
                                (tag, token, ordinal),
                            )
                        if pipeline is not None and ordinal % 128 == 0:
                            pipeline.sync()
            db.execute(
                "UPDATE intelligence_graph_heads SET metadata = %s WHERE scope = %s",
                (
                    seal(
                        _encode(truncated),
                        secret,
                        _aad(person, scope, stamp, "metadata", 0),
                    ),
                    tag,
                ),
            )


# Keep only bounded encrypted results. Always read and authenticate the
# current head inside the page transaction before consulting this cache.
_summaries = OrderedDict()
_summary_lock = threading.Lock()


def _name_summary(db, tag, person, scope, stamp, secret, generation, query):
    key = _token(secret, tag.hex(), stamp, generation, query)
    aad = _aad(person, scope, stamp, "summary", key.hex())
    with _summary_lock:
        cached = _summaries.get(key)
        if cached is not None:
            _summaries.move_to_end(key)
    if cached is not None:
        return json.loads(unseal(cached, secret, aad))
    count = matches = 0
    smallest = []
    with db.cursor(name="graph_names") as cur:
        cur.execute(
            "SELECT token, record FROM intelligence_graph_names WHERE scope = %s",
            (tag,),
        )
        for token, record in cur:
            name = json.loads(
                unseal(
                    record,
                    secret,
                    _aad(person, scope, stamp, "name", token.hex()),
                )
            )
            count += 1
            if query in name.casefold():
                matches += 1
                if len(smallest) < 50 or name < smallest[-1]:
                    bisect.insort(smallest, name)
                    if len(smallest) > 50:
                        smallest.pop()
    result = count, matches, smallest
    data = _encode(result)
    if len(data) <= 65536:
        sealed = seal(data, secret, aad)
        with _summary_lock:
            _summaries[key] = sealed
            if len(_summaries) > 32:
                _summaries.popitem(last=False)
    return result


def page(config, scope, stamp, body, *, versioned=False):
    person, secret, dsn, tag, version = _context(config, scope, stamp)
    offset = body.get("offset", 0)
    if type(offset) is not int or not 0 <= offset <= 2**63 - 1:
        raise ValueError
    search = body.get("filter")
    node = body.get("node")
    if (search is not None and not isinstance(search, str)) or (
        node is not None and not isinstance(node, str)
    ):
        raise ValueError("Invalid graph filter or node")
    query = (search or "").casefold()
    with psycopg.connect(dsn, autocommit=True) as db:
        _initialize(db)
        with db.transaction():
            db.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            head = db.execute(
                "SELECT stamp, metadata FROM intelligence_graph_heads WHERE scope = %s",
                (tag,),
            ).fetchone()
            if not head or head[0] != version:
                return None
            truncated = json.loads(
                unseal(head[1], secret, _aad(person, scope, stamp, "metadata", 0))
            )
            generation = hashlib.sha256(head[1]).hexdigest()
            if body.get("generation") not in (None, generation):
                raise FileExistsError("Graph generation changed")
            count, matches, smallest = _name_summary(
                db, tag, person, scope, stamp, secret, generation, query
            )
            node = node or next(iter(smallest), None)
            token = (
                _token(secret, person, scope, "name", node) if node is not None else b""
            )
            links = db.execute(
                "SELECT count(*) FROM intelligence_graph_links WHERE scope = %s AND token = %s",
                (tag, token),
            ).fetchone()[0]
            rows = db.execute(
                """SELECT e.ordinal, e.record FROM intelligence_graph_links l
                JOIN intelligence_graph_edges e ON e.scope = l.scope AND e.ordinal = l.ordinal
                WHERE l.scope = %s AND l.token = %s ORDER BY l.ordinal OFFSET %s LIMIT 16""",
                (tag, token, offset),
            ).fetchall()
            edges = [
                json.loads(
                    unseal(record, secret, _aad(person, scope, stamp, "edge", ordinal))
                )
                for ordinal, record in rows
            ]
            return {
                **({"generation": generation} if versioned else {}),
                "count": count,
                "links": links,
                "node": node,
                "names": smallest,
                "matches": matches,
                "edges": edges,
                "truncated": truncated,
            }


_MAX_PAGE_BYTES = 2 * 1024 * 1024


def group_token(config, scope, kind, value):
    person, secret, _, _, _ = _context(config, scope, "group")
    if kind == "names":
        if not isinstance(value, str) or value != value.casefold():
            raise ValueError("Invalid group name")
    elif kind == "facts":
        if (
            not isinstance(value, list)
            or len(value) != 3
            or any(not isinstance(v, str) or v != v.casefold() for v in value)
        ):
            raise ValueError("Invalid group fact")
    else:
        raise ValueError("Invalid group kind")
    return _token(secret, person, scope, "group", kind, value).hex()


def edge_page(config, scope, stamp, after=0, generation=None, limit=200):
    if type(after) is not int or not 0 <= after <= 2**63 - 1:
        raise ValueError("Invalid graph cursor")
    return _bounded_page(config, scope, stamp, None, after, generation, limit)


def group_page(config, scope, stamp, kind, after=None, generation=None, limit=200):
    if kind not in ("facts", "names"):
        raise ValueError("Invalid group kind")
    if after is None:
        cursor = (bytes(0), bytes(0), 0)
    elif isinstance(after, str) and re.fullmatch(
        r"[0-9a-f]{64}:[0-9a-f]{64}:[0-9]{1,19}", after
    ):
        token, citation, ordinal = after.split(":")
        cursor = (bytes.fromhex(token), bytes.fromhex(citation), int(ordinal))
        if not 0 < cursor[2] <= 2**63 - 1:
            raise ValueError("Invalid graph cursor")
    else:
        raise ValueError("Invalid graph cursor")
    return _bounded_page(config, scope, stamp, kind, cursor, generation, limit)


def _bounded_page(config, scope, stamp, kind, after, generation, limit):
    if type(limit) is not int or not 1 <= limit <= 200:
        raise ValueError("Invalid graph page size")
    if generation is not None and (
        not isinstance(generation, str) or not re.fullmatch(r"[0-9a-f]{64}", generation)
    ):
        raise ValueError("Invalid graph generation")
    if (after != 0 and after != (bytes(0), bytes(0), 0)) and generation is None:
        raise ValueError("Graph continuation requires a generation")
    person, secret, dsn, tag, version = _context(config, scope, stamp)
    with psycopg.connect(dsn, autocommit=True) as db:
        _initialize(db)
        with db.transaction():
            db.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            head = db.execute(
                "SELECT stamp, metadata FROM intelligence_graph_heads WHERE scope = %s",
                (tag,),
            ).fetchone()
            if not head or head[0] != version:
                return None
            actual = hashlib.sha256(head[1]).hexdigest()
            if generation is not None and generation != actual:
                raise FileExistsError("Graph generation changed")
            truncated = json.loads(
                unseal(head[1], secret, _aad(person, scope, stamp, "metadata", 0))
            )
            edges, ordinals, groups, names, citations = [], [], [], [], []
            size = 0
            next_after = None
            with db.cursor(name="bounded_graph_page") as rows:
                # Batch ordinary records within 2 MiB. Retrieve large records
                # individually from the same repeatable-read snapshot.
                rows.itersize = 32
                if kind is None:
                    rows.execute(
                        "SELECT ordinal, CASE WHEN octet_length(record) <= 65536 THEN record END FROM intelligence_graph_edges WHERE scope=%s AND ordinal>%s ORDER BY ordinal LIMIT %s",
                        (tag, after, limit + 1),
                    )
                else:
                    rows.execute(
                        """SELECT g.token, g.citation, e.ordinal, CASE WHEN octet_length(e.record) <= 65536 THEN e.record END FROM intelligence_graph_groups_v2 g
                        JOIN intelligence_graph_edges e ON e.scope=g.scope AND e.ordinal=g.ordinal
                        WHERE g.scope=%s AND g.kind=%s AND (g.token,g.citation,g.ordinal)>(%s,%s,%s)
                        ORDER BY g.token,g.citation,g.ordinal LIMIT %s""",
                        (tag, kind, *after, limit + 1),
                    )
                for row in rows:
                    token, citation, ordinal, record = (
                        (None, None, *row) if kind is None else row
                    )
                    if record is None and len(edges) < limit:
                        record = db.execute(
                            "SELECT CASE WHEN octet_length(record) <= 2097184 THEN record END "
                            "FROM intelligence_graph_edges WHERE scope=%s AND ordinal=%s",
                            (tag, ordinal),
                        ).fetchone()[0]
                    if record is None:
                        if not edges:
                            raise ValueError("Graph edge exceeds page byte limit")
                        next_after = (
                            ordinals[-1]
                            if kind is None
                            else groups[-1]
                            + ":"
                            + citations[-1]
                            + ":"
                            + str(ordinals[-1])
                        )
                        break
                    plain = unseal(
                        record, secret, _aad(person, scope, stamp, "edge", ordinal)
                    )
                    if len(plain) > _MAX_PAGE_BYTES:
                        raise ValueError("Graph edge exceeds page byte limit")
                    if len(edges) == limit or size + len(plain) > _MAX_PAGE_BYTES:
                        next_after = (
                            ordinals[-1]
                            if kind is None
                            else groups[-1]
                            + ":"
                            + citations[-1]
                            + ":"
                            + str(ordinals[-1])
                        )
                        break
                    edge = json.loads(plain)
                    edges.append(edge)
                    ordinals.append(ordinal)
                    size += len(plain)
                    if kind:
                        groups.append(token.hex())
                        citations.append(citation.hex())
                        if kind == "names":
                            candidates = {
                                edge["subject"].casefold(),
                                edge["object"].casefold(),
                            }
                            names.append(
                                next(
                                    name
                                    for name in candidates
                                    if _token(
                                        secret, person, scope, "group", kind, name
                                    )
                                    == token
                                )
                            )
            result = {
                "edges": edges,
                "ordinals": ordinals,
                "generation": actual,
                "next_after": next_after,
                "truncated": truncated,
            }
            if kind:
                result["groups"] = groups
            if kind == "facts":
                # A single fact can span pages. Compare the first and last
                # citation keys via the group index, without loading the group.
                result["corroborated"] = {
                    bytes(token).hex()
                    for (token,) in db.execute(
                        """SELECT t FROM unnest(%s::bytea[]) AS tokens(t)
                        WHERE (SELECT citation FROM intelligence_graph_groups_v2
                               WHERE scope=%s AND kind='facts' AND token=t
                               ORDER BY citation ASC LIMIT 1)
                           <> (SELECT citation FROM intelligence_graph_groups_v2
                               WHERE scope=%s AND kind='facts' AND token=t
                               ORDER BY citation DESC LIMIT 1)""",
                        ([bytes.fromhex(g) for g in set(groups)], tag, tag),
                    )
                }
            if kind == "names":
                result["names"] = names
                result["continued"] = bool(
                    groups
                    and after[0].hex() == groups[0]
                    and after[1].hex() == citations[0]
                )
            return result


def reachable(config, scope, stamp, query, hops):
    if not isinstance(query, str) or not query.strip() or len(query) > 4096:
        raise ValueError("Invalid question")
    if type(hops) is not int or not 1 <= hops <= 6:
        raise ValueError("Invalid hop count")
    person, secret, dsn, tag, version = _context(config, scope, stamp)
    with psycopg.connect(dsn, autocommit=True) as db:
        _initialize(db)
        with db.transaction():
            db.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            head = db.execute(
                "SELECT stamp, metadata FROM intelligence_graph_heads WHERE scope = %s",
                (tag,),
            ).fetchone()
            if not head or head[0] != version:
                return None
            truncated = json.loads(
                unseal(head[1], secret, _aad(person, scope, stamp, "metadata", 0))
            )
            # Stream encrypted rows without persisting plaintext normalized names.
            selected = {}
            frontier = set()
            visited = set()
            for depth in range(hops):
                targets = set()
                with db.cursor(name="graph_walk") as rows:
                    rows.itersize = 100
                    rows.execute(
                        "SELECT ordinal, record FROM intelligence_graph_edges WHERE scope = %s ORDER BY ordinal",
                        (tag,),
                    )
                    for ordinal, record in rows:
                        edge = json.loads(
                            unseal(
                                record,
                                secret,
                                _aad(person, scope, stamp, "edge", ordinal),
                            )
                        )
                        name = reasoner._key(edge["subject"])
                        if depth == 0:
                            if not reasoner._mentioned(name, query):
                                continue
                        elif name not in frontier:
                            continue
                        visited.add(name)
                        if not reasoner._predicate(edge["predicate"])[1]:
                            targets.add(reasoner._key(edge["object"]))
                        selected[ordinal] = edge
                        # Never synthesize from an incomplete set of alternatives.
                        if len(selected) >= 1000:
                            return {"edges": [], "truncated": True}
                frontier = targets - visited
                if not frontier:
                    break
            return {
                "edges": [selected[i] for i in sorted(selected)],
                "truncated": truncated,
            }


def discard(config, scope, stamp):
    _, _, dsn, tag, version = _context(config, scope, stamp)
    with psycopg.connect(dsn, autocommit=True) as db:
        _initialize(db)
        db.execute(
            "DELETE FROM intelligence_graph_heads WHERE scope = %s AND stamp = %s",
            (tag, version),
        )


def stats(config, scope):
    _, _, dsn, tag, _ = _context(config, scope, "stats")
    with psycopg.connect(dsn, autocommit=True) as db:
        _initialize(db)
        row = db.execute(
            """SELECT (SELECT count(*) FROM intelligence_graph_names WHERE scope = %s),
            (SELECT count(*) FROM intelligence_graph_edges WHERE scope = %s)
            FROM intelligence_graph_heads WHERE scope = %s""",
            (tag, tag, tag),
        ).fetchone()
        return {"nodes": row[0], "edges": row[1]} if row else {}
