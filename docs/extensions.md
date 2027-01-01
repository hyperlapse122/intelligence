# MCP tools and pinned skills

The extension adapter reads an operator-owned configuration. The model selects a
configured name and supplies tool arguments. Configure MCP endpoints and the
tools each endpoint may expose. For a local skill, pin the SHA-256 digest of its
approved `SKILL.md` bytes.

```json
{
  "mcp": {
    "catalog": {
      "url": "https://catalog.example/mcp",
      "token_env": "CATALOG_MCP_TOKEN",
      "tools": ["find_item"]
    }
  },
  "skills": {
    "catalog-guide": {
      "path": "/operator/skills/catalog-guide/SKILL.md",
      "sha256": "<64 lowercase hexadecimal digits>"
    }
  }
}
```

`token_env` is optional. When set, the adapter reads the bearer token from the
named environment variable. MCP endpoints use HTTPS, with HTTP allowed for
numeric loopback addresses. The adapter connects directly and rejects
redirects.

| Tool | Arguments | Result |
| --- | --- | --- |
| `mcp_list` | `server` | Advertised tool definitions that match the configured allowlist. |
| `mcp_call` | `server`, `tool`, `input` | MCP tool result. `input` contains a JSON object encoded as a string. |
| `skill_list` | None | Configured skill names. |
| `skill_read` | `name` | UTF-8 skill text after verification against its pinned digest. |

MCP requests use the session-based Streamable HTTP revisions from 2025-03-26
through 2025-11-25. The adapter negotiates the protocol version, supports JSON
and SSE responses, and uses a new session for each operation. A stable
`Idempotency-Key` accompanies tool calls. Deduplication requires support from
the MCP server. A failed or interrupted call can have reached the server before
the adapter received its response.

Skills are returned as text. The adapter checks the digest on every read and
requires a new operator pin after the file changes.

## OAuth for an MCP server

Register a public OAuth client at the operator's authorization server. Configure
the MCP server entry with its canonical resource URL and an `oauth` object.

```json
{
  "url": "https://catalog.example/mcp",
  "tools": ["find_item"],
  "oauth": {
    "issuer": "https://login.example",
    "authorization_endpoint": "https://login.example/authorize",
    "token_endpoint": "https://login.example/token",
    "resource_metadata_url": "https://catalog.example/.well-known/oauth-protected-resource/mcp",
    "authorization_metadata_url": "https://login.example/.well-known/oauth-authorization-server",
    "client_id": "intelligence",
    "redirect_uri": "http://127.0.0.1:8765/oauth/catalog",
    "scope": "tools"
  }
}
```

Use a separate registered callback for each issuer, especially for providers
that omit issuer identification in authorization responses. The operator
provides the callback receiver. The adapter verifies both configured metadata
documents, requires S256 PKCE, and binds the authorization and token requests
to the configured MCP resource. It also checks the callback URI, state and
issuer identification when advertised or supplied.

Use `intelligence_integrations::oauth::begin` with the trusted server configuration. Open the returned authorization URL and pass the full callback URL to `Authorization::complete`.

Choose either OAuth or `token_env` for each MCP server. Keep the returned token
in memory in the trusted operator process and pass that configuration to the
existing MCP adapter. Issue operator tool approval after attaching the token.
Replacing the token requires a new approval. The token endpoint must return an
`expires_in` lifetime. Start a new authorization when the access token expires.
The authorization attempt expires after ten minutes and can exchange a code
once. Treat the callback URL and token as credentials and keep them out of
logs and model context.

[MCP authorization](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization)
[OAuth 2.0 security best current practice](https://www.rfc-editor.org/rfc/rfc9700.html)
