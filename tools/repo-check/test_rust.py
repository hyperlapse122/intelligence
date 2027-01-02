import json
import subprocess

from planted import (
    ALLOWED,
    CLIENT,
    FORBIDDEN,
    HARNESS,
    ONE,
    PLATFORM,
    PROBE,
    TWO,
    PlantedTest,
)

FOLDERS = {
    ONE: "apps/one/crates/one",
    TWO: "apps/two/crates/two",
    PROBE: PROBE,
    PLATFORM: PLATFORM,
    HARNESS: HARNESS,
    CLIENT: CLIENT,
}
WORKSPACE = '[workspace]\nmembers = {}\nexclude = ["harness"]\nresolver = "3"\n[workspace.package]\npublish = false\n'
MANIFEST = """[package]
name = "{}"
version = "0.1.0"
edition = "2024"
publish.workspace = true
[lints]
workspace = true
"""
LINTS = '[workspace.lints.rust]\nunsafe_code = "forbid"\n'


class RustTests(PlantedTest):
    check_name = "rust"

    def setUp(self):
        super().setUp()
        self.write(
            "Cargo.toml",
            WORKSPACE.format('["apps/*/crates/*", "examples/*", "platform/*"]') + LINTS,
        )
        self.write(
            "harness/Cargo.toml", WORKSPACE.format('["crates/*", "client"]') + LINTS
        )
        everything = [folder.split("/")[-1] for folder in FOLDERS.values()]
        for owner, folder in FOLDERS.items():
            name = folder.split("/")[-1]
            self.write(f"{folder}/Cargo.toml", MANIFEST.format(name))
            self.write(f"{folder}/src/lib.rs", "")
            self.write(f"{folder}/src/text.rs", "")
            top = owner.split("/")[0]
            listing = (
                f"{owner}/app.toml"
                if top in ("apps", "examples")
                else f"{top}/crates.toml"
            )
            old = (
                (self.root / listing).read_text()
                if (self.root / listing).exists()
                else "[crates]\n"
            )
            self.write(listing, f"{old}{name} = {json.dumps(everything)}\n")

    def errors(self):
        for folder in (self.root, self.root / "harness"):
            subprocess.run(
                ["cargo", "generate-lockfile", "--offline", "-q"],
                cwd=folder,
                check=True,
            )
        return super().errors()

    def depend(self, source, target, table="dependencies", name=None, fields=""):
        folder = FOLDERS[source]
        package = FOLDERS[target].split("/")[-1]
        path = self.up(folder) + FOLDERS[target]
        self.write(
            f"{folder}/Cargo.toml",
            MANIFEST.format(folder.split("/")[-1])
            + f'[{table}]\n{name or package} = {{ path = "{path}", package = "{package}"{fields} }}\n',
        )

    def test_allowed_dependencies_pass(self):
        self.assertEqual(self.errors(), [])
        for source, target in ALLOWED:
            self.depend(source, target)
        self.write(
            f"{FOLDERS[ONE]}/src/lib.rs",
            """
            // include_str!("../../../../two/crates/two/src/text.rs") in a comment
            const QUOTE: char = '"';
            #[path = "text.rs"] mod text;
            include!(concat!(env!("OUT_DIR"), "/made.rs"));
            const A: &str = include_str!("../../../../../assets/tokens.css");
        """,
        )
        self.write("assets/tokens.css", "")
        self.assertEqual(self.errors(), [])

    def test_dependency_in_each_direction(self):
        for source, target in FORBIDDEN:
            with self.subTest(source=source, target=target):
                self.depend(source, target)
                self.assert_refused(
                    self.errors(), FOLDERS[source], FOLDERS[target], "normal dependency"
                )
                self.write(
                    f"{FOLDERS[source]}/Cargo.toml",
                    MANIFEST.format(FOLDERS[source].split("/")[-1]),
                )

    def test_indirect_dependencies(self):
        for how, options in {
            "renamed": {"name": "harmless"},
            "dev": {"table": "dev-dependencies"},
            "build": {"table": "build-dependencies"},
            "target": {"table": "target.'cfg(windows)'.dependencies"},
            "feature": {
                "fields": ', optional = true }\n[features]\nextra = ["dep:two"]\n#'
            },
        }.items():
            with self.subTest(how=how):
                if how == "build":
                    self.write(f"{FOLDERS[ONE]}/build.rs", "fn main() {}")
                self.depend(ONE, TWO, **options)
                self.assert_refused(
                    self.errors(), FOLDERS[ONE], FOLDERS[TWO], "dependency two"
                )

    def test_patch_of_a_registry_crate(self):
        text = (self.root / "Cargo.toml").read_text()
        self.write(
            "Cargo.toml",
            text + f'[patch.crates-io]\nitoa = {{ path = "{FOLDERS[TWO]}" }}\n',
        )
        self.write(
            f"{FOLDERS[TWO]}/Cargo.toml",
            MANIFEST.format("itoa").replace("0.1.0", "1.0.99"),
        )
        self.write("apps/two/app.toml", "[crates]\nitoa = []\n")
        self.write(
            f"{FOLDERS[ONE]}/Cargo.toml",
            MANIFEST.format("one") + '[dependencies]\nitoa = "1"\n',
        )
        self.assert_refused(
            self.errors(), FOLDERS[ONE], FOLDERS[TWO], "dependency itoa"
        )

    def test_target_outside_of_the_app(self):
        path = f"{self.up(FOLDERS[ONE])}{FOLDERS[TWO]}/src/text.rs"
        self.write(
            f"{FOLDERS[ONE]}/Cargo.toml",
            MANIFEST.format("one") + f'[lib]\npath = "{path}"\n',
        )
        self.assert_refused(
            self.errors(), FOLDERS[ONE], f"{FOLDERS[TWO]}/src/text.rs", "target one"
        )

    def test_included_files(self):
        target = f"{FOLDERS[TWO]}/src/text.rs"
        path = f"../../../../../{target}"
        for how, code in {
            "include_str!": f'const A: &str = include_str!("{path}");',
            "include_bytes!": f'const A: &[u8] = include_bytes! [ r#"{path}"# ];',
            "include!": f'include!("{path}");',
            "include_str! ": f'const A: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/{path[3:]}"));',
            "#[path]": f'#[path = "{path}"] mod a;',
            "#[path] ": f'#[cfg_attr(all(unix), path = "{path}")] mod a;',
        }.items():
            with self.subTest(code=code):
                self.write(f"{FOLDERS[ONE]}/src/lib.rs", code)
                self.assert_refused(
                    self.errors(), f"{FOLDERS[ONE]}/src/lib.rs", target, how.strip()
                )

    def test_path_with_an_escape_is_refused(self):
        self.write(f"{FOLDERS[ONE]}/src/lib.rs", '#[path = "\\u{2e}./a.rs"] mod a;')
        self.assertIn("without a backslash", "\n".join(self.errors()))

    def test_file_outside_of_the_repository(self):
        self.write(
            f"{FOLDERS[ONE]}/src/lib.rs",
            'const A: &str = include_str!("/etc/passwd");',
        )
        self.assertIn("leaves the repository", "\n".join(self.errors()))

    def compile(self, crate):
        result = subprocess.run(
            ["cargo", "check", "--offline", "-q", "-p", crate],
            cwd=self.root,
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_paths_that_the_compiler_finds(self):
        folder = f"{FOLDERS[ONE]}/src"
        for name in (
            "nested/inner.rs",
            "nested/deep/inner.rs",
            "file/nested/inner.rs",
            "elsewhere/inner.rs",
            "elsewhere/plain.rs",
        ):
            self.write(f"{folder}/{name}", "")
        self.write(f"{folder}/a.txt", "")
        self.write(
            f"{folder}/lib.rs",
            """
            mod file;
            pub mod nested {
                const BRACE: &str = "}";
                #[path = "inner.rs"] pub mod a;
                pub mod deep { #[path = "inner.rs"] pub mod a; }
                #[path = "../nested/inner.rs"] pub mod b;
            }
            #[path = "elsewhere"] pub mod other {
                #[path = "inner.rs"] pub mod a;
                pub mod plain;
            }
            macro_rules! text { ($name:literal) => { include_str!(concat!("./", $name)) } }
            pub const TEXT: &str = text!("a.txt");
            macro_rules! below { () => { include_str!("../a.txt") } }
        """,
        )
        self.write(
            f"{folder}/file.rs", 'mod nested { #[path = "inner.rs"] mod inner; }'
        )
        self.compile("one")
        self.assertEqual(self.errors(), [])

    def test_modules_of_another_app(self):
        file, two = f"{FOLDERS[ONE]}/src/lib.rs", FOLDERS[TWO]
        for code in (
            f'mod a {{ #[path = "../../../../../../{two}/src/text.rs"] mod b; }}',
            f'#[path = "../../../../../{two}/src"] mod a {{ pub mod text; }}',
            f'mod a {{ fn f() {{}} mod b {{}} #[path = "../../../../../../{two}/src/text.rs"] mod c; }}',
            f'const A: &str = include_str!(concat!("../../../../../", "{two}/src/text.rs"));',
        ):
            with self.subTest(code=code):
                self.write(f"{FOLDERS[ONE]}/src/a/b.rs", "")
                self.write(file, f"#![allow(dead_code)]\n{code}")
                self.compile("one")
                self.assert_refused(self.errors(), file, f"{two}/src")

    def test_crate_uses_only_what_its_list_allows(self):
        self.depend(ONE, PLATFORM)
        self.write("apps/one/app.toml", "[crates]\none = []\n")
        self.assertIn("does not let one use store", "\n".join(self.errors()))
        self.write("apps/one/app.toml", "[crates]\n")
        self.assertIn("apps/one/app.toml: list one", "\n".join(self.errors()))

    def test_exception_covers_one_pair_of_crates(self):
        old, core = (
            "apps/orbit/legacy/crates/intelligence",
            "harness/crates/intelligence-core",
        )
        text = (self.root / "Cargo.toml").read_text()
        self.write(
            "Cargo.toml",
            text.replace('"apps/*/', '"apps/orbit/legacy/crates/*", "apps/*/'),
        )
        self.write(f"{core}/Cargo.toml", MANIFEST.format("intelligence-core"))
        self.write(f"{core}/src/lib.rs", "")
        self.write(
            "harness/crates.toml",
            "[crates]\ncore = []\nclient = []\nintelligence-core = []\n",
        )
        self.write(
            "apps/orbit/app.toml",
            '[crates]\nintelligence = ["intelligence-core", "core"]\n',
        )
        path = f"../../../../../{core}"
        for target, extra in (
            (core, ""),
            (HARNESS, f'core = {{ path = "../../../../../{HARNESS}" }}\n'),
        ):
            self.write(
                f"{old}/Cargo.toml",
                f'{MANIFEST.format("intelligence")}[dependencies]\nintelligence-core = {{ path = "{path}" }}\n{extra}',
            )
            self.write(f"{old}/src/lib.rs", "")
            if extra:
                self.assert_refused(self.errors(), old, target)
            else:
                self.assertEqual(self.errors(), [])

    def test_manifest_policy_of_both_workspaces(self):
        for owner in (ONE, HARNESS):
            file = f"{FOLDERS[owner]}/Cargo.toml"
            valid = (self.root / file).read_text()
            for broken, message in (
                (
                    valid.replace("publish.workspace = true\n", ""),
                    "inherit publish.workspace",
                ),
                (
                    valid.replace("[lints]\nworkspace = true\n", ""),
                    "set [lints] workspace",
                ),
            ):
                with self.subTest(file=file, message=message):
                    self.write(file, broken)
                    self.assertIn(f"{file}: {message}", "\n".join(self.errors()))
            self.write(file, valid)
        for file in (".cargo/config.toml", "harness/.cargo/config"):
            for flags in (
                "[build]\nrustflags=['--cap-lints','allow']",
                "[target.abc]\nrustflags='--cap-lints=allow'",
            ):
                with self.subTest(file=file, flags=flags):
                    self.write(file, flags)
                    self.assertIn(f"{file}: remove --cap-lints", self.errors())
            (self.root / file).unlink()

    def test_manifest_outside_of_both_workspaces(self):
        self.write(
            "apps/one/hidden/Cargo.toml", MANIFEST.format("hidden") + "[workspace]\n"
        )
        self.assertIn(
            "apps/one/hidden/Cargo.toml: is in neither", "\n".join(self.errors())
        )
        # Cargo refuses a pattern without a match, so the first crate brings it.
        self.assertIn("add its folder to members", "\n".join(self.errors()))
