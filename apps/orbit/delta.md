# Incremental provider refresh

Set `"incremental": true` on a Google Drive source or a Microsoft Graph
`mail` source. The adapter config continues to select the account and
collection. Graph tracks one mail folder per source.

## Google Drive

The first refresh takes a Changes start token before listing and downloading
the collection. The next refresh picks up edits that arrived during that
listing. A configured `drive_id` uses the token and change log for that Shared
Drive. An account-wide source tracks the user change log and the individual
logs of the Shared Drives where the account is a member. Changes to Shared
Drive membership trigger a full refresh. Trashed files and entries reported
as removed leave the snapshot. [Drive change logs](https://developers.google.com/workspace/drive/api/guides/about-changes) · [Drive Changes API](https://developers.google.com/workspace/drive/api/reference/rest/v3/changes/list)

A Drive `query` refreshes file metadata to let Drive evaluate its search
expression. When a change arrives for an account-wide source with Shared Drive
memberships, the adapter also refreshes metadata to keep the configured user
corpus. These listings download content for changed or newly listed files.
Drive documents its change tokens as non-expiring. If a change request
explicitly rejects the cursor, the adapter takes fresh start tokens and
rebuilds the snapshot. [Drive start tokens](https://developers.google.com/workspace/drive/api/reference/rest/v3/changes/getStartPageToken)

## Microsoft Graph mail

Graph returns the initial folder contents over one or more delta pages.
Subsequent refreshes resume from the last completed delta link. A removal
deletes the message from the snapshot, including when the message moved out
of the folder. The adapter looks up messages in that folder when Graph provides
only a subset of their properties or sends conflicting updates for one ID.
Graph can expire Outlook state tokens or require a full reset. In that case
the adapter reads a fresh folder snapshot so stale local messages disappear.
[Graph message delta](https://learn.microsoft.com/en-us/graph/api/message-delta?view=graph-rest-1.0) · [Graph delta resets](https://learn.microsoft.com/en-us/graph/delta-query-overview#synchronization-reset)

Each refresh returns the full updated result and its opaque cursor together,
after pagination and content reads complete. Invalid continuations,
incomplete responses and failed reads fail the refresh. Each collection is
limited to 1,024 items.
