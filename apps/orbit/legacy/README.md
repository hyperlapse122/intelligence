# Live sources for the embedded host

Run one reader per collection on a Unix host with Python 3.11 or newer.
Each reader refreshes its collection on start, on a verified event and
at the configured interval in seconds. Install [reader dependencies](requirements.txt) in the active Python environment.

| Reader | Collection | Wake mechanism |
| --- | --- | --- |
| [Microsoft Graph](graph.md) | Teams posts and replies, Outlook folders and calendars, SharePoint list fields, drive file metadata | Graph notifications for subscribed resources, polling |
| [GitLab, GitHub and Slack](collaboration.md) | GitLab.com or self-managed project issues and merge requests, GitHub issues, Slack channel history | Webhook or Slack Events API, polling |
| [Google Workspace](drive.md) | Drive, shared drives, Gmail, Calendar | Drive and Calendar notifications, polling for all |
| [iCloud](icloud.md) | IMAP mail, selected iOS calendars and reminders, shared Notes text | IMAP IDLE on Python 3.14+ when available, device uploads, polling |
| [Apple Notes](apple_notes.md) | Personal notes on macOS, excluding locked notes and attachments | Polling via Apple Events |
| Documents | Local Markdown and text files | Polling or a trusted local refresh |

[Microsoft Purview file protection](../dotnet/Intelligence.Mip/README.md) runs separately on an
authorized user's documents. No reader automatically decrypts or publishes
a protected file.

See [personal automation](life.md) for approved writes, scheduled notifications and encrypted personal state.

## Start a reader

Create a private configuration file outside the document tree. For example,
save this as `/srv/brain/private/notes.json` and adjust the paths.

```json
{
  "adapter": "documents",
  "key_env": "SOURCE_KEY",
  "root": "/srv/brain/personal/notes",
  "source": "notes",
  "owner": "person:ada",
  "interval": 60
}
```

Supply a unique random 32-byte key as 64 hexadecimal digits in `SOURCE_KEY` through a private secret store. Back it up separately. Provide the same decoded key to the Rust host.

Run from the repository root under a dedicated account. The output parent
must already exist. Use a process supervisor to restart the reader after
reboots. Stop the process before changing its configuration.

```sh
python3 -B apps/orbit/legacy/sync.py /srv/brain/private/notes.json /srv/brain/private/notes.feed
```

For HTTP readers, use `token_env` to name an environment variable or
`token_file` for a private file containing the current access token. A
host-managed identity service can atomically replace that file before the
token expires. The reader rereads it on every refresh. For [automatic OAuth refresh](oauth.md), register the client and complete consent first. Never put
credentials inside the document tree. Follow the [notification guide](events.md)
for subscription setup and renewal. The optional listener binds to loopback.
If the port is busy, polling continues and the listener retries.

## Bind a collection

Give each collection a unique ID and a fixed audience such as `person:ada`
or `team:design`. Use personal owners for iCloud. For Drive and Graph files, configure a
[principal map](permissions.md). Each refresh checks file grants even if
the content is unchanged. Groups and sharing links may leave users out.
For other adapters, personal sources default to their owner and teams to
no readers. Set `"readers": ["ada"]` only after verifying upstream access
to the whole selection. The host also checks scope and source grants.

To restrict either policy further, set `acl_file` to a private JSON file
like `{"plan.md":["ada"]}`. Missing items grant nobody. Update this file
atomically. Its path is bound to the collection. Removing the setting
requires a new collection. Revoke grants on the host immediately when
access changes. Provider checks take effect after refresh and reload.

## Storage and recovery

Feeds use authenticated AES-256-GCM encryption. Enable [PostgreSQL](postgres.md)
for encrypted row updates and atomic cursor storage. The source ID remains
visible. The reader still publishes a complete encrypted file for Rust.
Enable [incremental reads](delta.md) for Drive and Outlook mail. Other
adapters perform full reads. Protect the configuration, local policies,
manual source snapshots, Host and Teams snapshots separately. These can
contain plaintext. Restoring older copies of all state can replay old grants.

To migrate, stop the old reader, isolate plaintext backups, choose a new
feed path and rebuild from the provider. Reload the host with new bindings.
There is no plaintext fallback. Never reuse a source ID for a different
collection. A failed refresh attempts to expire the previous feed. If the
reader stops or cannot decrypt or write the checkpoint, its previous lease
can remain active for up to two polling intervals. Restore damaged state
from a trusted backup. Reload the feed before every query and reminder read.

The feed limit is 256 MiB with at most 100,000 items. Individual providers
can impose smaller limits. HTTP responses are limited to 8 MiB. Notifications
wake the reader and do not guarantee instantaneous updates.

See [ranked retrieval](docs/retrieval.md) for loading the result in Rust.
Run `python3 -B -m unittest discover -s apps/orbit/legacy` for local reader tests
and `cargo test --locked -p intelligence --test live` for the Python-to-Rust test.

The local suite uses synthetic provider responses and Notes fixtures.
Set `TEST_POSTGRES_DSN` to an isolated test database to include PostgreSQL
tests. Before deployment, check account selection, revocation and token
renewal with the intended provider. Verify Notes automation in the Mac login
session. The tests do not establish that a live tenant or device is configured.
