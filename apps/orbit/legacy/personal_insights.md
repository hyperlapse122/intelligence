# Personal insights

The workspace API accepts `action: "personal_insights"` with `team: null`.
Every operation requires the personal `read` and `local` permissions.
The summary also requires `analyze`.

Orbit stores records and plan links in the existing encrypted PostgreSQL
state for the authenticated person. The personal insights operations
process those records locally. They keep the records out of team results,
knowledge search, and AI inputs. The personal audit log records operation
names and outcomes.

## Operations

| `op` | Request fields | Result |
| --- | --- | --- |
| `list` | Optional `kind` | `items` in kind and ID order |
| `save` | `record`, `expected`, `generation` | Saved record. A matching kind and ID replace the full prior record. |
| `delete` | `kind`, `id`, `expected`, `generation` | `deleted` reports whether the record existed. Remove a habit's logs before removing the habit. Orbit retains goals linked to proposals. |
| `preview_health` | `text` or `records` | Validated `items` from a UTF-8 file. No records are saved. |
| `import_health` | `records` | `items` containing the saved records. Submit 1 to 500 distinct health or exercise records in a single batch. Stable IDs let you retry the batch. Invalid records reject the batch. |
| `summary` | Optional `date` | Personal insights as of the date. The default is today in the account's time zone. |
| `plan` | `goal_id`, `date`, `time`, optional `minutes` and `operation` | A plan with the operation ID in `id`, the exact Life proposal in `change`, and its `goal_id`, `date`, `time`, `minutes`, `location`, and `zone`. |

## Concurrent edits

Use the record returned by `list` as `expected` and its entry in
`generations` under `kind:id` as `generation`. A missing entry means zero.
For a new record send a null expectation and generation zero. Each edit
that changes a record, including an import replacement, advances its
generation. Deletion advances it again. Replaying the last acknowledged
edit returns the same record without another increment. On HTTP 409,
reload and review the latest value before submitting another change.

For a staged upgrade, update Apple clients before the Orbit host. The client
requests `include_generation: true` on saves. An updated host returns
`record` and `generation` together. The client also accepts the older
record-only response and keeps its current generation on older hosts.
Older Apple clients on an updated host must reload the list after each edit
before editing or deleting again. A stale generation returns HTTP 409
even when two intervening edits restored the original text.

## Record fields

Each record has a `kind` and an `id`. Use up to 64 ASCII letters, digits,
hyphens, and underscores for the ID. Dates use `YYYY-MM-DD`.
Money amounts use nonnegative decimals with up to 12 whole digits and six
decimal places. The API accepts amounts as strings or JSON numbers and
returns strings. Currency codes use three uppercase letters.

| Kind | Required fields | Optional fields |
| --- | --- | --- |
| `habit` | `name` | |
| `habit_log` | `habit_id`, `date` | |
| `health` | `date`, `metric`, numeric `value`, `unit` | `measured_at` with a UTC offset |
| `exercise` | `date`, `activity`, integer `minutes` from 1 to 1440 | |
| `expense` | `date`, `name`, `amount`, `currency` | |
| `subscription` | `name`, `amount`, `currency`, `cadence`, `next_date` | |
| `trip` | `location`, IANA `zone`, `start_date`, `end_date` | |
| `contact` | `name`, `relationship` | `email`, `phone`, `birthday` |
| `goal` | `name`, `action` for a calendar block | `target_date` |

## Import health and exercise records

Select a file and preview the records. Check the entries marked for replacement
before confirming. The workspace sends the file text to the personal service
for preview and submits only the validated records to `import_health` on confirmation.

- JSON arrays use the record fields above, including IDs.
- CSV uses a header row. Use `date,metric,value,unit` for measurements or
  `date,activity,minutes` for exercise. Mixed files can include both sets
  with unused cells empty. Optional columns are `kind` and `id`. Without an
  ID, Orbit derives one from the row values. Give identical sessions distinct IDs.
- FHIR JSON accepts a single Observation or a Bundle of Observations.
  Each needs an `effectiveDateTime` (date or timestamp with time zone),
  `code.text` or the first coding’s display or code, and an exact
  `valueQuantity.value` with a unit or unit code. Orbit keeps the source
  calendar date and unit. A Bundle entry’s absolute `fullUrl` identifies the
  measurement across imports, so different providers can reuse a local ID.
  Orbit hashes the URI locally. Without it, Orbit uses the Observation ID
  or, if absent, the timestamp and measurement. Keep those IDs unique across
  sources. Earlier imports did not retain the URI. When a single candidate
  matches both the old ID and all measurement fields, the preview offers to
  link that record to the source or save both separately. Linking replaces
  the old ID with the source-specific one. If sources are mixed, review
  separate files. Changed or ambiguous measurements require manual review.
  Only import your own observations. Orbit does not verify patient identity.

## Summary

- `habits` shows completion on the requested date, the streak ending on
  that date, completed days during the last seven days, and weekday counts
  for the last 28 days. Weekday counts start on Monday. Multiple logs for
  one habit on one date count as one completed day.
- `health` shows the latest measurement per metric and unit through the
  requested date. Within a local day, timed measurements sort by instant after undated times. Equal times use record ID as a stable tie breaker. `exercise` includes sessions and total minutes for the
  seven days ending on that date.
- `spending` shows month-to-date totals by currency. `subscriptions` shows
  upcoming renewals during the 30 days starting on the requested date. A
  subscription uses its `next_date` as the anchor for its `weekly`,
  `monthly`, or `yearly` cadence. When an anchor day is absent in a renewal
  month, the renewal is on that month's final day.
- `travel` shows the trip covering the requested date or `null`. Trip
  date ranges are inclusive and must be disjoint. `zone` shows the trip's
  zone or the account zone.
- `contacts` and `goals` list saved entries. `plans` lists goal actions
  linked to Life proposals for the requested date.

## Daily plans and approval

Choose a local time in `HH:MM` and a duration from 1 to 1440 minutes.
The default duration is 30 minutes. Orbit uses the destination time zone
during a trip and the account time zone otherwise. A time that occurs
twice or does not occur during a clock change requires a new selection.
The plan stores the location and time zone selected at submission.

The goal's `action` becomes the proposed calendar block title. The block
appears on the Life agenda after approval in the existing local approvals
queue. Once approved, the block follows the Life agenda's normal account
settings for summaries, notifications, and export approvals.

Resubmit the same goal, date, time, and duration to retrieve the same plan.
An explicit `operation` sets the proposal ID and binds it to those inputs.
Use a new operation ID to submit again after rejection. The response includes
`pending` from the live approval queue. Matching pending requests return
the existing proposal. A retry of a decided request reports `pending: false`.

A preview includes a per-row `existing` flag and a `version` of the
affected records. Return that version with `import_health` to guard
the confirmation. A conflicting change returns HTTP 409 and requires
a fresh preview. Retrying an already applied batch succeeds. Direct
imports without a version can insert or repeat identical measurements.
Changes require confirmation. Deleting any health or exercise record
invalidates previews containing it so a delayed retry cannot restore a deletion.

A deletion retains a digest of the record kind and ID in encrypted personal
state. A delayed manual creation cannot reuse that ID. Use a new ID for a new
record, or confirm a fresh import preview to restore a stable device sample.
