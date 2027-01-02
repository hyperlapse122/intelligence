# Intelligence Orbit

Run `bash verify.sh` on a Mac with Xcode and XcodeGen. The script generates the project, builds both unsigned apps with embedded WidgetKit extensions and runs synthetic checks. Generated project files, plists and entitlements come from project.yml. Keep Checks.swift outside Orbit.

For device use, configure signing for io.intelligence.orbit and io.intelligence.orbit.shortcuts on both platforms. Enable Push Notifications and Handoff with the same development team. Use development APNs for the supplied entitlements. For distribution, provision production APNs and verify signed entitlements. Send only silent content-available hints. Background scheduling is opportunistic. Mac polling runs while the window is open.

Enter the HTTPS origin and one-time pairing code. The Keychain holds the session and per-pairing encryption key. Each workspace has independent AES-GCM authenticated state, corpus, draft and submission files. A validated workspace can reopen offline for the account lease, up to 24 hours on the device clock. Revocation becomes observable on contact with the server. Reconnect to refresh expired access. Disconnect clears the device locally, including unsent changes. Revoke the device separately on the server.

Search checks all downloaded documents locally and uses the server while online. Corpus access requires all five grants (read, ask, graph, index, resolve). A successful corpus delta starts a separate validity window. A reset replaces the stored documents. Goals and event proposals retain their request IDs until a receipt arrives. Reopen a workspace and refresh to retry its queue. Only draft edits and goal submissions can queue. Approval, execution and result requests need connectivity. Widget and Handoff links carry a destination only. They use the receiving device's current workspace after online validation.

Unsigned checks do not exercise live pairing, Keychain signing, APNs, Handoff delivery, widget display or real server behavior.

When the device learns that goal access has been disabled, it deletes unsent edits and queued goals for the affected workspace. Disabling read access also disables goals. Sync each device before revoking either permission if you need to keep these changes. Restoring permission cannot recover discarded drafts.

## Pairing and transport

Open the personal permissions page in [Orbit](../orbit/workspace.md) and issue a code. Enter it in the app within five minutes. A new code invalidates the previous one. Each account supports 20 devices. Use a separate code per device. Revocation stops future server access. It cannot erase local files while a device is offline.

For remote access, send only HTTPS POST /native to the loopback workspace service. Set the upstream Host to 127.0.0.1 and its listening port. Forward Authorization and Content-Length, reject cookies and browser origins, disable caching, rate-limit requests and keep request bodies and headers out of logs. The app rejects redirects. Use the base HTTPS origin in the app.

## Optional background notifications

Add this object under the personal configuration key `apns`. Point the named environment variable at the protected Apple signing key file on the scheduler host.

```json
{
  "environment": "sandbox",
  "team_id": "APPLE_TEAM_ID",
  "key_id": "APNS_KEY_ID",
  "key_path_env": "ORBIT_APNS_KEY_FILE",
  "topics": {"ios": "io.intelligence.orbit", "macos": "io.intelligence.orbit"}
}
```

Enable schedule, read and notify. Use production only with matching production credentials and device entitlements. A scheduler tick sends a coalesced refresh hint on changes to drafts, workflows, approvals and the local ledger. Apple receives the device token and a content-available flag. The app retrieves content after authorization. A retired token is removed on HTTP 410. Other failed deliveries remain eligible for the next tick. Foreground refresh and manual refresh work without push.

The [EventKit and shared notes package](../../packages/IntelligenceApple/README.md) runs separately from workspace sync. Before allowing multiple writers on a source, enable [revision mode](../orbit/icloud.md#several-devices-on-one-collection) on every listener. Legacy single-device mode cannot reconcile concurrent edits.

A rejected goal remains in the queue while later submissions can proceed. In Goals, stop retrying an individual item if it is obsolete. This only removes the local copy. A missing receipt can mean the server already accepted the goal. Check the server list before creating a replacement.

The [offline protocol](../../docs/orbit-architecture.md#offline-sync-and-continuity) describes the independent workspace and search validity windows, scope checks, reset behavior and server paging.
