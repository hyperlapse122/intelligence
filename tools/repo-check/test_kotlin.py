import shutil
from pathlib import Path

from planted import ALLOWED, FORBIDDEN, HARNESS, ONE, TWO, PlantedTest

ANDROID = Path(__file__).resolve().parents[2] / "apps/orbit/android"


class KotlinTests(PlantedTest):
    check_name = "kotlin"

    def setUp(self):
        super().setUp()
        shutil.copy(ANDROID / "gradlew", self.root)
        shutil.copytree(ANDROID / "gradle", self.root / "gradle")

    def build(self, folder, settings="", script=""):
        self.write(
            f"{folder}/settings.gradle.kts", f'rootProject.name = "app"\n{settings}\n'
        )
        self.write(
            f"{folder}/build.gradle.kts", f"plugins {{ `java-library` }}\n{script}\n"
        )

    def test_project_in_each_direction(self):
        # A computed path, so that only the evaluated build shows it.
        for source, target in (*FORBIDDEN, *ALLOWED):
            self.write(f"{target}/lib/build.gradle.kts", "plugins { `java-library` }\n")
            name = "-".join(target.split("/"))
            self.build(
                f"{source}/for-{name}",
                f'include(":lib")\nval up = List({source.count("/") + 2}) {{ ".." }}.joinToString("/")\n'
                f'project(":lib").projectDir = file(up + "/{target}/lib")',
                'dependencies { implementation(project(":lib")) }',
            )
        errors = self.errors()
        for source, target in FORBIDDEN:
            with self.subTest(source=source, target=target):
                self.assert_refused(errors, source, f"{target}/lib", "project :lib")
                self.assert_refused(
                    errors, source, f"{target}/lib", "implementation dependency"
                )
        for source, target in ALLOWED:
            self.assertNotIn(
                f"must not use {target}/lib",
                "\n".join(e for e in errors if e.startswith(source)),
            )

    def test_indirect_uses(self):
        up = 'val up = listOf("..", "..").joinToString("/")\n'
        self.build(f"{TWO}/build-logic")
        self.write(f"{TWO}/libs/a.jar", "")
        self.build(f"{ONE}/included", f'{up}includeBuild(up + "/two/build-logic")')
        self.build(
            f"{ONE}/files",
            "",
            f'{up}dependencies {{ runtimeOnly(files(up + "/two/libs/a.jar")) }}',
        )
        self.build(
            f"{ONE}/sources", "", f'{up}sourceSets["main"].java.srcDir(up + "/two/src")'
        )
        errors = self.errors()
        self.assert_refused(
            errors, f"{ONE}/included", f"{TWO}/build-logic", "included build"
        )
        self.assert_refused(
            errors, f"{ONE}/files", f"{TWO}/libs/a.jar", "runtimeOnly dependency"
        )
        self.assert_refused(errors, f"{ONE}/sources", f"{TWO}/src", "java sources")

    def test_import_of_a_package(self):
        self.write(f"{TWO}/a/Two.kt", "package org.two.data\nclass Two\n")
        self.write(f"{HARNESS}/a/Core.java", "package org.core;\nclass Core {}\n")
        self.write(f"{ONE}/a/Mine.kt", "package org.one\nclass Mine\n")
        self.write(
            f"{ONE}/a/One.kt",
            "package org.one.ui\nimport org.one.Mine\nimport kotlin.math.max\n",
        )
        self.assertEqual(self.errors(), [])
        self.write(f"{ONE}/a/One.kt", "import org.two.data.Two\nimport org.core.*\n")
        errors = self.errors()
        self.assert_refused(
            errors, f"{ONE}/a/One.kt", f"{TWO}/a", "import org.two.data.Two"
        )
        self.assert_refused(
            errors, f"{ONE}/a/One.kt", f"{HARNESS}/a", "import org.core."
        )

    def test_build_that_fails_is_reported(self):
        self.build(f"{ONE}/broken", "", 'error("no")')
        self.assertIn(
            f"{ONE}/broken/settings.gradle.kts: Gradle failed", "\n".join(self.errors())
        )
