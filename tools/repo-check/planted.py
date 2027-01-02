"""A temporary repository for tests that plant violations."""

from __future__ import annotations

import re
import subprocess
import tempfile
import unittest
from importlib import import_module
from pathlib import Path

from owners import Repository

# Every kind of owner, with a folder that is inside of it.
ONE, TWO = "apps/one", "apps/two"
PROBE, PLATFORM = "examples/probe", "platform/store"
HARNESS, CLIENT = "harness/crates/core", "harness/client"
FORBIDDEN = (
    (ONE, TWO),
    (ONE, PROBE),
    (ONE, HARNESS),
    (HARNESS, ONE),
    (HARNESS, PLATFORM),
    (PLATFORM, ONE),
)
ALLOWED = ((ONE, PLATFORM), (ONE, CLIENT), (PROBE, PLATFORM))


class PlantedTest(unittest.TestCase):
    check_name = ""

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)

    def write(self, name: str, text: str) -> None:
        file = self.root / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, "utf-8")

    def up(self, folder: str) -> str:
        """Return the path from a folder to the root of the repository."""
        return "../" * (folder.count("/") + 1)

    def errors(self) -> list[str]:
        subprocess.run(["git", "-C", str(self.root), "add", "-A"], check=True)
        repo = Repository(self.root)
        import_module(self.check_name).check(repo)
        return repo.errors

    def assert_refused(
        self, errors: list[str], source: str, target: str, how: str = ""
    ) -> None:
        pattern = rf"^{re.escape(source)}\S*: .*{re.escape(how)}.* must not use {re.escape(target)}"
        self.assertTrue(
            any(re.search(pattern, error) for error in errors),
            f"{source} -> {target} ({how}) was accepted. Errors: {errors}",
        )
