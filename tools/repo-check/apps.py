"""Find the apps and their CI jobs by path, so that a new app edits no shared file."""

from __future__ import annotations

import tomllib
from pathlib import PurePosixPath
from posixpath import normpath

from owners import APP_FOLDERS, Repository

KEYS = {"id", "entrypoints", "crates", "jobs"}
JOB_KEYS = {"runs-on", "rust", "run"}


def check(repo: Repository) -> None:
    jobs(repo)


def jobs(repo: Repository) -> list[dict[str, object]]:
    """Return one entry of the CI matrix for each job in an app.toml."""
    found: list[dict[str, object]] = []
    folders = {
        "/".join(PurePosixPath(name).parts[:2])
        for name in repo.files
        if name.startswith(tuple(f"{folder}/" for folder in APP_FOLDERS))
        and name.count("/") > 1
    }
    for folder in sorted(folders):
        file = f"{folder}/app.toml"
        if file not in repo.files:
            repo.error(f"{folder}: add app.toml, or CI does not build it")
            continue
        app = tomllib.loads(repo.read(file))
        if unknown := app.keys() - KEYS:
            repo.error(f"{file}: unknown key {', '.join(sorted(unknown))}")
        if app.get("id") != PurePosixPath(folder).name:
            repo.error(f"{file}: id must be the name of the folder")
        for path in app.get("entrypoints", ()):
            if normpath(f"{folder}/{path}") not in repo.files:
                repo.error(f"{file}: {path} does not exist")
            repo.use(file, f"{folder}/{path}", "entry point")
        if not app.get("jobs"):
            repo.error(f"{file}: add a CI job")
        for name, job in app.get("jobs", {}).items():
            if job.keys() - JOB_KEYS or not job.get("run") or not job.get("runs-on"):
                repo.error(
                    f"{file}: job {name} needs run and runs-on, and may set rust"
                )
                continue
            entry = {
                "rust": False,
                **job,
                "app": folder,
                "name": f"{app.get('id')} {name}",
            }
            found.append(entry)
    return found
