# Decision records

All 15 were accepted on 2027-01-02 with the [target architecture](README.md). "Prototype" means throwaway code that ran
before the decision on one Linux development machine, with PostgreSQL 18 and D1 in the local Workers runtime.

## 1. One directory per app, one platform layer, the harness beside them

**Reason.** A path names its owner, and CI can check it.

**Rejected.**

- One backend with app plug-ins. Every app would be in one Worker bundle, a new app would be a release of Orbit, and one
  wrong query could cross products.
- Grouping by platform. A new app would edit every folder.
- Separate repositories. One change would become several reviews.

## 2. Ownership is read from resolved build files and proved by building each app alone

**Reason.** A text scan misses generated projects and linked files.

**Rejected.** Naming rules only, and static checks without an isolated build.

## 3. One identity provider per deployment, and a secret per device

Personal uses Cloudflare Access, company uses Entra ID. Identity is a library with tables in the database of each app.

**Reason.** A revoked grant and the write it stops are in one commit.

**Rejected.**

- A shared identity service. It adds a network dependency and a place where apps share data.
- better-auth.rs. Versions 0.10.0 and 1.0.0-alpha.5 did not build for WASM, and it cannot act as a provider.
- Our own token issuer.
- Requests signed by the device, and DPoP. Both cost a database write per request.

**Accepted risk.** A stolen token together with the stolen device secret works until the device is revoked. In the signed
designs they work only from the key store of that device.

**Fallback.** If Access proves unsuitable, better-auth in TypeScript behind the same checks.

## 4. One store port: read, decide, commit once with guards

The commit type can only be built by the identity layer, which adds the permission guards. Therefore the `Store` trait
lives in the identity crate.

**Reason.** A prototype ran the same tests on PostgreSQL and D1 with this port.

**Rejected.**

- One adapter method per use case. It needed 80 to 90 lines of SQL per adapter for two use cases and deadlocked in the
  prototype.
- SeaORM for app data. Its transactions do nothing on D1.
- One global lock per person.

## 5. Large data is staged and published by moving one pointer

**Reason.** Generation columns on rows give atomic publication and the change feed together.

**Rejected.**

- One giant batch. D1 has a 30-second limit and a memory limit.
- A tree of manifests. It checks the full set on every read, but needs much more code. We check the set at publication
  and daily instead (B6).

## 6. Encrypted index segments for search

**Reason.** In a prototype they found everything a full scan found, wrote 6 rows instead of 2.3 million for 10,000
documents, and hid word frequencies. The [comparison](data.md#search-over-encrypted-documents) has the numbers.

**Rejected.** A lookup tag per word, decrypting every document, and the full-text search of either database, which needs
plain text on disk and ranks differently.

## 7. Orbit runs every model call on the harness with tokens signed per request

Orbit keeps leases, budgets, evidence and approvals.

**Reason.** Model access has one owner, and later apps use the same contract.

**Rejected.** An own model client, shared static tokens, RPC that exists only on Workers, and harness approvals for Orbit
writes, which would give one decision two owners.

## 8. The client core is one synchronous reducer with effects

Each app has one binding library, so that hardware crates can join later.

**Reason.** UniFFI needs `Send`, and JavaScript futures are not `Send`.

**Rejected.** Async callbacks across the boundary, and rules written again in Swift and Kotlin.

## 9. Merge in the client, check on the server, always show it

Different lines merge. The same line asks and may offer a combined sentence.

**Reason.** A prototype ran each method on 65 merge examples. The author of the prototype also wrote the examples.

| Method | Wrong merges | Questions that were not needed |
| --- | --- | --- |
| Rule of commit `3623108` | 1 | 22 |
| Lines, with checks for moved blocks, adjacent edits and overlapping deletions (chosen) | 1 | 6 |
| Words, Korean word groups or characters | 14 to 22 | 3 |
| CRDT libraries (loro, yrs, diamond-types) | 40 or 41 | 0, they never report a conflict |

**Rejected.** Word and character merges, CRDT libraries, and silent merging on the server, which is the behavior of
commit `3623108`.

## 10. Web offline is limited to an open tab and 24 hours

TanStack DB is a release candidate, so its version is pinned exactly.

- **What is stored.** Rows that were loaded, the outbox, and the lease. Rows and outbox are encrypted.
- **Key.** It stays on the server and in the memory of the open page. A prototype found a key that was stored in Chromium
  as raw bytes in the browser profile, so a copied profile reveals it. This is also why the page cannot open while
  offline.
- **Expiry.** It is checked before every read, before fetching again, on resume and by a timer in an open tab. Expired
  rows are never shown and are erased, and the server deletes their key. Unsent edits stay encrypted until the next
  sign-in.
- **Sign-out and revocation.** Stop late answers, tell other tabs, then delete key, outbox, database and lease in that
  order. An interrupted deletion continues at the next start, before anything opens.
- **Conflicts.** The Rust core decides them.
- **Not supported.** Opening the page while offline, offline work in a second tab, and browsers without OPFS. Each shows
  its reason.

## 11. Desktop shares screens, not the server framework

The desktop app uses Vite, TanStack Router and Tauri, with the cache in Rust.

**Rejected.** Start inside Tauri, which adds an unused server bundle. `tauri-plugin-sql`, which failed in 4 of 4 prototype
runs and gives the web view access to SQL.

## 12. Attachments live in the database as encrypted chunks

**Reason.** Files are at most 640 KiB, and uploads arrive in parts of 8 MiB.

**Rejected for now.** R2 plus a second adapter for the company.

## 13. The audit chain is checked at its end on each use and in full each day

**Reason.** Checking the whole chain on every read grows without limit. This changes behavior and was approved as B3.

## 14. pnpm workspace

**Reason.** It is the requested default, and no measurement speaks for another choice.

## 15. The new server grows beside Python and replaces it at the end

**Rejected.** Moving single actions, which needs both servers to write the same encrypted state.
