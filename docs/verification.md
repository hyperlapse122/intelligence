> Historical checks before the Rust migration. Paths are the ones in use up to commit 3623108, before the product directories. See [current checks](migration-review.md) for the replacement suite.

# Verification record

The two source revisions and outstanding feature gaps are in [parity](parity.md).
Local checks used fixtures unless marked as remote. No application was
deployed and no messaging channel was added.

| Boundary | Check and observation |
| --- | --- |
| Rust | Formatting, Python workspace policy and its tests, strict workspace and wasm32 Clippy passed. Thirteen Rust tests passed including checkpoint recovery, tool identity after failure, malformed batches, compaction, external claims and tenant mapping. |
| Native | Ten contracts in `bash scripts/test-native.sh` passed against a disposable PostgreSQL/pgvector server. The provider fixture exercised fallback on 503, a versioned question, parallel synthesis, operator receipts, scheduled recovery and restart during approval. |
| Local model | Ollama qwen3-coder:30b requested artifact_put and artifact_get for demo. The operator approved the write. The native service returned the stored value tulip to the model and completed with tulip at version 5. |
| Container | The final non-root native Docker image ran with a read-only root and dropped capabilities. The readiness check returned HTTP 204 and run creation returned Ready. |
| S3 | A local Moto endpoint exercised the S3 client, tenant isolation, overwrites, PostgreSQL fallback reads, restart and an oversized object. No live object store was used. |
| Cloudflare | worker-build release, cf build and cf deploy --prebuilt --dry-run passed. Local Vite/workerd loaded the release module. The D1 fixture supplied a pending tool batch. The Agent alarm attempted an R2 read, paused at a skill approval and accepted one receipt before cancellation. |
| Operator | Forty-five tests across the local Worker, receipts and workspace components, including delegated drafts, monitoring, OAuth, policy, loopback voice, pinned skills and sandbox validation, passed. Five sandbox tests including three Docker execution tests passed separately. Two validation tests belong to both sets. |
| Kubernetes | Strict schema checks passed for the Deployment, Service, RuntimeClass and generated Job. No cluster workload ran. |
| Telephony and integrations | Automated tests used loopback fixtures for KAT, Telnyx, GitHub, paired control and MCP. The separately authorized KAT call is described below. |

## Remote storage checks

Using the cf CLI with temporary H82 resources, the D1 migration, run insert and conditional revision update passed. R2 returned the uploaded fixture. A three-dimensional Vectorize configuration was rejected before creation. The project preset accepted a synthetic 768-dimensional vector and returned its ID in a nearest-neighbor query after indexing. The test deleted the object, bucket, database and index and verified the resource names were absent from the lists. No Worker was deployed. These checks covered storage APIs independently of Worker bindings.

## Operator and service follow-up

The updated local suite passed 60 tests including Docker execution, JavaScript
review and replay, typed Python plugins, report approvals, watch revocation and task reset. The
native suite passed seven contracts including group cancellation after restart.
Strict kubeconform validation passed for the Node.js Job, Deployment, Service
and RuntimeClass. No cluster workload ran.

Before adopting BYOK-only routing, the H82 cf CLI returned one 768-dimensional Workers AI embedding for a sample
document. Browser Run converted inline fixture HTML to Markdown. Neither check
used a deployed Worker or sent application data.

## Remote BYOK and telephone checks

The authenticated H82 intelligence gateway had BYOK-only mode enabled before
inference. OpenAI gpt-4.1-mini and Anthropic claude-haiku-4-5 returned the
expected word. OpenAI text-embedding-3-small returned 768 dimensions.
ElevenLabs eleven_multilingual_v2 returned 47,554 bytes of 8 kHz μ-law audio.
Temporary account run tokens were deleted after testing.

A temporary HTTPS tunnel passed signed callback, invalid-signature and
WebSocket playback checks. One authorized KAT call used per-call VoiceML and
status URLs without changing inbound routing. KAT reported completed with a
duration of seven seconds. The stream returned the final playback mark.
Recording was disabled. The tunnel and callback listener were stopped.
This first call verified a one-way announcement.

## Live bidirectional KAT test

A separate authorized call used the authenticated BYOK-only intelligence
gateway with OpenAI gpt-realtime-mini. The preflight exercised a synthetic
ElevenLabs question, a generated audio answer and a playback echo. The first
temporary DNS registration timed out before dialing. The replacement passed
the public callback checks and sent one dial request.

KAT reported completed after 60 seconds. The bridge detected six end-of-speech
events and received six corresponding audio responses. The greeting and five
answers received playback marks. During the other answer the bridge detected
speech, cleared playback, requested truncation and received a new answer.
The measured interval from server-side speech end to the first model audio
delta ranged from 0.36 to 0.47 seconds. It excludes silence detection and
downstream device playback. No call content was used for semantic grading.

The carrier recording flag and input transcription were off. Test logging
retained event names and timings only for the conversation. The temporary
webhook, tunnel and account run tokens were removed, and the line was checked
for temporary routing. The 21 voice, gateway, integration and policy tests
passed, including interruption and stale playback marks.

## Model routes, compaction and receipt recovery

The local follow-up passed 13 Rust tests, 65 Python tests including Docker
sandboxes, 10 native PostgreSQL contracts and one local Worker contract.
Both hosts rejected unauthorized or changed routes before dispatch. Both
preserved pending approvals during attempted compaction and compacted complete
groups on an idle run. The native fixture observed different primary and
delegate models and output caps. An interrupted receipt delivery resumed
without executing the adapter twice. The local Worker release build and
strict host and wasm32 Clippy checks passed. This round used no live models,
carrier calls or deployments.

## Goals, learning reviews and booking evidence

The follow-up passed 77 local Python tests, including Docker sandboxes,
and 11 native PostgreSQL/pgvector contracts. The local provider fixture
returned a premature answer, then a matching answer after a restart.
The ledger retained both unpriced reservations and prevented a third call.
File checks rejected missing evidence even with an exact answer. Mock review
tests covered independent spending limits, interrupted responses, approval
and stale skill versions. Signed fixture events exercised offer, confirmation,
cancellation, expiry, redaction and replay rejection. No live booking provider,
model, deployment or phone call was used for these checks.

## Release gaps

End-to-end remote Worker binding calls remain unverified.
D1 and Vectorize writes can diverge after interruption. Neither server can
guarantee a single provider charge across a crash. Verify provider limits,
reconciliation, identity policies, tenant-specific backups and telemetry
before admitting production data. The on-premises browser adapter reads
bounded HTTPS responses and does not execute page JavaScript. The [operator
guide](runs.md) explains which actions require a trusted Rust operator.

## Detached groups and skill consolidation

The local run passed 84 operator tests, 12 native integration tests against
temporary PostgreSQL with pgvector, and the workspace policy test. The native
test recovered a queued group, read its completed summary twice with only
three synthetic model calls, and cancelled a child waiting for approval.
Operator tests exercised expiry, stale workers, external receipt reconciliation,
conflicting edits, revoked proposals and rollback. No live providers were used
for these checks.

## Automatic job polling

89 operator tests, 12 native integration tests and one workspace policy
test passed locally. Two workers contended for one job without duplicate
dispatch. A third group started while a slow first group was still running.
Restart preserved failure backoff, cancellation bypassed the delayed retry,
and shutdown stopped dispatch at a checkpoint. The native test used the
poller to complete the group against temporary PostgreSQL and pgvector.
These tests use one machine and synthetic model responses.

## PostgreSQL distributed workers

The local test run passed 14 native contracts, 89 operator tests and one
workspace policy test. Two independent workers raced for the same group.
The synthetic model saw two child calls and one summary. Concurrent budget
reservations with room for one call admitted one winner. Closing the lock
session allowed takeover and rejected a stale checkpoint.

The separate Docker test held a claim in one container, verified independent
work and contention in another, killed the owner and recovered both jobs in
a fresh container with a synthetic group response. Strict kubeconform checks
accepted both Deployments and the Service. No cluster rollout was performed.

## Timer recovery and claim ownership

Two concurrent SQLite scans after restart delivered each overdue turn once
in deadline order. Withdrawal prevented delivery after a context reset.
The PostgreSQL contract also paused a job between lock acquisition and
snapshot retrieval and verified that the superseded claimant yielded.
The independent Docker crash takeover check passed again.

## Timer runtimes

16 native and PostgreSQL contracts, 91 operator tests, one workspace policy
test and one local Cloudflare timer test passed. Two PostgreSQL clients
drove ordered follow-ups against a synthetic provider. The local Worker
verified authentication, replay, conflict, withdrawal, earlier scheduling
and reconciliation of a cancelled D1 run. The Worker build and strict
validation of four Kubernetes resources passed. The Docker takeover test
covers detached groups. Live inference, Worker eviction, the five-minute
repair interval and a cluster rollout were not tested in this pass.

## Recovery follow-up

The local Cloudflare build and timer contract passed. With the original
five-minute repair interval, a timer scheduled 14 seconds ahead survived
a full cf dev restart. The new process logged a D1 run read before any
client status request. GET then reported the pre-cancelled fixture as
cancelled. In a separate temporary build, the test removed the primary
schedule after PUT while retaining its ID and shortened the repair interval
to three seconds. The repair callback restored the missing schedule and
read the cancelled run before the first GET. This checks the recovery path,
not the full five-minute interval or production eviction.

The distributed Docker test now kills the session owner after it pins the
first goal. A competing container observes the session lock and queues a
follow-up. On takeover the replacement uses the same run ID and goal,
includes the recovered answer in the follow-up and makes no third dispatch.
The fixture substitutes a local runner for model inference.

## Private space contracts

The standalone Cargo consumer used identical session and operation IDs for
two users, restored its snapshot and continued only the first user's history.
The embedded storage test exercised approval, stale writes, memory and
artifacts. Native PostgreSQL tests rejected mismatched operator credentials
before writing. Two local Workers used a real Service Binding against the
compiled WASM module and simulated D1. An invalid credential returned 401,
another user saw 404 before creating their own run of the same name, and
cancelling that run left the first user's snapshot unchanged. The TypeScript
fixture also used the same channel ID under both credentials.
