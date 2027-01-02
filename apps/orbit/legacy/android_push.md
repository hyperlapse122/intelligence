# Android background refresh

## Registration

After pairing and whenever Firebase rotates the registration token, send
`POST /native` with the paired device's bearer credential and a JSON body.

```json
{"action":"fcm","token":"<Firebase registration token>"}
```

The account needs `read` and `notify`. A successful request returns
`{"ok":true}`. Registering the same token preserves the delivery stamp.
A replacement token gets a fresh invalidation on the next tick. Orbit keeps
the registration and stamp in the encrypted device record, separate from APNs.

## Receiving a refresh

The FCM data payload is always `{"refresh":"1"}`. Messages share the Android
collapse key `orbit-refresh`. On receipt, schedule an authenticated sync for
the paired account. Sync on foreground entry too, since Android may delay or
drop background messages. A refresh contains no workspace data and grants
no access. Duplicate refreshes are safe to coalesce.

## Server configuration

Add this section to the personal configuration.

```json
{"fcm":{"project_id":"example-project","token_path_env":"ORBIT_FCM_TOKEN_FILE"}}
```

Set `ORBIT_FCM_TOKEN_FILE` to the path of a private file containing a raw,
short-lived OAuth access token with Firebase Messaging send permission for
the project. An external issuer must replace the file atomically before
expiry. Orbit reads it once per pending batch.

An HTTP 200 records FCM acceptance for that device and workspace version.
A typed FCM `UNREGISTERED` response removes the matching registration.
Other failures leave delivery pending until the next scheduler tick.
Overlapping ticks or an interrupted write can cause duplicate delivery.

## Offline delivery check

With the disposable PostgreSQL and Life host test environment configured,
run `python -B -m unittest discover -s apps/orbit/legacy -p test_refresh_delivery.py`.
The test pairs a client, registers a synthetic token, and sends the HTTP
request through a loopback receiver. It checks subsequent authenticated
delta fetches, changes to research and personal records, and suppression
of duplicate notifications. The Android unit test reads the same
`orbit-refresh.json` data through the handler used by Firebase messaging.
This does not contact Firebase or check delivery by Google Play services.
