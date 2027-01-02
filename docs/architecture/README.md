# Target architecture

Orbit becomes the first app of a repository that can hold several apps. It runs on Apple devices, Android, desktop and
the web, with a Rust server on two hosts and the agent harness that is already here.

**This is the target, not the code of today.** The owner approved it on 2027-01-02, based on commit `3623108`. It
arrives in 35 pull requests, listed in the [delivery plan](delivery.md). Until a pull request has landed, the
[current project boundaries](../orbit-architecture.md) apply to its part.

| Part of the target | Pull requests |
| --- | --- |
| Directories, ownership checks | 01 to 03 |
| Harness contract for apps | 04 to 06 |
| Store, sign-in, second app | 07 to 09 |
| Orbit core and server | 10 to 22 |
| Web and desktop | 23 to 27 |
| Apple and Android | 28 to 33 |
| Removal of the Python server, guides | 34 and 35 |

More detail: [data](data.md), [identity](identity.md), [clients](clients.md), [decision records](decisions.md),
[delivery plan](delivery.md). The [behavior ledger](../../apps/orbit/tests/README.md) lists what must not get lost on
the way, and [approved changes](../../apps/orbit/tests/approved-changes.md) lists what goes or changes on purpose.
Items such as A1 and B6 in these documents refer to that list.

Measured numbers come from prototypes that ran before the design was approved. Unless a text says otherwise, they ran on
one Linux development machine with synthetic data, PostgreSQL 18 and D1 in the local Workers runtime (`workerd`), without
network delay. Remote D1 and production limits were not measured.

## Shape

Each app owns a directory, a database, a job queue, its clients, its keys and its releases. Apps share three things: a
small Rust platform layer, the agent harness as a separate service, and the brand assets. An app never imports another
app, and nothing shared imports an app.

```mermaid
flowchart TB
  subgraph orbit["apps/orbit"]
    clients["Web, desktop, Apple, Android"]
    core["Client core in Rust<br/>offline copy, drafts, merge"]
    server["Server<br/>one router, two hosts"]
    db[("Own database<br/>D1 or PostgreSQL")]
    clients --> core
    clients -- "HTTPS" --> server
    server --> db
  end
  probe["examples/probe<br/>second app"]
  platform["platform<br/>store, identity, vault"]
  harness["harness service<br/>runs, model calls"]
  models["Model providers"]
  server --> platform
  probe --> platform
  server -- "signed requests" --> harness
  probe -- "signed requests" --> harness
  harness -- "HTTPS" --> models
```

```text
apps/orbit/
  app.toml                     app id, allowed crates, CI jobs
  crates/                      Rust crates of the app
  db/{postgres,d1}/            numbered migrations
  packages/{ui,sdk}/           shared React screens; generated TypeScript types and the WASM core
  web/                         TanStack Start, entries for Node and Workers
  desktop/                     Vite and TanStack Router, src-tauri
  apple/                       SwiftUI for iOS and macOS, collectors, widget
  android/                     Jetpack Compose
  dotnet/                      Microsoft Information Protection (MIP) wrapper and probe, unchanged
  tests/                       behavior ledger, test data, HTTP contract tests, flow scenarios
  deploy/{personal,company}/   Worker configuration; Kubernetes manifests
  docs/
platform/
  store/ store-postgres/ store-d1/   guarded reads and atomic commits
  identity/                    sign-in, sessions, devices, scope checks
  vault/                       encryption, lookup tags, key versions
  contract/ contract-worker/   the storage contract and its host in workerd, for tests only
harness/
  crates/                      intelligence-{core,database,native,worker,jobs,operator,...}
  protocol/ client/            wire types and request signing; the only way in for apps
  cloud/                       the Cloudflare Worker
  deploy/ tests/ docs/
examples/probe/                the second app, built in CI only
assets/                        tokens, logos, licensed fonts
tools/repo-check/              ownership and path checks, filtered builds, CI jobs of the apps
scripts/check_ledger.py        ledger check
```

Some folders exist only until the pull request that replaces them:

```text
apps/orbit/
  legacy/                      the Python server and the old web, until PR 34
    crates/                    intelligence and intelligence-life-host
    docs/                      documents that the intelligence crate includes
    deploy/                    installer and systemd units
    tests/                     browser tests of the old web
  apple/
    IntelligenceApple/         collection package, until PR 30
    ios-eventkit/              its simulator fixture, until PR 30
```

`apps/orbit/legacy/crates/intelligence` does not stay a library. Its ledger, recurrence, graph and retrieval functions
move to `orbit-rules` and `orbit-domain`. Its embedded agent host has no user and goes (A6).

## Ownership rules

There are two Cargo workspaces: `harness/` with its own lockfile, and the root for `platform`, `apps`, `examples` and
`tools`. The root excludes `harness`. Otherwise Cargo pulls the harness client into the root workspace and the build
fails. A harness image therefore never needs app source.

An app may use itself, `platform/*`, `harness/client` and `assets/`. The harness and the platform may each use only
themselves. The build files in the repository root belong to nobody: everyone may use the Rust toolchain file and the
pnpm files, and apps also `Cargo.toml` and `Cargo.lock`. Everything else fails. Each example counts as an app. The owner
follows from the real path of a file, and no manifest can override it.

| Language | What the check reads |
| --- | --- |
| Rust | `cargo metadata` with all features: normal, build, dev, renamed and target-specific dependencies; `include_str!`, `include_bytes!`, `#[path]`; the allowlist of each crate below |
| All | symbolic links; parent paths (`../`) in the text of build files, Compose files and C, C++ and Objective-C includes; every path in Dockerfiles, their ignore files, Compose files, package scripts, and the entry points and jobs of an `app.toml` |
| TypeScript | workspace manifests, every import resolved with the TypeScript resolver, CSS `@import` and `@source` |
| Swift | `swift package dump-package`, the generated Xcode project, imports against a local module map |
| Kotlin | projects, included builds and dependencies from a Gradle init script, imports against a namespace map |
| .NET | evaluated MSBuild items: `ProjectReference`, `Reference`, linked files |

`python3 tools/repo-check check` runs these checks. Swift and Xcode projects need macOS, so they run in the macOS jobs.
The crates that each crate may use are listed under `[crates]`, for an app in its `app.toml` and for shared code in
`harness/crates.toml` and `platform/crates.toml`. Until PR 34 there is one exception: the crate `intelligence` in
`apps/orbit/legacy` may use `intelligence-core`.

A static check can miss a path, such as one that a Rust macro puts together. So every CI job that builds an app, the
platform or the harness first replaces its checkout, `.git` included, with a copy of what that owner may use. `python3
tools/repo-check filter <owner> <folder>` makes the copy, and only the workflow deletes the checkout. For an app and the
platform, the member list and the lockfile of the root workspace are reduced to the copy offline, and the job stops if
that adds or changes a version. Every language has one planted violation per direction, and CI fails if the checker
accepts any of them.

Each app lists its CI jobs in `app.toml`. CI finds these files by path and runs every job in such a copy. A command
there cannot use `scripts/`, `tools/` or another app, also not through `$GITHUB_WORKSPACE`. It may run a file that the
job has built, if Git ignores the path of that file.

A hidden path can still reach two places, because the copies need them:

- Until PR 34 the copy of Orbit holds `intelligence-core` for the one excepted crate. Any other Orbit file could read it.
- The copy of every app holds `harness/protocol`, because `harness/client` needs it. An app that names it is refused.

## Rust crates

`P` runs native and on wasm32, `N` native, `W` in a Worker, `B` in a browser, `M` on Apple and Android. All crates
inherit `unsafe_code = "forbid"`. The prototypes of the store, the bindings and the desktop app needed no exception.

| Crate | For | Job | May use |
| --- | --- | --- | --- |
| `platform-vault` | P | AES-256-GCM encryption, HKDF labels, lookup tags | |
| `platform-store` | P | tables, selects, guards, plans, SQL for both databases | |
| `platform-identity` | P | token checks, sessions, devices, `Access`, and the `Store` trait with its `Sealed` commit | store, vault |
| `platform-store-postgres`, `-d1` | N, W | database adapters | store, identity |
| `platform-contract`, `-contract-worker` | N, W | test only: one storage contract for both databases, and its host in workerd | store, identity, vault, one store adapter |
| `harness-protocol` | P | wire types, claims | |
| `harness-client` | P | signed requests over an HTTP port | protocol |
| `intelligence-*` | as today | harness service | each other as today, protocol |
| `orbit-types` | P | ids, requests, responses, error codes | |
| `orbit-rules` | P | validation, dates, planner, gating, ranking, merge | types |
| `orbit-client` | P | offline copy, outbox, draft and lease reducer | types, rules |
| `orbit-domain` | P | use cases and their ports | types, rules, store, identity, vault |
| `orbit-connectors` | P | provider APIs, parsers, webhooks, push | types, rules, domain |
| `orbit-http` | P | the one router and dispatcher | types, domain, identity |
| `orbit-server`, `orbit-worker` | N, W | hosts, scheduler, queue | all server crates, one store adapter |
| `orbit-uniffi`, `orbit-wasm` | M, B | bindings | types, client |
| `orbit-desktop` | N | Tauri commands, encrypted cache, folder picker | types, client |

Model tasks are functions in `orbit-domain` that call `harness-client` through a port. They have no crate of their own.

## API and hosts

One router in `orbit-http` runs on both hosts. `POST /v1/commands` takes a tagged action with space, request id and
expected revision. Sign-in, webhooks, uploads and the NDJSON export have their own paths. Operator limits come from the
deployment settings, and a person cannot raise them. One table says which action a session or a device may call.

Types are generated from Rust: TypeScript types and validators for the web, UniFFI records for Swift and Kotlin,
`tauri-specta` types for desktop. The Rust client core builds and parses the HTTP bodies on native clients, so there is
no second wire format.

| | Personal deployment | Company deployment |
| --- | --- | --- |
| Web | Start on a Worker, service binding to the API Worker | Start on Node (srvx), HTTPS to axum inside the cluster |
| API | `orbit-worker`, D1 | `orbit-server`, PostgreSQL |
| Timer | one cron per minute puts due job ids on a queue | one worker process claims due rows |
| Harness | `harness/cloud` through a service binding | `intelligence-native` through TLS |
| Models | AI Gateway with own provider keys only | Anthropic Messages API and OpenRouter directly |

Only these two combinations are supported. A job is one page or one step, and saves its checkpoint before it is
acknowledged. A sweeper finds jobs whose queue message was lost.

### Models

Every model call is a text-only run in the harness. Orbit owns goals, leases, budgets, evidence checks and approvals,
and stores the run id before the call. A failed attempt starts again at the first step with new reads. A run started by
hand is answered inside the request and is not stored.

The harness owns the step claim and the connection to the model. Run state is encrypted with a key that Orbit sends per
run, and the run is deleted after Orbit stored the result. Until then a finished run can be read again with the same key,
so a lost reply costs no second model call. Abandoned runs are deleted after 24 hours. Harness timers have no caller and
cannot open encrypted state, so these runs have no timers.

Every OpenRouter request carries `data_collection: "deny"`, and a test fails without it. Zero data retention is not
requested. Fallback stays inside one provider. Model endpoints are HTTPS only.

When the harness is down, sign-in, sync, search, schedule, approvals, writes and notifications still work. Summaries,
extraction and planning use the rule-based fallback and say so. Chat shows sources only.

### Not possible on Workers

| Feature | Reason | Instead |
| --- | --- | --- |
| Apple Notes, local folders | no file system or `osascript` | clients collect and upload |
| `az` sign-in | no subprocess | Entra OAuth |
| IMAP IDLE | a socket lives at most 15 minutes, IDLE runs 25 | polling every 5 minutes over `connect()` with TLS. Not run yet; PR 16 tests it first |
| Loading a 256 MiB source at once | 128 MB memory | item rows and chunks |
| word2vec file of 120 MB | memory | hashed vectors stay, the file goes |
| MIP wrapper | native .NET library | a separate service for the company |
| Push to Apple devices (APNs) | needs HTTP/2, not yet measured here | PR 20 tests it first. The fallback is FCM for Apple devices, with its own tests for the message form and for retired tokens |

## A second app

[`examples/probe`](../../examples/probe/README.md) is a whole app in its smallest form: one private note, one text run,
one server-rendered page, and one round trip through Swift, Kotlin and WebAssembly. Start from a copy of it.

1. Choose an id. It starts with a lowercase letter and has at most 16 lowercase letters, digits and hyphens. Copy the
   tracked files, and put the id into every name, here with bash and GNU sed:

   ```sh
   id=notes
   mkdir -p "apps/$id"
   git archive HEAD:examples/probe | tar -x -C "apps/$id"
   grep -rli probe "apps/$id" | xargs sed -i "s#examples/probe#apps/$id#g; s/probe/$id/g; s/Probe/${id^}/g"
   ```

   An id with a hyphen needs an underscore in Rust, Swift and Kotlin names. Paths still fit, because both folders have
   the same depth.
2. Keep the crates, clients and jobs that you need, and delete the others in `app.toml` too. Cargo, pnpm and the CI
   matrix find the folder by path. pnpm looks in `web/`, `desktop/` and `packages/*`, and the check refuses a
   `package.json` anywhere else in an app. `[crates]` lists what each crate uses of this repository, and CI compares it.
3. Write the two lockfiles and check. Nothing else outside of the new folder changes.

   ```sh
   cargo metadata --format-version 1 > /dev/null
   pnpm install --no-frozen-lockfile
   git add "apps/$id" Cargo.lock pnpm-lock.yaml
   python3 tools/repo-check check
   ```
4. Build it alone, as its CI jobs do:

   ```sh
   python3 tools/repo-check filter --rust "apps/$id" "/tmp/$id"
   cd "/tmp/$id" && cargo test --locked --workspace --exclude 'platform-*'
   ```
5. Give each deployment its own database, hostnames, `DATA_KEY` and first administrator. Create the tables with the
   output of `schema postgres` or `schema d1` of the server. At Access use one application for the page and another one
   for devices. The README of the example lists every setting.
6. [Register the app](../../harness/protocol/README.md#let-an-app-in) with the harness of the deployment: its public key
   and the model routes that it may use.

The table of an app belongs to a `Task` and a `Feature` of `platform-identity`. Every read and every commit goes through
the `Access` of one person and one space, and `Access::vault` seals the content. The harness builds its own space from
the app id and the person, so two apps never share a run.

`apps/*/desktop/src-tauri` is not a member pattern of Cargo yet, because Cargo refuses a pattern that matches nothing. It
arrives with the first desktop app (PR 27). Until then the check refuses a crate there and says so.

CI builds the probe without `apps/orbit`, and Orbit without the probe. Its job `probe` runs two copies with the same
person and the same run id, on PostgreSQL with Entra ID and on D1 with Access, and checks that each refuses the
credentials and data of the other. From PR 22 Orbit and the probe do the same.

## Recorders and smart glasses later

These files change, and nothing else moves:

- `apps/orbit/crates/uniffi` gets an optional feature `hardware` with `recorders =0.1.4` and `smart-glasses =0.2.1` from
  crates.io. Cargo cannot fetch their Git revisions, because the repositories use SHA-256 object names. There is one
  UniFFI version, 0.33.0.
- The bindgen crate lists both crates for metadata and sets the library name for `even_sdk`.
- Apple `project.yml` and Android `build.gradle.kts` get the Bluetooth permission and adapters. The package must not
  contain a second `.so`.

A prototype ran this on an Android emulator (API 36, x86_64). The stripped arm64 library was 0.46 MB without hardware and
10.28 MB with it, so the feature stays off by default. An Apple build with hardware and an arm64 device with 16 KB pages
have not been run.
