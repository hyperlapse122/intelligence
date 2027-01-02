"""Swift packages, generated Xcode projects and imports of local modules. Needs macOS."""

from __future__ import annotations

import json
import re
import subprocess
from pathlib import PurePosixPath

from owners import Repository, may_use

IMPORT = re.compile(
    r"(?m)^\s*(?:@\w+(?:\([^)]*\))?\s+)*(?:(?:public|package|internal|fileprivate|private)\s+)?"
    r"import\s+(?:(?:struct|class|enum|protocol|typealias|func|let|var|actor)\s+)?(\w+)"
)
VARIABLE = re.compile(
    r"^(?:-[A-Z]\w*?)?\$[({]?(?:SRCROOT|PROJECT_DIR|SOURCE_ROOT)[)}]?/?"
)
Modules = dict[str, set[str]]  # Module name to the folders that define it.


def run(*command: str) -> str:
    return subprocess.run(command, check=True, stdout=subprocess.PIPE, text=True).stdout


def read_package(
    repo: Repository, folder: str, package: dict, modules: Modules
) -> None:
    """Check the output of `swift package dump-package`."""
    name = f"{folder}/Package.swift"
    for dependency in package["dependencies"]:
        for item in dependency.get("fileSystem", ()):
            repo.use(name, item["path"], f"package {item['identity']}")
    for target in package["targets"]:
        kind = "Tests" if target["type"] == "test" else "Sources"
        path = target.get("path") or f"{kind}/{target['name']}"
        if target.get("url"):
            continue
        place = PurePosixPath(folder) / path
        repo.use(name, place, f"target {target['name']}")
        modules.setdefault(target["name"], set()).add(str(place))


def read_project(
    repo: Repository, folder: str, project: dict, modules: Modules
) -> None:
    """Check project.pbxproj as JSON. `folder` holds the .xcodeproj."""
    objects = project["objects"]
    here = PurePosixPath(folder)

    def visit(key: str, parent: PurePosixPath) -> None:
        item = objects[key]
        tree, path = item.get("sourceTree"), item.get("path", "")
        if tree not in {"<group>", "SOURCE_ROOT", "<absolute>"}:
            return  # Products and SDK frameworks.
        place = (here if tree == "SOURCE_ROOT" else parent) / path
        if path:
            repo.use(here, place, f"Xcode {item['isa']}")
        for child in item.get("children", ()):
            visit(child, place)

    for item in objects.values():
        kind = item["isa"]
        if kind == "PBXProject":
            visit(item["mainGroup"], here)
        elif kind == "XCLocalSwiftPackageReference":
            repo.use(here, here / item["relativePath"], "Xcode package")
        elif kind == "PBXNativeTarget":
            modules.setdefault(item["name"], set()).add(folder)
        elif kind in {"XCBuildConfiguration", "PBXShellScriptBuildPhase"}:
            values = item.get("buildSettings", {}).values()
            fields = ("shellScript", "inputPaths", "inputFileListPaths")
            for value in [*values, *(item.get(field, "") for field in fields)]:
                for word in " ".join(
                    [value] if isinstance(value, str) else value
                ).split():
                    path = VARIABLE.sub("", word.strip("\"'"))
                    if path.startswith("@"):
                        continue  # A place inside the built app.
                    if ".." in path.split("/") or path.startswith(str(repo.root)):
                        repo.use(here, here / path, "Xcode setting")


def check_imports(repo: Repository, modules: Modules) -> None:
    for name in repo.named(".swift"):
        for module in IMPORT.findall(repo.read(name)):
            places = sorted(modules.get(module, ()))
            if places and not any(may_use(name, place) for place in places):
                repo.use(name, places[0], f"import {module}")


def check(repo: Repository) -> None:
    modules: Modules = {}
    for name in repo.named("Package.swift"):
        folder = str(PurePosixPath(name).parent)
        text = run(
            "xcrun",
            "swift",
            "package",
            "--package-path",
            str(repo.root / folder),
            "dump-package",
        )
        read_package(repo, folder, json.loads(text), modules)
    for name in repo.named("project.yml"):
        run("xcodegen", "generate", "--quiet", "--spec", str(repo.root / name))
    # Generated projects are ignored by Git, so look at the disk.
    for file in sorted(repo.root.glob("*/**/*.xcodeproj/project.pbxproj")):
        folder = repo.relative(file.parent.parent)
        text = run("plutil", "-convert", "json", "-o", "-", str(file))
        read_project(repo, str(folder), json.loads(text), modules)
    check_imports(repo, modules)
