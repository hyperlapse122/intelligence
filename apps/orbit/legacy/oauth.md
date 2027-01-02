# Automatic OAuth refresh

Register an OAuth client and complete the provider's consent flow once.
Choose the read permissions listed in the source guide. Keep the client
credentials and the first refresh token in the reader's private environment.

Replace `token_env` or `token_file` in the source configuration with these
fields. This example uses a confidential Google client.

```json
{
  "key_env": "SOURCE_KEY",
  "oauth": {
    "client_id_env": "GOOGLE_CLIENT_ID",
    "client_secret_env": "GOOGLE_CLIENT_SECRET",
    "refresh_token_env": "GOOGLE_INITIAL_REFRESH",
    "cache_file": "/srv/brain/private/ada-google.oauth"
  }
}
```

Set `SOURCE_KEY` to the reader's 32-byte encryption key encoded as 64 hex
digits. Give the reader a private writable directory outside the document
tree for the cache. Keep the key separate from the cache. Omit
`client_secret_env` only for public clients that use no secret.

## Provider settings

| Reader | Initial grant and extra fields inside `oauth` |
| --- | --- |
| [Microsoft Graph](graph.md) | Request `offline_access` with the delegated Graph permissions. Set `tenant` to the directory ID or domain used for [authorization](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow). |
| [Google Workspace](drive.md) | Request [offline access](https://developers.google.com/identity/protocols/oauth2/web-server#offline) for the configured account. |
| [GitLab](collaboration.md#gitlab) | Set `redirect_uri` to the exact URI used in the [original grant](https://docs.gitlab.com/api/oauth2/). The reader uses GitLab.com by default. For a self-managed instance, verify the source's HTTPS `base_url` before starting. The reader sends the client credentials there. |
| [Slack](collaboration.md#slack) | Enable [token rotation](https://docs.slack.dev/authentication/using-token-rotation/) and supply the client secret. Use the refresh token for the bot or user with access to the channel. |

## Rotation and recovery

Use one cache file per grant. Readers sharing a grant must use the same
local file, key, owner, client ID, provider endpoint, account or workspace,
and refresh token variable name. The reader locks the file's adjacent
`.lock` file during refresh. Leave that file in place. Separate hosts
or owners need separate grants.

The first read exchanges the initial refresh token. The reader encrypts
the access token, expiry and latest refresh token together, then replaces
the cache atomically. After that, the initial variable's value is optional.
Keep its name in the configuration. The reader renews the token on a read
when at most one minute remains.

If refresh fails, check the environment, permissions, disk space and
provider grant. A damaged cache or a changed binding stops token reuse.
An interruption after the provider rotates a token but before the reader
saves it can invalidate the cached grant. To authorize again, stop all
readers sharing the grant, obtain a fresh refresh token, set its environment
variable and select a new cache path for those readers before restarting.
