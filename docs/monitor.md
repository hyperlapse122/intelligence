# Reminders and watches

Use `intelligence_tools::monitor::Monitor` with a persistent SQLite database. The monitor
records events and acknowledgements locally. The operator controls how often
to call it and how to deliver pending events.

Open `Monitor::new(pool).await?`, register reminders and watches, then call `tick`. Deliver entries from `pending` and acknowledge each successful delivery.

Keep the original `started` value if you register a reminder again after a
restart. Registering a name with identical settings preserves its cursor.
Set `once: true` for a single reminder at the first qualifying occurrence.

## Time and delivery

Pass jiff timestamps and IANA zone names from the system timezone
database. Reminders use local wall-clock time. On a clock change, a repeated
time fires at the first occurrence. A skipped time moves to the first valid
minute on that local date. If the entire date is skipped, the next date
qualifies.

Each tick advances at most 31 dates per reminder, starting with the oldest
outstanding date. Call `tick` regularly to catch up after downtime. Quiet
hours include their start and exclude their end. A range may cross midnight.
Pending events stay in SQLite during quiet hours. Treat the event ID as the
delivery deduplication key and acknowledge an event after handling it.

## Watch sources and history

Use an absolute path to a trusted local file, or register a watch without a
path and call `monitor.observe(name, content, now)` with trusted bytes.
Content must fit within 1 MiB. Call `observe` with `None` after an acquisition
failure. File reads that fail, exceed the limit, or detect a concurrent
modification count as unavailable observations.

The first successful observation records a baseline in history and creates no
pending notification. Identical observations create no new events. An outage
records one event and keeps the last successful baseline. Recovery records
another event and compares the recovered content with that baseline. Change
events contain the previous and current digests. The monitor stores no
source bytes.

Use `history(last_id, limit)` to read events in ID order, including baselines
and acknowledged events.

## Optional authorized reports

Use `monitor.report(event_id, now, drive)` with an authorized callback. The host decides how to run the report. The request includes event metadata and the recorded detail. It
uses a stable run ID so a later call resumes the same report. Acknowledge the
event separately after handling the result.

## Revocable file watches

Use `monitor.approve_file(name, absolute_path, revision, cadence, expires)` for
a reviewed file. Supply a unique grant revision, a cadence in seconds and an
expiry timestamp. The monitor pins the device and inode at registration.
Pass a trusted clock and `authorize(name, path, revision)` callback to
`monitor.tick(now, Some(&authorize))`. The callback must return true for
the current grant before every eligible read. Keep the callback fast since
the monitor holds its SQLite write transaction during the check.

Missing authorization, expiry and revocation skip the read. Replacing the
file produces an outage instead of importing a new baseline. Approve a new
watch name for the replacement. Call `monitor.revoke_file(name, revision)` to
stop future reads. Existing operator-only `add_watch` entries remain ungated.
