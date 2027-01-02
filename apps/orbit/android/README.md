# Intelligence Orbit for Android

Open this folder in Android Studio or run `./gradlew testDebugUnitTest lintDebug assembleDebug` with JDK 21 and Android SDK 37.0. Install the debug APK in `build/outputs/apk/debug/` on Android 9 or later. For isolated builds, set `ORBIT_BUILD_DIR` to an absolute output directory.

## Connect and work offline

1. Use the [Orbit web app](../legacy/workspace.md) to issue a one-time personal device code. Enter the HTTPS origin and the code in the Android app. The [server proxy](../apple/README.md#pairing-and-transport) must preserve Authorization.
2. Sync each workspace you want to carry offline. The personal view has this week's agenda, search, goals, a shared draft and approval requests. Team views omit personal life data. The home screen widget opens a destination without displaying private content.
3. Search matches all entered terms across the locally stored title, body and source. An initial download requires read, ask, graph, index and resolve. Reconnect within the configured lease (24 hours by default). A device cannot learn about access changes while disconnected.
4. Use the draft save button before leaving the editor. If someone else saved first, review both versions. Keep the server version or edit your text and explicitly replace the displayed revision.
5. Saving a goal records it on the device before sending. The same request ID survives a restart. A queued goal may include up to 21 calendar proposals. Check the schedule in your device time zone. Approval and execution require the server. Stopping retries does not undo a request already received by the server.

WorkManager requests a refresh every 30 minutes with network access. Android controls the actual timing. Reopening the app or tapping sync refreshes the selected workspace. Android Keystore protects the AES-GCM key. The encrypted state lives in internal no-backup storage. Disconnect erases the local account, downloaded data and unsent changes. Use the web permissions page to revoke the server registration.

See [offline protocol](../../../docs/orbit-architecture.md#offline-sync-and-continuity) for recovery and retention rules.

Use **서버에서 질문하기** for an online answer. A failed queue item remains visible while later valid submissions can proceed. While access remains active, the app removes a queued item on a matching receipt or explicit local removal. After a draft conflict, verify the displayed server text before replacing it.

When the device learns that goal access has been disabled, it deletes unsent edits and queued goals for the affected workspace. Disabling read access also disables goals. Sync each device before revoking either permission if you need to keep these changes. Restoring permission cannot recover discarded drafts.

## Live workspace tools

Use **대화** to ask about workspace material, read sources, and revisit prior answers. Use **관계** to filter names and follow a node’s connected items. **활동** shows goal progress and, in the personal workspace, pending approvals. Personal administrators can add or remove team members under **관리**.

With personal memory access, **자료 추가** imports files, photos, and audio. The Android share sheet can also open a file or shared text here for review. Files must be at most 640 KiB. Non-text files need a search description. Uploads require a connection.

## Optional Firebase refresh

To build with Firebase Cloud Messaging, register the Android package `io.intelligence.orbit` in your Firebase project. Set `ORBIT_FIREBASE_APP_ID`, `ORBIT_FIREBASE_PROJECT_ID`, and `ORBIT_FIREBASE_API_KEY` to that app’s public client configuration before running Gradle. The standard build works with these values unset. Keep service credentials on the [Orbit server](../legacy/android_push.md).

After pairing, enable the personal workspace’s notification permission and opt in under **활동**. Firebase sends a data-only refresh signal. WorkManager fetches changes with the paired credential when Android runs the work. Refresh by opening the app or tapping **동기화**.
