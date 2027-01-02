# App access

The harness serves apps, not people. An app server signs every request with its own Ed25519 key, and the harness knows
only the public key. This crate holds the wire types and the token. Rust callers use [harness-client](../client), and a
Worker with a service binding uses [space-client.ts](../cloud/space-client.ts).

## Let an app in

An app id starts with a lowercase letter and has at most 16 lowercase letters, digits and hyphens. Create a key pair on
a trusted machine. The first line is the secret of the app server and the second one is the public key.

```sh
node -p 'const {d, x} = crypto.generateKeyPairSync("ed25519").privateKey.export({format: "jwk"}); d + "\n" + x'
```

Run this in the database of the harness, which is PostgreSQL for the native service and D1 for the Worker. `routes`
lists the model routes that the app may use.

```sql
INSERT INTO apps (id, routes) VALUES ('notes', '["default"]');
INSERT INTO app_keys (app, id, public_key) VALUES ('notes', '2027-01', '<public key>');
```

Set `INTELLIGENCE_ENVIRONMENT` on the harness to the name of the deployment, such as `production`. Without it every
request is refused. Use another name and another key for each deployment.

## Change a key

Both hosts read the registry on every request, so each change works at once.

1. Insert the new public key under a new id. Both keys work now.
2. Switch the app server and the job workers to the new secret and key id.
3. On the Worker, repeat the drive request of unfinished runs and the PUT of waiting timers. Saved work belongs to the
   key that started it, and this renews it. Repairs of the search index go on while the app has any key.
4. Delete the old key.

After a leak delete the key first. `DELETE FROM app_keys WHERE app = 'notes' AND id = '2027-01'` stops its requests and
its saved work. [Job workers](../../docs/runs.md#conversation-turns) continue their waiting timers once they get a new
key.

## Token

`Authorization: Bearer harness1.<key id>.<claims>.<signature>`. The claims are JSON. The claims and the signature are
base64url without padding. The signature covers everything before the last dot.

| Claim | Meaning |
| --- | --- |
| `app`, `space` | The harness stores the data under `<app>_<space>`, with at most 64 characters. |
| `environment` | The deployment the request is for. |
| `routes` | Model routes that the request may use. The registry and `MODEL_ROUTES` must allow them too. |
| `method`, `path` | As sent, with the query. |
| `body_sha256` | SHA-256 of the body, also of an empty one. |
| `version` | The number in `If-Match`, or null. |
| `request` | A random id. It works once. |
| `issued`, `expires` | Unix seconds, at most 300 apart. |

The harness uses up the id before it starts the work. When a reply is lost, read the run with a new token and decide
then. Never send the same token again.

| Status | Reason |
| --- | --- |
| 401 | The token is not genuine, expired, used already, or made for another request or deployment. |
| 403 | The route is not allowed, `X-Intelligence-Space` names another space than the token, or the run has another key. |
| 413 | The body has more than 100,000 bytes. |

The space header is optional and can only refuse a request.

## Run key

The harness stores a run and its queued messages encrypted and does not keep the key. The app sends the key of the run
in `X-Intelligence-Seal` with every request for it: 32 bytes as base64url without padding. Both clients ask for a `seal`
secret, 32 random bytes that the app keeps next to its signing key:

```sh
node -p 'crypto.randomBytes(32).toString("base64url")'
```

`harness-client` derives the run key with HKDF-SHA256 from this secret, without a salt and with the info
`harness run key/<app>_<space>/<run id>`. So the app stores no key per run, and a new signing key changes nothing. A
changed `seal` secret makes the stored runs of the app unreadable for good. Change it when no run is open, or after a
leak.

The content is bound to the space, the run id and the version. It does not open in another place, and an older copy does
not open as the current one. The database still shows ids, sizes, times and versions.

A run that the harness continues without the app cannot be sealed. Create it with `"background": true` and without a key.
Its content is readable in the database until it is deleted or expires.

| Status | Reason |
| --- | --- |
| 400 | The key is malformed, or a create request has both a key and `background`, or neither. |
| 403 | The run has another key, or the key is missing. |
| 410 | A run with this id was deleted or expired. The id stays used for 30 days. |

## End of a run

`DELETE /runs/{id}` with the version in `If-Match` erases the run and its queued messages and answers 204. With another
version it answers 412 and changes nothing. It works while a step is in progress. The answer of that step is then
discarded. After a lost reply or an error send it again and treat 404 as done. Delete a run as soon as the app has saved
its result. A run that nobody changes for 24 hours expires, also one that waits for an approval. An accepted message
counts as a change. An expired run is unreadable at once and erased within minutes. Of an erased run the database keeps
the id, the version, the times and the session of its timer for 30 days. Backups of the database keep the sealed content
until they end.

Memory and artifacts that a run wrote belong to the space. They are not sealed and stay after the run.

## Lost model calls

A step saves that it has started before it sends anything. Until it ends, the status is `Running` and every other action
gets 409. When the host stops, the connection to the model breaks, or the provider or the gateway reports a timeout, a missing
answer or an error inside an answer, nobody knows whether the model ran to its end. The run then shows the status `Unknown`, at the latest five minutes after the start, and counts one request in
`unmetered_requests`. The harness never repeats such a call by itself. The app decides: `retry` sends it again and may
pay twice, `cancel` or a delete gives it up. An answer that still arrives before the decision is saved.
