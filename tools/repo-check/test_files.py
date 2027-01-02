import os

from planted import ALLOWED, FORBIDDEN, HARNESS, ONE, TWO, PlantedTest


class FileTests(PlantedTest):
    check_name = "files"

    def link(self, source, target):
        self.write(f"{target}/shared/file.txt", "")
        (self.root / source).mkdir(parents=True, exist_ok=True)
        os.symlink(f"{self.up(source)}{target}/shared", self.root / source / "link")

    def test_link_in_each_direction(self):
        for source, target in FORBIDDEN:
            with self.subTest(source=source, target=target):
                self.link(source, target)
                self.assert_refused(
                    self.errors(), source, f"{target}/shared", "symbolic link"
                )
                (self.root / source / "link").unlink()

    def test_allowed_links_pass(self):
        for source, target in ALLOWED:
            self.link(source, target)
            self.assertEqual(self.errors(), [])
            (self.root / source / "link").unlink()

    def test_link_out_of_the_repository(self):
        self.write(f"{ONE}/file.txt", "")
        os.symlink("/etc", self.root / ONE / "link")
        self.assertIn("leaves the repository", "\n".join(self.errors()))

    def test_parent_paths_in_build_files(self):
        for name, text in {
            "android/build.gradle.kts": 'if (ci) { apply(from = "../../two/a.gradle.kts") }',
            "android/settings.gradle": "includeBuild('../../two')",
            "dotnet/a.csproj": r'<Import Project="$(MSBuildThisFileDirectory)..\..\two\a.targets" />',
            "dotnet/a.sln": r'Project("{X}") = "A", "..\..\two\a.csproj"',
            "apple/project.yml": "targets:\n  App:\n    sources: [../../two/Shared]\n",
            "apple/Package.swift": '.package(path: "../../two")',
            "web/package.json": '{"scripts": {"build": "cd ../../two && node build.js"}}',
        }.items():
            with self.subTest(name=name):
                self.write(f"{ONE}/{name}", text)
                self.assert_refused(self.errors(), f"{ONE}/{name}", TWO)
                (self.root / ONE / name).unlink()

    def test_paths_inside_an_app_pass(self):
        self.write(
            f"{ONE}/android/build.gradle.kts",
            'file("../shared/a.txt")\nfile("../../../assets/a.svg")\n',
        )
        self.write(
            f"{ONE}/apple/Package.swift",
            '.package(url: "https://example.org/a", "1.0.0"..<"2.0.0")',
        )
        self.assertEqual(self.errors(), [])

    def test_link_between_root_files(self):
        self.write("AGENTS.md", "")
        self.write(f"{ONE}/a.md", "")
        os.symlink("AGENTS.md", self.root / "CLAUDE.md")
        self.assertEqual(self.errors(), [])
        os.symlink(f"{ONE}/a.md", self.root / "one.md")
        self.assertIn(f"must not use {ONE}/a.md", "\n".join(self.errors()))
        (self.root / "one.md").unlink()
        os.symlink("apps", self.root / "all")
        self.assertIn("must not use apps", "\n".join(self.errors()))

    def test_container_files(self):
        """A build context is the whole repository, so the paths name the owner."""
        build = "services:\n  a:\n    build:\n      context: {}\n      dockerfile: {}\n"
        for name, text in {
            "deploy/Dockerfile": "FROM scratch\nCOPY apps/two/a.txt /a\n",
            "deploy/jobs.Dockerfile": 'FROM scratch\nADD ["apps/two/*", "/a/"]\n',
            "deploy/Dockerfile.dockerignore": "**\n!apps/two/**\n",
            "deploy/compose.yaml": build.format("../../../apps/two", "Dockerfile"),
            "compose.yml": build.format("../..", "apps/two/Dockerfile"),
            "docker-compose.yml": "services:\n  a:\n    volumes:\n      - ../../apps/two/a.txt:/a\n",
        }.items():
            for source in (ONE, "harness/a"):
                with self.subTest(name=name, source=source):
                    self.write(f"{source}/{name}", text)
                    self.assert_refused(self.errors(), f"{source}/{name}", TWO)
                    (self.root / source / name).unlink()
        self.write(
            "harness/deploy/Dockerfile",
            "FROM scratch\nCOPY rust-toolchain.toml harness/Cargo.toml ./\nCOPY --from=a /x /x\n",
        )
        self.write(
            "harness/deploy/Dockerfile.dockerignore",
            "**\n!rust-toolchain.toml\n!harness/crates/**\n**/target\n",
        )
        self.write(
            "harness/deploy/compose.yaml",
            build.format("../..", "harness/deploy/Dockerfile"),
        )
        self.assertEqual(self.errors(), [])

    def test_paths_of_an_app_file(self):
        app = f"{ONE}/app.toml"
        self.write("harness/protocol/a.json", "")
        self.write("harness/client/a.rs", "")
        for text, target in (
            ("[jobs.a]\nrun = 'cat harness/protocol/a.json'", "harness/protocol"),
            ("[jobs.a]\nrun = 'python3 tools/repo-check jobs'", "tools/repo-check"),
            ("[jobs.a]\nrun = 'cat \"$GITHUB_WORKSPACE/apps/two/a\"'", TWO),
            ("[jobs.a]\nrun = '''\ncd apps/one\ncat ../two/a\n'''", TWO),
        ):
            with self.subTest(text=text):
                self.write(app, text)
                self.assert_refused(self.errors(), app, target)
        self.write(
            app,
            "[jobs.a]\nrun = '''\ncat harness/client/a.rs\ncargo build\n./target/debug/one\n'''",
        )
        self.write(".gitignore", "/target/\n")
        self.assertEqual(self.errors(), [])

    def test_folder_variables(self):
        self.write(f"{ONE}/android/settings.gradle.kts", "")
        self.write(f"{ONE}/apple/project.yml", "")
        for name, path in {
            "android/app/build.gradle.kts": "$rootDir/../../",
            "android/app/a.gradle.kts": "${rootDir}/../../",
            "android/app/b.gradle": "${rootProject.projectDir}/../../",
            "android/app/c.gradle": "$projectDir/../../../",
            "apple/config/a.xcconfig": "$(SRCROOT)/../../",
        }.items():
            with self.subTest(name=name):
                self.write(f"{ONE}/{name}", f'if (ci) {{ a = "{path}two/a.jar" }}')
                self.assert_refused(
                    self.errors(), f"{ONE}/{name}", f"{TWO}/a.jar", "path"
                )
                self.write(f"{ONE}/{name}", f'a = "{path}../assets/a.svg"')
                self.assertEqual(self.errors(), [])

    def test_script_phase_that_keeps_a_path_in_a_variable(self):
        name = f"{ONE}/apple/project.yml"
        self.write(name, '- script: DATA="$SRCROOT/../../two/data.txt"; cat "$DATA"\n')
        self.assert_refused(self.errors(), name, f"{TWO}/data.txt")

    def test_included_headers(self):
        for source, line in (
            (ONE, '#import "../two/Bridge.h"'),
            (ONE, '  # include "../../harness/crates/core/a.h"'),
            (HARNESS, "#include <../../../apps/two/a.h>"),
        ):
            for name in ("a.h", "a.m", "a.cpp"):
                with self.subTest(line=line, name=name):
                    self.write(f"{source}/{name}", f"{line}\n")
                    self.assertRegex(
                        "\n".join(self.errors()),
                        rf"{source}/{name}: path .* must not use (apps/two|harness)",
                    )
                    (self.root / source / name).unlink()
        self.write(
            f"{ONE}/apple/a.m", '#import "../Kit/a.h"\n#import <UIKit/UIKit.h>\n'
        )
        self.assertEqual(self.errors(), [])
