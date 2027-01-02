# Cloudflare Worker

This deployment runs the Rust agent loop on Workers. D1 stores each run and its
version under the space of the signed request, [sealed with a key of the
app](../protocol/README.md#run-key) unless it is a background run. R2 stores artifacts under that tenant's
prefix. D1 stores exact memory values. With an embedding model, OpenRouter embeds them through AI
Gateway and Vectorize ranks them. The `search` and `memory_search` tools
[search memory](../../docs/runs.md#memory-search) by meaning and by words. Browser Run returns markdown from
operator-configured HTTPS origins.

## Local development

Install Node.js 26, pnpm, the Rust `wasm32-unknown-unknown` target, and
`worker-build` 0.10.0. Run the following in `harness/cloud`.

```sh
pnpm install --frozen-lockfile
export INTELLIGENCE_D1_ID=11111111-1111-4111-8111-111111111111
pnpm run db:generate
pnpm exec cf d1 migrations apply "$INTELLIGENCE_D1_ID" --local
pnpm run dev
```

Set `INTELLIGENCE_ENVIRONMENT=local` before the start and
[register an app](../protocol/README.md#let-an-app-in) in the local D1
database. The local Worker can
create, read and cancel runs with simulated D1 and R2. Set
`INTELLIGENCE_REMOTE_BINDINGS=1` and an authorized Cloudflare account to exercise
Vectorize and Browser Run against designated resources.

## Configure an environment

Create a D1 database named `intelligence-state`, an R2 bucket named
`intelligence-artifacts`, and a Vectorize index named `intelligence-search-openai-v1`
with 768 dimensions and cosine similarity. Every space and embedding model has a
namespace of its own in it, so vectors of two models are never compared. Export
`INTELLIGENCE_D1_ID` and run `pnpm run db:generate` from this directory. Apply the generated files to a fresh D1 database with
`pnpm exec cf d1 migrations apply "$INTELLIGENCE_D1_ID"`.

Set `CLOUDFLARE_ACCOUNT_ID`, `AI_GATEWAY_ID` and
[`MODEL_ROUTES`](../../docs/runs.md#model-selection-and-checkpoint-compatibility) for the Worker
build. Set `INTELLIGENCE_ENVIRONMENT` to the name of the deployment. Set `AI_GATEWAY_ID=intelligence`. Store the
Anthropic and OpenRouter keys that your routes need in the gateway, each under its default key
alias. The gateway needs these settings:

- Turn on authentication.
- Turn on "Require provider credentials". Each request also sends `cf-aig-no-wholesale`, so
  Cloudflare never pays for a call with the credits of the account when a key is missing.
- Turn off "Retry Requests", because a repeated call can be paid twice. Each request also sends
  `cf-aig-max-attempts: 1`, but nobody has tried yet whether a real gateway then never retries.

To search memory by meaning, set `INTELLIGENCE_EMBEDDING_MODEL` to an OpenRouter embedding model
that can return 768 dimensions, such as `openai/text-embedding-3-small`. You can set, change or
remove it at any time. Without it the Worker searches memory by words and uses Vectorize only to
delete the old vector of an entry that changes. Set the Worker secret `AI_GATEWAY_TOKEN` and
[register each app](../protocol/README.md#let-an-app-in). Set `BROWSER_ORIGINS` to a comma-separated
list of HTTPS origins you authorize. An empty value disables browsing. Browser Run uses the Worker
binding and applies a same-origin request filter. Memory changes take some seconds to appear in
Vectorize, and until then a search finds them by their words.

Use `pnpm run build` to package the Worker. To validate the package without
uploading it, run `pnpm exec cf deploy --prebuilt --dry-run` from this directory.

## Run API

| Request | Behavior |
| --- | --- |
| `GET /health` | Check that the Worker is serving requests. |
| `POST /runs/{id}` | Create a run with the JSON body `{"goal":"..."}`. |
| `GET /runs/{id}` | Read the saved run. |
| `DELETE /runs/{id}` | [Delete the run](../protocol/README.md#end-of-a-run) and its queued messages. |
| `POST /runs/{id}/step` | Execute its pending model request or tool call. |
| `POST /runs/{id}/approve` | Approve the pending tool call. |
| `POST /runs/{id}/compact` | Keep the goal and latest complete tool group when Ready and idle. |
| `POST /runs/{id}/retry` | Retry a failed run, or repeat a step with an unknown result. |
| `POST /runs/{id}/cancel` | Cancel a run. |

Sign every run request with an [app token](../protocol/README.md#token) and add the
[run key](../protocol/README.md#run-key). IDs may contain
letters, digits, underscores and hyphens, with a maximum of 64 bytes. Successful run
responses contain `version` and `run`. For actions on an existing run, pass its version as a quoted
`If-Match` value, such as `If-Match: "0"`. A version mismatch returns 412.
Concurrent changes and actions that cannot proceed in the current state return
409. Read the saved run before retrying either response.

A step claims the run before making an external call, which raises the version
once, and saves the result with another version. An interrupted step becomes
[`Unknown`](../protocol/README.md#lost-model-calls) after five minutes and only an
explicit retry repeats it. When the caller disconnects, Cloudflare gives the step up
to 30 more seconds to save its answer. A slower model call is cut off and becomes
`Unknown`, so keep the connection open until the step answers. D1 memory writes and R2 artifact writes happen before
the result is saved. They replace the same tenant-scoped key on retry.

## Background execution

Create the run with `"background": true` and without a run key, because the harness
must read it on its own. Then send a signed `POST /runs/{id}/drive` without
a body. A sealed run answers 409. A 202 response means the SQLite-backed RunDriver Agent scheduled a
wake. Each wake reads D1 and attempts one versioned step. It stops when the
run leaves Ready. Call drive again after approval, a receipt, or a manual retry.
The Agent stores the run ID and the app, key and routes of the drive request. Each
wake checks that the key is still registered and stops otherwise. External actions require the trusted
operator client described in the [run guide](../../docs/runs.md).

See [model selection](../../docs/runs.md#model-selection-and-checkpoint-compatibility) for space grants, delegate models and checkpoint checks.

## Conversation timers

Send a signed request with the `default` route to
`PUT /conversations/{session}/timers/{operation}` and a JSON body such as
`{"input":"Review totals","due":1900000000}`. The timestamp is Unix seconds.
Use GET on the same path for the run ID, state and final answer. DELETE
withdraws a scheduled or stopped input. Changed terms under an existing ID return 409.
The default route handles these turns. Use the existing run controls to
resolve approval waits, unknown results and external receipts. The runs of timers
are background runs, and the turns keep their input and answer as context for
later turns. Deleting the run of a turn clears that turn, also after the run expired.
Repeat a delete that ended with an error, because the turn may still be there. Later
turns that already quoted it keep the quote until their own runs are deleted. A turn
whose run expires ends as `expired`, and the next turn can start.

A session Agent stores inputs, pinned goals and results in SQLite. It arms
the earliest deadline, polls active runs at roughly ten-second intervals
and schedules a five-minute backstop while work remains. These wakeups
consume resources even for distant deadlines. Before you
remove a key, repeat the PUT with the new one. A due timer whose last PUT was
signed with a removed key gets the state `stopped`, and the later timers of the
session run. The same PUT with a registered key continues it. Avoid registering
the same work in both operator and Agent queues.

Run `pnpm run test:spaces` after building the Worker locally. The suite answers the model calls itself and kills the local
runtime to check what survives.

## Trusted Service Binding client

Use `spaceClient(binding, sign, seal)` in the calling Worker. `sign` gets each request
and returns its [app token](../protocol/README.md#token). `seal` gets a run ID and
returns its [run key](../protocol/README.md#run-key), or undefined for a background run.
The client exposes `start`, `read`, `drive`, `cancel`, `approve`, `reject`, `retry`,
`compact`, `receipt` and `delete`. Bind each client to a verified user. Restrict review methods to
authorized reviewers. Send the version of the reviewed snapshot for every
manual change. Pass receipt text as the third argument, limited to 16 KiB
of UTF-8. Read again after a conflict and review the new pending action.

The local test entrypoint intercepts embedding and completion requests and
simulates a lost Vectorize acknowledgement. The deployed entrypoint never
imports the fixture. Vectorize supplies ranked IDs and scores. The Worker
resolves current text in D1 under the authenticated tenant, ignores duplicate
and out-of-space IDs, and sends no text metadata with new vector writes.

For text-only routes, use `await client.stream(id, version)` to receive
newline-delimited JSON. Use `client.steer(id, version, instruction)` to
replace a ready run's goal between steps. See [live responses](../../docs/runs.md#live-responses-and-revised-instructions).
Apply every migration before you deploy. Do not point this build at a
database created before the SeaORM baseline.

## Scheduled work

A schedule every five minutes erases expired runs.

Set `INDEX_REPAIR_CRON` in the build environment to a Cloudflare cron expression
such as `*/5 * * * *` to repair the index as well from the next deployment on.
Omit it to leave the repair disabled. No public repair route is
exposed. Each tick embeds one memory entry without a vector of the current model in each of up to
100 spaces of apps with a registered key, four at a time. A search does the same for one entry of its space. The handler uses the existing BYOK embedding
connection. Failed writes remain pending for later ticks. Size the schedule
and number of spaces for the Worker's subrequest and inference budgets.

For queued input see [the run inbox](../../docs/runs.md#queue-a-follow-up-during-inference).
