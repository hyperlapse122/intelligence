"""Runs on a Mac with Xcode and XcodeGen. test_swift.py replays the same tree elsewhere."""

from swift_tree import SwiftTree


class MacSwiftTests(SwiftTree):
    def test_planted_tree(self):
        self.plant()
        self.assert_planted(self.errors())
