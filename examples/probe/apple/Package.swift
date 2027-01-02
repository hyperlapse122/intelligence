// swift-tools-version: 6.0
import PackageDescription

// test.sh writes everything below Generated first.
let package = Package(
    name: "Probe",
    platforms: [.macOS(.v14), .iOS(.v17)],
    targets: [
        .systemLibrary(name: "probe_notesFFI", path: "Generated/probe_notesFFI"),
        .target(
            name: "ProbeNotes",
            dependencies: ["probe_notesFFI"],
            path: "Generated/ProbeNotes",
            linkerSettings: [.linkedLibrary("probe_uniffi")]
        ),
        .testTarget(name: "ProbeNotesTests", dependencies: ["ProbeNotes"], path: "Tests"),
    ]
)
