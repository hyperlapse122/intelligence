"""Encrypted source snapshots on a dedicated PostgreSQL session."""

import hashlib
import hmac
import json
import os
from contextlib import contextmanager

import psycopg
from sealed import key, seal, unseal


def _encode(value):
    return json.dumps(
        value, sort_keys=True, separators=(",", ":"), allow_nan=False
    ).encode()


def _initialize(db):
    if db.execute("""
        SELECT to_regclass('intelligence_sources') IS NOT NULL
           AND to_regclass('intelligence_items') IS NOT NULL
    """).fetchone()[0]:
        return
    with db.transaction():
        # Serialize first use across sources, including concurrent CREATE TABLE.
        db.execute("SELECT pg_advisory_xact_lock(192874, 1)")
        db.execute("""
            CREATE TABLE IF NOT EXISTS intelligence_sources (
                source text PRIMARY KEY, metadata bytea NOT NULL
            )
        """)
        db.execute("""
            CREATE TABLE IF NOT EXISTS intelligence_items (
                source text REFERENCES intelligence_sources ON DELETE CASCADE,
                token bytea, record bytea NOT NULL, PRIMARY KEY (source, token)
            )
        """)


@contextmanager
def writer(config):
    source = config["source"]
    secret = key(config)
    dsn = os.environ[config["postgres_env"]]
    if not dsn.strip():
        raise ValueError("Empty PostgreSQL connection string")
    with psycopg.connect(dsn, autocommit=True) as db:
        locked = db.execute(
            "SELECT pg_try_advisory_lock(hashtextextended(%s, 0))", (source,)
        ).fetchone()[0]
        if not locked:
            raise RuntimeError("Source already has a writer")
        _initialize(db)
        yield _Store(db, source, secret)
        # Closing the session releases the lock even after a failed transaction.


def _manifest(rows):
    # Fixed-length pairs commit the metadata to the complete ciphertext set.
    digest = hashlib.sha256()
    for token, (_, checksum) in sorted(rows.items()):
        digest.update(token)
        digest.update(checksum)
    return digest.hexdigest()


class _Store:
    def __init__(self, db, source, secret):
        self.db = db
        self.source = source
        self.secret = secret
        self.prefix = _encode(["intelligence/postgres/v1", source])
        self.rows = None

    def _token(self, item_id):
        return hmac.digest(
            self.secret, self.prefix + b"id" + item_id.encode(), "sha256"
        )

    def load(self):
        self.rows = None
        with self.db.transaction():
            self.db.execute(
                "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY"
            )
            head = self.db.execute(
                "SELECT metadata FROM intelligence_sources WHERE source = %s",
                (self.source,),
            ).fetchone()
            records = self.db.execute(
                "SELECT token, record FROM intelligence_items WHERE source = %s",
                (self.source,),
            ).fetchall()
        rows = {}
        if head is None and not records:
            self.rows = rows
            return None
        if head is None:
            raise ValueError("Missing source metadata")
        metadata, manifest = json.loads(
            unseal(head[0], self.secret, self.prefix + b"meta")
        )
        items, readers = {}, {}
        for token, record in records:
            raw = unseal(record, self.secret, self.prefix + b"item" + token)
            item, acl = json.loads(raw)
            item_id = item["id"]
            if token != self._token(item_id):
                raise ValueError("Invalid item identifier")
            items[item_id] = item
            if acl is not None:
                readers[item_id] = acl
            rows[token] = (
                hashlib.sha256(raw).digest(),
                hashlib.sha256(record).digest(),
            )
        if metadata["source"] != self.source or manifest != _manifest(rows):
            raise ValueError("Inconsistent source snapshot")
        self.rows = rows
        return dict(metadata, items=items, readers=readers)

    def save(self, payload):
        if self.rows is None:
            self.load()
        metadata = payload.copy()
        items = metadata.pop("items")
        readers = metadata.pop("readers")
        if metadata["source"] != self.source or readers.keys() - items.keys():
            raise ValueError("Invalid source or reader binding")
        rows, changes = {}, []
        for item_id, item in items.items():
            if item_id != item["id"] or (
                item_id in readers and not isinstance(readers[item_id], list)
            ):
                raise ValueError("Invalid item or reader binding")
            token = self._token(item_id)
            raw = _encode([item, readers.get(item_id)])
            checksum = hashlib.sha256(raw).digest()
            if token in self.rows and self.rows[token][0] == checksum:
                rows[token] = self.rows[token]
                continue
            record = seal(raw, self.secret, self.prefix + b"item" + token)
            rows[token] = (checksum, hashlib.sha256(record).digest())
            changes.append((self.source, token, record))
        head = seal(
            _encode([metadata, _manifest(rows)]), self.secret, self.prefix + b"meta"
        )
        with self.db.transaction(), self.db.cursor() as cur:
            cur.execute(
                """
                INSERT INTO intelligence_sources (source, metadata) VALUES (%s, %s)
                ON CONFLICT (source) DO UPDATE SET metadata = excluded.metadata
            """,
                (self.source, head),
            )
            removed = list(self.rows.keys() - rows.keys())
            if removed:
                cur.execute(
                    "DELETE FROM intelligence_items WHERE source = %s AND token = ANY(%s)",
                    (self.source, removed),
                )
            if changes:
                cur.executemany(
                    """
                    INSERT INTO intelligence_items (source, token, record) VALUES (%s, %s, %s)
                    ON CONFLICT (source, token) DO UPDATE SET record = excluded.record
                """,
                    changes,
                )
        self.rows = rows
