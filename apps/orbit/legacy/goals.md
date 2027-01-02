# Autonomous goals

The goals module queues bounded research, review, and planning work for an
authenticated personal app. Run an individual goal with `run(app, goal_id)`,
or call `tick(app)` from the app's scheduler. Each call to `tick` attempts
each queued goal once and returns the execution metadata.

```python
import goals

goals.submit(
    app, "trip-review", "review: Look for conflicting travel details", team="travel"
)
result = goals.run(app, "trip-review")
metadata = goals.status(app, "trip-review")
goals.cancel(app, "trip-review")
```

Use `research:`, `review:`, or `plan:` at the beginning of the query to
select the goal type. Plain queries default to research. The deterministic
plans run reasoning for research, add memory consolidation for review, and
add recommendations for planning. A small budget can shorten a plan to its
reasoning step. When the scoped AI configuration is available and the
budget has room, the model can select a list of distinct read steps starting
with reasoning. It receives the caller's query, goal type, and step limit.
Invalid responses fall back to the deterministic plan.

The default budget is six attempts, up to the account's budget limit. A
calendar batch raises this default when needed to cover all its events plus
three reads, within the same limit. Each planning model request, read, or
proposal reserves one attempt before it starts, including on retries.
Pass `expires` as an absolute Unix timestamp in whole seconds. By default a
goal expires after 24 hours. Submitting the same ID with the same inputs
returns its current metadata and preserves the original deadline. Use a new
ID to change the terms.

The encrypted PostgreSQL store records the goal and execution metadata.
The query and optional change are removed from goal state when it finishes,
expires, is cancelled, or exhausts its budget. A successful `run` returns
fresh read results once. Later calls and scheduler reports return metadata
only. A manual run does not save the result.

When the scheduler completes a goal, check `has_result` in its metadata.
Use `goals.result(app, goal_id, team=team)["results"]` to retrieve the
saved reads. Omit `team` for a personal goal. The app checks the original
scope, current permissions and source evidence again before returning data.
A change in access or evidence can prevent retrieval even when `has_result`
is true.

The encrypted personal store retains scheduled results across all scopes
according to the account's limits. When the store exceeds the result count
limit, it removes the oldest results first. The next scheduler tick or goal
access removes expired data. If retention is enabled, a scheduled result
that exceeds the byte limit fails the attempt before staging changes.
Narrow the query if the result exceeds this limit.

After a source failure, a later attempt starts the reads again.
A five-minute lease allows recovery after a worker disappears. An attempt
that loses its lease, expires, or is cancelled discards any read result it
was still computing. Calls already admitted may finish in the underlying
app. The executor checks the scoped goals permission before each step.

A caller can supply a personal ledger change using `change`. The payload uses
the same format as `app.propose` and needs a budget of at least two. The
executor stages it under the reported `proposal_id` after the reads, with
the same ID and payload on retries. The existing personal approval flow
requires an explicit decision on that exact change. Cancelling a goal stops
future goal steps. Use the personal approval flow to reject a proposal that
has already been staged.

Run `python -B -m unittest test_goals` from this directory. Set
`TEST_POSTGRES_DSN` to enable the encrypted storage and scope audit test.

An external write can be staged from a personal goal using the existing target
configuration and approval process.

```python
goal = goals.submit(
    app, "calendar-review", "계획: Review the schedule",
    write={"name": "calendar", "action": calendar_action},
)
report = goals.run(app, goal["id"])
# Review and decide using app.decide_write(), then dispatch separately.
```

External writes and personal ledger changes are mutually exclusive. Team goals
cannot stage either kind. The external action is validated by the target when
staged. The run verifies the current permissions and evidence before staging.
An incomplete or truncated read blocks staging. The goal stages a proposal
with a stable ID and never approves or dispatches it. The existing approval,
target revalidation, unknown-send reconciliation and dispatch behavior applies.
The same goal ID and write arguments can be replayed. Changes to either need a
new ID. Proposal contents are removed from the goal on termination. A staged
proposal is retained until it is resolved through the existing approval flow.

Korean prefixes `연구:`, `조사:`, `검토:` and `계획:` select the corresponding
goal types. Existing English prefixes and records remain supported.

Metadata includes an approval type and the latest 20 run outcomes. Outcomes
contain a timestamp, status and cumulative attempt count, without provider
errors, query, action or read results. Failed scheduled runs wait at least
30 seconds, doubling up to one hour. Calling `run` directly retries immediately
and consumes the same bounded attempt budget. The scheduler skips a goal until
its next scheduled attempt. The budget and expiry still limit retries. Read
results can include `truncated`, `next_after` and `generation` where returned
by the underlying operation. Review the truncation indicator before acting.

## Personal calendar instruction

In a personal research goal, append a calendar instruction to the question. Replace `home` with the configured personal target. Use an explicit UTC offset on each timestamp.

```text
Atlas 프로젝트 담당자를 확인해 줘 / 일정 추가: home 2027-04-05T09:00+09:00 2027-04-05T10:00+09:00 프로젝트 회의
```

Only the part before the delimiter is used for research. The remaining fields specify a target, start, end and title. The executor accepts one explicit calendar instruction. The model cannot supply a destination or propose an additional write. Goal completion and staging the pending approval share one transaction. Review the target and event in the personal approvals queue before approving. A completed goal can still have a pending approval. For scheduled dispatch, check the separate delivery receipt before assuming the event exists.

The authenticated workspace `submit` action also accepts `write` or `change`, `budget` and `expires`. An incomplete read prevents staging. A large review can exceed a single aggregation page. Narrow the research goal or review subsequent batches through the [graph API](graph_store.md) before preparing a separate change.


## Personal calendar batches

Pass `writes` to submit distinct events in one goal, up to the account's
event limit. Supply whole Unix seconds for the start and end. Use a separate
goal for a ledger change or a single `write`.

```python
writes = [
    {"name": "home", "action": {
        "kind": "event", "verb": "create", "title": title,
        "start": start, "end": start + 3600,
    }}
    for title, start in [("Review", 1800000000), ("Planning", 1800003600)]
]
goals.submit(app, "meetings", "Check meeting details", writes=writes)
report = goals.run(app, "meetings")
if report["proposal_staged"]:
    ids = report["proposal_ids"]
```

The event order and fields are part of the request. Reusing the goal ID with
different events fails. Staging validates all targets and creates all reviews
in one transaction. Read `proposal_ids` from the completed goal in event
order. An identical event on the same target reuses its existing review
unless it was rejected. Each review needs its own decision. Cancelling before
completion prevents staging the entire batch.

## Account limits

Set `limits` in the operator-managed personal account profile. Each omitted
field uses its default. Values must be integers in the ranges below.

| Field | Default | Range | Applies to |
| --- | ---: | ---: | --- |
| `events` | 21 | 0–256 | Calendar events per goal. Zero disables calendar event proposals in goals. |
| `budget` | 24 | 1–512 | Attempts per goal, including retries and proposals. Every goal needs at least one attempt for a read. |
| `result_count` | 16 | 0–100 | Scheduled results retained across the account. Zero turns off result retention. |
| `result_bytes` | 524288 | 1–2097152 | Maximum JSON size in bytes for one scheduled result. |
| `result_ttl` | 86400 | 1–2592000 | Seconds to keep a scheduled result after completion. |
| `offline_seconds` | 86400 | 0–86400 | Seconds a device can use a cached workspace view without connecting. Zero disables offline use. |

The event and budget limits apply when a goal is submitted. A batch also
needs enough budget for at least one read and one proposal per event. A
retention change can remove saved results. Raising the time limit applies
to new results. A new offline validity period takes effect when a device
next syncs.
