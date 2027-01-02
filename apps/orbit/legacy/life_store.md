# Personal state store

Set `person` to a bare person ID of 1 to 64 ASCII letters, digits, underscores,
or hyphens. Set `postgres_env` to the environment variable containing the
PostgreSQL connection string and `key_env` to the variable containing a
32-byte key as 64 hexadecimal digits. Keep the key outside PostgreSQL and back
it up separately. The database role needs permission to create a table in its
trusted search path on first use, and read and write it afterward.

```python
with life_store.edit(config) as state:
    state["snapshot"] = snapshot
```

New state contains empty `snapshot`, `jobs`, `receipts`, and `proposals` maps.
A clean exit commits the complete state; an exception rolls it back. Editors
for the same person wait for one another, including on first insert. Keep the
context short because it holds a database transaction and connection open.
Use a direct connection or a session pool.

PostgreSQL can see person IDs, ciphertext sizes, and update patterns. The
ciphertext is authenticated and bound to the person ID. Database deletion or
rollback to an older valid ciphertext cannot be detected by this store.
Restore the database and key together.

Run `python -B -m unittest test_life_store` in this directory with psycopg 3,
cryptography, and `TEST_POSTGRES_DSN` set to a test database whose role can
create schemas.

Pass a mutable audit dictionary to commit an audit event with the state. Set its
`scope`, `feature`, and `outcome` to nonempty strings before leaving the context.
An event is appended on every successful exit, even if state did not change.
An exception or an invalid audit event rolls back both changes.

```python
audit = {"scope": "account", "feature": "sync", "outcome": "started"}
with life_store.edit(config, audit=audit) as state:
    state["snapshot"] = snapshot
    audit["outcome"] = "complete"
events = life_store.audit_log(config, scope="account", after=0, limit=100)
```

Events have a per-person, per-scope sequence starting at 1, a UTC timestamp
`at`, and the `feature` and `outcome` strings. `after` excludes earlier
sequence numbers. Reading verifies the complete scope chain, so read cost grows
with its length. Append checks the last entry. The database sees person IDs,
keyed scope tags, sequence numbers, ciphertext sizes, and access patterns.
Event contents are encrypted. Authenticated chaining detects altered records
and gaps on reads, but cannot detect removal of a complete chain or a valid
suffix, or rollback of the whole chain, without an external trusted checkpoint.
