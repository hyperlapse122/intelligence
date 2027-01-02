# Restarting workers on the current schema

Start with empty databases for the SeaORM baseline. These instructions cover
restarts and worker replacement within that baseline. There is no import
from older SQLite, PostgreSQL or D1 installations.

## Handoff

1. Stop new submissions and stop the old workers gracefully. Let in-flight
   requests settle. Keep the run service and its state available. Never run
   both worker generations against the same active queue.
2. Back up the job database, run store and approval journals together. Use a
   consistent SQLite backup that includes committed WAL changes. Verify the
   tenant and the owner of each file or database before opening it.
3. Reuse the same endpoint, tenant, route, principal, job keys and signing
   secrets. The distributed service expects a dedicated tenant database and
   a direct connection with the `agent_jobs` search path. Preserve old run
   IDs, deadlines, poll times, reservations and the ordered list of goals.
4. Start one replacement worker and check its [migration ledger](../harness/crates/intelligence-database/README.md).
   Check waiting jobs, expired deadlines and pending receipts before adding
   replicas. PostgreSQL uses session locks and generation checks. A working
   network connection to the run service does not establish job ownership.
5. Resume submissions. Keep paused jobs paused until an explicit resume.
   A group with a durable stop or changed terms cannot dispatch. Inspect
   the stored decision before changing a job. Never clear a stop flag to
   force a retry.

A completed child is read back after a creation conflict and does not incur a
second model step. Up to four children may advance concurrently. The summary
keeps their original order. Each run version and transcript position is
recorded once. The worker cannot reconstruct messages already removed from
both the run store and journal.

An `External` action may already have taken effect. The worker leaves it
pending, cancels eligible siblings and blocks acknowledgement until the
receipt is reconciled. An uncertain charge also stays reserved. Verify the
provider outcome before intervening. See [receipt recovery](policy.md#recover-a-claimed-effect).
Old plugin code requires translation to JavaScript and a new digest before
use. Keep changed approvals pending for fresh review.

## Historical behavior comparison

These results describe the earlier Rust port. They do not establish schema
compatibility with previous releases.

The compatibility comparison ran the old operator and the Rust worker
against disposable PostgreSQL databases with a loopback service. The
following observations matched on both implementations.

| Check | Observed result |
| --- | --- |
| Cancellation before registration | Zero requests and no change to a same-ID remote run |
| Durable group stop | Zero requests |
| Sibling reconciliation | One child remained External and the second became Cancelled |
| Terminal acknowledgement | Acknowledged once |
| HTTP 503 | One attempt, HTTPError and a future retry |
| Group identity | Same digest, including an embedded comma in an owner field |
| Parallel children | The second request arrived while the first was waiting |
| Completed group journal | Three history rows, nine messages and one group |
| Follow-up prompt | Identical serialized history, including spaces inside arrays |

The maintained [worker test](../harness/crates/intelligence-jobs/tests/worker.rs)
also seeds a waiting generation-9 job with one completed and one ready child.
The replacement completes generation 10 without charging the finished child.
The SQLite tests cover reopening a current workspace, stale revisions, pending
turns and searching both compact and spaced JSON across page boundaries.

## Local verification

Run these in `harness` with Docker and the fixture images available.

```sh
cargo test --locked --workspace --all-features
cargo build --locked -p intelligence-native -p intelligence-jobs
bash tests/test-native.sh
bash tests/test-distributed.sh
```

The container checks supply the PostgreSQL database that standalone Rust
tests skip when TEST_DATABASE_URL is unset. The native fixture initializes an empty
schema and checks that repeated starts apply each version once. The distributed fixture exercises lock recovery and non-root worker
restart. Neither check requires a production database, live model or carrier.

## Repository and runtime verification

On the fresh baseline, the all-feature workspace suite passed 107 tests
including the local container checks. The SQLite-only packages, D1 migration
generator tests, standalone Rust consumer, workspace policy check and both
Clippy configurations passed. The PostgreSQL suite passed 12 tests, including
tenant filtering, mixed embedding dimensions, lock conflicts and rollback.
The distributed worker script exercised replacement, stale generations and
timer recovery on local PostgreSQL.

The release Worker ran locally against D1 through a private Service Binding.
Fixtures verified BYOK headers, redirect rejection, tool-free routes, lost
index acknowledgements, tenant-scoped results and manual run transitions.
These checks did not contact the model provider or a remote Vectorize index.
Strict Kubernetes schema validation covered six resources across five files.
No cluster or gVisor runtime was used.

## Streaming and recovery checks

The revised workspace passed 109 tests and the local PostgreSQL suite
passed 13. Miniflare exercised streamed Service Binding results, denied a
foreign reader, and simulated a provider switch after HTTP 503. The child
read test covers checkpoint restoration, revocation and the one-read limit.

Temporary H82 resources verified the generated D1 baseline, a stale
acknowledgement and two writes of the same 768-dimensional vector. Alice
retrieved one match and Bob retrieved zero. Both resources were deleted.
The authenticated BYOK-only intelligence gateway returned the requested
word, stop event and DONE marker for OpenAI gpt-4.1-mini and Anthropic
claude-haiku-4-5 over the compatibility endpoint. Initial requests received
401 before a fresh token became usable. Both temporary tokens were revoked.
These direct service checks did not run a deployed Worker or Kubernetes Pod.

## Inbox and scheduled recovery

The PostgreSQL integration suite passed 14 tests. A fixture withheld the
model response while two identical requests competed for the first inbox
position. It checked cross-space denial, changed-content conflicts, ordered
delivery after restart and an empty inbox after the last step. Miniflare
also checked D1 replay and invoked the scheduled handler before a search,
verifying the acknowledgement marker directly in D1.
