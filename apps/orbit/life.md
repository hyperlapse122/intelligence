# Personal automation

See [knowledge agents](../../docs/knowledge-agent.md) for scoped questions, preferences, graph evidence and proactive recommendations.

Use one private operator configuration per person. The Python service
authenticates the bearer token and checks permissions. A private Rust child
process evaluates the [personal ledger](../../docs/life.md) and verifies
each feed's owner, expiry and item grants. Keep the binary, Python objects,
keys and configuration under trusted application control. Never accept a
configuration, executable path or approval call from model output.

## Prepare the runner

Run from the repository root with Python 3.11 or newer and the IANA time zone database.

```sh
python3 -m venv .venv
. .venv/bin/activate
python -m pip install -r apps/orbit/requirements.txt
cargo build --locked -p intelligence-life-host --release
```

Install the resulting `target/release/life_host` in a private
executable directory. Provision a unique random bearer token of at least
32 printable ASCII characters, a separate random 32-byte hex state key,
and a [PostgreSQL connection](life_store.md). The key for each feed must
match the reader. The example uses environment variable names throughout.

```json
{
  "person": "ada",
  "zone": "Asia/Seoul",
  "host": "/srv/brain/bin/life_host",
  "token_env": "ADA_TOKEN",
  "key_env": "ADA_STATE_KEY",
  "postgres_env": "ADA_DATABASE",
  "permissions": {},
  "feeds": {
    "mail": {"path": "/srv/brain/ada/mail.feed", "key_env": "MAIL_KEY", "extract": true},
    "notes": {"path": "/srv/brain/ada/notes.feed", "key_env": "NOTES_KEY", "extract": true},
    "cal": {"path": "/srv/brain/ada/cal.feed", "key_env": "CAL_KEY"}
  },
  "targets": {
    "home": {"owner": "person:ada", "provider": "google", "calendar_id": "primary", "list_id": "TASK_LIST_ID", "token_env": "GOOGLE_WRITE_TOKEN"}
  },
  "ai": {"endpoint": "https://model.example/v1", "model": "configured-model", "token_env": "MODEL_TOKEN"},
  "notification": {"owner": "person:ada", "url": "https://notify.example/personal", "token_env": "NOTIFY_TOKEN"},
  "schedule": {"daily": "07:30", "weekly": "19:00", "weekday": 6, "extract_minutes": 30, "due": true}
}
```

Omit unconfigured sections. A listed feed grants this person source access
and must load successfully. Only personal feeds with `extract: true` supply
document text to extraction. External models receive those documents and
authorized report data. Review the destination before enabling a remote
endpoint. Omit `ai` for [local parsing and summaries](life_ai.md).

## Permissions

Every feature defaults to allowed for the authenticated owner. Set specific
flags to false, for example `"permissions": {"external": false, "ai": false}`.
Unknown names or non-boolean values fail configuration. Recreate the service
object after changing permissions or credentials. The timer reloads the file
on each invocation. No flag grants provider consent or access to team data.

| Flag | Controls |
| --- | --- |
| read | Reports, history, personal document reads and pending lists |
| local | Local proposals, decisions and initial migration |
| extract | Extract and review dated suggestions |
| ai | Model calls and generated summaries. Local date parsing remains available |
| analyze | Conflict detection and priority ranking |
| external | Propose, approve, withdraw and dispatch provider writes |
| notify | Deliver reports and due items to the private webhook |
| schedule | Run the timer |

## Host integration

Add `apps/orbit` to the trusted application import path. Pass the incoming
authorization from the signed-in person. Do not log responses or request bodies.

```python
from life import Personal

app = Personal(config, authorization)
today = app.report()
week = app.report(weekly=True)
app.extract()
pending = app.pending()
```

To migrate, stop the old writer and call `app.import_snapshot(snapshot)`
once with the decoded JSON object for this person only. It refuses populated
state. The runner commits each change to encrypted PostgreSQL. The raw Rust
snapshot is plaintext in memory and on the private pipe. Never alternate
writers or restore a stale database while a timer is active.

Use `app.propose(id, change)` with the serialized Rust change. For example,
`{"Create":{"title":"Review","start":1800000000,"end":null,"repeat":"WeeklyForever","zone":"Asia/Seoul"}}`.
Use `app.decide(id, reviewed_change, approve=True)` only after a human
decision. For an extracted suggestion, pass its key and exact reviewed object
to `app.decide_extracted(key, suggestion, approve=True)`. Use false to reject.
The source generation and access are rechecked on acceptance. Relative dates
use the first observation of that version of the document as their anchor.
Approval creates an independent local item that survives later source removal.

## Publish an approved change

1. Call `review = app.propose_export("send1", "home", "review", 0)` for a local series and occurrence. Supply `remote_id` and `etag` for an existing resource. A completed or cancelled occurrence maps to completion or deletion. Use `app.propose_write(id, name, action)` for a [direct provider action](life_writes.md).
2. Present the full target and action to the owner. Call `app.decide_write("send1", review, approve=True)` only for their exact decision. A false decision rejects it. Use `app.withdraw_write("send1")` to stop a queued write before dispatch.
3. Call `app.dispatch("send1")` or let the timer drain approved writes. The runner rechecks the owner, target configuration and linked occurrence. Each approval covers one operation. Do not rebind a credential variable to a different account.
4. Read `app.history()` for status and receipts. The runner commits `unknown` before network I/O. If preparation raises `WriteNotStarted`, the runner restores `ready` unless an operator has already reconciled the write. If a conditional request reports a missing or changed revision, the runner records `not_sent` with reason `stale_revision`. Refresh the source and obtain approval for a new operation ID. For retryable failures, the next tick rechecks the approval and permissions. A crash or timeout during a write can leave this state even if delivery succeeded. There is no automatic resend. Stop concurrent dispatch, check the remote record, then call `app.reconcile("write:send1", delivered=True, receipt=receipt)` or use false for confirmed non-delivery. A new attempt requires a fresh ID and approval.

## Schedule

Run this once a minute with the service account's environment, using a
supervised timer or cron. This command runs one tick and exits. It prints
counts and error types. Use a private config path and absolute paths in cron.

```sh
/srv/brain/venv/bin/python -B /srv/brain/deploy/sources/life_delivery.py /srv/brain/ada/life.json
```

Daily and weekly delivery runs once on the configured local date at or after
the specified time. Monday is 0 and Sunday is 6. A missed day is not replayed.
Due alerts cover starts within the last hour in the current briefing.
The HTTPS endpoint receives a bearer token, a stable Idempotency-Key and
JSON with a kind and either a report or an item. A successful 2xx response
acknowledges delivery. Ambiguous deliveries follow the same reconciliation
rule as provider writes. The timer cannot deliver while the host is offline.

## Test

Point `TEST_POSTGRES_DSN` at a disposable database with schema creation
rights and set `LIFE_HOST` to the built binary. Run
`python -B -m unittest discover -s apps/orbit`. Tests use synthetic
model and provider responses and local PostgreSQL. They send no real messages.

For a Linux user service, the [service](../../deploy/sources/life@.service) and [timer](../../deploy/sources/life@.timer)
templates assume the layout above. Install both under the dedicated account's
`~/.config/systemd/user/`. For instance `life@ada.timer` reads private
`/srv/brain/ada/life.env` and `/srv/brain/ada/life.json`. Store variable
assignments in the environment file with mode 0600. Adapt the paths to the
deployment. Enable the timer only after checking the owner and destinations.
A user manager must remain running for unattended delivery.

See [installation](../../deploy/sources/installation.md) and [reasoning and goals](advanced.md).
