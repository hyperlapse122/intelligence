# Storage contract

One suite checks that PostgreSQL 18 and D1 keep the same promises. The cases are the same code:
the native runner calls them with the PostgreSQL store, and
[the contract Worker](../contract-worker/src/lib.rs) calls them inside workerd with the D1 store.

```sh
platform/contract/run.sh            # both, about three minutes
platform/contract/run.sh postgres   # needs docker, and faketime for a wrong host clock
platform/contract/run.sh d1         # needs worker-build, wasm-bindgen and wrangler
```

CI pins the versions of these tools in the job `platform`.

## Add a case

1. Write `async fn a_promise_in_words(w: &World<'_>) -> Check` in the module it belongs to.
   Take the store, randomness and waits from `w`, and a space of its own from `w.space(..)`.
2. Name it in `cases()` of that module: `case!(a_promise_in_words)`.
3. If a guard keeps the promise, name the guard: `case!(.., without "version")`. The runner removes
   that check from the database and expects the case to end in `Fail::Violation`.

Both databases, the wrong clocks and CI pick it up from there. A case for the HTTP API follows the
same steps. Its client becomes one more field of `World`, which each host fills in.

A case that needs a failure wraps the store in `Faulty`, which refuses, loses or delays the commits
that it is told to. What a publisher owes the database after such a failure is in
[owed.rs](src/owed.rs).

`run.sh` starts seven runners and one child next to each other on a PostgreSQL with its default of
100 connections. Each uses at most 11. The run fails if the server refused a connection, also when
every case passed. Count again before you add a part.

Sign-in cases start with a [`Lab`](src/lab.rs): one deployment with its mock provider, and the browsers
and apps of people. The [mock](src/issuer.rs) plays Cloudflare Access and Entra ID inside the process.
Its private keys in `keys/` are public test data and sign nothing else. `lab.opened(space)` changes rows
of identity behind its back, to let time pass or to tamper. `lab.meeting.of(n, table)` makes the next
`n` readers of a table decide on the same state, so a race happens in every run.

Races that need two open PostgreSQL transactions are in [races.rs](src/races.rs). D1 runs batches
one after another, so they have no D1 version.

## Measure

`platform-contract postgres <url> bench` and `platform-contract d1 <url> bench` measure the
largest publications and imports. They do not run in CI.

### Results of 2 January 2027

D1 is a remote database in the region `apac`, called by a deployed Worker. PostgreSQL 18 ran in a
container on a workstation, so its numbers show the shape and not a production latency. All 47
checks that the suite had then passed on the remote D1 too. Times are milliseconds per commit.

| Work | Commits | D1 median | D1 slowest | PostgreSQL median | PostgreSQL slowest |
| --- | ---: | ---: | ---: | ---: | ---: |
| Update one row | 50 | 199 | 205 | 9 | 28 |
| Insert four rows of 2 MB, the largest batch | 5 | 938 | 1,762 | 71 | 80 |
| Stage 500 import records of 64 KiB | 25 | 1,008 | 1,454 | 52 | 736 |
| Insert those 500 records at once | 1 | 235 | 235 | 47 | 47 |
| Replace 500 records at once | 4 | 226 | 248 | 50 | 72 |
| Stage 100,000 items | 100 | 395 | 793 | 15 | 55 |
| Publish 100,000 items | 1 | 198 | 198 | 9 | 9 |
| Stage a replacement of all 100,000 | 100 | 400 | 698 | 64 | 147 |
| Undo that replacement | 201 | 213 | 245 | 29 | 96 |
| Collect the old generation | 100 | 231 | 275 | 9 | 265 |
| Stage 64 items of 4 MiB | 256 | 427 | 7,849 | 21 | 1,319 |
| Publish them | 1 | 187 | 187 | 584 | 584 |

A small read on D1 took 164 ms. Staging 100,000 items took 42 s on D1 and 256 MiB took 140 s.
No batch came near the 30 s after which D1 stops it. The slowest took 7.8 s, so a lease must be
much longer than one batch.
