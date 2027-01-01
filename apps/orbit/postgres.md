# PostgreSQL source store

Set `postgres_env` to the name of the environment variable that holds the
PostgreSQL connection string. Set `key_env` to the name of a separate variable
that holds the 32-byte encryption key as 64 hexadecimal digits. Keep the key
outside the database and back it up separately.

Use a direct connection or a session pool. Transaction pooling can move the
writer to a different session and leave its lock behind. Give the runner a
trusted schema on its search path and permission to create tables there on
first use. The runner needs read and write access to both tables afterward.

```python
with postgres_store.writer(config) as store:
    previous = store.load()
    payload = refresh_source(previous)
    store.save(payload)
```

Keep the context open across the provider read. A second writer for the same
source in the database raises `RuntimeError` immediately. Each save commits
independently. Closing the connection releases the lock.

`load()` returns the last committed payload or `None` for a new source.
Pass the complete replacement payload to `save()`. The caller sets the
generation and can keep it unchanged for a cursor or expiry update.
The store writes only new or changed items, including reader changes, and
deletes omitted items in the same transaction as the metadata update.

PostgreSQL sees the source name, stable HMAC identifiers, ciphertext sizes
and update patterns. Each encrypted record binds an item and its readers to
the source and identifier. The encrypted metadata includes the cursor and a
digest of the complete record set. Loading fails if records are missing,
substituted or older than the metadata. A complete database rollback or
deletion of all state for a source cannot be detected locally. Restore both
tables together and use the original key.

To run the integration tests, set `TEST_POSTGRES_DSN` to a test database
where the role can create schemas. Run `python -B -m unittest test_postgres_store`
in this directory with psycopg 3 and cryptography installed. Each test creates
and drops its own schema.
