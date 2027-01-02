# Persistent research goals

The workspace action `autonomy` takes an explicit `team` and an `op`. Use
`null` for personal scope. Each person owns separate encrypted plans for
each scope. Team members do not share a queue.

| Operation | Fields | Effect |
| --- | --- | --- |
| `create` | `query`, optional `budget` and `horizon_days` | Queue a plan. Defaults are up to 16 units and 30 days. New plans are capped at the lower of the account budget and 100 units, with a maximum of 365 days. |
| `list` | None | Return visible goals and their recommendations. |
| `get` | `id` | Return a goal with its steps and results. |
| `run` | `id` | Attempt one ready step. |
| `pause`, `resume` | `id` | Suspend or continue execution. |
| `feedback` | `id`, `text` | Keep the latest eight notes and replace the plan. |
| `replan` | `id` | Replace the plan without changing its budget or deadline. |
| `cancel` | `id` | Discard steps, results, feedback, and recommendations. |

Every operation except `list` returns one goal. The deadline is a Unix
timestamp in seconds. Each scope holds 64 goals. A new goal can replace
an expired or cancelled record when the scope is full. Failed and
budget-exhausted plans also expire at their deadline. Completed reports
remain available until cancelled, subject to current permissions.

## Execution

The scheduler calls `autonomy.tick(app)` for one attempt per eligible
goal. It requires the schedule permission and returns only IDs, statuses,
and spent units. Manual runs require no schedule permission. The planner
selects up to four questions. Researchers follow local evidence paths.
The reviewer groups matching claims. The advisor reads scoped suggestions.
Missing evidence and conflicting claims can prompt follow-up recommendations.
These agents cannot approve proposals or send messages.

The operator can set `ai.routes` to an array such as
`[{"model":"small","cost":2},{"model":"large","cost":5}]`.
The planner uses the cheapest allowed model that leaves one unit for
research and one for each enabled review and recommendation stage.
Without routes the configured model costs two units. Only the
query and feedback go to the configured endpoint. Local planning prioritizes
the latest feedback and splits the query by line. Each local step costs one
unit. Units count attempts at operator-defined rates, independent of provider
billing. A short budget can end a plan before all agents run.

A run commits its charge and a five-minute lease before starting work.
Interrupted attempts keep their charge. The next run recovers an expired
lease. A failed model plan switches to local planning. A failed researcher
retries the original question. Three failed attempts stop a step. A changed
lease prevents late results from overwriting a newer plan. The host checks
evidence again before returning results. When evidence changes, the goal
stays visible with `stale: true` and its steps and recommendations are
withheld. Replan to refresh stale evidence.

New clients keep one `request_id` per creation attempt until the server
acknowledges it. Repeating that ID and inputs in the same scope retrieves
the original plan while it is retained. Different inputs conflict. Separate
IDs allow intentionally identical research. A client acting on an existing
goal sends `expected: [revision, spent, status]`. A stale command returns
409 before reserving more budget. Reload the goal before another action.
Older callers without these fields retain the original invocation semantics.

If a source changes before a step starts, the worker pauses the plan for replanning without spending units. After validation the worker rechecks its lease and commits the cost before starting work. Cancellation after that point cannot recall an in-flight operation. Failures after execution begins still count against the budget. Refresh always reads current state.
