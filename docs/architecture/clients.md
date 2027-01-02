# Clients

Part of the [target architecture](README.md). The shared core arrives with PR 10 and 11, the web with PR 23 to 26,
desktop with PR 27, Apple with PR 28 to 30 and Android with PR 31 to 33.

Apple, Android, desktop and web run the same scenario file: search, open the source, quote it in the draft, edit offline,
resolve the conflict, confirm on a second device. Variants are offline, revoked, empty and partly failed.

## Shared core

```rust
// orbit-client: one synchronous reducer per account and space.
pub fn reduce(state: Replica, event: Event, now: ClockSample) -> (Replica, Vec<Effect>);

// orbit-rules
pub enum Merge { Merged { text: String, notices: Vec<Notice> },
                 Conflicted { segments: Vec<Segment>, notices: Vec<Notice> } }
pub fn merge(base: &str, local: &str, remote: &str) -> Merge;
pub fn resolve(parts: &[Segment], picks: &[Pick]) -> Result<String, Error>;
```

State, queue, draft, lease and search rules are one reducer in Rust. It returns effects such as "send", "store" and
"erase", and each platform carries them out. The server returns an evidence revision with answers and with the
`activity` poll. When it changes, clients hide answers built on the old evidence. A late answer from an earlier account or
space is dropped by its epoch.

## Drafts

The client merges, and the server checks by running the same function. Changes on different lines are merged
automatically. When both people changed the same line, the app asks. If their sentences can be combined, the combined line
is offered as a third choice beside "mine" and "theirs", and is never applied by itself. Every automatic change is listed,
deletions included, with the place it came from, and the previous version can be restored.

A save sends the base revision, the local text and the expected head. After a conflict it also sends the choices, or a
text the person wrote, for the head that was on screen. The server repeats the merge, applies the choices and refuses when
the head has moved. It stores both inputs. When a moved block and an edit belong together, one choice covers both, or the
app offers the two complete versions.

No text rule can see that two lines contradict each other ("Capacity 20", "Booked 30"). In 45 cases written to provoke
this, a prototype that also combined sentences within a line merged 10 into a contradiction. The rule of commit
`3623108` merged 7, without any notice. Asking on the same line removes 3 of the 10. The rest stay, and the list of
automatic changes is the protection. These cases do not estimate how often it happens in real use.

## Expiry

Two things are kept apart. Downloaded data is unreadable when the lease ends and is erased. Edits the person wrote but
has not sent stay encrypted and hidden, and are sent after a new sign-in confirms the right to do so (B2). When the
allowed offline period is zero, nothing downloaded is kept, and a person can still write and send while online. The search
index has its own expiry, which refreshing the account does not extend. Revocation erases both and reports how many edits
were lost. The web prototype erased both at expiry, so PR 24 has to prove the new rule.

## Web

TanStack Start, one code base and two builds. The first HTML holds the rows of the signed-in person. Router and Query
live for one request, and signed-in pages are `no-store`. The app uses Start, Router, Query, DB and Virtual. Table, Form
and AI are added only by a screen that needs them. Components are shadcn/ui on Base UI with the brand tokens.

| Topic | What TanStack DB supports | What we do |
| --- | --- | --- |
| Persistence | SQLite on OPFS, release candidate | exact version; attached after hydration; rows stored encrypted |
| Offline writes | `offline-transactions` with an outbox | our own closable IndexedDB adapter, encrypted |
| Several tabs | leader election; a prototype measured one writer | one Web Lock per person; other tabs work online and say so |
| Browser without OPFS | no persistence | online only, with a notice |
| Server rendering | no persistence on the server | Query fills the first page |
| Reload while offline | not covered, needs a service worker | not included |

Rows and unsent edits are encrypted on disk with a key that the server keeps per browser and hands out after sign-in. The
page holds it in memory only. Rows are decrypted into memory, where the Rust core searches them, because a prototype
showed that SQL search over encrypted rows finds nothing. Deleting the key on the server makes the copy unreadable, also
when the browser is closed or the disk was copied. That happens for rows at sign-out, revocation and the end of the
24-hour lease. Unsent edits have their own key, which survives the end of the lease and is deleted at revocation. The
prototype ran with plain rows, so PR 24 first proves this with 2,000 expected hits after a restart.

## Desktop

The same screens from `packages/ui` in Vite and Tauri. Rust holds sign-in, the reducer and the encrypted cache, with the
key in the credential store of the system. Without one, data stays in memory and the app says so. The web view gets only
our own commands.

## Apple

SwiftUI for iOS 17 and macOS 14 and later, one actor for effects, files protected by the Keychain key. iPhone Duo support
keeps selection, draft and scroll position. The macOS app collects Apple Notes and folders.

## Android

Compose, a repository with the reducer, Keystore encryption, WorkManager, FCM, adaptive panes for foldables and desktop
windows.
