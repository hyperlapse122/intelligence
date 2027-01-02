# Conversation timer research

The [Cloudflare Agent](../harness/cloud/README.md#conversation-timers) and [PostgreSQL operator](../harness/deploy/README.md#conversation-timers) now implement the two paths below. The Agent uses a per-session repair schedule in place of a global registry.

The SQLite operator currently appends due inputs only when the host calls
`wake`, `ready_sessions` or `advance`. Keep it for a single local operator.
A stopped operator can recover missed inputs but cannot wake itself.

## Recommended contract

Store the tenant, session, operation ID, immutable input, UTC due time,
stable tie breaker, version and state. Reject conflicting ID reuse. Preserve
the order of already queued turns. Once due, append the turn and mark the
timer placed in one transaction. Withdrawal competes with placement using
the same state check. Resume using the original run ID after a crash.
This guarantees uniqueness at the queue boundary only. Keep approval,
budget and external receipt checks in the existing runner.

## Cloudflare

Use a session-scoped Agent named from tenant and session. The existing
RunDriver is keyed by run, which cannot order several future turns in one
session. Store timers and queued turns together in the session's SQLite
storage. Schedule the earliest deadline with the [Agents scheduling
API](https://developers.cloudflare.com/agents/api-reference/schedule-tasks/).
Pass only the session generation to the callback. Re-read due rows, drain a
bounded batch, then rearm. Ignore stale callbacks after cancellation.
Reconcile missing wakeups on startup and with a periodic repair pass over
a durable session registry. Test the installed SDK before rollout.

The [Durable Objects alarm API](https://developers.cloudflare.com/durable-objects/api/alarms/)
supports one alarm per object and at-least-once delivery with bounded retries.
Avoid writing raw alarms over the Agent scheduler's alarm. Test duplicate
callbacks, eviction, earlier insertions and failure between commit and rearm.

## Kubernetes

Reuse the PostgreSQL deployment and worker process. Use database time and a
partial index on (session, due, id) for scheduled rows in a tenant database.
Index (due, id) for due scans. Use separate transactions for queue placement
and model work. Protect turn execution with a per-session claim and generation.
A [Kubernetes CronJob](https://kubernetes.io/docs/concepts/workloads/controllers/cron-jobs/)
can miss or duplicate a launch. Reserve it for coarse repair work.

The [PostgreSQL locking clause](https://www.postgresql.org/docs/current/sql-select.html#SQL-FOR-UPDATE-SHARE)
lets consumers skip locked rows. Without the earlier-row guard, a locked first
timer would let a later timer from the same session overtake it. The
original experiment selected only the earliest
pending row per session before skipping locks. Two connections on PostgreSQL
17 verified that another session progressed, tied deadlines stayed ordered,
rollback restored eligibility and replay produced no extra turn. Future work
includes racing cancellation against placement, measuring backlog latency and
testing failover during actual execution. This experiment uses an isolated
schema and does not change the runtime.
