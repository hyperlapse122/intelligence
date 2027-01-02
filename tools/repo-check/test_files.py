import os

from planted import ALLOWED, FORBIDDEN, ONE, TWO, PlantedTest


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
