# Data

Part of the [target architecture](README.md). It arrives with PR 07 (commits, staged publication), PR 12 to 14
(organization, drafts, sources and search) and PR 17 to 22 (the other rows of Orbit).

## Types that carry the rules

```rust
// platform-store: knows tables only as descriptors. No SQL crosses this port.
pub struct Select { table: &'static Table, key: Key, columns: Columns }
pub enum Guard { Version(Key, Version), Absent(Key),
                 Before(Key, Column), Expired(Key, Column),   // compared with database time
                 Lease { key: Key, holder: Id, fence: u64 } }
pub enum Op { Insert(Row), Update(Key, Version, Row), Delete(Key, Version), Publish(SetMove) }

// platform-identity. `Sealed` has a private constructor, so only this crate can build a commit.
pub trait Store: Send + Sync {
    fn read(&self, selects: Vec<Select>) -> Io<'_, Rows>;
    fn commit(&self, plan: Sealed) -> Io<'_, Committed>;   // all or nothing
}
pub enum StoreError { Conflict(&'static str), TooLarge, Unavailable, Unknown }

pub enum Principal { Person(..), Source(..), System(Task) }
pub struct Access<'a> { /* private: actor, space, credential, features, guards */ }
impl Access<'_> {
    pub async fn read(&self, selects: Vec<Select>) -> Result<Rows, Error>;
    pub async fn commit(&self, plan: Plan, intent: Intent) -> Result<Receipt, Error>;
}
pub async fn open<'a>(db: &'a Db, who: Principal, space: Requested, need: Feature) -> Result<Access<'a>, Error>;
```

A use case receives an `Access`, never a `Store`. `Access` refuses every read, write, guard and set move outside its
space. It is opened for one feature. Each table names the features that may read or change it and its row rule, such as
the document access list. So a permission for the agenda cannot read sources in the same space.

`Access::commit` adds the guards for the person, membership, policy and credential, plus the receipt and the audit row.
No other crate can build a commit, which the compiler checks. New lease times are written as "database time plus n
seconds", never from the clock of the host.

There are three kinds of principal:

- `Person` carries the guards for person, membership, policy and credential.
- `Source` refreshes one source for its owner, a person or a team, with the guards for that owner and the connector. A
  team source keeps working when the colleague who added it leaves.
- `System` does named tasks such as claiming due jobs or removing old generations, each with its own list of tables.

The last two are built only inside `platform-identity` from a stored job row. A queue message carries no rights.

## Commit

On PostgreSQL one transaction locks the keys in a fixed order, checks the guards and writes. On D1 one `batch()` runs on
the primary. Each guard is an insert into a table with a named `CHECK`, which aborts the whole batch. A prototype passed
the same contract tests on both. With 50 parallel saves of one revision, one succeeded and 49 were refused. Lease and
expiry guards compare with database time.

An unknown outcome is resolved by reading the receipt with the same request id. A receipt says whether we committed. It
never gives permission to send something to a provider again.

## Large publications

Source generations, graphs and imports can exceed one batch. They are staged first and become visible through one small
commit.

- Each `item` row has `added_gen` and `removed_gen`. An item is visible at generation g when it was added at or before g
  and not removed by g. A publisher holds a fenced lease, writes the next generation in bounded batches, and moves the
  head once.
- The same columns give clients their change feed, so there is no separate list of changes for sources. The readers of
  an item are part of its row, so a change of readers reaches the feed. Changes of membership, policy or access list move
  an access number that is part of the cursor. A cursor with an old number, an expired source or a lost source gives a
  reset.
- A source upload from a client uses the same staging. A large Notes collection arrives in parts and appears once, when
  it is complete. The commit that makes it visible has the receipt of the request and the audit entry of the person, so
  the same request id publishes once.
- Each item row is encrypted with its key and generation. The head holds a keyed check value over the set of visible
  items, so an old, missing or swapped row is found at each publication and by a daily job (B6).
- A source has an expiry, two read intervals after its last success. An expired source is not searched, shown or used as
  evidence, on the server too.
- A folder can belong to a team. Then only devices of a team administrator may upload to it, and the readers come from
  the list on the server, never from the upload. Apple Notes and iCloud stay personal. In a source with a document access
  list, a document that is not listed has no readers, and losing the list closes the source.
- An import stages its records and moves them with set-based SQL in one commit.

A prototype ran this on PostgreSQL 18 and local D1 with 100,000 items, 256 MiB and 500 records of 64 KiB. 46 checks
passed. 47 control runs, each with one guard removed, all showed the violation the guard prevents. They cover a stop
between batches, a killed process, an old publisher that continues, revoked access, an expired lease, racing imports, a
lost reply and cleanup during a read. No reader saw a half-published or mixed state.

| One run each, one machine, no network delay | PostgreSQL | local D1 |
| --- | --- | --- |
| Stage 100,000 items, 100 batches | 1.7 s | 2.2 s |
| Stage 256 MiB, 342 batches | 6.0 s | 9.4 s |
| Final batch of a source | 7 to 8 ms | 31 to 38 ms |
| Final batch of 500 records | 10 to 14 ms | 32 to 43 ms |

Rules that the prototype showed to be necessary:

- An import moves references to staged bodies instead of copying them.
- PostgreSQL locks the head row before it checks guards, compares leases with `clock_timestamp()` and reads the head and
  a page in one `REPEATABLE READ` transaction.
- An undo batch checks that it is newer than the stage it undoes.
- Each stage batch has a sequence number, so a repeated message does not count twice.
- A Worker runs one publisher at a time, for memory.

Remote D1 was not run. At an assumed 100 ms per batch, 342 batches add about 34 seconds.

## Rows

| Group | Main rows |
| --- | --- |
| Identity (from `platform-identity`) | data key, person, subject, team, membership, policy, sign-in state, session, sign-in flow, device, rate window |
| Organization | policy, directory head, connector, connector secret, write target |
| Sources | source, source head, item, chunk, reader set, index segment |
| Knowledge | graph head, name, edge, link; claims, memory, interest, dialogue |
| Plans | ledger entry, occurrence, reminder, proposal, external write, goal, attempt, research, budget |
| Personal | record, record head, plan, capture, import preview |
| Draft | draft head, revision, merge inputs |
| Delivery | change, receipt, audit head, audit, job, lease, push token |

Attachments and documents are stored as encrypted chunks of 256 KiB in both databases. Captures are at most 640 KiB and
uploads arrive in parts of at most 8 MiB, so a second storage service (R2) is not worth a second adapter. This needs
another look when recordings arrive.

## What commits together

| Change | Guards beyond person, membership, policy and credential |
| --- | --- |
| Goal claim and completion | revision, budget, unexpired lease and fence; completion also checks that evidence is current, and publishes result, proposals, spend and release together |
| Approval of an external write | pending revision, the exact target, payload and provider version that was shown, evidence versions |
| Dispatch | all approval guards again, then `ready` to `unknown` is committed before the first byte leaves. Only the winner sends. `unknown` is never retried automatically. A person settles or withdraws it on a screen that every client has. A Worker cannot tell a refused connection from a broken one, so there only a failed name lookup counts as not sent (B9) |
| Import | preview version, input digest, record head. 1 to 500 records or none |
| Draft save | expected head. Keeps both inputs of a merge |
| Source publication | lease, fence, old head, owner, readers, complete stage |
| OAuth token refresh | lease on the account; the new refresh token is stored before the access token is used. If a crash loses it, the source asks for a new sign-in |

## Encryption

Payloads, titles, connector secrets, audit details and receipts are encrypted with AES-256-GCM, with the app, table,
space, key and version as associated data. Each person, team and source has a data key, wrapped by a deployment key from
Worker Secrets or a Kubernetes secret. Lookup, audit, data and run keys use different HKDF labels.

Ids in rows are random or keyed tags, never the id of a provider or an email address. Versions, sizes, statuses, due
times and row counts stay readable for queries (B10).

The audit log is a hash chain per person and per team. Reading or writing checks the end of the chain against its head,
and a daily job checks it all (B3).

## Search over encrypted documents

The server keeps an encrypted index in segments of up to 4,096 documents. A search decrypts the segments in memory and
ranks with the same Rust function as the offline clients. It then reads access list, version, source expiry and text of
the hits in one database snapshot. Access is never read from a segment. The evidence is checked once more before a text
goes to a model, and again before a derived answer is returned or saved.

A prototype compared this with lookup tags per word and with decrypting everything, on a synthetic Korean corpus:

| | Segments | Tags per word | Decrypt all |
| --- | --- | --- | --- |
| Local D1, 10,000 documents, median | 40 ms, 14 ms cached | 11 ms | 839 ms |
| Local D1, 100,000 documents, median | 285 ms, 77 ms cached | 32 ms | about 7,700 ms |
| Rows written to index 10,000 | 6 | 2,345,472 (2.35 USD beyond the D1 allowance) | 0 |
| Found compared with a full scan | all | 17% to 100%, misses parts of Korean compounds | all |
| A database reader learns | sizes and times | word frequency: 17 of the 100 most common words guessed | sizes |

After a revocation or deletion the next search returned none of the removed documents, cached or not. Each source
records the generation up to which its index is complete. When the source is ahead, the answer says that it is
incomplete, also when it found nothing.

Segments are stored as `bytea` on PostgreSQL and as base64 text on D1. Reading 25 parts of 940 kB from local D1 took
about 90 ms as text and 800 ms as a blob, in 4 runs each. A segment stays below the 2 MB row limit, and its revision is
part of the associated data, which the prototype did not do. New and changed documents go to a small tail segment that is
merged under the source lease.

Memory probably caps the Worker near 200,000 documents. This is an estimate. Graph names and links use lookup tags,
because they are found by exact name.
