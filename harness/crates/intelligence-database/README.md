# Intelligence database

Start with an empty database or schema. The [initial SeaORM migration](src/migration/m20270101_000001_baseline.rs)
is the first version of all targets. The [registry of apps](src/migration/m20270102_000001_apps.rs) follows for the
run service and the Worker. [Sealed runs](src/migration/m20270103_000001_sealed_runs.rs) replace the
first run tables and drop their rows, which held readable content. The baseline does not import previous ledgers,
alter old tables or delete data. Use a new database name for a fresh start.
Retain old databases separately if you need to recover their contents.

| Feature | Entry point | Tables and version tracking |
| --- | --- | --- |
| `sqlite` | Local store constructors call `sqlite` | All local stores in each file, including shared work tables. SeaORM records the version in `seaql_migrations`. |
| `postgres` | `jobs` | Work tables and conversation ownership in a dedicated tenant database with search path `agent_jobs`. |
| `postgres` | `native` | Runs, pgvector memory, artifacts and the registry of apps in the service schema. Each PostgreSQL schema has its own `seaql_migrations`. |
| `d1` | `d1::connect` | Runs, memory and the registry of apps in the STATE binding. Cloudflare records applied batches in `d1_migrations`. |

## Entity and migration workflow

Keep one [entity](src/entities) per logical table, grouped by domain. Use
`DeriveEntityModel`, explicit primary keys and named relations. Shared job
models exclude the server-generated PostgreSQL ordering keys. SQLite uses
its implicit rowid. The service models use native JSONB and vector types.

Register migrations in [the migrator](src/migration/mod.rs) in order. Use
SeaQuery with entity identifiers for indexes, checks and composite keys.
SeaQuery 0.32 has no view builder, so the SQLite proposal_state view uses
inline DDL. The native connectors reuse the caller's SQLx pool and serialize
startup with a PostgreSQL advisory lock or SQLite writer lock. Startup
rejects conflicting tables and unrecognized versions. SQLite and PostgreSQL
check entity projections on every open, including when the ledger is current.
This catches missing columns without checking every type or constraint. For rollback, restore
a backup. There is no destructive down migration.

## Cloudflare

The [Worker adapter](src/d1/proxy.rs) implements SeaORM's ProxyDatabaseTrait.
Build the Worker with the d1 feature alone to keep SQLx and the migration
runner out of Wasm. The [store](src/d1/mod.rs) binds one space.
It requires no interactive transaction. Both hosts share one [run store](src/runs.rs). Each change
of a run is one conditional statement that checks the version, the lease and the expiry. The
row of a deleted or expired run stays for 30 days without content, so that its ID cannot start again.

Run `pnpm run db:generate` in harness/cloud. The host tool renders the D1
tables of each version into an ignored, numbered Cloudflare migration file.
Apply them as described in the [Worker guide](../../cloud/README.md).
No DDL runs on incoming requests. The baseline uses frozen SeaQuery identifiers
so model edits cannot rewrite it. Append a new numbered migration for schema
changes. Generation accepts identical files and refuses conflicting files
or unexpected SQL in the staging directory. Inspect and move those files to a
separate directory before regenerating.

## Verification

In `harness`, run `cargo test --locked -p intelligence-database --all-features --all-targets` for fresh
initialization, competing writers, rollback, tenant isolation and lease
fencing. Run the [container checks](../../../docs/migration-review.md#local-verification)
for PostgreSQL. In harness/cloud, run `pnpm run build` and `pnpm run test:spaces`
to exercise the Wasm proxy through Miniflare.

## Repository boundaries

The native service and Worker construct their stores from an `Access`, which
only the [registry](src/access.rs) can give out for a signed request. Callers pass an operation ID or object key to the store and cannot
override its tenant per query. D1 retrieves current memory text by matching
the ranked vector IDs inside the caller's space. A failed index write is
retried once with the same ID if the value is still current. Each D1 write
leaves indexed unset or false until acknowledgement. A search retries one
pending row in that space before querying Vectorize. A stale acknowledgement
marks the row pending again. The optional scheduled Worker also repairs one pending row per space on each tick.

SQLite stores use `sqlite_connection` to reuse the original pool.
`storage::begin_write` acquires the writer lock before reads that determine a
write. Keep domain decisions in the calling crate. The storage, learning,
operator and local worker modules own their queries and transaction boundaries.

PostgreSQL operations use `postgres_connection`. A native step holds no connection
during its external call and then commits the tool write together with the run.
The job worker's session module deliberately uses SQLx on a checked-out
connection to hold its advisory lock throughout a job. Moving those queries
to an arbitrary pooled connection would break that guarantee. A cancelled
acquisition closes the connection if its lock state is uncertain.

For compatibility, `Budget::goal_spend` also accepts an existing SQLite
connection. That adapter executes the same SeaQuery statement through SQLx
so callers see uncommitted charges on their own connection.
