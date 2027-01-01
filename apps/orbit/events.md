# Wake a source on provider changes

Add these fields to one source's JSON configuration. Give each source its own
loopback port and HTTPS callback URL. Choose one provider per listener.

```json
{
  "event_port": 9171,
  "event_secret_env": "INBOX_EVENT_SECRET",
  "events": { "provider": "graph", "subscription_id": "replace-with-subscription-id" }
}
```

Set the named environment variable to a separate random secret for each
source. Use at least 32 ASCII characters, for example 32 random bytes encoded
as hex. For Slack, use the app's signing secret. Keep read credentials separate.

Configure a reverse proxy with a publicly trusted certificate. Forward only
POST requests for the exact callback path to `http://127.0.0.1:9171/events`.
Preserve the query string, provider headers and exact body bytes. Send a
Content-Length after buffering the request. Pass the runner's plain text
response through unchanged. Keep `/refresh` private. Apply request size and
rate limits, and keep secrets, query strings and request bodies out of logs.

A valid notification wakes the runner to read the configured collection with
its own credentials. The runner discards any item data in the notification.
Duplicate deliveries can trigger another read. Keep the polling interval
enabled to catch missed changes. Restart the runner after editing its config
or environment.

## Microsoft Graph

Start with `"events": {"provider": "graph"}`. Create a
[change notification subscription](https://learn.microsoft.com/en-us/graph/change-notifications-delivery-webhooks)
for the source resource. Set `notificationUrl` to the HTTPS callback,
`clientState` to the event secret, and choose supported change types and an
expiration time. Leave resource data disabled. The runner echoes the decoded
`validationToken` during registration without starting a read.

Copy the returned subscription ID into `events.subscription_id` and restart.
Every notice in a batch must match that ID and secret. Renew the subscription
before expiration. Update the ID if you create a replacement.

## Google Drive and Calendar

Use `"events": {"provider": "google", "channel_id": "your-channel-uuid"}`.
Choose a unique channel ID before registering the watch. Start the runner,
then call [Drive changes.watch](https://developers.google.com/workspace/drive/api/guides/push)
with a start page token for the drive, or
[Calendar events.watch](https://developers.google.com/workspace/calendar/api/guides/push)
for the calendar. Set the watch body's `id` to the channel ID, `type` to
`web_hook`, `address` to the HTTPS callback and `token` to the event secret.
The initial sync notification can trigger a read immediately. Replace the
watch before it expires and update the runner with the new channel ID.
Gmail requires a separate delivery mechanism.

## GitLab and GitHub

For [GitLab project webhooks](https://docs.gitlab.com/user/project/integrations/webhooks/),
use `"events": {"provider": "gitlab"}`. Set the URL and secret token,
then enable issue and merge request events. The runner checks
`X-Gitlab-Token` and the project's full path against `project`.

For [GitHub repository webhooks](https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries),
use `"events": {"provider": "github"}`. Set the payload URL, select
`application/json`, enter the secret and subscribe to issues. The runner
checks the SHA-256 signature over the raw body and matches the payload's
repository name against `repository`.

## Slack

Use `"events": {"provider": "slack"}` and set the source's `channel` to the
channel ID. Configure the app's [Events API request URL](https://docs.slack.dev/apis/events-api/using-http-request-urls/)
and subscribe to channel message events, such as `message.channels` for a
public channel. Slack allows one request URL per app. Use a dedicated app
per source for direct delivery. Keep the host clock synchronized. The runner
[checks Slack's signature](https://docs.slack.dev/authentication/verifying-requests-from-slack/)
and requires a timestamp within five minutes. It answers signed verification
challenges and acknowledges unrelated channels without waking the source.
