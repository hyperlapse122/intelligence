# Probe

The smallest whole app on `platform` and `harness`: a person signs in, keeps one private note and asks a model for a
summary. It shows that a second app needs no change to Orbit. CI builds and tests it, and nobody deploys it. To start
an app from it, follow [the recipe](../../docs/architecture/README.md#a-second-app).

| Folder | Contents |
| --- | --- |
| `crates/notes` | the wire format, shared by the server and every client |
| `crates/app` | sign-in, the note and the summary, for both hosts |
| `crates/server` | the native host: PostgreSQL, Entra ID, a harness at an address |
| `crates/worker` | the Cloudflare host: D1, Access, a harness behind a service binding |
| `crates/uniffi`, `crates/wasm`, `crates/bindgen` | `notes` for Swift and Kotlin, for a browser, and the generator |
| `web` | the page, on Node.js and on Workers |
| `apple`, `kotlin` | one test each, against `tests/round-trip.json` |

The page sends `/v1/*` on to the API and decides nothing. A device calls the API itself with an access token and the
credential from `POST /v1/devices`.

## Settings

Both hosts read the same names. Keys are 32 random bytes in base64url without padding.

| Name | Value |
| --- | --- |
| `APP_ID` | the id at the harness; also part of every data key |
| `ORIGIN` | the address of the page, such as `https://probe.example.com` |
| `DATA_KEY` | wraps the data keys. Without it the data is lost |
| `FIRST_ADMINISTRATOR` | the subject at Access, or the object id at Entra ID |
| `HARNESS_URL`, `HARNESS_ROUTE` | the harness, and a model route without tools |
| `HARNESS_ENVIRONMENT` | `INTELLIGENCE_ENVIRONMENT` of that harness |
| `HARNESS_KEY_ID`, `HARNESS_KEY` | the registered key and its secret |
| `HARNESS_SEAL` | the secret behind the keys of the runs. It stays when the signing key changes |
| `ACCESS_TEAM`, `ACCESS_WEB`, `ACCESS_API` | the team domain and the audience of each Access application |
| `ENTRA_TENANT`, `ENTRA_WEB`, `ENTRA_SECRET`, `ENTRA_API`, `ENTRA_SCOPE` | instead of Access |
| `DATABASE_URL`, `BIND` | native server only |

The Worker has the bindings `DB` (D1) and `HARNESS` (service). The page has the binding `API` (service) on Workers, and
`API_URL`, `HOST` and `PORT` on Node.js. The native server takes the last address in `X-Forwarded-For` as that of the
visitor, so it must stand behind an ingress that adds it.

`probe-server schema postgres` and `probe-server schema d1` print the statements that create the tables.

## Tests

From the root of the repository:

```sh
cargo test -p probe-notes
examples/probe/kotlin/gradlew -p examples/probe/kotlin test   # JDK 21
examples/probe/apple/test.sh                                  # Xcode 27 or Swift 6 on Linux
```

The WebAssembly test and the exact commands of each job are in [app.toml](app.toml). The tests of the servers and the
page need a built harness. They start PostgreSQL in Docker and a local Workers runtime, with a mock issuer and a mock
model. Build both as the job `probe` in [ci.yml](../../.github/workflows/ci.yml) does, set the variables that its last
step sets, and run this in `web`:

```sh
node --test tests/native.test.mjs tests/workers.test.mjs
```
