# Intelligence Orbit organization mode

Product names follow the form `Intelligence <name>`. This app is **Intelligence Orbit**. One server handles one organization. Each user keeps their own [personal settings](life.md) and a separate storage key. The server accepts connections only from the local computer.

## Sign-in settings

When you update an existing installation, update the Python dependencies and the Rust host together with the [installation script](../../deploy/sources/installation.md). The following is an example server configuration. Omit the whole entry for a provider you do not use.

```json
{
  "workspace_port": 8765,
  "directory_file": "/srv/brain/private/directory.json",
  "accounts": {
    "ada": "/srv/brain/ada/life.json",
    "bob": "/srv/brain/bob/life.json"
  },
  "entra": {"tenant": "<tenant UUID>", "client_id": "<application UUID>"},
  "google": {
    "client_id": "<client ID>",
    "secret_env": "ORBIT_GOOGLE_SECRET",
    "domain": "example.com"
  }
}
```

- Register `http://127.0.0.1:8765/callback/entra` as the redirect address of a single-tenant Microsoft Entra ID public client. For a confidential client, set secret_env too. See the [Microsoft authorization code flow](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow).
- The redirect address of a Google Workspace web client is `http://127.0.0.1:8765/callback/google`. Set domain to the domain you allow. See [Google OpenID Connect](https://developers.google.com/identity/openid-connect/openid-connect).
- Set the same directory_file path in each life.json. Every path, including scheduled runs, uses the organization's team membership. Put team sources and feature limits in teams in the directory. Keep personal feeds in life.json.
- Use separate environment variables for each account. The server needs the environment variables of every registered account. Store the configuration and the directory in a folder that only the operating account uses. We recommend mode 0700 for the folder and 0600 for the files.

## Organization directory

```json
{
  "organization": "Studio",
  "users": {
    "ada": {"admin": true, "active": true, "entra": "<object UUID>"},
    "bob": {"active": true, "google": "<Google sub>"}
  },
  "teams": {
    "lab": {
      "members": ["ada", "bob"],
      "feeds": {"notes": {"path": "/srv/brain/lab/notes.enc", "key_env": "LAB_NOTES_KEY"}}
    }
  }
}
```

The operator links user identifiers to account paths. The server checks the tenant and oid for Entra, and hd and sub for Google, instead of the email address. A user cannot sign in if the link is missing or duplicated. To link one person to both providers, set both identifiers in that user's entry.

```sh
/srv/brain/venv/bin/python -B /srv/brain/deploy/sources/workspace.py /srv/brain/private/server.json
```

Sign in at the printed address. A sign-in attempt is valid for 5 minutes and a session for 8 hours. In a personal development environment that is already authenticated, you can add `--azure-cli` to the end of the command. The server then checks the current tenant and the Graph user ID in Azure CLI and shows a one-time address. Do not use this option on a shared computer.

## Organization management and activity notifications

In the personal workspace, open **조직 관리** (organization management) to change the organization name, whether an account is active, administrator roles and team membership. Administrators cannot change their own role or active state. Expand the sources of a team to restrict a user's access or to add a document ID shown in search evidence. After you lift a restriction, the user still needs read permission in the source service to see a document. These changes apply only to Intelligence Orbit.

While the screen is open, it checks for changes in goal status and the number of pending approvals about every 3 seconds. Activity notifications appear inside the app. The server reads the index for the relationship graph and shows the connections of the selected item 16 at a time. Name search offers up to 50 candidates. If the index changes while you page through results, the query starts again from the first page. Name search scans the stored names in order. Source feeds and permission checks still use the memory of the Rust host. See [configuration checks and index recovery](readiness.md).
