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
| 403 | The route is not allowed, or `X-Intelligence-Space` names another space than the token. |
| 413 | The body has more than 100,000 bytes. |

The space header is optional and can only refuse a request.
