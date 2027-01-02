# Delivery plan

The [target architecture](README.md) arrives in 35 pull requests in one line. Each targets the branch of the one before
it, and 01 targets `main`. Sizes are changed handwritten lines with tests, without moves, generated files and lockfiles.
They are estimates. Nothing is deployed and no stored data is migrated.

Until PR 34 the Python server and the old web stay runnable with their own database, and the new server runs only in
tests and local runs. A new client is built beside the old one and replaces it in one PR once it has every old screen, so
no build talks to two servers.

| PR | Title | Content | Deletes | Size | Checked beyond CI |
| --- | --- | --- | --- | --- | --- |
| 01 | `test(repo): record protected behaviors and build paths` | the [behavior ledger](../../apps/orbit/tests/README.md) with owner PR and state for every behavior of Orbit, `crates/intelligence` and `IntelligenceApple` that had a test, and for 7 client features that had none; a checker; path checks for Docker, CI, Xcode, Gradle and Markdown links; these documents | | 700 | break a path, drop a row, see both fail |
| 02 | `refactor(repo): give Orbit and the harness their own directories` | moves to the [target directories](README.md#shape), a second Cargo workspace for `harness`, pnpm workspace, every path in build files, scripts, ignore files and the Python installer, and new CI jobs: `cf build`, `test:spaces`, the native image, the Python installer with its smoke test; Python, the old web, `crates/intelligence` and the life host go to `apps/orbit/legacy` | npm lockfile, `examples/rust-consumer` with its CI step (A6) | 1,300 | both Docker images, `cf build`, Apple verify on the Mac, Android build |
| 03 | `build(repo): enforce ownership in five languages` | `tools/repo-check`, filtered builds, app discovery for the CI matrix, link check. `legacy` to `intelligence-core` is the one exception, by name, until PR 34 | `scripts/check-layout.py`, `tools/workspace-check` (its policy on both Cargo workspaces moves to `tools/repo-check`) | 2,000 | planted violations per language and direction |
| 04 | `feat(harness): sign every app request` | `harness/protocol`, `harness/client`, key registry, single-use tokens, timers, jobs, Runner and index repair | `TENANT_TOKENS` | 2,200 | replay, changed run version, key change, foreign space, distributed test |
| 05 | `feat(harness): seal runs and claim before calling a model` | sealed state, `DELETE`, expiry of abandoned runs, step claim without a held connection | | 1,900 | kill during a step, before the app saves and before deletion; 14 parallel steps on a pool of 10 |
| 06 | `feat(harness): route Anthropic, OpenRouter and AI Gateway` | Messages adapter, route targets, optional embeddings, `data_collection: "deny"` | plain HTTP and loopback endpoints | 1,600 | remove the option and see the test fail; a run with real keys if the owner provides them |
| 07 | `feat(platform): commit guarded changes on PostgreSQL and D1` | `store`, both adapters, `vault`, contract runner, staged publication | | 3,000 | 50 parallel saves, guard removal, a host clock that is wrong, largest import, kill between batches |
| 08 | `feat(platform): sign people in and register devices` | `identity`, both identity providers, sessions, devices, rate limits, mock providers | | 3,000 | each deployment refuses the other's tokens; app token on the web hostname and without a device secret; lost phone with a live provider session, before and after recovery; real test accounts if the owner provides them |
| 09 | `feat(examples): prove a second app` | `examples/probe` on both hosts, one page, one run, one binding round trip in Swift, Kotlin and WASM | | 2,600 | build without Orbit; two copies of the probe with the same person and run id |
| 10 | `feat(orbit): add the shared rules, merge and client core` | `types`, `rules`, `client`, vectors | | 3,500 | 56 merge cases within the size limit, among them the 45 [contradiction cases](clients.md#drafts), expected text for each choice, property tests |
| 11 | `build(orbit): run the core on Swift, Kotlin and WASM` | bindings, bindgen, `packages/sdk` | | 1,300 | same vectors on four runtimes; zero tests must fail the job |
| 12 | `feat(orbit): serve signed-in commands on both hosts` | router, organization, policy, document access lists, operator limits, devices, audit reading, readiness check, `server`, `worker` | | 2,800 | one contract binary on axum with PostgreSQL and workerd with D1; feature denied inside an allowed space |
| 13 | `feat(orbit): sync drafts and changes` | draft save and restore, change feed, receipts | | 2,200 | two devices, late replay, forged base, revoked between read and commit |
| 14 | `feat(orbit): store, search and open sources` | publication, expiry, set check, uploads in parts, search, evidence revision and `activity`, resolve, export | | 3,000 | 100,000 items, source or reader removed between search and text, readers changed without an edit, index behind with no hit, the colleague who added a team source leaves |
| 15 | `feat(orbit): read Microsoft and Google sources` | connectors, OAuth, delta cursors, permissions, webhook checks and refresh command | | 2,600 | cursor loss, page loss, member without access |
| 16 | `feat(orbit): read GitHub, GitLab, Slack and iCloud` | connectors, webhooks, mail polling | | 2,400 | TLS mail polling from workerd, forged webhook |
| 17 | `feat(orbit): port the planner and the agenda` | Korean planner, ledger, recurrence, calendar rules | | 3,500 | same inputs through Python and Rust, compared |
| 18 | `feat(orbit): approve and send external writes` | proposals, approval, dispatch, outcome, `reconcile` and `withdraw`, calendar and task writers | | 2,400 | crash before and after `unknown`, refused and broken connections on both hosts, target changed after review |
| 19 | `feat(orbit): keep personal records and captures` | records, health import, plans, captures, notes (`remember`) | | 2,400 | 500 records, racing import, lost reply |
| 20 | `feat(orbit): schedule jobs, reminders and push` | jobs, daily audit and set check, reminders, FCM, APNs, notifications | | 2,000 | lost queue message, daylight saving, APNs from workerd |
| 21 | `feat(orbit): answer from the knowledge graph` | graph, claims, chat, memory, suggestions from documents, team reports | | 3,200 | six hops, changed evidence, lexical fallback |
| 22 | `feat(orbit): run goals and research on the harness` | one goal engine, attempts, budgets, fallbacks | | 2,800 | harness off, revoked during a model call, late worker; Orbit and the probe with the same person and run id |
| 23 | `feat(web): search, cite and draft with server rendering` | Start on both hosts, sign-in, theme, the scenario online | | 3,500 | first HTML without JavaScript for two people on both hosts |
| 24 | `feat(web): keep work offline` | TanStack DB, outbox, lease, conflict screen, erasure | | 2,200 | encrypted rows searched after a restart, three browsers, expiry in an open tab and with the browser closed, late answer after sign-out |
| 25 | `feat(web): add schedule, records, studio and goals` | schedule, life records, health import, day summary, workflow studio, run history, goals, research, unknown results of external writes | | 3,800 | keyboard, screen reader tree, 320 px, dark theme |
| 26 | `feat(web): add chat, graph, reports and administration` | chat, captures, activity, graph, export, team reports, approvals, feature permissions, devices, audit log, organization | | 3,500 | every web screen on both hosts |
| 27 | `feat(desktop): add the Linux and Windows app` | `desktop`, folder collector, Windows CI job | | 2,200 | scenario in the built Linux package; missing keyring |
| 28 | `feat(apple): run the scenario on the shared core` | new app target beside the old one: sign-in, sync, search, sources, draft, conflicts | | 3,500 | scenario on iOS simulator and macOS, on the Mac |
| 29 | `feat(apple): move every screen and retire the old client` | goals, research, approvals with unknown results, agenda, records, chat, graph, captures, activity, organization, team reports, settings; deep links, Handoff, background refresh; the new target becomes the app | old Swift client | 3,800 | each old screen compared side by side, VoiceOver |
| 30 | `feat(apple): add collectors and finish adaptive layouts` | Notes, folders, HealthKit, EventKit, share extension, widget, push, iPhone Duo | `apps/orbit/apple/IntelligenceApple`, `apps/orbit/apple/ios-eventkit` | 3,000 | real Notes on the Mac, fold and resize |
| 31 | `feat(android): run the scenario on the shared core` | as 28, in a new module | | 3,500 | scenario on an emulator |
| 32 | `feat(android): move every screen and retire the old client` | as 29, with the home-screen widget, pasted health records and backup switched off | old Kotlin client | 3,800 | each old screen compared side by side, TalkBack |
| 33 | `feat(android): finish adaptive screens and background work` | panes, foldables, shares, push, WorkManager | | 2,600 | fold, resize, process death |
| 34 | `refactor(orbit): delete the Python backend and the old web` | | `apps/orbit/legacy` with its `crates`, `docs`, `tests` and `deploy` (installer and systemd units), their CI steps and the `installer` job | 400, minus 35,000 | ledger has no open row; search for old paths |
| 35 | `docs(repo): describe the structure and close the issue` | second-app guide, deployment guides, README, DESIGN.md, brand section 8, evidence index. Closes issue 12 | ledger states that only the migration needs | 1,500 | empty database to the full scenario on both deployments, locally |

Documents that name a moved path change in the PR that moves it. PR 35 adds the new guides.

## Why CI passes at each step

- 01 to 03 change no behavior and keep every current job.
- 04 to 06 change the harness, which Orbit does not call yet. Its Worker build, space tests and native image run in CI
  from PR 02. Before that, CI builds neither host.
- 07 to 22 add crates that only tests and the probe call.
- 23 to 33 add or replace one client at a time, each with its own tests.
- 34 deletes old code only after the ledger shows a passing test or an approved removal for each row.

## Ledger

A row of the [behavior ledger](../../apps/orbit/tests/README.md) is `open`, `test:<name>` or `removed:<item>`. Every PR
closes the rows it owns. The checker takes the test names from the reports of tests that ran, so a skipped or renamed
test fails the check. From PR 34 an open row fails CI.

## Undo

Before 34, a client PR can be reverted alone, because Python and its database are untouched. Reverting a lower PR means
reverting those above it first. Data entered in the new server does not flow back to the old one.

## Merge with squash only

Merge from the bottom, one at a time. Every PR body records the head of its parent. After PR n was squash-merged:

```sh
git fetch origin
# 1. Base first. CI starts on a push, so the push must come after this.
gh pr edit <n+1> --base main
# 2. The next PR: drop the commits that main now holds as one squash commit.
git rebase --onto origin/main <recorded parent head> <branch n+1>
git push --force-with-lease=<branch n+1>:<its old head> origin <branch n+1>
# 3. Every PR above, in order.
git rebase --onto <new head of its parent> <recorded parent head> <branch>
git push --force-with-lease=<branch>:<its old head> origin <branch>
# 4. Write the new parent head into each PR body. The next merge needs it.
```

Compare each branch before and after with `git range-diff`. Regenerate lockfiles instead of merging them. Merge the next
PR only after CI passed on its new base. GitHub changes the base by itself when the merged branch is deleted, but it does
not rebase the branch. These steps were tried for two merges on a stack of four against a local remote.

## What only real accounts and devices can prove

Cloudflare Access Managed OAuth with real clients, Entra ID with the policies of the company tenant, remote D1, real
model keys, push through APNs and FCM, physical phones, and Windows on a real machine. Without them the code is tested
against local stand-ins, and the PR names the gap.
