# Collaboration sources

Use one JSON configuration per source. Set the named environment variable to the access token. The runner sends it as a bearer token on each request.

## GitLab

```json
{
  "adapter": "collaboration", "provider": "gitlab",
  "source": "app-work", "key_env": "SOURCE_KEY",
  "owner": "team:engineering", "readers": ["ada"], "interval": 900,
  "token_env": "GITLAB_TOKEN", "project": "group/subgroup/app",
  "base_url": "https://git.example.org/gitlab"
}
```

Omit `base_url` for GitLab.com. For self-managed GitLab, supply the HTTPS installation URL, including any port and installation path. Leave off `/api/v4`. Use the unescaped project path and a token with read API access to the project.

A refresh reads all visible [project issues](https://docs.gitlab.com/api/issues/#list-project-issues) and [merge requests](https://docs.gitlab.com/api/merge_requests/#list-project-merge-requests) in every state. IDs such as `issues:7` and `merge_requests:7` keep the two numbering systems separate. Both lists must succeed.

## GitHub

```json
{
  "adapter": "collaboration", "provider": "github",
  "source": "app-issues", "key_env": "SOURCE_KEY",
  "owner": "team:engineering", "readers": ["ada"], "interval": 900,
  "token_env": "GITHUB_TOKEN", "repository": "org/app"
}
```

Give the token Issues read access to the repository. The connector reads open and closed [repository issues](https://docs.github.com/en/rest/issues/issues#list-repository-issues) and skips pull requests. Each item uses the issue number as its ID. Both Git providers import titles and descriptions without comments.

## Slack

```json
{
  "adapter": "collaboration", "provider": "slack",
  "source": "app-chat", "key_env": "SOURCE_KEY",
  "owner": "team:engineering", "readers": ["ada"], "interval": 900,
  "token_env": "SLACK_TOKEN", "workspace": "acme", "channel": "C123"
}
```

Use the workspace subdomain from `acme.slack.com` and the channel ID. Give the app access to the channel and the corresponding history scope, such as `channels:history` for public channels or `groups:history` for private channels. The workspace determines citation links. The token and channel determine which messages Slack returns.

The connector follows [conversations.history](https://docs.slack.dev/reference/methods/conversations.history/) cursors and preserves message timestamps as IDs. It reads message text only. It does not fetch file contents or separate thread replies. Slack retention and token visibility determine the available history. A limited-history flag, a missing required cursor or a rate limit fails the refresh.

## Collection limits

Each refresh reads the full visible collection. The connector rejects more than 1,024 imported items, a title or body over 65,536 UTF-8 bytes, duplicate IDs and malformed pages. Git provider pages contain up to 100 records. A short page ends the list. Slack can return a cursor even on a short page. A failed read never publishes a partial collection.
