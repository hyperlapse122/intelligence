"""The planted Swift tree. recorded.json holds what the Apple tools print for it."""

from __future__ import annotations

from planted import ALLOWED, FORBIDDEN, ONE, TWO, PlantedTest


def package(name: str, dependencies: list[str]) -> str:
    listed = ", ".join(f'.package(path: "{path}")' for path in dependencies)
    return (
        "// swift-tools-version: 6.0\nimport PackageDescription\n"
        f'let package = Package(name: "{name}", dependencies: [{listed}], targets: [.target(name: "{name}")])\n'
    )


class SwiftTree(PlantedTest):
    check_name = "swift"

    def plant(self) -> None:
        pairs = (*FORBIDDEN, *ALLOWED)
        for folder in sorted({folder for pair in pairs for folder in pair}):
            name = folder.replace("/", "_")
            uses = [target for source, target in pairs if source == folder]
            self.write(
                f"{folder}/kit/Package.swift",
                package(name, [f"../{self.up(folder)}{target}/kit" for target in uses]),
            )
            self.write(f"{folder}/kit/Sources/{name}/a.swift", "")
        self.write(f"{TWO}/Shared/b.swift", "")
        self.write(f"{TWO}/Bridge.h", "")
        self.write(
            f"{ONE}/apple/App/a.swift",
            "import SwiftUI\n@testable import apps_two\nimport struct platform_store.A\n",
        )
        self.write(
            f"{ONE}/apple/project.yml",
            """name: One
packages:
  Kit:
    path: ../../two/kit
targets:
  One:
    type: application
    platform: macOS
    sources: [App, ../../two/Shared]
    settings:
      SWIFT_OBJC_BRIDGING_HEADER: $(SRCROOT)/../../two/Bridge.h
    dependencies:
      - package: Kit
        product: apps_two
    postBuildScripts:
      - script: cp $SRCROOT/../../../harness/crates/core/kit/Package.swift .
        name: Copy
      - script: DATA="$SRCROOT/../../two/data.txt"; cat "$DATA"
        name: Variable
""",
        )

    def assert_planted(self, errors: list[str]) -> None:
        for source, target in FORBIDDEN:
            with self.subTest(source=source, target=target):
                self.assert_refused(
                    errors, f"{source}/kit/Package.swift", f"{target}/kit", "package"
                )
        project = f"{ONE}/apple"
        for target, how in (
            (f"{TWO}/Shared", "Xcode PBX"),
            (f"{TWO}/kit", "Xcode package"),
            (f"{TWO}/Bridge.h", "Xcode setting"),
            ("harness/crates/core/kit", "Xcode setting"),
            (f"{TWO}/data.txt", "Xcode setting"),
        ):
            with self.subTest(target=target, how=how):
                self.assert_refused(errors, project, target, how)
        self.assert_refused(
            errors, f"{project}/App/a.swift", f"{TWO}/kit", "import apps_two"
        )
        for source, target in ALLOWED:
            self.assertFalse(
                [e for e in errors if e.startswith(source) and f"use {target}/" in e]
            )
