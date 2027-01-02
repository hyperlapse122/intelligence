# Personal and team knowledge

See [knowledge sources](../apps/orbit/legacy/docs/knowledge-sources.md) for document, GitHub issue and Slack message imports.

The embedded Rust library federates reads across notebooks in one process.
The trusted application owns a private `Host` and a separate `Teams` store.
Use the same stable person IDs in the directory and membership policy.
Pair the stores with one identity directory and never reuse person or team IDs.

## Decisions

A shared team login would let a team run private jobs and hide who edited a
note. A global index would need its own revocation and deletion rules.
Instead, authenticate the person once and read the selected notebooks directly.
Keep private memory, approvals and scheduled work on the existing personal
session. Team records contain only notes. No search result enters a prompt,
a job or another notebook automatically.

For example, Alice can search her private notes and the design team for
“launch”. A team-only request must select just that team. A combined answer
is private to Alice, even if some of its sources are shared. The application
must choose scopes for the intended audience before sending any result.

## Storage and policy

Open each store with its own snapshot, using `{}` for a new store. Restore
grants from trusted configuration after every restart. A team snapshot
contains plaintext notes and editor IDs, never grants. Save the changed store
atomically before acknowledging a write. Use one writer. A membership change
takes effect on the next borrow. It cannot retract results already delivered.

The embedded host supports [live readers](../apps/orbit/legacy/README.md). Distributed synchronization,
native service routes and Worker storage need their own authorization and
persistence tests before rollout.

## Using the library

The operator calls `teams.set_access("design", "alice", Some(Access::Editor))`.
Use `Access::Reader` for read-only members and `None` to revoke access.
Only trusted code may change grants. A caller receives the authenticated
`Brain` or personal `Session`, never the stores.

```rust
let mut brain = host.brain(authorization, &mut teams)?;
let revision = brain.put_team("design", "launch", 0, "Friday")?;
brain.put_team("design", "launch", revision, "Monday")?;
let hits = brain.search(&[Scope::Personal, Scope::Team("design")], "launch", 10)?;
```

Pass revision zero to create a note. For edits, pass the revision from the
hit. A stale write returns `Error::Conflict`. The author is the last editor.
Search matches literal, case-sensitive substrings in keys and values. It
checks every grant before returning any hits, visits each selected scope
once in request order, and sorts keys within a scope. The global maximum
is 64 hits. An empty selection returns nothing.

For a private reminder, use
`host.connect(authorization)?.schedule("life", "call", "Call dentist", due)?`.
The host must still poll and dispatch due work. Scheduling alone sends no
notification. See the [host guide](../apps/orbit/legacy/crates/intelligence/README.md).

Run `cargo test --locked -p intelligence --test federation` to exercise the
public API with two people, two teams, overlapping keys and a restart.
