"""Items and imported files of evaluated MSBuild projects."""

from __future__ import annotations

import json
import re
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import PurePosixPath

from owners import Repository

ITEMS = (
    "ProjectReference Reference Compile Content None EmbeddedResource AdditionalFiles Analyzer"
).split()


def msbuild(repo: Repository, project: str, option: str) -> str | None:
    result = subprocess.run(
        ["dotnet", "msbuild", str(repo.root / project), "-nologo", option],
        capture_output=True,
        text=True,
    )
    if result.returncode:
        repo.error(f"{project}: MSBuild failed\n{result.stdout}{result.stderr}".strip())
        return None
    return result.stdout


def check_project(repo: Repository, project: str) -> None:
    items = msbuild(repo, project, f"-getItem:{','.join(ITEMS)}")
    text = msbuild(repo, project, "-preprocess")
    if items is None or text is None:
        return
    # In the preprocessed project a comment names each imported file.
    used = [("Import", path) for path in re.findall(r"(?m)^(/\S.*)$", text)]
    for kind, entries in json.loads(items)["Items"].items():
        for item in entries:
            path = item.get("HintPath") or (kind != "Reference" and item["FullPath"])
            if path:
                used.append((kind, path.replace("\\", "/")))
    for kind, path in used:
        target = PurePosixPath(project).parent / path
        # The SDK and the NuGet cache are outside of the repository.
        if repo.relative(target):
            repo.use(project, target, f"{kind} {PurePosixPath(path).name}")


def check(repo: Repository) -> None:
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(lambda project: check_project(repo, project), repo.named("proj")))
