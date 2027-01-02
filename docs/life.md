# Personal Life Operations

Use an authenticated `Session` for one person's calendar, tasks and document
reminders. The embedded host owns the approval boundary. Let an assistant
propose changes. Reserve approval and rejection for the signed-in person's
explicit decision. Do not expose those methods to a model or feed reader.

For encrypted persistence, automated extraction, delivery and provider
writes, use the [personal automation runner](../apps/orbit/life.md).

## Create and review

```rust
use intelligence::{Host, Sources, Error, life::{Change, Repeat}};
# fn main() -> Result<(),Error> {
let mut host = Host::open(r#"{"ada":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#, "{}")?;
let mut session = host.connect("Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")?;
let sources = Sources::open("{}")?;
let now = 1_800_000_000;
let task = Change::Create {
    title: "Review the travel plan".into(),
    start: now + 3600,
    end: None,
    repeat: Repeat::Weekly(4),
    zone: "Asia/Seoul".into(),
};
session.propose_life("travel", task.clone())?;
assert_eq!(session.pending_life().count(), 1);
assert!(session.daily_briefing(&sources, now, "Asia/Seoul")?.agenda.is_empty());

// Only after the user approves the exact proposal they reviewed.
session.approve_life("travel", &task, now)?;
let week = session.weekly_review(&sources, now, "Asia/Seoul")?;
assert_eq!(week.agenda.len(), 1);
# Ok(())
# }
```

Give each proposal a unique ID per person. The creation ID also identifies
the series. Use `end: Some(end)` for an event. Use `Change::Complete` for
a task or `Change::Cancel` for either kind, with the series ID and zero-based
occurrence index from `Origin::Local`. These operations need their own proposals.
An approval checks the entire change and the current occurrence. A competing
change can make a pending proposal stale. Reject it with `reject_life`.
Replaying an approved change preserves its original result.

Persist `Host::snapshot` after each decision or proposal before acknowledging
it. Serialize writers and protect this plaintext snapshot. It includes local
titles, times, decisions and rejected proposals. A source database backup
does not include this ledger. Old snapshots open with an empty ledger.

## Time and reports

Pass UTC Unix seconds and an IANA zone. Use `DailyCount(n)` or `WeeklyCount(n)`
with a positive 64-bit count including the first occurrence. Use `DailyForever`
or `WeeklyForever` for no end date. The earlier `Daily(n)` and `Weekly(n)`
forms still work. New snapshots store rules and individual exceptions.
Old materialized series retain their original times. Use `life_occurrence`
to read a specific zero-based index. The report evaluates the latest 10,000
eligible indices per rule and sets `truncated` if it skips older indices.
Dates must be representable by the calendar library.
The start follows local wall time and events retain elapsed duration.
A missing local time moves forward by the gap. A repeated local time uses
the earlier occurrence after the explicitly supplied first instant.


The briefing covers the current local day. The review covers Monday through
the following Monday, excluding the final midnight. Both include overlapping
events, open tasks and reminders in time order, overdue work, tasks
completed in the period through now and the count awaiting approval.
Use the current clock. These views do not reconstruct historical state.
Call them from a host timer for scheduled delivery. Reading a report never
runs a task or sends a message.

A refused connection or DNS lookup failure leaves a notification marked
`not_sent`. The next timer tick retries it with the same idempotency key
while its daily, weekly or reminder window is open. Timeouts and resets
remain `unknown` because the destination may have accepted the message.
Check the destination before using `Personal.reconcile`. Confirmed
non-delivery makes a notification eligible for the next tick. An external
calendar write still requires a new approval after confirmed non-delivery.

If a source feed expires or cannot be read, the scheduler reports a
`due_feeds` error and checks local reminders and each readable feed separately.
It deduplicates reminders across projections, including the previous day when
the one-hour delivery window crosses midnight. Full reports still require all
configured sources to be available.

## External calendars

[Reload the encrypted feeds](../apps/orbit/README.md) and current grants
before reading a report. Only authorized personal events appear. Team
collections are excluded even when the same person can search them.
The reader uses the times returned by Google Calendar, Microsoft Graph
and iCloud EventKit. Set `calendar_zone` on Google Calendar sources for
date-only events without a zone. Use the calendar's actual IANA zone.

Events with missing, ambiguous or unsupported times remain searchable but
have no agenda slot. The adapters use the instances supplied by the provider.
They do not expand external recurrence rules. The iCloud export does not
carry a cancellation flag. The reader stays read-only. To publish a change,
review a separate write to the configured personal target. Local approval
alone does not publish it.
