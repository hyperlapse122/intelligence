import json

from planted import ALLOWED, FORBIDDEN, HARNESS, ONE, PLATFORM, TWO, PlantedTest

WEB = f"{ONE}/web"
UP = "../../../"


class TypeScriptTests(PlantedTest):
    check_name = "typescript"

    def setUp(self):
        super().setUp()
        self.write(
            f"{WEB}/package.json",
            '{"name": "one-web", "dependencies": {"react": "19.0.0"}}',
        )
        self.write(f"{TWO}/src/value.ts", "export const value = 1;\n")
        self.write(f"{TWO}/package.json", '{"name": "@two/ui"}')

    def test_import_in_each_direction(self):
        for source, target in FORBIDDEN:
            with self.subTest(source=source, target=target):
                self.write(f"{target}/src/value.ts", "export const value = 1;\n")
                self.write(
                    f"{source}/a.ts",
                    f'import {{ value }} from "{self.up(source)}{target}/src/value";\n',
                )
                self.assert_refused(
                    self.errors(), f"{source}/a.ts", f"{target}/src/value.ts", "import"
                )
                (self.root / source / "a.ts").unlink()

    def test_allowed_imports_pass(self):
        for source, target in ALLOWED:
            self.write(f"{target}/src/value.ts", "export const value = 1;\n")
            self.write(
                f"{source}/a.ts", f'import "{self.up(source)}{target}/src/value";\n'
            )
        self.write(
            f"{WEB}/b.tsx",
            """
            import fs from "node:fs";
            import path from "path";
            import { useState } from "react";
            import { env } from "cloudflare:workers";
            import made from "./build/made.js";
            // import "../../two/src/value";
            const text = 'import "../../two/src/value"';
            const page = new URL("https://example.org/", import.meta.url);
        """,
        )
        self.write(
            f"{WEB}/style.css",
            """
            /* @import "../../two/a.css"; */
            @import "tailwindcss" source("./src");
            @import url(https://example.org/a.css);
            @import "../../../assets/design-tokens.css";
            @source inline("underline");
        """,
        )
        self.assertEqual(self.errors(), [])

    def test_indirect_imports(self):
        value = f"{UP}{TWO}/src/value"
        for code in (
            f'export * from "{value}";',
            f'const a = await import("{value}");',
            f'const a = require("{value}");',
            f'type A = import("{value}").A;',
            f'import a = require("{value}");',
            f'/// <reference path="{value}.ts" />',
            f'const a = new URL("{value}.ts", import.meta.url);',
            f'const a = import.meta.glob(["./x.ts", "{UP}{TWO}/src/*.ts"]);',
            f'import text from "{value}.css?raw";',
            'import { a } from "@two/ui/button";',
        ):
            with self.subTest(code=code):
                self.write(f"{WEB}/a.ts", code)
                self.assert_refused(self.errors(), f"{WEB}/a.ts", TWO)

    def test_alias(self):
        options = {"compilerOptions": {"paths": {"~/*": [f"{UP}{TWO}/src/*"]}}}
        self.write(
            f"{WEB}/tsconfig.json",
            '{"files": [], "references": [{"path": "./tsconfig.web.json"}]}',
        )
        self.write(
            f"{WEB}/tsconfig.web.json", json.dumps({**options, "include": ["src"]})
        )
        self.write(f"{WEB}/src/a.ts", 'import { value } from "~/value";\n')
        self.assert_refused(
            self.errors(), f"{WEB}/src/a.ts", f"{TWO}/src/value.ts", '"~/value"'
        )

    def test_alias_that_only_the_bundler_knows(self):
        self.write(f"{WEB}/a.ts", 'import { value } from "shared/value";\n')
        self.assertIn('cannot resolve "shared/value"', "\n".join(self.errors()))

    def test_files_of_a_tsconfig(self):
        self.write(f"{TWO}/tsconfig.json", "{}")
        for how, config in {
            "extends": {"extends": f"{UP}{TWO}/tsconfig.json", "files": []},
            "include": {"include": [f"{UP}{TWO}/src"]},
            "reference": {"files": [], "references": [{"path": f"{UP}{TWO}"}]},
        }.items():
            with self.subTest(how=how):
                self.write(f"{WEB}/tsconfig.json", json.dumps(config))
                self.assert_refused(self.errors(), f"{WEB}/tsconfig.json", TWO, how)

    def test_style_sheets(self):
        for rule in (
            f'@import "{UP}{TWO}/a.css";',
            f"@import url({UP}{TWO}/a.css) layer(base);",
            '@import "@two/ui/a.css";',
            f'@source "{UP}{TWO}/src/**/*.tsx";',
            f'@import "tailwindcss" source("{UP}{TWO}/src");',
        ):
            with self.subTest(rule=rule):
                self.write(f"{WEB}/style.css", rule)
                self.assert_refused(self.errors(), f"{WEB}/style.css", TWO)
        self.write(f"{WEB}/style.css", '@source "../../{one,two}/src";')
        self.assert_refused(self.errors(), f"{WEB}/style.css", "apps")

    def test_package_manifests(self):
        for group, name, version in (
            ("dependencies", "@two/ui", "workspace:*"),
            ("devDependencies", "harmless", "workspace:@two/ui@*"),
            ("optionalDependencies", "harmless", f"link:{UP}{TWO}"),
            ("peerDependencies", "harmless", f"file:{UP}{TWO}"),
            ("dependencies", "@two/ui", "1.0.0"),
        ):
            with self.subTest(version=version):
                self.write(
                    f"{WEB}/package.json",
                    json.dumps({"name": "one-web", group: {name: version}}),
                )
                self.assert_refused(
                    self.errors(), f"{WEB}/package.json", TWO, f"{group} {name}"
                )

    def test_override_that_links_a_folder(self):
        self.write(
            "pnpm-workspace.yaml",
            f"packages:\n  - apps/*\noverrides:\n  react: link:{HARNESS}\n",
        )
        self.assertIn("pnpm-workspace.yaml: link:", "\n".join(self.errors()))

    def test_allowed_package_passes(self):
        self.write(f"{PLATFORM}/package.json", '{"name": "store"}')
        self.write(
            f"{WEB}/package.json",
            '{"name": "one-web", "dependencies": {"store": "workspace:*"}}',
        )
        self.write(f"{WEB}/a.ts", 'import "store/a";\n')
        self.assertEqual(self.errors(), [])

    def install(self, name, files):
        """Lay out a package as pnpm does."""
        store = f"node_modules/.pnpm/{name.replace('/', '+')}@1.0.0/node_modules/{name}"
        for file, text in files.items():
            self.write(f"{store}/{file}", text)
        link = self.root / WEB / "node_modules" / name
        link.parent.mkdir(parents=True, exist_ok=True)
        link.symlink_to(self.root / store)

    def test_registry_packages_with_and_without_an_installation(self):
        self.write(".gitignore", "node_modules/\n")
        names = ("@tsconfig/strictest", "@types/geojson", "@types/two__scoped", "pkg")
        self.write(
            f"{WEB}/package.json",
            json.dumps({"devDependencies": {name: "1.0.0" for name in names}}),
        )
        self.write(
            f"{WEB}/tsconfig.base.json",
            '{"extends": ["@tsconfig/strictest/tsconfig.json", "pkg/tsconfig"]}',
        )
        self.write(f"{WEB}/tsconfig.json", '{"extends": "./tsconfig.base.json"}')
        code = """
            import type { Feature } from "geojson";
            import type { Scoped } from "@two/scoped/part";
        """
        self.write(f"{WEB}/a.ts", code)

        def both_states():
            yield "missing"
            self.install("@tsconfig/strictest", {"tsconfig.json": "{}"})
            self.install("pkg", {"tsconfig.json": "{}"})
            self.install("@types/geojson", {"index.d.ts": "export type Feature = 1;"})
            self.install("@types/two__scoped", {"part.d.ts": "export type Scoped = 1;"})
            yield "installed"

        for state in both_states():
            with self.subTest(state=state):
                self.assertEqual(self.errors(), [])
                self.write(f"{WEB}/b.ts", 'import "absent";')
                self.write(f"{WEB}/tsconfig.b.json", '{"extends": "@absent/a/b.json"}')
                errors = "\n".join(self.errors())
                self.assertIn('b.ts: cannot resolve "absent"', errors)
                self.assertIn('tsconfig.b.json: cannot resolve "@absent/a/b', errors)
                (self.root / WEB / "b.ts").unlink()
                (self.root / WEB / "tsconfig.b.json").unlink()

    def test_config_of_a_workspace_package(self):
        self.write(".gitignore", "node_modules/\n")
        self.write(f"{TWO}/tsconfig.json", "{}")
        self.write(f"{WEB}/tsconfig.json", '{"extends": "@two/ui/tsconfig.json"}')
        self.assert_refused(self.errors(), f"{WEB}/tsconfig.json", TWO, "extends")
        link = self.root / WEB / "node_modules/@two/ui"
        link.parent.mkdir(parents=True)
        link.symlink_to(self.root / TWO)
        self.assert_refused(self.errors(), f"{WEB}/tsconfig.json", TWO, "extends")

    def test_alias_to_an_asset(self):
        paths = {
            "~/*": ["./src/*"],
            "@logo": ["./src/logo.svg"],
            "two/*": [f"{UP}{TWO}/src/*"],
        }
        self.write(
            f"{WEB}/tsconfig.json", json.dumps({"compilerOptions": {"paths": paths}})
        )
        for name in (f"{WEB}/src/app.css", f"{WEB}/src/logo.svg", f"{TWO}/src/a.css"):
            self.write(name, "")
        self.write(
            f"{WEB}/src/a.ts",
            """
            import "~/app.css";
            import css from "~/app.css?url";
            import logo from "~/logo.svg#part";
            import exact from "@logo";
            import { made } from "~/made/by-a-tool";
        """,
        )
        self.assertEqual(self.errors(), [])
        for name in ("two/a.css", "two/a.css?url", "two/made.css"):
            with self.subTest(name=name):
                self.write(f"{WEB}/src/a.ts", f'import "{name}";\n')
                self.assert_refused(self.errors(), f"{WEB}/src/a.ts", f"{TWO}/src")
