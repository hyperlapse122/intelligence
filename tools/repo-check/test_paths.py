from planted import PlantedTest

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
    "pnpm-workspace.yaml": "packages:\n  - harness/cloud\n  - apps/*/web\nallowBuilds:\n  x: true\n",
    "apps/orbit/android/shared/src/a.kt": "",
    "apps/orbit/apple/Shared/a.swift": "",
    "apps/orbit/apple/Orbit/a.swift": "",
    "apps/orbit/apple/Widget/a.swift": "",
    "apps/orbit/apple/verify.sh": "",
    "apps/orbit/android/src/main/a.kt": "",
    "apps/orbit/app.toml": (
        'entrypoints = ["apple/verify.sh"]\n'
        "[jobs.a]\nrun = '''\nbash scripts/run.sh\ncd web\nnode index.js\n'''\n"
    ),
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
        "      - working-directory: ${{ runner.temp }}/app\n        run: bash ${{ matrix.run }}\n"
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


class PathTests(PlantedTest):
    check_name = "paths"

    def setUp(self):
        super().setUp()
        for name, text in FILES.items():
            self.write(name, text)

    def test_valid_paths_pass(self):
        self.assertEqual(self.errors(), [])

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
            ("apps/orbit/app.toml", "apple/verify.sh", "apple/gone.sh"),
            ("apps/orbit/app.toml", "scripts/run.sh", "scripts/gone.sh"),
            ("apps/orbit/app.toml", "index.js", "gone.js"),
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
                self.assertRegex(
                    "\n".join(self.errors()), rf"(?m)^{name}: .* does not exist$"
                )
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
                self.assertIn(f"{name}: {missing} does not exist", self.errors())
        self.write(name, FILES[name])
        name = "deploy/Dockerfile"
        self.write(name, 'COPY --link ["Cargo.toml", "crates", "./"]\n')
        self.assertEqual(self.errors(), [])
        self.write(name, 'ADD ["Cargo.toml", "gone", "./"]\n')
        self.assertIn(f"{name}: gone does not exist", self.errors())

    def test_untracked_file_does_not_count(self):
        self.write(".gitignore", "web/\n")
        self.assertIn("README.md: web/index.js does not exist", self.errors())

    def test_deleted_entry_point_is_reported(self):
        self.errors()
        (self.root / "apps/orbit/apple/verify.sh").unlink()
        self.assertIn(
            "apps/orbit/app.toml: apple/verify.sh does not exist", self.errors()
        )

    def test_application_file_in_deploy_is_refused(self):
        self.write("harness/deploy/server.py", "")
        self.assertIn(
            "Move application files out of deployment assets: harness/deploy/server.py",
            self.errors(),
        )
