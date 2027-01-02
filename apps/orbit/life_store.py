"""Encrypted personal state with transactional per-person editing."""

import hashlib
import hmac
import json
import os
import re
from contextlib import contextmanager
from contextvars import ContextVar
from datetime import UTC, datetime

import psycopg
from sealed import key, seal, unseal


_request_guard = ContextVar("life_request_guard", default=None)


@contextmanager
def request_guard(check):
    """Bind a request to its current grant without locking across I/O."""
    token = _request_guard.set(check)
    try:
        yield
    finally:
        _request_guard.reset(token)


def _initialize(db):
    with db.transaction():
        db.execute("SELECT pg_advisory_xact_lock(192874, 2)")
        db.execute("""
            CREATE TABLE IF NOT EXISTS intelligence_life_state (
                person text PRIMARY KEY, state bytea NOT NULL
            )
        """)

        db.execute("""
            CREATE TABLE IF NOT EXISTS intelligence_life_audit (
                person text NOT NULL, scope_tag bytea NOT NULL,
                sequence bigint NOT NULL CHECK (sequence > 0), entry bytea NOT NULL,
                PRIMARY KEY (person, scope_tag, sequence)
            )
        """)


def _context(config):
    person = config["person"]
    if not isinstance(person, str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", person):
        raise ValueError("Invalid person ID")
    secret = key(config)
    dsn = os.environ[config["postgres_env"]]
    if not dsn.strip():
        raise ValueError("Empty PostgreSQL connection string")
    return person, secret, dsn


def _scope_tag(secret, person, scope):
    if not isinstance(scope, str) or not scope:
        raise ValueError("Invalid audit scope")
    data = json.dumps(
        ["intelligence/life/audit/scope/v1", person, scope],
        ensure_ascii=False,
        separators=(",", ":"),
    ).encode()
    return hmac.digest(secret, data, "sha256")


def _audit_aad(person, scope, sequence):
    return json.dumps(
        ["intelligence/life/audit/v1", person, scope, sequence],
        ensure_ascii=False,
        separators=(",", ":"),
    ).encode()


def _read_audit(cursor, person, secret, scope, after, limit, include=None):
    tag = _scope_tag(secret, person, scope)
    cursor.execute(
        "SELECT sequence, entry FROM intelligence_life_audit "
        "WHERE person = %s AND scope_tag = %s ORDER BY sequence",
        (person, tag),
    )
    previous = ""
    entries = []
    for expected, (sequence, cipher) in enumerate(cursor, 1):
        if sequence != expected:
            raise ValueError("Audit integrity check failed")
        record = json.loads(unseal(cipher, secret, _audit_aad(person, scope, sequence)))
        if not isinstance(record, dict) or record.get("previous") != previous:
            raise ValueError("Audit integrity check failed")
        entry = {
            name: record[name] for name in ("sequence", "at", "feature", "outcome")
        }
        if (
            sequence > after
            and len(entries) < limit
            and (include is None or include(entry["feature"]))
        ):
            entries.append(entry)
        if record.get("sequence") != sequence:
            raise ValueError("Audit integrity check failed")
        previous = hashlib.sha256(cipher).hexdigest()
    return entries


@contextmanager
def edit(config, *, audit=None):
    person, secret, dsn = _context(config)
    aad = json.dumps(["intelligence/life/v1", person], separators=(",", ":")).encode()
    with psycopg.connect(dsn, autocommit=True) as db:
        _initialize(db)
        with db.transaction():
            # Acquire before reading, including when no row exists yet.
            db.execute(
                "SELECT pg_advisory_xact_lock(hashtextextended(%s, 0))",
                ("life:" + person,),
            )
            row = db.execute(
                "SELECT state FROM intelligence_life_state WHERE person = %s", (person,)
            ).fetchone()
            original = unseal(row[0], secret, aad) if row else None
            state = (
                json.loads(original)
                if row
                else {"snapshot": {}, "jobs": {}, "receipts": {}, "proposals": {}}
            )
            if not isinstance(state, dict):
                raise TypeError("Invalid personal state")
            # Serialize the grant check with revocation and the mutation.
            guard = _request_guard.get()
            if guard is not None:
                guard(state)
            yield state
            raw = json.dumps(state, ensure_ascii=False, allow_nan=False).encode()
            if raw != original:
                db.execute(
                    """
                    INSERT INTO intelligence_life_state (person, state) VALUES (%s, %s)
                    ON CONFLICT (person) DO UPDATE SET state = excluded.state
                    """,
                    (person, seal(raw, secret, aad)),
                )
            if audit is not None:
                if not isinstance(audit, dict) or any(
                    not isinstance(audit.get(name), str) or not audit[name]
                    for name in ("scope", "feature", "outcome")
                ):
                    raise ValueError("Invalid audit record")
                scope = audit["scope"]
                tag = _scope_tag(secret, person, scope)
                last = db.execute(
                    "SELECT sequence, entry FROM intelligence_life_audit "
                    "WHERE person = %s AND scope_tag = %s ORDER BY sequence DESC LIMIT 1",
                    (person, tag),
                ).fetchone()
                sequence = last[0] + 1 if last else 1
                if last:
                    unseal(last[1], secret, _audit_aad(person, scope, last[0]))
                previous = hashlib.sha256(last[1]).hexdigest() if last else ""
                record = {
                    "sequence": sequence,
                    "at": datetime.now(UTC).isoformat(),
                    "feature": audit["feature"],
                    "outcome": audit["outcome"],
                    "previous": previous,
                }
                encoded = json.dumps(
                    record, ensure_ascii=False, allow_nan=False
                ).encode()
                db.execute(
                    "INSERT INTO intelligence_life_audit VALUES (%s, %s, %s, %s)",
                    (
                        person,
                        tag,
                        sequence,
                        seal(encoded, secret, _audit_aad(person, scope, sequence)),
                    ),
                )


def audit_log(config, *, scope, after=0, limit=100, include=None):
    if type(after) is not int or after < 0 or type(limit) is not int or limit < 1:
        raise ValueError("Invalid audit pagination")
    person, secret, dsn = _context(config)
    with psycopg.connect(dsn, autocommit=True) as db:
        _initialize(db)
        # Verify the entire chain, including records outside the requested
        # page, without buffering the entire result set in the client.
        with db.transaction(), db.cursor(name="audit_history") as cursor:
            cursor.itersize = 128
            return _read_audit(cursor, person, secret, scope, after, limit, include)
