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
| `save` | `record` | Saved record. A matching kind and ID replace the full prior record. |
| `delete` | `kind`, `id` | `deleted` reports whether the record existed. Remove a habit's logs before removing the habit. Orbit retains goals linked to proposals. |
| `import_health` | `records` | `items` containing the saved records. Submit 1 to 500 distinct health or exercise records in a single batch. Stable IDs let you retry the batch. Invalid records reject the batch. |
| `summary` | Optional `date` | Personal insights as of the date. The default is today in the account's time zone. |
| `plan` | `goal_id`, `date`, `time`, optional `minutes` and `operation` | A plan with the operation ID in `id`, the exact Life proposal in `change`, and its `goal_id`, `date`, `time`, `minutes`, `location`, and `zone`. |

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
| `health` | `date`, `metric`, numeric `value`, `unit` | |
| `exercise` | `date`, `activity`, integer `minutes` from 1 to 1440 | |
| `expense` | `date`, `name`, `amount`, `currency` | |
| `subscription` | `name`, `amount`, `currency`, `cadence`, `next_date` | |
| `trip` | `location`, IANA `zone`, `start_date`, `end_date` | |
| `contact` | `name`, `relationship` | `email`, `phone`, `birthday` |
| `goal` | `name`, `action` for a calendar block | `target_date` |

Health and exercise imports accept these record objects as JSON. Each entry
uses the metric, unit, date, and identifier supplied in the request.

## Summary

- `habits` shows completion on the requested date, the streak ending on
  that date, completed days during the last seven days, and weekday counts
  for the last 28 days. Weekday counts start on Monday. Multiple logs for
  one habit on one date count as one completed day.
- `health` shows the latest measurement per metric and unit through the
  requested date. `exercise` includes sessions and total minutes for the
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
Use a new operation ID to submit again after rejection.
