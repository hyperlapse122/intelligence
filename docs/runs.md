# Run an agent

For a new Rust host start with the [embedded client](../apps/orbit/legacy/crates/intelligence/README.md)
and its [tests](../apps/orbit/legacy/crates/intelligence/tests/embedded.rs). A trusted
Worker can use the private [service binding](../harness/cloud/space-client.ts).
Resolve the authenticated user to a space on the server. Never let a message
choose its own credentials, database, file root, budget or principal.

## Operator

Use the [native service](../harness/deploy/README.md) or [Worker](../harness/cloud/README.md)
with one trusted operator context per person. Keep SQLite files on private,
encrypted storage. They contain prompts, results and approval records.
Use the workspace crates as path dependencies. The native operator owns local
I/O and credentials. Only the Worker and its portable dependencies target WASM.

```rust
use intelligence_operator::{Runner, Signer};

async fn start(endpoint: &str, signer: Signer, space: &str) -> anyhow::Result<serde_json::Value> {
    let runner = Runner::new(endpoint, signer, space, "default")?;
    runner.create_or_resume("report_42", "Review the monthly totals").await
}
```

Create the `Signer` from the [registered key](../harness/protocol/README.md) of the app
and its [`seal` secret](../harness/protocol/README.md#run-key). It signs each request and
adds the key of the run. Keep the same run ID and goal on retry. Read the current version before any
transition. Stop on a conflict and re-read before asking for a new decision.
For metered work use the local job or conversation worker. Calling
`Runner::step` directly leaves budget enforcement to the host.

## Review a proposal

Inspect the first pending call and its arguments. For external actions use
[Policy and Journal](policy.md). Issue an approval bound to the reviewed
version and principal. Pass it to `Journal::execute`. The operator claims
the action, checks authority again and records the result before delivery.
Use `Journal::recover` after a lost response. Never retry an uncertain side
effect automatically. For a question use `Runner::answer`. Other explicit
controls include reject, cancel, retry and compact.

## Detached groups

For SQLite use `intelligence_local::Jobs` with a per-space workspace and
budget. Use `Jobs::run` for one metered run and `Workspace::history` for the transcript. Submit a stable key, goals, summary objective and time limits.
A job may last up to seven days, longer than the [24 hours](../harness/protocol/README.md#end-of-a-run)
after which an unchanged run expires. The job saves the answer of each finished
run and does not ask for it again. A run that expires or is deleted before its
answer is saved gets the status `Expired`, and the job ends as `failed`.
Use inspect, advance and control to manage the job. The local worker uses
a cancellation token for shutdown. For PostgreSQL use
[the distributed worker](../harness/deploy/README.md) and keep the same
space, endpoint, principal and routing configuration across replicas.
Stop old workers before the [handoff](migration-review.md). Pending jobs can stay in the same database when both workers use the current baseline.

## Conversation turns

Use the local Conversations store to submit or schedule a stable operation
under a session. Wake due turns, advance ready sessions, withdraw pending
turns and export history before resetting context. The PostgreSQL worker
uses its own session ownership and database clock. Cloudflare uses
Durable Object alarms backed by D1. After a [key change](../harness/protocol/README.md#change-a-key) the
two differ. The PostgreSQL worker is a process of the app and signs every call
with the key that it is given, so its waiting timers continue as soon as you
start it with the new key. Withdraw unwanted timers before that. The Worker
holds no key of the app, so each timer there stops until the app repeats its
PUT with the new key. Never share a local operator store
between different people.

## Scheduled report approval

Use `intelligence_operator::schedules::Schedule` for proposals, review,
decisions and due work. Keep schedule approval separate from authorization
of individual tool calls. Use `intelligence_storage::goals` for persistent
goal checks and `intelligence_tools::monitor` for [reminders](monitor.md).

## Checks

In `harness`, run `cargo test --workspace --locked --all-features`. For the container
fixtures run `cargo build --locked -p intelligence-native -p intelligence-jobs`, then
`bash tests/test-native.sh` and `bash tests/test-distributed.sh`.
The [Cloudflare guide](../harness/cloud/README.md) covers local RPC tests.

## Model selection and checkpoint compatibility

Both hosts read `MODEL_ROUTES` as a JSON array. The space
comes from the [app token](../harness/protocol/README.md#token), which must also allow the
alias. An alias grants access to the spaces in `tenants` and pins both
model configurations and the permitted tools in the run.

```json
[{
  "alias": "review",
  "tenants": ["notes_alice"],
  "tools": ["memory_get", "delegate"],
  "primary": {"provider": "anthropic", "model": "configured-primary", "max_tokens": 1024, "reasoning_effort": "medium"},
  "delegate": {"provider": "openrouter", "model": "configured-helper", "max_tokens": 256, "reasoning_effort": "low"}
}]
```

Each target names its `provider`, `anthropic` or `openrouter`, and a model ID of that
provider. Set `reasoning_effort` to `low`, `medium` or `high` only when both the
model and its optional fallback support it. Reasoning counts toward `max_tokens`, which
can be up to 16384. A model call ends after two minutes, so a slow model with a high
limit can end as `Unknown`. The text of an answer can have up to 128 KiB, which holds that
many tokens.

`fallback` is another model of the same provider. Only HTTP 429, 503 and 529 trigger
it, because the first model did not run then. These make the run
[`Unknown`](../harness/protocol/README.md#lost-model-calls) instead, because the model may
have answered and charged for it:

- HTTP 408, 504 and 524, and a timeout that the provider names under another status
- an error inside an answer or a stream that began with HTTP 200
- an answer that is lost or cut off
- error 2005 of AI Gateway, which got no answer from the provider

Any other error status fails the run. Its message holds the status and a kind of error that
the provider documents, and no other text of the provider. A refused or truncated answer
also fails the run, and its tokens count. A refusal that Anthropic does not bill counts at
its full price too, because the unbilled categories may change and the budget must not fall
short. Delegates have no tools by default.

`usage` lists each call. `cache_read_tokens` and `cache_write_tokens` are the parts of
`prompt_tokens` that a provider bills at their own rates.

The native service calls the provider directly with its own key. The Worker calls it
through the intelligence AI Gateway, which adds the stored key. Every OpenRouter
request sets `data_collection` to `deny`, so OpenRouter picks only endpoints that
do not collect user data. No setting turns this off.

Omitting `tools` keeps the original tool catalog. Set `tools` to an empty array
for a text-only route. Unknown and duplicate names invalidate the catalog.
A single forbidden tool rejects the entire batch before it enters the queue.
The route check runs again before a step or approval. Changed grants, models,
limits or effort can block a saved run with HTTP 403. Review the original
configuration before restoring access. A route grant does not replace the
operator's separate approval, provider permissions or receipt checks.

Rust callers constructing route literals can set `Route.tools`, `Route.delegate_tools` and
`Target.reasoning_effort` to `None` to keep the original defaults.

## Live responses and revised instructions

Use `spaceClient(...).steer(id, version, instruction)` or POST UTF-8 text to
the native run's `/steer` action with the current quoted If-Match version.
The new instruction replaces the user goal in the next model request. Prior
tool results remain in context. Only a Ready run without pending tools can
change its goal. Reload after a conflict or version mismatch. This
operation cannot interrupt a provider call already in flight.

For a route with `"tools":[]`, call `await client.stream(id, version)` on a
Worker Service Binding or request `application/x-ndjson` with Accept on the
native step action. Decode the byte stream as UTF-8 across chunk boundaries.
Each line contains a provisional `delta` string or a final numeric `status`
for the step. Always read the saved run to determine whether it completed.
A successfully persisted Failed state can also return 200. Do not publish
partial text as a completed answer. A stream requires a stop event and the
end marker of the provider, and nothing after the marker matters. It cannot switch
models after emitting text.

Text that a model writes beside a tool call stays in the history. The reasoning of a tool
loop goes back to the same model unchanged and is saved with the run. A change of earlier messages, such as a new instruction or a
compaction, drops all of it, because it is only valid after the original messages.

To grant a delegate one read per delegation, set `"delegate_tools":["memory_get"]`
alongside `"tools":["delegate","memory_get"]`. The only other supported read
is `artifact_get`. Every child grant must also be available to the parent.
The delegate receives the task and the single read result. The next delegate
request repeats the tool list but forbids another call. Both requests use the delegate model and count toward
the parent's budget. Changing either grant blocks checkpoint resumption.

## Memory search

Both hosts search memory in the same way. Each vector is stored with its model and width, and a
search compares only vectors of the current ones. Entries that it does not find this way are
found by their words, so memory stays searchable when you turn embeddings on or off or change
the model. The Worker embeds waiting entries again, one in each search and one per space on its
repair schedule. An entry that the model refuses waits and holds back no other. Vectorize shows
a new vector some seconds late, and words find the entry until then. The native service embeds
an entry when it is written.

A result has up to five entries by meaning and five by words, in turns. A value above
2 KiB is cut, and an entry that no longer fits into the tool output is left out.
`memory_get` returns the whole value.

## Queue a follow-up during inference

Use a stable message ID scoped to the authenticated space and run. The Worker
client returns a zero-based position. An identical retry returns the same
position. Changing the content under an existing ID returns a conflict.

```ts
const position = await client.enqueue(runId, "follow_01", "Include the tax breakdown.");
// Then step the run, or call drive for a background run.
```

On the native host, POST JSON to the run's `/enqueue` action with
`{"message_id":"follow_01","content":"Include the tax breakdown."}`.
Enqueue does not require If-Match or modify the run version. An accepted
message keeps the run for another 24 hours. A message for a run that is over
gets 404 or 409 and is not stored. The caller
continues the normal versioned step loop. When the stored inbox_cursor
exceeds the accepted position, that message has entered the conversation.
Check the run status separately for completion or retry.

The append log accepts 64 IDs per run and 16 KiB of UTF-8 per message.
Use letters, digits, underscores or hyphens for IDs of 1 to 64 characters.
Start another run when that lifetime limit or the model budget is reached.
A model call already in progress keeps its original input. One message
enters the next eligible primary model step, after pending tools and reviews.
A completed answer remains in history when a follow-up reopens the run.
Failed runs and runs with an unknown result require retry. Cancellation and exhaustion stop delivery.

The log lives in the fresh D1 and PostgreSQL schemas. Its position advances
in the same checkpoint as the run state. This protects against duplicate
conversation entries after restart. A crash during a model call leaves the
run [`Unknown`](../harness/protocol/README.md#lost-model-calls), and only an explicit
retry repeats the call.
