"""What Gradle builds use, and imports of packages that another owner declares."""

from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path, PurePosixPath

from owners import Repository, may_use

INIT = Path(__file__).with_name("gradle.init.gradle")
PACKAGE = re.compile(r"(?m)^\s*package\s+([\w.`]+)")
IMPORT = re.compile(r"(?m)^\s*import\s+(?:static\s+)?([\w.`]+)")


def check_build(repo: Repository, settings: str) -> None:
    folder = PurePosixPath(settings).parent
    wrapper = next(
        (
            path / "gradlew"
            for path in (folder, *folder.parents)
            if str(path / "gradlew") in repo.files
        ),
        None,
    )
    if wrapper is None:
        repo.error(f"{settings}: no gradlew in this folder or above it")
        return
    command = [repo.root / wrapper, "-q", "-I", INIT, "-p", repo.root / folder, "help"]
    result = subprocess.run(list(map(str, command)), capture_output=True, text=True)
    lines = [
        json.loads(line.removeprefix("repo-check "))
        for line in result.stdout.splitlines()
        if line.startswith("repo-check ")
    ]
    if result.returncode or not lines:
        repo.error(f"{settings}: Gradle failed\n{result.stderr.strip()}")
    for source, target, how in lines:
        # The Android SDK and the Gradle cache are outside of the repository.
        if repo.relative(target):
            repo.use(source, target, how)


def check_imports(repo: Repository) -> None:
    sources = {name: repo.read(name) for name in repo.named(".kt", ".java")}
    folders: dict[str, set[str]] = {}
    for name, text in sources.items():
        for package in PACKAGE.findall(text)[:1]:
            real = repo.relative(PurePosixPath(name).parent)
            folders.setdefault(package.replace("`", ""), set()).add(real or name)
    for name, text in sources.items():
        for imported in IMPORT.findall(text):
            package = imported.replace("`", "").rstrip(".")
            while package and package not in folders:
                package = package.rpartition(".")[0]
            places = sorted(folders.get(package, ()))
            if places and not any(may_use(name, place) for place in places):
                repo.use(name, places[0], f"import {imported}")


def check(repo: Repository) -> None:
    for name in repo.named("settings.gradle.kts", "settings.gradle"):
        check_build(repo, name)
    check_imports(repo)
