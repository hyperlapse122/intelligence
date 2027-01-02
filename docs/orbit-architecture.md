# Intelligence Orbit project boundaries

This page describes the repository as it is. The [target architecture](architecture/README.md) describes where it goes
and which pull requests bring it.

| Owner | Responsibilities | Local verification |
| --- | --- | --- |
| [Orbit](../apps/orbit/legacy/README.md) | Python application, browser assets, identity, workflows, sources and encrypted projections | `uv sync --locked --project apps/orbit/legacy` then `uv run --locked --project apps/orbit/legacy python -B -m unittest discover -s apps/orbit/legacy` |
| [Life host](../apps/orbit/legacy/crates/intelligence-life-host/Cargo.toml) | JSON pipe into the Rust knowledge and personal workflow domain | `cargo build --locked -p intelligence-life-host` |
| [Cloud Worker](../harness/cloud/README.md) | Worker entrypoint, service client, build configuration and local contract tests | Run the Worker guide from harness/cloud |
| [Android app](../apps/orbit/android/README.md) | Jetpack Compose, Keystore, WorkManager and shortcuts widget | Run `./gradlew testDebugUnitTest lintDebug assembleDebug` from apps/orbit/android |
| [Apple apps](../apps/orbit/apple/README.md) | SwiftUI clients, encrypted drafts and background refresh | `bash apps/orbit/apple/verify.sh` on macOS with XcodeGen |
| [IntelligenceApple](../apps/orbit/apple/IntelligenceApple/README.md) | Swift package for selected calendars, reminders, shared text and snapshot delivery | Run package tests on an iOS simulator and the [SwiftUI fixture](../apps/orbit/apple/ios-eventkit/Host.swift) on a separate simulator with access |
| [Intelligence.sln](../apps/orbit/dotnet/README.md) | .NET 8 MIP File SDK wrapper and independent OAuth probe | `dotnet build apps/orbit/dotnet/Intelligence.sln -c Release` |
| [Orbit installer](../apps/orbit/legacy/deploy/installation.md) | Installation script and service units | `python3 tools/repo-check check paths` and the isolated installation smoke test |
| [Native service and job images](../harness/deploy/README.md) | Images, manifests and operator instructions | `python3 tools/repo-check check paths`, then `bash harness/tests/test-native.sh` and `bash harness/tests/test-distributed.sh` |

For full Python integration tests set LIFE_HOST to the absolute path of the compiled life_host binary and TEST_POSTGRES_DSN to a disposable PostgreSQL database with schema creation privileges. The install script still produces `bin/life_host` and `deploy/sources` inside the installation prefix. This keeps existing service commands working. The repository stores the application under apps/orbit/legacy. Regenerate the pinned pip input from the project lock after changing dependencies.

```sh
uv export --project apps/orbit/legacy --locked --no-hashes --no-header --no-annotate --format requirements-txt > apps/orbit/legacy/requirements.txt
```

## Workflow ownership

The authenticated host selects the person and team. A Studio draft is provisional. The browser lets the user edit the query, read steps and up to 21 personal calendar proposals. The server validates the exact plan, records an idempotent request ID and stores a copy in the encrypted goal transaction. Execution uses that ordered list. A separate approval binds the destination and payload before dispatch. Team goals can only read. Manual runs return their results once. The scheduler retains encrypted results for up to 24 hours, subject to the [retention limits](../apps/orbit/legacy/goals.md). The activity view shows execution history and pending decisions.

The graph projection stays scoped to the caller. Export uses an ordered NDJSON stream, rechecks permissions for each page and checks the browser session for each record. The final end record distinguishes a complete transfer from an interrupted one. A source truncation flag identifies incomplete extraction even after successful transfer. See [graph storage](../apps/orbit/legacy/graph_store.md).

## Design decision

Arena compared four proposals on a 0–2 scale. The columns score native ownership, install compatibility, approval boundaries and bounded streaming respectively.

| Candidate | Ownership | Compatibility | Approvals | Streaming |
| --- | ---: | ---: | ---: | ---: |
| 1 | 2 | 2 | 2 | 1 |
| 2 | 2 | 2 | 2 | 2 |
| 3 | 2 | 2 | 2 | 2 |
| 4 | 2 | 1 | 2 | 2 |

Candidate 2 supplied the base because it identified the installed command contract. Candidate 1 added the isolated install check. Candidate 3 added stale-plan checks through request fingerprints and candidate 4 supplied explicit per-language build entrypoints. All four converged on native packages. The configured judge pool had only the runners' vendor, so the independent cross-vendor step was skipped. A single container could not own both EventKit permissions and the Linux MIP runtime. Existing activity polling remains in place. NDJSON is used for export, where each record is saved once and completion can be verified.

Interrogate reproduced stale relative dates, ambiguous calendar requests, Korean entity particles, unrelated consolidation results and moved documentation links. Regression tests and link checks cover the corrections. The review of streaming and the separate review of execution order found no reproducible failures. The later native client release added scoped retrieval of completed scheduled runs.

## Verification record

The installed release passed the three-hop, scheduler, duplicate suppression and encrypted recovery smoke test. The browser test revised a personal event, added a recommendation and reached pending approval without sending data. A second run against the installed release removed a step by conversation and returned the scoped Atlas citation. The Python suite passed 166 tests. Rust passed 57 tests across intelligence, intelligence-life-host and workspace-check. The Worker bundle and local contract suite passed. The Release build of the MIP solution produced zero warnings and errors.

On the linked Mac, Xcode 27.3 built the package for a fresh iPhone 18 Pro simulator running iOS 27.3. Xcode could not enumerate the isolated simulator set directly, so the test bundle was built for testing and executed with the XCTest runner. Shared text, upload validation and withdrawal passed. The separate SwiftUI fixture reproduced a reminder callback isolation failure and verified both synthetic snapshots after the callback was marked @Sendable. The six package files matched the tested copy by SHA-256. The test used local simulator data only.

## Native clients and concurrent writers

Arena compared four designs against recovery from a lost response, approval integrity, scope isolation and Apple background execution. All four combined local editing with server reconciliation. We chose B's server-owned revision and encrypted result store. A contributed per-item decisions, C the rule against replaying stale mutations, and D the background refresh triggers. The four runners shared a provider, so the selection used a direct comparison without a cross-provider vote.

The [native apps](../apps/orbit/apple/README.md) share the server's workflow, evidence and policy code. Device enrollment is personal. Each person has one draft per scope. The server compares revisions and records the request digest under the same PostgreSQL lock. Two devices editing one revision get one commit and one conflict. The losing device keeps its draft and displays the server text. Choosing the local text rebases it onto the observed server revision. Another change can cause another conflict. Identical retries on the same device return the committed revision while that revision is current.

A goal with multiple events validates the complete batch before any approval becomes visible. Each approval binds the exact target and proposed change. The delivery queue handles external writes independently. A successful review does not guarantee that an external service accepted the change. See [scheduler retention](../apps/orbit/legacy/goals.md) and [multi-device collection uploads](../apps/orbit/legacy/icloud.md).

Interrogate reproduced a stale availability flag after 17 results in one tick, optional permission failures clearing a device session, and duplicate submissions after a lost reply. The scheduler now reports availability after eviction. The apps check features, fall back to personal scope on team access loss and persist each queued submission ID across process restarts. Check existing goals before manually creating a new submission.

## Offline sync and continuity

Both clients use the authenticated native endpoint. Existing clients may continue using sync. A device first requests delta with an empty cursor and an explicit workspace. The response carries current features, membership, pending reviews, draft metadata, targets and a replacement set of rows. Later responses send only changed and deleted weekly agenda entries and goals. The client commits the resulting rows and cursor together. Approval and run requests remain online.

For an already paired device with readable teams, opting out of personal read access returns an empty personal delta with reset enabled, no features and a zero offline lifetime. The device clears the personal replica and retains the authorized team queues. Personal data operations still require personal read access. When no workspace remains readable, a personal delta returns 403 and the client removes the account.

Each device keeps a server manifest of row hashes for up to 16 scopes. An unknown cursor, scope eviction, another device's cursor or a lost response triggers a full replacement. The native week starts on Monday in the account time zone. It includes overlapping events, tasks due this week and completions recorded this week. Older overdue tasks remain in the separate review backlog. If the weekly projection itself is incomplete the request fails before the cursor advances. This reduces transfer volume. Computing the delta still requires projecting the current weekly report and goals on the server.

Corpus requests read the existing Rust knowledge projection in pages of 64. They require read, ask, graph, resolve and index. The stamp binds the person, scope and projected content. A matching first page renews offline use. A changed corpus invalidates the old copy and requires downloading all pages. Changes during pagination produce HTTP 409. Clients publish only complete downloads. Offline keyword matching uses authorized document text and metadata. The original files and server inference stay on the server.

The account and corpus each have a 24-hour offline window measured by the device clock. A known loss of access invalidates the affected local view. A disconnected device cannot receive immediate revocations. Reconnect to check permissions and replay queued goal submissions under their original IDs. Explicitly disabled goal access discards pending local goal edits. The Apple Handoff activity and both platforms' widgets carry a destination without the document, query, draft or device credential.

## Phase 1. Search and sync policy

The native clients use `corpus_delta` for a per-device, per-scope diff. The original `corpus` endpoint remains available to older clients. A changed citation removes its old ID and adds the new document. The server pages through the authorized corpus at a consistent stamp and records only row hashes in the device manifest. Cold sync and a stale cursor require a complete replacement in one response. The server still scans the corpus and holds the response in memory.

Configure `embedding_file` on the personal or team profile to load a local word2vec text file. Its first line contains the word count and dimensions. Each subsequent line contains one case-folded word and its coordinates. The server averages normalized vectors, weights repeated terms up to four times and expands the query with matching documents. Without a model, the fallback uses sparse hashed word features and optional `search_aliases` (a per-scope dictionary from word to canonical term). It cannot infer unseen synonyms without matching context. The mobile clients use the supplied document vectors and lexical matches to find related entries locally.

Account [limits](../apps/orbit/legacy/goals.md) can shorten offline validity to zero. Changes reach disconnected devices on their next contact. A client that supplies the original draft text can reconcile independent line edits against one of 32 recent revision hashes. Overlapping edits or a structural change require manual resolution.

### Design decision

Arena compared device manifests (A), a shared embedding contract (B), extensions to the existing authenticated coordinator (C) and scoped, cited views (D). We selected C and incorporated A’s cursor resets, B’s vector format and D’s cited results. Swarm assigned separate files to each platform and domain. All panel models were from the same vendor, so no independent vendor vote was available.

## Phase 2. Conversation and capture

Web, Apple and Android call the same workspace actions through their existing sessions. A device credential is checked again after dispatch. Team membership comes from the current directory. Only personal administrators can edit membership, using the directory revision displayed when they opened the form.

Each scope retains the last 20 turns in encrypted account state. Answers from an older corpus generation disappear from history. The default answer comes from the knowledge host. Setting `ai.chat` to true sends the question and up to three 512-character excerpts to the configured model when AI is allowed. The local answer remains available on provider failure. Linked search matches are related documents and may differ from the host’s answer evidence.

Capture accepts personal attachments up to 640 KiB. Use UTF-8 text or describe an image, audio recording or binary file. Only the description, filename and initial text enter search. The original can be retrieved with `capture_get` by ID subject to memory and read access. Keep the request ID unchanged on retry. The [Android notification channel](../apps/orbit/legacy/android_push.md) signals a refresh without including document contents.
