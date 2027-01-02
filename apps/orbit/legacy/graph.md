# Microsoft 365

Use one source per Microsoft Graph collection. This example reads the Inbox of
one mailbox. Replace the user ID with the mailbox owner's directory object ID.

```json
{
  "adapter": "graph",
  "source": "ada_inbox",
  "key_env": "SOURCE_KEY",
  "owner": "person:ada",
  "token_env": "GRAPH_ACCESS_TOKEN",
  "interval": 300,
  "resource": "mail",
  "user": "11111111-2222-3333-4444-555555555555",
  "folder": "inbox"
}
```

Supply a Microsoft Graph access token through the named environment variable.
For rotation without restart, use a host-renewed `token_file` instead of `token_env`.
An expired token or denied request fails the whole refresh. Check the token
and the account's access to the collection before retrying. Keep the output
on encrypted storage with access restricted to the trusted host. Grant each
source only to people authorized to read every item it contains.

Choose a resource and include its fields as strings. Use the original Graph
IDs without URL encoding. The permissions below are delegated examples.

| Resource | Fields | Permission | Imported items |
| --- | --- | --- | --- |
| [mail](https://learn.microsoft.com/en-us/graph/api/user-list-messages?view=graph-rest-1.0) | `user`, `folder` | `Mail.Read` | Subjects and bodies in one folder |
| [calendar](https://learn.microsoft.com/en-us/graph/api/calendar-list-events?view=graph-rest-1.0) | `user`, `calendar` | `Calendars.Read` | Event subjects, bodies and times, with one record per recurring series |
| [teams](https://learn.microsoft.com/en-us/graph/api/channel-list-messages?view=graph-rest-1.0) | `team`, `channel` | `ChannelMessage.Read.All` | Channel posts and [replies](https://learn.microsoft.com/en-us/graph/api/chatmessage-list-replies?view=graph-rest-1.0) |
| [files](https://learn.microsoft.com/en-us/graph/api/driveitem-list-children?view=graph-rest-1.0) | `drive`, `folder` | `Files.Read` for the user's files | File names and descriptions directly inside a OneDrive or SharePoint folder |

For SharePoint, use the document library's drive ID and a token with read
access to the target files. The runner skips subfolders and attachments.
[File downloads](https://learn.microsoft.com/en-us/graph/api/driveitem-get-content?view=graph-rest-1.0)
redirect to a preauthorized URL outside the runner's Graph origin, so this
adapter reads metadata only.

By default each refresh reads the full collection. Outlook folders support [incremental reads](delta.md). Teams requires a separate request
per thread for replies. The 1,024-record limit counts every record Graph
returns, including deleted posts and folders. Choose smaller collections if
the record limit or the 65,536-byte item text limit prevents a refresh.

For [SharePoint list items](https://learn.microsoft.com/en-us/graph/api/listitem-list?view=graph-rest-1.0)
use `"resource":"list"`, a `site` ID, a `list` ID and an explicit array of
internal column names, for example `"fields":["Title","Status"]`. The token
needs read access to that list. Only selected scalar fields are indexed.
Changing the column selection requires a fresh source ID and file.

File sources require a [principal map](permissions.md). For other team collections configure verified `readers` instead.
