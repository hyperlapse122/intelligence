# Apple Notes on macOS

Run the [source reader](README.md) in the Mac login session of the person who owns the feed. The reader asks Notes for all notes in the selected accounts, including iCloud notes synced to this Mac. It reads titles and plain text. It skips password-protected notes even when unlocked. It does not copy attachments, formatting or the contents of scans.

## Choose accounts

Open Notes and let sync finish. To list account names and IDs, run this command in the same login session. Approve access to Notes only for a trusted host.

```sh
/usr/bin/osascript -l JavaScript -e 'JSON.stringify(Application("com.apple.Notes").accounts().map(a => [a.name(), a.id()]))'
```

Save the following configuration in a private directory. Replace the account ID with one from the listing. The owner must be a person with access to every note in the selection.

```json
{
  "adapter": "apple_notes",
  "source": "mac-notes",
  "key_env": "SOURCE_KEY",
  "owner": "person:ada",
  "accounts": ["NOTES_ACCOUNT_ID"],
  "interval": 900
}
```

Omit `accounts` to include **every account** visible to Notes, including accounts added later. An empty list is invalid. Use a fresh source ID and feed path when changing the account selection or moving to another Mac.

## Run the reader

Run this command at the repository root. The directory must already exist and only the owner should have access. Supply the [feed key](README.md) through the environment.

```sh
python3 -B apps/orbit/legacy/sync.py "$HOME/private/notes.json" "$HOME/private/notes.feed"
```

Allow the process that hosts the reader to automate Notes. If access fails, check Automation under Privacy & Security in System Settings. For automatic refresh after login, supervise the same command in the user's graphical session and verify access under that host. No iCloud password or Full Disk Access is needed.

Each poll reads the entire selection through the Notes scripting interface. The note's scripting ID identifies it across edits. Deleted and newly protected notes drop out on the next successful poll. The script accepts up to 100,000 unprotected notes, 4 MiB per plain text body and 256 MiB for the serialized snapshot. A missing selected account, denied access, a detected change during enumeration, a ten-minute timeout or an oversized snapshot fails the whole refresh. The reader expires the previous feed on failure. Expiry does not erase its contents.

The reader can see only what Notes exposes locally. It cannot verify that iCloud has finished syncing. A concurrent edit can escape detection if Notes reports the same modification time. For manually shared text on iOS, see [shared Notes text](icloud.md#shared-notes-text).
