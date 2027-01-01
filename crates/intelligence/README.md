# Private user spaces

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
consumer and import [spaceClient](../../deploy/cloud/space-client.ts).
Resolve the authenticated sender to a server-held credential. Never use a
sender-supplied space ID. The binding offers start, read, drive and cancel.
Run `npm run build` followed by `npm run test:spaces` in deploy/cloud with
Node 26 and the local configuration in its README. This launches two local
Workers and exercises the compiled Rust module and D1. The fixture's
simulated channel uses local dummy credentials.

Separate [operator crates](../../docs/runs.md) handle distributed work, budgets, approvals, voice, learning and integrations.
The host supplies inference and scheduling. The existing platform adapters
retain their own persistence and execution loops. No new public HTTP route
is required for the client.
