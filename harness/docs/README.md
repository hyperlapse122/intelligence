# Composing services with the embedded harness

The baseline is 5428be1. That change introduced isolated inboxes and scheduled repair.
The [parity inventory](../../docs/parity.md) records earlier migration goals.
The [six consumers](../../apps/orbit/legacy/crates/intelligence/tests/services.rs) use only public APIs.
They run against deterministic model responses and private fixtures. They measure
whether a host can express a workflow, not model quality or provider availability.

## Evidence and responsibility

Each linked report separates sources from proposed interfaces. Proposed tests
in those reports are research questions unless the verification record names them.
The priority reflects reach, cost and failure impact. P0 protects state and
authorization. P1 removes repeated host logic. P2 checks composition and migration.

| Evidence and user need | Baseline and owner | Decision and proof |
|---|---|---|
| [A](research/A.md) Finish one booking after a channel change | Partial. Run holds the pending action privately. | P0 inspect the exact request, persist External, reconcile through the adapter. See assistant recovery. |
| [B](research/B.md) Run a briefing while offline | Partial. Session schedules an occurrence but callers track every session ID. | P1 discover outstanding work from the snapshot. Services own local time, recurrence and notification delivery. |
| [C](research/C.md) Resume work after a timeout | Supported for explicit retry. Run holds tool state. | Keep read retries distinct from uncertain writes. See research recovery. |
| [D](research/D.md) Correct a preference across sessions | Limited to string replacement. No embedded deletion. | P0 compare revisions and retain deletion markers. P1 search current records. See personalized chat. |
| [E](research/E.md) Ignore a duplicate trigger | Supported per space, session and operation. | Keep schedule and withdraw. Automation adapts event IDs and checks duplicate delivery. |
| [F](research/F.md) Stop a patch during a freeze | Partial. Operator owns grants and sandbox configuration. | Recheck policy before I/O. See coding freeze. |
| [G](research/G.md) Resume a pending decision | Supported by versioned apply and trusted snapshots. | Keep one transition owner. P2 cover legacy snapshot reads. |
| [H](research/H.md) Ask a worker to verify a fact | Bounded delegate with one optional read. Parallel job orchestration lives in intelligence-jobs. | Keep recursive delegation disabled. See delegation test. |
| [I](research/I.md) Discover unattended or stalled work | Repeated host bookkeeping. | P1 expose pending state without making approval waits runnable. |
| [J](research/J.md) Limit damage when agents err | Partial. Text can misreport outcomes. | Check actual receipts separately from model text. Use cancellation and restart probes below. |
| [K](research/K.md) Assess retrieval and execution independently | Core records usage, route and compaction. No embedded quality evaluator. | P2 deterministic consumer fixtures. Keep ranking, benchmarks and provider pricing outside Run. |
| [L](research/L.md) Interrupt a live interaction | Partial. Voice and streaming adapters have independent lifetimes. | Leave audio interruption, accessibility and participant consent to adapters and applications. |

## Boundaries and alternatives

The portable core owns model messages, pending calls, step ceilings and status.
The embedded crate owns per-space turns, history, memory and artifacts.
The operator owns [authorization and reconciliation](../../docs/policy.md).
[Extension adapters](../../docs/extensions.md) expose allowlisted MCP tools and pinned skills.
Route selection and provider fallback belong to the host. The embedded host has
no automatic model transport, wake daemon, budget reservation or trace exporter.
[Jobs](../../docs/runs.md) and [tracing](../../docs/tracing.md) document the separate runtime paths.
Native PostgreSQL and Worker D1 use their own storage contracts. Changes to
embedded snapshots do not migrate those stores.

Four independent designs scored 0 to 2 on state ownership, public API,
snapshot compatibility and failure handling. The main assessment was
1 (2/2/2/2), 2 (2/1/2/2), 3 (1/1/1/2), 4 (1/1/1/2).
The independent OpenAI cross-judge reached the same ranking. Design 1 keeps
the string map and one versioned command path. Design 2 contributed wake
discovery. Designs 3 and 4 reinforce separate delivery and dispatch receipts,
which remain host responsibilities. A second approval ID, scheduler and
vector index would each need another consistency protocol. No measured
workload justified them. A live scan costs time proportional to stored text.

The dependency order is public consumer probes, review, then independent
memory, action inspection and schedule discovery changes, then integration.
Service prompts, calendars, booking rules, UI and real accounts remain outside
the library. No adapter may infer a successful external operation from a
Completed message alone.

## Verification record, 2027-01-01

The original six probes at 5428be1 passed five scenarios. Only the
personalized chat failed. The model requested memory_search with a query
and storage_step rejected it as Invalid before looking at the tool name.
The integrated suite exercises all six plus three lifecycle cases.
The booking fixture now inspects the actual arguments and simulates lost
acknowledgement. These are functional comparisons. The changed fixtures
do not support latency, cost or code savings claims.

| Public consumer | Application code in services.rs, including assertions | Host input and observed outcome |
|---|---|---|
| Assistant | lines 26–71 | An MCP reservation is approved once. Two stale approvals after reload leave one simulated booking. |
| Research | lines 74–93 | A timeout and reload preserve the original search query for retry. |
| Coding | lines 96–116 | A freeze cancels the pending patch. Late approval and a false success command fail. |
| Event automation | lines 119–130 | Two identical submissions produce one completed occurrence. |
| Delegation | lines 133–144 | A worker cannot delegate again. Its answer reaches the parent. |
| Personalized chat | lines 147–162 | Literal search returns the user's saved locale in the next model input. |

The shared fixture supplies credentials and model outputs. No consumer
imports private modules. The [API guide](../../apps/orbit/legacy/crates/intelligence/README.md)
describes the caller's remaining work. The six examples need no product-specific
core branches. A native provider, remote storage, UI or delivery service
would require additional code. No live competitive parity, inference quality,
provider latency, memory consumption or cost was measured.

### Failure evidence

- [Memory lifecycle](../../apps/orbit/legacy/crates/intelligence/tests/memory.rs) covers old
  snapshots, stale approvals, interleaved edits, retries, separation between
  users and delayed proposals after deletion. [Pickle's retention policy](research/A2.md)
  motivated separate control of new retrieval and history. The reset test
  checks the new prompt and preserves deduplication. Copies in other sessions,
  providers and backups need their own retention policies.
- [External effects](../crates/intelligence-core/tests/loop.rs) cover a
  16,384-byte receipt, structured confirmation, failed commands and the
  step budget. The [duplicate delivery report](research/J2.md) motivated
  replay after lost acknowledgement. The partial failure test retries the
  unfinished read after an issue receipt. The host still needs provider lookup
  or idempotency. A new model proposal can repeat an earlier business action.
- [Operator tests](../crates/intelligence-integrations/tests/http.rs)
  cover revocation between model steps and before dispatch. The embedded
  caller must enforce those grants. The [incident review](research/J.md)
  maps a database freeze to the coding cancellation test and lost continuity
  to restored pending actions. Refusing success after a failed transition
  does not detect false prose in a valid model completion. Advice quality
  and sycophancy require separate model evaluations.
- [Jobs tests](../crates/intelligence-jobs/tests) ran with a disposable
  PostgreSQL 17 cluster on a private Unix socket. They exercised competing
  budget reservations, worker replacement, pause and resume, and lock release
  on process death. Timer discovery after reopening is covered in the
  embedded fixture. It does not establish remote timer delivery.

### Review decisions

The first panel found receipt truncation twice and one stale approved edit.
An accepted JSON receipt of 9,046 bytes reached the model as 8,192 bytes
and failed to parse. A stale write replaced Korean with French after reload.
Both failures reproduced and have regression coverage. Two reviewers also
confirmed that delegated memory_search fails at the catalog boundary.
We dropped that proposal to keep child access limited to explicitly granted
key reads. An unconfigured embedded child has no read authority. Missing
methods in the baseline were planned work. The fourth reviewer reproduced
the known Invalid error.

The integrated panel found two more issues. A delayed model proposal could
restore a deleted value after a read. The turn now retains the first observed
revision for each returned key. Both read paths reject that stale approval.
The shared model schema promised similarity search. It now describes the
embedded case-sensitive lookup. Two reviewers reported no verified failures.
The audit also narrowed the PostgreSQL claim to the observed lock and
generation checks. See the [decision log](decisions.tsv).

### Repeat the checks

Run the [workspace checks](../../README.md#check-a-change), then run the
standalone consumer as described in the API guide. Use a disposable
TEST_DATABASE_URL for the jobs suite. With local Node and a preloaded
node:24-bookworm-slim image, run the optional fixture tests separately.

```sh
cargo test --locked -p intelligence --test services --test memory
cargo test --locked -p intelligence-jobs
cargo test --locked --all-features -p intelligence-integrations --test reviews node_guest_plugin_and_resume -- --ignored
TEST_DOCKER_SOCKET=/var/run/docker.sock cargo test --locked --all-features -p intelligence-tools --lib docker_isolation_and_limits -- --ignored
```

### Independent recheck

The final review reproduced the case-sensitive search contract. With Korean
stored, korean returned no hits and Korean found locale. Approving a delayed
write after deletion returned Conflict and the value stayed absent.
The reviewer also confirmed the distinction between PostgreSQL lock recovery
and embedded wake discovery. All three focused checks passed.
