# Native run service

The Rust service stores run state, artifacts, and the memory of each space in PostgreSQL
with pgvector. Several replicas can share a database. Runs are
[sealed with a key of the app](../protocol/README.md#run-key). Each step claims
the run with one short write before calling a provider or tool and holds no
database connection during the call. PostgreSQL commits tool writes and the
run update together. If a process dies during a provider call, the run becomes
[`Unknown`](../protocol/README.md#lost-model-calls) and only an explicit retry
repeats the call. Every replica erases expired runs at its start and every five
minutes.

## Configuration

| Variable | Value |
| --- | --- |
| `DATABASE_URL` | PostgreSQL connection URL. Install pgvector on the server and enable the `vector` extension in the database. The service creates its tables at startup. |
| `INTELLIGENCE_ENVIRONMENT` | Name of this deployment, such as `production`. Tokens for another name are refused. |
| `MODEL_ROUTES` | [Model routes](../../docs/runs.md#model-selection-and-checkpoint-compatibility) as JSON. Each target names its provider. |
| `ANTHROPIC_API_KEY` | Required when a route names `anthropic`. |
| `OPENROUTER_API_KEY` | Required when a route names `openrouter` or an embedding model is set. |
| `INTELLIGENCE_EMBEDDING_MODEL` | Optional OpenRouter embedding model. Memory search then ranks entries by meaning. An entry without a vector of this model and its width is [found by its words](../../docs/runs.md#memory-search). |
| `ANTHROPIC_BASE_URL`, `OPENROUTER_BASE_URL` | Optional HTTPS address in front of a provider. The defaults are `https://api.anthropic.com` and `https://openrouter.ai/api/v1`. |
| `INTELLIGENCE_SEARCH_URL` | Optional trusted JSON search endpoint. The service sends a GET with the query in the `q` parameter. |
| `INTELLIGENCE_BROWSE_HOSTS` | Optional comma-separated hostnames. Browsing permits exact HTTPS hosts on port 443 that resolve to public addresses. |
| `INTELLIGENCE_S3_BUCKET` | Optional pre-existing S3-compatible bucket for artifact contents. PostgreSQL stores the contents by default. |
| `AWS_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`, `AWS_ENDPOINT`, `AWS_ALLOW_HTTP` | Access to the [artifact bucket](#s3-compatible-artifacts). |
| `INTELLIGENCE_BIND` | Listen address. The binary defaults to `127.0.0.1:8080`. The image defaults to `0.0.0.0:8080`. |

The service calls the providers itself and trusts the certificate authorities of
the system, or those in `SSL_CERT_FILE`. It refuses to start with a model address
that is not HTTPS or that contains credentials. A model call ends after two minutes.

Use `docker compose -f harness/deploy/compose.yaml up --build` from the repository
root with the environment and provider variables set. Then
[register an app](../protocol/README.md#let-an-app-in). Compose includes a PostgreSQL
database with local development credentials and a named data volume.

## S3-compatible artifacts

Set `INTELLIGENCE_S3_BUCKET` on every service replica to store new artifact
contents in a bucket. The S3 client reads `AWS_REGION` and the standard AWS
credential environment variables. For an S3-compatible provider, set
`AWS_ENDPOINT` to its HTTPS endpoint. Set `AWS_ALLOW_HTTP=true` only for
local testing. Give the service credentials read and write access under the
`artifacts/` prefix. Use the same bucket and endpoint on all replicas.

PostgreSQL keeps the tenant-scoped artifact record and publishes a pointer to a
new object in the same transaction as the run update. Existing PostgreSQL
artifact contents stay readable. An overwrite or interrupted database commit
can leave an unreferenced object. Preserve referenced objects when cleaning up
old data.

## Kubernetes

Build and publish the image for your cluster architecture.

```sh
docker build -f harness/deploy/Dockerfile -t intelligence-native:local .
```

Install gVisor on the nodes that run this workload. Use the cluster's existing
RuntimeClass or register `runtimeclass.yaml` if its container runtime exposes
the `runsc` handler. Set `runtimeClassName` in `workload.yaml` to the registered
class. For a mixed-runtime cluster, configure RuntimeClass node selection.

Create the namespace-local Secret `intelligence-native` with the environment
entries listed above that you use. The Deployment passes all of them on. Set the deployment image to the reference
published to your registry, preferably by digest. Configure your TLS
termination before opening the service to clients. The Service is internal
to the cluster.

## HTTP API

Sign every run request with an [app token](../protocol/README.md#token). It
names the space. Add the [run key](../protocol/README.md#run-key). Run IDs allow up to 64 ASCII letters, digits, hyphens and
underscores.

| Request | Effect |
| --- | --- |
| `POST /runs/{id}` with `{"goal":"..."}` | Create a run, version 0. |
| `DELETE /runs/{id}` | [Delete the run](../protocol/README.md#end-of-a-run) and its queued messages. |
| `GET /runs/{id}` | Read current state. |
| `POST /runs/{id}/step` | Execute one pending effect. |
| `POST /runs/{id}/approve` | Resume a run waiting for approval. |
| `POST /runs/{id}/compact` | Keep the goal and latest complete tool group when Ready and idle. |
| `POST /runs/{id}/retry` | Resume a failed run, or repeat a step with an unknown result. |
| `POST /runs/{id}/cancel` | Cancel a run. |
| `GET /healthz` | Check process liveness. |
| `GET /readyz` | Check database connectivity. |

Run responses include a `version` integer, a `run` object, and the version in
the `ETag` header. Send that ETag as `If-Match` to advance, approve, retry,
cancel or delete. A step raises the version twice, when it starts and when it ends. A missing version yields 428. A stale version yields 412. A busy run,
duplicate create, or unavailable transition yields 409.

Memory and artifacts share keys across runs within their space. A put replaces
the current value for its key. [Memory search](../../docs/runs.md#memory-search) returns
entries by meaning and by words. Browse and search return bounded responses to the model.

Use the [run guide](../../docs/runs.md) to drive work, reject proposals,
and reconcile external receipts. Only a trusted app server should hold a signing
key. The native server does not run operator-side adapters inside its pod.

See [model selection](../../docs/runs.md#model-selection-and-checkpoint-compatibility) for space grants, delegate models and checkpoint checks.

## Distributed jobs

Build the operator image from the repository root with
`docker build -f harness/deploy/jobs.Dockerfile -t intelligence-jobs:local .`.
The optional [worker Deployment](jobs.yaml) runs two gVisor replicas.
Use a registry image pinned by digest when preparing a cluster rollout.
Keep the native API and model credentials in the native service.

Provision a dedicated PostgreSQL database per space. The worker role creates
the `agent_jobs` schema on first use. [SeaORM](../crates/intelligence-database/README.md) manages table versions. Configure the same
`intelligence-jobs` Secret for every replica and the trusted submitting process.

| Variable | Value |
| --- | --- |
| JOB_DATABASE_URL | Direct PostgreSQL connection string with verified TLS. Session locks require a stable session. Transaction pooling is incompatible. |
| JOB_APP | Registered app id |
| JOB_SPACE | The app's own name for the space. The database belongs to `<app>_<space>`. |
| JOB_ENVIRONMENT | `INTELLIGENCE_ENVIRONMENT` of the run service |
| JOB_KEY_ID | Id of the registered key |
| JOB_ENDPOINT | Stable HTTPS API origin without a path, trusted by the container. The sample HTTP ClusterIP needs a TLS front end. |
| JOB_KEY | [Secret of the app](../protocol/README.md#let-an-app-in). The worker signs every request with it. |
| JOB_SEAL | [Secret for the run keys](../protocol/README.md#run-key), the same for every worker on this database |
| JOB_DAILY_MICROS | Shared daily allowance in positive integer micro-units |
| JOB_CALL_MICROS | Per-call reservation in the same units. The default worker conservatively retains this charge when rates are absent. |
| JOB_MODEL_RATES | Optional JSON map from the model name in the `usage` of a run to its rates, for example `{"model":{"input":3000000,"output":15000000,"cache_read":300000,"cache_write":3750000}}`. A rate is the price of a million tokens in micro-units. Without `cache_read` such tokens cost the input rate. A call that wrote to a cache keeps its whole reservation until `cache_write` is set. |
| JOB_ROUTE | Optional permitted model alias, default `default` |
| JOB_CONCURRENCY | Concurrent groups per replica, 1 through 4, default 2 |

Use `intelligence_jobs::jobs::Jobs::submit` with an immutable key and Terms. Configure the same agent_jobs search path and owner tuple as the worker.

A job can last longer than the 24 hours of its runs. The [run guide](../../docs/runs.md#detached-groups) says what it
keeps. Use its controls for inspection,
approval waits, cancellation and acknowledgement. A PostgreSQL session lock
protects each group. Losing that session releases ownership once PostgreSQL
detects the disconnect. The next claimant advances the generation to reject
stale writes. Replicas share poll times and daily ledger.
Use synchronized clocks and identical limits on all replicas. Each active
group needs a dedicated connection plus transient connections for children.
A worker crash can leave an unsettled model reservation. Reconcile it before
retrying the same version. An upstream request already in flight can finish.

SQLite workspaces remain separate. Follow the [handoff guide](../../docs/migration-review.md) to resume pending jobs on the current schema.
Separate worker modes cover groups and conversations. Approval credentials
and other operator workflows remain under the trusted operator's control.
Run `bash harness/tests/test-distributed.sh` to exercise lock contention and forced
container termination on an isolated local network.

## Conversation timers

Use [the conversation Deployment](conversations.yaml) alongside the group
workers. It uses the same image and a separate Secret named
`intelligence-conversations` with the same required variables as distributed
jobs. Set `JOB_MODE=conversations` as in the manifest. Use a dedicated
database per space and identical endpoint, principal and route across replicas. The
first advance binds that identity. The daily ledger is shared with detached
groups in the same database. Each replica processes up to JOB_CONCURRENCY sessions concurrently
and scans again five seconds after a pass.

Use `intelligence_jobs::conversations::Conversations::schedule` with a session, operation, input and deadline.

Use Unix seconds. Placement uses database time and selects one due head per
session per scan. Each worker takes a session lock before driving a turn.
Use `queue.history("planning")` for placed turns and
`queue.withdraw("planning", "review-42")` to withdraw an unstarted input.
A worker waits for the normal approval or receipt when required, and for a
retry or cancel when the result of a model call is unknown. A turn whose run
expires ends as `expired`, and the next turn can start. Existing
SQLite timers are not migrated automatically.
