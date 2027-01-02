# iCloud sources

Run one reader per mailbox, calendar selection, reminder list selection or collection of shared notes. Keep private data in a personal scope. Each refresh accepts at most 1,024 records and 65,536 UTF-8 bytes per title or body. The reader rejects incomplete snapshots. Give a different collection a new source ID and output file.

## Mail
On Python 3.14 or later a second read-only IMAP session uses IDLE when advertised. Mailbox changes wake the reader. Periodic full reads continue on all supported versions.

```json
{
  "source": "icloud-inbox",
  "key_env": "SOURCE_KEY",
  "owner": "person:ada",
  "adapter": "icloud",
  "kind": "mail",
  "username": "ada@icloud.com",
  "mailbox": "INBOX",
  "token_env": "ICLOUD_MAIL_PASSWORD",
  "interval": 300
}
```

Set the named environment variable to an app-specific password. The reader follows [Apple's IMAP settings](https://support.apple.com/en-us/102525) and connects to `imap.mail.me.com` on port 993 with certificate verification. Use an ASCII mailbox name in IMAP wire format. Spaces are allowed. Quotes and backslashes are unsupported.

Each poll reads the whole folder in read-only mode without marking messages read. Message IDs combine UIDVALIDITY and UID. A changed UID list, missing body or message over 8 MiB including attachments fails the refresh. Use a smaller folder for large accounts. The index includes the subject, sender, recipients, date and plain text or HTML body text. It excludes attachments.

## Calendar and Reminders

```json
{
  "source": "icloud-calendar",
  "key_env": "SOURCE_KEY",
  "owner": "person:ada",
  "adapter": "icloud",
  "kind": "calendar",
  "calendars": ["SELECTED_CALENDAR_IDENTIFIER"],
  "path": "/private/import/calendar.json",
  "interval": 60
}
```

For reminders use `"kind": "reminders"` with the selected reminder list identifiers. The Swift files in [IntelligenceApple](../../packages/IntelligenceApple/) are host integration code for iOS 17 or later. An existing app must supply authorization, selection, lifecycle and credentials.

1. Link the IntelligenceApple package product to the app and import IntelligenceApple. Provide the relevant Info.plist purpose string under `NSCalendarsFullAccessUsageDescription` or `NSRemindersFullAccessUsageDescription`. [EventKit](https://developer.apple.com/documentation/eventkit) requires full access for reading. This exporter performs no EventKit writes.
2. Obtain authorization from a user action through the host or `authorize()`. Let the person choose specific iCloud calendars or lists from the authorized store. EventKit can also expose other accounts. Pass the same `EKCalendar.calendarIdentifier` values in the reader configuration and in `EventKitSource(kind: .calendar, calendarIDs: ids, file: url)` or its `.reminders` equivalent.
3. Start one task per source in the active scene. Call `await source.observe { result in ... }` and cancel on deactivation. Restart on return to recheck permissions. Report failures in the host and offer Settings for denied access.
4. Use a private file URL per source. The exporter writes an atomic, protected JSON file on start, on store changes and every five minutes while running. In the observer callback, capture each result immediately with `let upload = try SnapshotUpload(result, kind: "calendar", calendars: ids)`. For reminder lists use `"reminders"`. Send both successes and failures through the HTTPS endpoint below. A failure sends a dated withdrawal even when the device could not write the local failure marker.

Events span the last 30 days and next 365 days. Recurring occurrences have separate IDs. Reminders include completed items. A missing list or denied permission invalidates the export. The reader rejects EventKit files older than 15 minutes or dated in the future, so keep the clocks aligned. iOS suspension can stop updates. The next poll detects stale data.

## Shared Notes text

```json
{
  "source": "shared-notes",
  "key_env": "SOURCE_KEY",
  "owner": "person:ada",
  "adapter": "icloud",
  "kind": "notes",
  "path": "/private/import/notes.json",
  "interval": 60
}
```

Link the IntelligenceApple package product to a host share extension that accepts a single text attachment. Use one `SharedNotes(file: url)` writer in a private App Group directory. Call `try await writer.receive(item, id: id)` with the selected `NSExtensionItem` and a host-assigned UUID. Wait for success before completing the extension request. Retain the UUID for replacement and removal. Call `try await writer.save(id: id, text: nil)` to remove a share. After each successful share or removal, capture `let upload = try SnapshotUpload(.success(url), kind: "notes")` and await delivery before completing the request. A failed upload leaves the prior server copy in place. Keep the UUID and report the failure so the person can retry.

Shared copies persist until updated or removed. The extension receives only text the person shares. It cannot browse the Notes database, track edits or detect deletion of the original. Links and attachments do not provide access to the original note.

## HTTPS delivery

Add the following fields to each Calendar, Reminders or shared Notes configuration. Use a separate source, private directory, port, hostname and secrets for each collection. The owner must be a person.

```json
{
  "event_port": 9172,
  "event_secret_env": "CALENDAR_WAKE_SECRET",
  "upload_secret_env": "CALENDAR_UPLOAD_SECRET"
}
```

Create the configured `path` parent directory on the server with access limited to the reader. Use a new file path for a new collection. Set each named environment variable to a different random value, such as 32 random bytes encoded as hex. Give the device only the upload secret and keep it in the Keychain. Restart the reader after configuration changes.

Route HTTPS POST requests for exactly `/snapshot` on the collection's host to `http://127.0.0.1:9172/snapshot`. Keep `/refresh` private. Preserve Authorization and the raw JSON body. Buffer up to 8 MiB, supply Content-Length, limit request rates and exclude headers and bodies from logs. Configure the device with the final HTTPS URL. The sender refuses redirects.

Call `try await upload.send(to: endpoint, secret: uploadSecret)` in an async task. The sender posts the JSON file with bearer authentication. HTTP 202 means the reader accepted the file and scheduled a refresh. The receiver checks the collection and selection, validates records and replaces the configured file atomically. A withdrawal disables the source at refresh. An empty complete snapshot removes every item.

Keep both clocks aligned. All deliveries must arrive within 15 minutes of capture. The default single-device policy rejects captures dated earlier than the stored file or withdrawal. Retry the same upload after a lost response. After the deadline, refresh EventKit or save the current shared notes again. If the device cannot reach the server, a withdrawal cannot take effect until delivered. EventKit data still expires on the server. Shared notes have no automatic expiry after acceptance.

Use the authenticated upload endpoint. The server encrypts staging files with the source key. Copying raw device JSON into the server path will fail. For automatic Notes collection see [macOS Notes](apple_notes.md).

## Several devices on one collection

Set `"upload_policy": "revision"` on every listener for the collection and restart them together. Use a local filesystem that supports directory locks and atomic rename. The existing encrypted file can stay in place. Give the upload secret only to devices you trust to **read and replace the entire collection**. Rotate the secret before switching if earlier writers should lose access. Preserve the `X-Snapshot-Revision` header and allow empty POST bodies at the proxy. Disable caching.

1. Call `let current = try await SnapshotUpload.current(at: endpoint, secret: uploadSecret)`. An authenticated empty POST to `/snapshot` returns HTTP 200 with the revision and snapshot. A missing file has revision `empty` and a null snapshot. A withdrawal has `complete: false` and no items.
2. Keep the revision with the snapshot you edited. Reconcile local changes against that collection before capturing a replacement. For shared notes, preserve other devices' UUIDs and resolve competing edits or deletions. For EventKit, confirm the same selection has synced before exporting it again.
3. Call `let revision = try await upload.send(to: endpoint, secret: uploadSecret, base: current.revision)`. This sends the base in `X-Snapshot-Revision`. HTTP 202 returns the accepted revision as plain text. Save it with the accepted local copy. After a lost response, retry the same bytes with the same base. If those bytes are still current, the server returns the same revision without another refresh.
4. On `SnapshotUpload.Failure.conflict` or HTTP 409, keep the unsent changes. Fetch the current collection again and resolve differences before capturing a new upload. Never attach a fresh revision to an old export. This applies to withdrawals and empty collections too.

Revisions determine write order. The 15-minute delivery window still applies to new captures. Clients without a revision cannot write in this mode. The default single-device listener rejects revision requests and never returns the snapshot.
