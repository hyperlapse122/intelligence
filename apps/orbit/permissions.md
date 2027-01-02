# File permissions

Add `principals` to a [Google Drive](drive.md) or
[Microsoft Graph files](graph.md) source. Map each verified provider user ID
to a local person ID without the `person:` prefix. Keep the mapping private
and bind it to one source account or tenant.

```json
{
  "principals": {
    "11111111-2222-3333-4444-555555555555": "ada",
    "22222222-3333-4444-5555-666666666666": "sam"
  }
}
```

For Google, replace the example keys with the user's opaque
[Drive permission ID](https://developers.google.com/workspace/drive/api/reference/rest/v3/permissions).
The reader calls [permissions.list](https://developers.google.com/workspace/drive/api/reference/rest/v3/permissions/list)
for each file, including files on shared drives. It accepts user roles from
reader through owner. It skips deleted users and grants limited to a view.
When Drive supplies permission details, a direct file grant must appear there.

For Microsoft, use the directory user ID in
[`grantedToV2.user.id`](https://learn.microsoft.com/en-us/graph/api/resources/permission?view=graph-rest-1.0).
The reader checks [each item's permissions](https://learn.microsoft.com/en-us/graph/api/driveitem-list-permissions?view=graph-rest-1.0)
for read, write or owner access. It ignores site-local IDs, invitations and
links. Graph can limit the returned permissions to those visible to the
calling account.

Both readers use the file's own response. They skip grants marked as
inherited and never infer access from a folder, group, email address,
domain or public link. Some providers omit inheritance details, including
SharePoint and OneDrive for Business. In that case the reader relies on
the effective user permission returned for the file. It skips expiring
grants because the local reader list has no per-user deadline.

Every refresh checks all files, even when their contents are unchanged.
An empty mapping or a file with no matching user grants denies access.
A failed page, a repeated permission ID or more than 1,024 permissions
per file fails the refresh. Allow for the extra API requests when choosing
a polling interval. Revoke the local source grant for immediate removal.
