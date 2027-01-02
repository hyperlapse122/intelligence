"""Symbolic links, parent paths in build files and headers, and paths in container files,
package scripts and CI jobs. Needs no build tool."""

from __future__ import annotations

import re
from pathlib import PurePosixPath
from posixpath import normpath, relpath

from owners import Repository
from paths import COMMAND_FILES, COMPOSE_FILE, paths_in

BUILD_FILES = (
    ".gradle",
    ".gradle.kts",
    "proj",
    ".props",
    ".targets",
    ".sln",
    ".slnx",
    ".xcconfig",
    "project.yml",
    "Package.swift",
)
HEADER_USERS = (".h", ".hh", ".hpp", ".pch", ".m", ".mm", ".c", ".cc", ".cpp", ".metal")
INCLUDE = re.compile(r"(?m)^\s*#\s*(?:import|include)\s*[\"<](.*)[\">]")
PARENT_PATH = re.compile(
    r"[\w@.+/-]*\.\./[\w@.+/-]*|(?:(?<=[\"': ])|[\w@.+/-]*/)\.\.(?=[\"'\s;)]|$)"
)
# Variables that hold a folder, and the files that mark it. Without one it is the
# folder of the file itself.
GRADLE = ("settings.gradle.kts", "settings.gradle")
XCODE = ("project.yml",)
FOLDERS = {
    "rootDir": GRADLE,
    "rootProject.projectDir": GRADLE,
    "projectDir": (),
    "SRCROOT": XCODE,
    "PROJECT_DIR": XCODE,
    "SOURCE_ROOT": XCODE,
}
VARIABLE = re.compile(rf"\$[({{]?({'|'.join(map(re.escape, FOLDERS))})\b[)}}]?/?")


def parent_paths(repo: Repository, folder: str, text: str) -> list[tuple[str, str]]:
    """Return each path with `..` in the text, as written and from the repository root."""

    def expand(match: re.Match[str]) -> str:
        here = PurePosixPath(folder)
        for place in (here, *here.parents):
            if any(f"{place}/{mark}" in repo.files for mark in FOLDERS[match[1]]):
                return f" {relpath(place, here)}/"
        return " ./"

    text = VARIABLE.sub(expand, text.replace("\\", "/"))
    return [
        (path, f"{folder}/{path.lstrip('/')}")
        for path in PARENT_PATH.findall(text)
        if not path.startswith("@")  # A place inside the built app.
    ]


def check(repo: Repository) -> None:
    for name in repo.links:
        target = repo.relative(name)
        if "/" in f"{name}{target}" or target not in repo.files:
            # The link belongs to the folder that holds it, not to its target.
            repo.use(PurePosixPath(name).parent, name, f"symbolic link {name}")
    for name in repo.files:
        file = PurePosixPath(name)
        here = str(file.parent)
        compose = COMPOSE_FILE.fullmatch(file.name)
        used: list[tuple[str, str]] = []
        # The build tools report what one evaluation used. A path behind a condition
        # that is off on this machine shows up only in the text.
        if compose or name.endswith(BUILD_FILES):
            used += parent_paths(repo, here, repo.read(name))
        elif name.endswith(HEADER_USERS):
            used += parent_paths(
                repo, here, "\n".join(INCLUDE.findall(repo.read(name)))
            )
        if compose or name.endswith((*COMMAND_FILES, "Dockerfile", ".dockerignore")):
            for folder, path in paths_in(name, repo.read(name)):
                # The part before a pattern decides which owners it reaches.
                fixed = re.split(r"[*{\[?]", path)[0]
                used.append((path, f"{folder}/{fixed.lstrip('/')}"))
        for path, target in used:
            # A build context is the whole repository. The ignore file narrows it.
            if compose and normpath(target) == ".":
                continue
            if file.name in COMMAND_FILES and repo.ignored(target):
                continue
            repo.use(name, target, f"path {path}")
