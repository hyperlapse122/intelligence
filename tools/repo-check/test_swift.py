import json
from pathlib import Path
from unittest.mock import patch

from planted import ONE, TWO
from swift_tree import SwiftTree

RECORDED = Path(__file__).with_name("recorded.json").read_text("utf-8")


class RecordedSwiftTests(SwiftTree):
    def replay(self, *command):
        """Answer like the Apple tools did for the planted tree."""
        if command[0] == "xcodegen":
            project = Path(command[-1]).with_name("One.xcodeproj")
            project.mkdir(exist_ok=True)
            (project / "project.pbxproj").touch()
            return ""
        path = next(word for word in command if word.startswith(str(self.root)))
        answer = json.loads(RECORDED)[str(Path(path).relative_to(self.root))]
        return json.dumps(answer).replace("/repo", str(self.root))

    def test_planted_tree(self):
        self.plant()
        with patch("swift.run", self.replay):
            self.assert_planted(self.errors())

    def test_each_form_of_import(self):
        self.plant()
        source = f"{ONE}/apple/App/a.swift"
        for line in (
            "import apps_two",
            "@testable import apps_two",
            "@_spi(Test) public import apps_two",
            "internal import struct apps_two.Value",
        ):
            with self.subTest(line=line), patch("swift.run", self.replay):
                self.write(source, f"{line}\n")
                self.assert_refused(
                    self.errors(), source, f"{TWO}/kit", "import apps_two"
                )
