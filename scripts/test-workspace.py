"""Exercise the policy check against real Cargo manifests in isolation."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class WorkspacePolicy(unittest.TestCase):
    def test_new_member(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_bytes((ROOT / "Cargo.toml").read_bytes())
            member = root / "crates" / "example"
            (member / "src").mkdir(parents=True)
            (member / "src/lib.rs").touch()
            manifest = member / "Cargo.toml"
            package = '[package]\nname = "example"\nversion = "0.1.0"\nedition.workspace = true\n'
            private = "publish.workspace = true\n"
            lints = "[lints]\nworkspace = true\n"
            manifest.write_text(package + private + lints)
            subprocess.run(["cargo", "generate-lockfile"], cwd=root, check=True)

            for settings, error in [
                (private + lints, None),
                (lints, "publish.workspace"),
                (private, "[lints]"),
            ]:
                with self.subTest(settings=settings):
                    manifest.write_text(package + settings)
                    result = subprocess.run(
                        [sys.executable, ROOT / "scripts/check-workspace.py"],
                        cwd=root, capture_output=True, text=True,
                    )
                    if error is None:
                        self.assertEqual(result.returncode, 0, result.stderr)
                    else:
                        self.assertEqual(result.returncode, 1, result.stderr)
                        self.assertIn(error, result.stderr)


if __name__ == "__main__":
    unittest.main()
