# Private user spaces

See [knowledge agents](../../docs/knowledge-agent.md) for scoped questions, preferences, graph evidence and proactive recommendations.

See [Personal Life Operations](../../docs/life.md) for private calendars, tasks and approvals.

See [personal and team knowledge](../../docs/federation.md) for scoped search and team notes.

Add the path dependency `intelligence = { path = "../intelligence/crates/intelligence" }`
to an application outside the workspace. The [standalone Rust consumer](../../examples/rust-consumer/src/main.rs)
shows submission, cancellation, model results, snapshot restore and a follow-up.
Run it from the repository root with
`cargo run --locked --manifest-path examples/rust-consumer/Cargo.toml`.

## Trust boundary

Provision one stable opaque ID and a unique random credential per person.
The directory is an operator-owned JSON object mapping each ID to its token.
IDs use 1 to 64 ASCII letters, digits, underscores or hyphens. Credentials
need at least 32 visible ASCII bytes. Duplicate keys or tokens are rejected.
Keep this directory outside prompts, snapshots and client devices.
Never reuse an ID for another person. Rotate a credential by replacing the
token under the same ID. Reopen the host and retire existing sessions.

Use `Host::open(directory, "{}")` for a new embedded installation.
Pass the authenticated Bearer value to `connect` on the trusted server.
Only the returned session can access its own data through the scoped methods.
Never give untrusted callers the Host, snapshots, mutable storage or the
ability to fabricate approvals or model responses. The host alone controls
`apply`. An in-process library cannot isolate arbitrary code running with
the host's privileges.

Schedule an input with a session ID, operation ID and UTC Unix second.
Poll `next` with the current time and dispatch the returned Run effect.
Use `storage_step` for memory and artifact tools. Apply an approval only
after an authorized person accepts the exact action. Keep the version
returned by the same turn. A stale version fails. Persist `Host::snapshot`
atomically after transitions and before dispatching external effects. It
contains plaintext for **all users**. Store it privately. Use a single
writer. The embedded snapshot is a separate format from D1 and PostgreSQL.

## Runtime integration

Cloudflare and native use the same Rust directory validation and run engine.
Use TENANT_TOKENS or INTELLIGENCE_TENANT_TOKENS respectively. Existing storage
uses the tenant column as the private space ID. Configure a separate operator
database, file root, credentials and budget per person. The Rust transport
sends X-Intelligence-Space to reject mismatched workspace credentials.
The header never grants access. Both runtimes require the actual credential.

Before upgrading, check for shared tokens, duplicate JSON keys and native
IDs containing periods or exceeding 64 bytes. The stricter directory rejects
them. Back up the old stores. Preserve each valid personal ID. Keep shared
historical data offline until ownership is established. Start new spaces
empty and migrate only verified records and associated object keys. No
automated assignment of shared history is performed.

For private Worker calls bind the deployed harness as AGENT in the trusted
consumer and import [spaceClient](../../apps/cloud/space-client.ts).
Resolve the authenticated sender to a server-held credential. Never use a
sender-supplied space ID. The binding offers start, read, drive and cancel.
Run `npm run build` followed by `npm run test:spaces` in apps/cloud with
Node 26 and the local configuration in its README. This launches two local
Workers and exercises the compiled Rust module and D1. The fixture's
simulated channel uses local dummy credentials.

Separate [operator crates](../../docs/runs.md) handle distributed work, budgets, approvals, voice, learning and integrations.
The host supplies inference and scheduling. The existing platform adapters
retain their own persistence and execution loops. No new public HTTP route
is required for the client.

## Resume a private workspace

After authentication, iterate over `session.pending()`. Each item identifies
the session, operation, UTC due time, version and optional status. Items follow
submission order. An absent status means the input has yet to start. Use
`next(session_id, now)` to select the next turn within that session.

1. Resume active work first. Dispatch Ready effects under the current policy.
   Handle Failed explicitly. An approval or receipt wait blocks later turns in
   that session.
2. Arm the host timer for `next_wake()`. It excludes blocked sessions.
   Recompute after every transition, including cancellation. A time in the past
   means work is due. None means no unblocked timer, even if work is active.
3. Give each event or recurring occurrence a stable operation ID. Retry the
   same input and due time under that ID. Give a changed occurrence a new ID
   after withdrawing the old one. The host owns recurrence and delivery.

## Review an action

Read `work.run.pending_action()` for the exact call ID, name and arguments.
Inspect the status before acting. Approval waits for a decision. External
means a previous approval has claimed the action. Use its details for lookup.
A model can reuse a call ID. Bind the decision to the authenticated space,
session, operation, version, arguments and resolved destination. Keep credentials
out of the review payload.

Recheck grants before approval and immediately before dispatch. Serialize
that check with revocation in the host. Reject or cancel undispatched work
if the grant changed. Apply Approve once with the reviewed version. Persist
the External checkpoint before making the call. On restart reconcile with
the provider. Supply a nonempty Receipt of at most 16,384 bytes after
confirmation. Keep unresolved claims pending. Cancelling a run cannot undo
a remote effect. Keep a separate service ledger for reconciliation and refunds.

## Control conversation history

Call `reset_context(session_id)` before starting a new topic in the same
session. Finish or cancel active work first. A conflict leaves history intact.
The next prompt omits previous completed pairs. Queued inputs, operation
IDs, original turn records, artifacts and saved memories remain. Apply
retention rules separately to the underlying store and backups.

See the [public consumer tests](tests/services.rs) and the
[design and evidence](../../docs/harness/README.md).

## Edit saved memory

Use `remember(key, value)` for an intentional unconditional user write.
Use `inspect(key)` to read a value with its source and revision. Pass that
revision to `correct(key, revision, value)` or `forget(key, revision)`.
On Conflict, fetch the current entry and request a fresh decision. Deletion
removes the live value and retains the key and revision to reject stale edits.

`search(query, limit)` returns up to 64 literal, case-sensitive matches on
keys or values in key order. An empty query lists the first entries.
The memory_search tool uses the same scan. Its JSON array fits in 8,192 bytes.
An oversized first result contains a prefix and `truncated: true`. Use inspect for the whole value.
Search covers the authenticated space across sessions. Give different users
different credentials. Delegate reads remain restricted by the core catalog.

The host pins the first revision of each key that a turn reads through storage_step or proposes to write. Search pins the returned keys.
Approval and storage_step both check them. If a conflict appears after
approval, cancel the turn and issue a fresh request. A second write to the same key requires a fresh turn after the first changes its revision. A memory copied into application input or a transcript has no automatic revision guard.
Use reject while waiting for approval.

Old string memories load as revision zero with unknown provenance.
Unversioned pending memory writes fail closed. Cancel and resubmit them.
Back up the original snapshot before upgrading. To roll back, restore that
backup offline and reconcile later changes. An old writer drops metadata and
context exclusions. Never alternate writers on one snapshot.
