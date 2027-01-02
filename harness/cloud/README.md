# Cloudflare Worker

This deployment runs the Rust agent loop on Workers. D1 stores each run and its
version under the authenticated tenant. R2 stores artifacts under that tenant's
prefix. D1 stores exact memory values, and OpenAI embeddings via AI Gateway and Vectorize provide
similarity search with the tenant as the namespace. The `search` and
`memory_search` tools query that namespace. Browser Run returns markdown from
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

Put a JSON mapping of tenant IDs to unique, randomly generated bearer tokens in
the `TENANT_TOKENS` entry of an ignored `.dev.vars` file. Each token needs at
least 32 bytes. Use a different token per environment. The local Worker can
create, read and cancel runs with simulated D1 and R2. Set
`INTELLIGENCE_REMOTE_BINDINGS=1` and an authorized Cloudflare account to exercise
Vectorize and Browser Run against designated resources.

## Configure an environment

Create a D1 database named `intelligence-state`, an R2 bucket named
`intelligence-artifacts`, and a Vectorize index named `intelligence-search-openai-v1`.
Use 768 dimensions with cosine similarity for `text-embedding-3-small`.
Re-embed prior D1 entries before switching search traffic. Keep vectors from
different models in separate indexes even when dimensions match. Export
`INTELLIGENCE_D1_ID` and run `pnpm run db:generate` from this directory. Apply the generated batch to a fresh D1 database with
`pnpm exec cf d1 migrations apply "$INTELLIGENCE_D1_ID"`.

Set `CLOUDFLARE_ACCOUNT_ID`, `AI_GATEWAY_ID` and `OPENAI_MODEL` for the Worker
build. Set `AI_GATEWAY_ID=intelligence` and keep authentication and BYOK-only mode enabled. Configure the OpenAI provider
key under its default key alias. Set the Worker secrets `AI_GATEWAY_TOKEN` and
`TENANT_TOKENS`. Set `BROWSER_ORIGINS` to a comma-separated list of HTTPS
origins you authorize. An empty value disables browsing. Browser Run uses the
Worker binding and applies a same-origin request filter. Memory changes can take
time to appear in Vectorize search.

Use `pnpm run build` to package the Worker. To validate the package without
uploading it, run `pnpm exec cf deploy --prebuilt --dry-run` from this directory.

## Run API

| Request | Behavior |
| --- | --- |
| `GET /health` | Check that the Worker is serving requests. |
| `POST /runs/{id}` | Create a run with the JSON body `{"goal":"..."}`. |
| `GET /runs/{id}` | Read the saved run. |
| `POST /runs/{id}/step` | Execute its pending model request or tool call. |
| `POST /runs/{id}/approve` | Approve the pending tool call. |
| `POST /runs/{id}/compact` | Keep the goal and latest complete tool group when Ready and idle. |
| `POST /runs/{id}/retry` | Retry a failed run. |
| `POST /runs/{id}/cancel` | Cancel a run. |

Send `Authorization: Bearer <token>` for all run requests. IDs may contain
letters, digits, underscores and hyphens, with a maximum of 64 bytes. Send
`Content-Length` on creation. Successful run responses contain `version` and
`run`. For actions on an existing run, pass its version as a quoted
`If-Match` value, such as `If-Match: "0"`. A version mismatch returns 412.
Concurrent changes and actions that cannot proceed in the current state return
409. Read the saved run before retrying either response.

A step claims the current version before making an external call. An
interrupted claim expires after ten minutes. A later worker can reclaim it, so
external calls can repeat after an interruption. D1 memory writes and R2
artifact writes replace the same tenant-scoped key on retry.

## Background execution

After creating a run, send an authenticated `POST /runs/{id}/drive` without
a body. A 202 response means the SQLite-backed RunDriver Agent scheduled a
wake. Each wake reads D1 and attempts one versioned step. It stops when the
run leaves Ready. Call drive again after approval, a receipt, or a manual retry.
The Agent stores the tenant name and run ID. It resolves the bearer token from
the current Worker secret at wake time. External actions require the trusted
operator client described in the [run guide](../../docs/runs.md).

See [model selection](../../docs/runs.md#model-selection-and-checkpoint-compatibility) for tenant grants, delegate models and checkpoint checks.

## Conversation timers

Use the tenant bearer token with
`PUT /conversations/{session}/timers/{operation}` and a JSON body such as
`{"input":"Review totals","due":1900000000}`. The timestamp is Unix seconds.
Use GET on the same path for the run ID, state and final answer. DELETE
withdraws a scheduled input. Changed terms under an existing ID return 409.
The default route handles these turns. Use the existing run controls to
resolve approval waits and external receipts.

A session Agent stores inputs, pinned goals and results in SQLite. It arms
the earliest deadline, polls active runs at roughly ten-second intervals
and schedules a five-minute backstop while work remains. These wakeups
consume resources even for distant deadlines. Keep the same tenant ID
and do not remove its token while a run is active. Avoid registering the
same work in both operator and Agent queues.

Run `pnpm run test:spaces` after building the Worker locally. The fixture pre-cancels the run before scheduling.

## Trusted Service Binding client

Use `spaceClient(binding, authorization)` in the calling Worker. It exposes
`start`, `read`, `drive`, `cancel`, `approve`, `reject`, `retry`, `compact` and
`receipt`. Bind each client to a verified user. Restrict review methods to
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
The fresh D1 baseline includes the nullable memory.indexed marker. Do not
point this build at a database created with the earlier baseline.

## Scheduled index recovery

Set `INDEX_REPAIR_CRON` in the build environment to a Cloudflare cron expression
such as `*/5 * * * *` to register the scheduled handler on the next deployment.
Omit it to leave periodic processing disabled. No public repair route is
exposed. Each tick attempts one pending memory per configured space, in
batches of four spaces. The handler uses the existing BYOK embedding
connection. Failed writes remain pending for later ticks. Size the schedule
and number of spaces for the Worker's subrequest and inference budgets.

For queued input see [the run inbox](../../docs/runs.md#queue-a-follow-up-during-inference).
Use the new baseline with both the run_inbox table and memory.indexed column.
