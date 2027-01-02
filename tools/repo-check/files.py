"""Symbolic links and parent paths in build files. Needs no build tool."""

from __future__ import annotations

import re
from pathlib import PurePosixPath

from owners import Repository
from paths import paths_in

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
PARENT_PATH = re.compile(r"[\w@.+/-]*\.\./[\w@.+/-]*|(?<=[\"': ])\.\.(?=[\"'\s])")


def check(repo: Repository) -> None:
    for name in repo.links:
        # The link belongs to the folder that holds it, not to its target.
        repo.use(PurePosixPath(name).parent, name, f"symbolic link {name}")
    # The build tools report what one evaluation used. A path behind a condition
    # that is off on this machine shows up only in the text.
    for name in repo.named(*BUILD_FILES):
        for path in PARENT_PATH.findall(repo.read(name).replace("\\", "/")):
            repo.use(
                name, PurePosixPath(name).parent / path.lstrip("/"), f"path {path}"
            )
    for name in repo.named("package.json"):
        for folder, path in paths_in(name, repo.read(name)):
            repo.use(name, PurePosixPath(folder) / path, "script")
