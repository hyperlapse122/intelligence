import json
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

from owners import Repository
from planted import PlantedTest

ROOT = Path(__file__).resolve().parents[2]
TOOL = Path(__file__).parent
SECOND = """id = "second"
[crates]
second = []
[jobs.rust]
runs-on = "ubuntu-24.04"
rust = true
run = "cargo test --locked"
"""
MANIFEST = """[package]
name = "second"
version = "0.1.0"
edition.workspace = true
publish.workspace = true
[lints]
workspace = true
[dependencies]
serde_json.workspace = true
"""


class SecondAppTests(PlantedTest):
    """Adds a throwaway app to a copy of this repository."""

    def setUp(self):
        super().setUp()
        for name in Repository(ROOT).files:
            self.copy(name)
        self.before = {
            name: (self.root / name).read_bytes() for name in Repository(ROOT).files
        }
        self.write("apps/second/app.toml", SECOND)
        self.write("apps/second/crates/second/Cargo.toml", MANIFEST)
        self.write(
            "apps/second/crates/second/src/lib.rs",
            "#[test]\nfn json() { assert!(serde_json::json!(1).is_u64()); }\n",
        )
        self.run_in(
            self.root, "cargo", "metadata", "--offline", "--format-version", "1"
        )
        self.run_in(self.root, "git", "add", "-A")

    def copy(self, name):
        (self.root / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / name, self.root / name)

    def run_in(self, folder, *command, check=True):
        return subprocess.run(
            command, cwd=folder, check=check, capture_output=True, text=True
        )

    def tool(self, *arguments, check=True):
        return self.run_in(
            self.root,
            sys.executable,
            "-B",
            str(TOOL),
            "--root",
            str(self.root),
            *arguments,
            check=check,
        )

    def packages(self, folder):
        lock = tomllib.loads((folder / "Cargo.lock").read_text())
        return {
            (item["name"], item["version"], item.get("checksum"))
            for item in lock["package"]
        }

    def filter(self, app):
        target = self.root / "target" / app
        self.tool("filter", "--rust", app, str(target))
        return target

    def test_ci_finds_the_app_without_a_change_to_a_shared_file(self):
        jobs = json.loads(self.tool("jobs").stdout)["include"]
        self.assertIn(
            {
                "app": "apps/second",
                "name": "second rust",
                "runs-on": "ubuntu-24.04",
                "rust": True,
                "run": "cargo test --locked",
            },
            jobs,
        )
        self.assertTrue(any(job["app"] == "apps/orbit" for job in jobs))
        self.tool("check", "paths", "apps", "files", "rust")
        changed = {
            name
            for name, old in self.before.items()
            if (self.root / name).read_bytes() != old
        }
        self.assertEqual(changed, {"Cargo.lock"})

    def test_each_app_builds_without_the_other(self):
        full = self.packages(self.root)
        second, orbit = self.filter("apps/second"), self.filter("apps/orbit")
        self.assertFalse(
            (second / "apps/orbit").exists() or (second / "harness/crates").exists()
        )
        self.assertFalse((orbit / "apps/second").exists())
        self.assertEqual(
            [path.name for path in (orbit / "harness/crates").iterdir()],
            ["intelligence-core"],
        )
        for folder in (second, orbit):
            self.assertLess(self.packages(folder), full)
            self.run_in(
                folder,
                "cargo",
                "metadata",
                "--locked",
                "--offline",
                "--format-version",
                "1",
            )
        self.assertNotIn("intelligence", {name for name, *_ in self.packages(second)})
        result = self.run_in(second, "cargo", "test", "--locked", "--offline")
        self.assertIn("1 passed", result.stdout)

    def test_example_builds_without_any_app(self):
        manifest = self.root / "Cargo.toml"
        manifest.write_text(
            manifest.read_text().replace('crates/*"]', 'crates/*", "examples/*"]')
        )
        shutil.move(
            self.root / "apps/second/crates/second", self.root / "examples/second"
        )
        shutil.move(self.root / "apps/second/app.toml", self.root / "examples/second")
        self.run_in(self.root, "git", "add", "-A")
        folder = self.filter("examples/second")
        self.assertFalse((folder / "apps").exists())
        result = self.run_in(folder, "cargo", "test", "--locked", "--offline")
        self.assertIn("1 passed", result.stdout)

    def test_hidden_use_of_another_app_fails_in_the_filtered_build(self):
        # A macro hides the path from the static check.
        self.write(
            "apps/second/crates/second/src/lib.rs",
            """
            macro_rules! text { ($m:ident) => { $m!("../../../../orbit/app.toml") } }
            pub const TEXT: &str = text!(include_str);
        """,
        )
        self.tool("check", "rust")
        result = self.run_in(
            self.filter("apps/second"),
            "cargo",
            "check",
            "--locked",
            "--offline",
            check=False,
        )
        self.assertIn("orbit/app.toml", result.stderr)
        self.assertNotEqual(result.returncode, 0)

    def test_lockfile_that_would_gain_a_package_is_refused(self):
        lock = self.root / "Cargo.lock"
        header, *packages = lock.read_text().split("[[package]]\n")
        kept = [item for item in packages if not item.startswith('name = "itoa"')]
        self.assertLess(len(kept), len(packages))
        lock.write_text("[[package]]\n".join([header, *kept]).replace(' "itoa",\n', ""))
        result = self.tool(
            "filter", "--rust", "apps/second", str(self.root / "target/x"), check=False
        )
        self.assertIn("The reduced lockfile adds or changes itoa", result.stderr)
        self.assertNotEqual(result.returncode, 0)


class AppFileTests(PlantedTest):
    check_name = "apps"

    def test_mistakes_are_reported(self):
        self.write("examples/probe/main.rs", "")
        self.assertIn("examples/probe: add app.toml", "\n".join(self.errors()))
        for text, message in (
            (SECOND.replace('"second"', '"other"', 1), "id must be the name"),
            (SECOND.split("[jobs")[0], "add a CI job"),
            (SECOND.replace("runs-on", "runner"), "job rust needs"),
            ("owner = 'platform'\n" + SECOND, "unknown key owner"),
        ):
            with self.subTest(message=message):
                self.write("apps/second/app.toml", text)
                self.assertIn(message, "\n".join(self.errors()))
