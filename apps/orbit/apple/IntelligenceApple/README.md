# IntelligenceApple

Add this local Swift package to an iOS 17+ application and import `IntelligenceApple`. The library reads selected EventKit calendars and reminder lists, accepts a shared text attachment, and prepares protected snapshots and withdrawals for the [Orbit receiver](../../apps/orbit/icloud.md). The application owns permission prompts, selection, foreground observation and upload credentials.

## Verification

On a Mac with Xcode, run the package tests on a fresh simulator without calendar or reminder grants. Pick an installed iPhone destination from `xcodebuild -scheme IntelligenceApple -showdestinations`.

```sh
xcodebuild test -scheme IntelligenceApple -destination "platform=iOS Simulator,id=$DEVICE_ID" -derivedDataPath "$TMPDIR/IntelligenceApple-tests"
```

The [SwiftUI simulator fixture](../../examples/ios-eventkit/Host.swift) covers the granted path. From the repository root on Apple silicon, run `examples/ios-eventkit/build.sh "$TMPDIR/OrbitProbe"` with an unused output directory. Install EKProbe.app on a disposable simulator and allow access to events and reminders. It creates and removes one local calendar and one local reminder list, checks each synthetic record's title and unique notes, and records the outcome in Documents/result.log. A successful run ends with PASS. The fixture never uploads data. Use a separate simulator for the denied path.
