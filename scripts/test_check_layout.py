import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

CHECK = Path(__file__).with_name("check-layout.py")
REQUIRED = runpy.run_path(str(CHECK))["REQUIRED"]

FILES = {
    "Cargo.toml": "",
    "crates/app/lib.rs": "",
    "scripts/run.sh": "",
    "scripts/test_one.py": "",
    "web/index.js": "",
    "web/nested/only.ts": "",
    "actions/setup/action.yml": "",
    "harness/tests/all.sh": "",
    "tool/Cargo.toml": "",
    "pnpm-workspace.yaml": "packages:\n  - harness/cloud\nallowBuilds:\n  x: true\n",
    "apps/orbit/android/shared/src/a.kt": "",
    "apps/orbit/apple/Shared/a.swift": "",
    "docs/one guide.md": "",
    "deploy/Dockerfile": (
        "FROM rust AS build\nCOPY Cargo.toml \\\n  crates ./\n"
        "COPY --from=build --link /app /app\n"
    ),
    "deploy/Dockerfile.dockerignore": "**\n!Cargo.toml\n!crates/**\n**/target\n",
    "deploy/compose.yaml": (
        "services:\n  app:\n    build:\n      context: ..\n"
        "      dockerfile: deploy/Dockerfile\n"
    ),
    ".github/workflows/ci.yml": (
        "jobs:\n  a:\n    steps:\n      - uses: actions/checkout@abc # v6\n"
        "      - run: bash scripts/run.sh\n"
        '      - run: |\n          for file in web/*.js; do node "$file"; done\n'
        '          "$RUNNER_TEMP/bin/tool" && python3 -m unittest discover -s scripts -p test_one.py\n'
        "      - uses: ./actions/setup\n"
        "      - working-directory: docs\n        run: make\n"
        "      - working-directory: apps/orbit/apple\n        run: bash ./verify.sh\n"
        "  b:\n    defaults:\n      run:\n        working-directory: harness\n"
        "    steps:\n      - run: cargo run --manifest-path ../tool/Cargo.toml\n"
        "      - run: |\n          bash tests/all.sh\n"
        "      - working-directory: web\n        run: node index.js\n"
        "  c:\n    steps:\n      - run: bash scripts/run.sh\n"
    ),
    "apps/orbit/apple/project.yml": (
        "targets:\n  App:\n    sources: [Orbit]\n    info:\n      path: Made.plist\n"
        "  Widget:\n    sources:\n      - Widget\n      - path: Shared\n"
    ),
    "apps/orbit/android/settings.gradle.kts": 'include(":shared")\n',
    "apps/orbit/android/build.gradle.kts": 'val x = file("src/main")\nval y = file(name)\n',
    "harness/cloud/package.json": (
        '{"scripts": {"build": "cd ../../crates/app && build --out-dir ../../out",'
        ' "start": "cd ../../web && node ./index.js"}}'
    ),
    "README.md": (
        "[a](docs/one%20guide.md#part) [b](https://example.org/x) [c](#here) [d]\n"
        "`[e](missing.md)`\n\n```md\n[f](missing.md)\n```\n\n[d]: web/index.js\n"
    ),
}


class LayoutTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for name, text in {**dict.fromkeys(REQUIRED, ""), **FILES}.items():
            self.write(name, text)
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)

    def write(self, name, text):
        (self.root / name).parent.mkdir(parents=True, exist_ok=True)
        (self.root / name).write_text(text, encoding="utf-8")

    def stage(self):
        subprocess.run(["git", "-C", str(self.root), "add", "-A"], check=True)

    def check(self, stage=True):
        if stage:
            self.stage()
        return subprocess.run(
            [sys.executable, "-B", str(CHECK), str(self.root)],
            capture_output=True,
            text=True,
        )

    def test_valid_paths_pass(self):
        result = self.check()
        self.assertEqual((result.returncode, result.stderr), (0, ""))

    def test_each_broken_path_is_reported_with_its_file(self):
        for name, good, bad in (
            ("deploy/Dockerfile", "crates ./", "crate ./"),
            ("deploy/Dockerfile.dockerignore", "!crates/**", "!crate/**"),
            ("deploy/compose.yaml", "deploy/Dockerfile", "deploy/Other"),
            (".github/workflows/ci.yml", "scripts/run.sh", "scripts/gone.sh"),
            (".github/workflows/ci.yml", "web/*.js", "web/*.ts"),
            (".github/workflows/ci.yml", "./actions/setup", "./actions/old"),
            (".github/workflows/ci.yml", "directory: docs", "directory: doc"),
            (".github/workflows/ci.yml", "-s scripts", "-s script"),
            (".github/workflows/ci.yml", "test_one.py", "test_two.py"),
            (
                ".github/workflows/ci.yml",
                "directory: apps/orbit/apple",
                "directory: apps/orbit/mac",
            ),
            (".github/workflows/ci.yml", "./verify.sh", "./other.sh"),
            (".github/workflows/ci.yml", "../tool/", "../gone/"),
            (".github/workflows/ci.yml", "tests/all.sh", "tests/gone.sh"),
            (".github/workflows/ci.yml", "directory: harness", "directory: harnes"),
            ("pnpm-workspace.yaml", "harness/cloud", "harness/clouds"),
            ("apps/orbit/apple/project.yml", "[Orbit]", "[Orbit, Old]"),
            ("apps/orbit/apple/project.yml", "- Widget", "- Widgets"),
            ("apps/orbit/apple/project.yml", "path: Shared", "path: Common"),
            ("apps/orbit/android/settings.gradle.kts", ":shared", ":common"),
            ("apps/orbit/android/build.gradle.kts", "src/main", "src/other"),
            ("harness/cloud/package.json", "crates/app", "crates/old"),
            ("harness/cloud/package.json", "index.js", "gone.js"),
            ("README.md", "one%20guide.md", "two.md"),
            ("README.md", "[d]: web/index.js", "[d]: web/gone.js"),
            ("README.md", "docs/one%20guide.md", "../outside.md"),
        ):
            with self.subTest(file=name, path=bad):
                self.write(name, FILES[name].replace(good, bad))
                result = self.check()
                self.assertEqual(result.returncode, 1)
                self.assertRegex(result.stderr, rf"(?m)^{name}: .* does not exist$")
                self.write(name, FILES[name])

    def test_other_spellings_are_read(self):
        name = "deploy/compose.yaml"
        for build, missing in (
            ("build:\n      dockerfile: Gone\n      context: ..\n", "Gone"),
            ("build: ../web\n", "Dockerfile"),
            ("build:\n      context: ../crates\n", "Dockerfile"),
        ):
            with self.subTest(build=build):
                self.write(name, f"services:\n  app:\n    {build}    init: true\n")
                self.assertIn(f"{name}: {missing} does not exist", self.check().stderr)
        self.write(name, FILES[name])
        name = "deploy/Dockerfile"
        self.write(name, 'COPY --link ["Cargo.toml", "crates", "./"]\n')
        self.assertEqual(self.check().stderr, "")
        self.write(name, 'ADD ["Cargo.toml", "gone", "./"]\n')
        self.assertIn(f"{name}: gone does not exist", self.check().stderr)

    def test_untracked_file_does_not_count(self):
        self.write(".gitignore", "web/\n")
        self.assertIn("web/index.js does not exist", self.check().stderr)

    def test_missing_entry_point_is_reported(self):
        self.stage()
        (self.root / "apps/orbit/apple/verify.sh").unlink()
        self.assertIn(
            "Missing project file apps/orbit/apple/verify.sh",
            self.check(stage=False).stderr,
        )

    def test_application_file_in_deploy_is_refused(self):
        self.write("harness/deploy/server.py", "")
        self.assertIn(
            "Move application files out of deployment assets: harness/deploy/server.py",
            self.check().stderr,
        )


if __name__ == "__main__":
    unittest.main()
