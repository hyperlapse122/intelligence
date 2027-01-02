# Google Workspace

Use one source per account, service and query. Set `adapter` to `drive` for all three services. Supply the OAuth access token through the named environment variable. For rotation without restart, replace `token_env` with a private `token_file` path. Keep the token bound to the configured account. Drive and Calendar use the token's principal and rely on the operator to match it to the account label.

```json
{
  "source": "team-files",
  "key_env": "SOURCE_KEY",
  "owner": "team:research",
  "principals": {"DRIVE_PERMISSION_ID": "ada"},
  "adapter": "drive",
  "service": "drive",
  "account": "reader@example.com",
  "drive_id": "SHARED_DRIVE_ID",
  "token_env": "GOOGLE_DRIVE_TOKEN",
  "interval": 300
}
```

Choose a service and grant its read scope under `https://www.googleapis.com/auth/`.

| Service | Scope | Collection |
| --- | --- | --- |
| `drive` (default) | `drive.readonly` | The user's visible files, including shared items. Set `drive_id` to list one shared drive. |
| `gmail` | `gmail.readonly` | The mailbox named by `account`, excluding trash and spam. |
| `calendar` | `calendar.events.readonly` | The primary calendar or the calendar named by `calendar_id`. |

Set `query` to the service's `q` expression to narrow a collection. For example, use `name contains 'Budget'` in Drive or `label:project` in Gmail. Calendar accepts free text. Choose a new source and snapshot path when changing the account, service, collection or query.

Drive excludes trashed files. It downloads UTF-8 text, JSON and XML, and exports Docs and Slides as plain text. Sheets uses [OpenDocument export](https://developers.google.com/workspace/drive/api/guides/ref-export-formats) to include tab names and paragraph text across all tabs. The reader discards formatting, cell coordinates and formulas. It skips folders, shortcuts and other file types. Every listed file counts toward the item limit.

Gmail reads the subject, sender, date and preferred plain text body, falling back to HTML source. It skips attachments. Calendar reads event titles, times, locations and descriptions. It skips cancellations and leaves recurring series unexpanded.

Each refresh follows all page tokens. An incomplete search, failed download, duplicate ID, more than 1,024 items or over 65,536 UTF-8 bytes of text in one item fails the refresh. The 8 MiB response ceiling also applies to the spreadsheet's decompressed content XML.

File sources require a [principal map](permissions.md). For other team collections configure verified `readers` instead.
