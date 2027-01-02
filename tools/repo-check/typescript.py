"""Workspace packages, imports resolved by TypeScript, and paths in style sheets."""

from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path, PurePosixPath

from owners import Repository

SCRIPT = Path(__file__).with_name("typescript.mjs")
LOCAL = re.compile(r"(?:link|file|portal|workspace):(.*)")
# @import "tailwindcss" source("../src") holds two paths.
STYLE = re.compile(r"@(import|source|reference|config|plugin)\b([^;]*)")
STYLE_PATH = re.compile(r"""(["'])(.*?)\1|url\(\s*([^"')]+?)\s*\)""")


def check_manifest(repo: Repository, name: str, packages: dict[str, str]) -> None:
    data = json.loads(repo.read(name))
    here = PurePosixPath(name).parent
    for group in ("", "dev", "peer", "optional"):
        key = f"{group}Dependencies" if group else "dependencies"
        for alias, version in data.get(key, {}).items():
            how = f"{key} {alias}"
            local = LOCAL.match(version)
            path = local[1] if local else version
            target = re.sub(r"(?<=.)@[^@/]*$", "", path.removeprefix("npm:"))
            if path.startswith((".", "/")):
                repo.use(name, here / path, how)
            elif target in packages or alias in packages:
                repo.use(name, packages.get(target) or packages[alias], how)
            elif local:
                repo.use(name, here / path, how)


def check_style(repo: Repository, name: str, packages: dict[str, str]) -> None:
    text = re.sub(r"/\*.*?\*/", "", repo.read(name), flags=re.S)
    for rule, body in STYLE.findall(text):
        for _, quoted, plain in STYLE_PATH.findall(body):
            path = quoted or plain
            if re.match(r"[a-z]+:|//", path):
                continue
            package = "/".join(path.split("/")[: 2 if path[0] == "@" else 1])
            # The part before a pattern: its folder decides which owners it reaches.
            fixed = re.split(r"[*{\[?]", path)[0]
            target = packages.get(package) or PurePosixPath(name).parent / fixed
            repo.use(name, target, f'@{rule} "{path}"')


def check(repo: Repository) -> None:
    manifests = repo.named("package.json")
    packages = {
        package: str(PurePosixPath(name).parent)
        for name in manifests
        if (package := json.loads(repo.read(name)).get("name"))
    }
    for name in manifests:
        check_manifest(repo, name, packages)
    for name in repo.named("pnpm-workspace.yaml", ".npmrc"):
        # An override would replace a registry package for every app.
        if found := re.search(r"\b(?:link|file|portal|workspace):\S*", repo.read(name)):
            repo.error(f"{name}: {found[0]} links a folder for every owner")
    for name in repo.named(".css"):
        check_style(repo, name, packages)
    result = subprocess.run(
        ["node", str(SCRIPT)],
        input=json.dumps(
            {"root": str(repo.root), "files": repo.files, "packages": packages}
        ),
        check=True,
        stdout=subprocess.PIPE,
        text=True,
    )
    for line in result.stdout.splitlines():
        item = json.loads(line)
        if "error" in item:
            repo.error(f"{item['source']}: {item['error']}")
        else:
            repo.use(item["source"], item["target"], item["how"])
