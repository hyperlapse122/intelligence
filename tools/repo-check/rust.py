"""Cargo packages of both workspaces, and files that Rust code includes."""

from __future__ import annotations

import json
import re
import subprocess
import tomllib
from pathlib import Path, PurePosixPath

from owners import Repository, is_app, owner

WORKSPACES = ("Cargo.toml", "harness/Cargo.toml")
STRING = r'(?:r(?P<hash>#*)"(?P<raw>.*?)"(?P=hash)|"(?P<text>(?:\\.|[^"\\])*)")'
NO_COMMENTS = re.compile(
    rf"""(?P<keep>{STRING}|'(?:\\.|[^\\'])')|//[^\n]*|/\*.*?\*/""", re.S
)
INCLUDE = re.compile(
    r"\b(include(?:_str|_bytes)?)\s*!\s*[(\[{]\s*(?:concat\s*!\s*[(\[{]\s*)?"
)
CRATE = r'env\s*!\s*\(\s*"CARGO_MANIFEST_DIR"\s*,?\s*\)'
PART = re.compile(rf"(?:(?P<crate>{CRATE})|{STRING})\s*,?\s*", re.S)
# What decides the folder of a module. Any string that is not a #[path] is skipped.
MODULE = re.compile(
    "|".join(
        (
            rf"(?P<path>#\s*\[\s*(?:cfg_attr\s*\([^\]]*?,\s*)?path\s*=\s*)?{STRING}",
            r"'(?:\\.|[^\\'])'",
            r"\bmod\s+(?:r#)?(?P<name>\w+)\s*(?P<body>[{;])",
            r"(?P<brace>[{}])",
        )
    ),
    re.S,
)


def value(match: re.Match[str]) -> str:
    return match["raw"] if match["text"] is None else match["text"]


def allowed_crates(repo: Repository, name: str) -> tuple[str, dict[str, list[str]]]:
    """Return the file that lists the crates of an owner, and its list."""
    file = f"{name}/{'app' if is_app(name) else 'crates'}.toml"
    text = repo.read(file) if file in repo.files else ""
    return file, tomllib.loads(text).get("crates", {})


def check_workspace(repo: Repository, manifest: str) -> set[str]:
    """Check one workspace and return the manifests of its members."""
    command = "cargo metadata --format-version 1 --all-features --locked".split()
    result = subprocess.run(
        [*command, "--manifest-path", str(repo.root / manifest)],
        cwd=repo.root,
        capture_output=True,
        text=True,
    )
    if result.returncode:
        repo.error(f"{manifest}: cargo metadata failed\n{result.stderr.strip()}")
        return set()
    data = json.loads(result.stdout)
    local = {item["id"]: item for item in data["packages"] if item["source"] is None}
    folders = {key: Path(item["manifest_path"]).parent for key, item in local.items()}
    names = {folders[key]: item["name"] for key, item in local.items()}

    # The resolved graph holds every platform and feature, and also a crates.io
    # name that [patch] sends to a local path.
    edges = {
        (folders[node["id"]], folders[item["pkg"]], kind["kind"] or "normal")
        for node in data["resolve"]["nodes"]
        for item in node["deps"]
        for kind in item["dep_kinds"]
        if node["id"] in local and item["pkg"] in local
    }
    for source, target, kind in sorted(edges):
        repo.use(source, target, f"{kind} dependency {names[target]}")
    for key, package in local.items():
        for target in package["targets"]:
            repo.use(folders[key], target["src_path"], f"target {target['name']}")

    members = {key: local[key] for key in data["workspace_members"]}
    if not members:
        repo.error(f"{manifest}: the workspace has no members")
    manifests = set()
    for key, package in members.items():
        file = repo.relative(package["manifest_path"]) or package["manifest_path"]
        manifests.add(file)
        if package["publish"] != []:
            repo.error(f"{file}: inherit publish.workspace = true")
        lints = tomllib.loads(repo.read(file)).get("lints", {})
        if lints.get("workspace") is not True:
            repo.error(f"{file}: set [lints] workspace = true")
        listing, crates = allowed_crates(repo, owner(file))
        uses = {names[target] for source, target, _ in edges if source == folders[key]}
        if package["name"] not in crates:
            repo.error(
                f"{listing}: list {package['name']} and what it may use in [crates]"
            )
        elif extra := uses - set(crates[package["name"]]):
            repo.error(
                f"{file}: {listing} does not let {package['name']} use {', '.join(sorted(extra))}"
            )
    return manifests


def module_paths(text: str, file: PurePosixPath):
    """Yield each #[path] with the places that it can name.

    Inside an inline module the path starts in the folder of that module. Below
    a.rs that folder is in a/, unless a.rs is a crate root or is itself loaded by
    #[path]. The text does not tell, so both are candidates.
    """
    scopes = [[file.parent]]
    paths: list[str] = []
    for match in MODULE.finditer(text):
        if match["path"]:
            paths.append(value(match))
        elif match["name"]:
            starts = scopes[-1]
            for path in paths:
                yield "#[path]", path, [start / path for start in starts]
            if match["body"] == "{":
                if len(scopes) == 1 and not paths:
                    starts = [file.parent, file.with_suffix("")]
                names = paths or [match["name"]]
                scopes.append([start / name for start in starts for name in names])
            paths = []
        elif match["brace"] == "{":
            scopes.append(scopes[-1])
        elif match["brace"] and len(scopes) > 1:
            scopes.pop()


def included_paths(text: str, folder: PurePosixPath, crate: PurePosixPath):
    """Yield each include with its place, unless a macro or build.rs makes the path."""
    for match in INCLUDE.finditer(text):
        start, path, at = folder, "", match.end()
        while part := PART.match(text, at):
            if part["crate"]:
                start, path = crate, "./"
            else:
                path += value(part)
            at = part.end()
        if path and text[at : at + 1] in {")", "]", "}"}:
            yield f"{match[1]}!", path, [start / path]


def check_source(repo: Repository, name: str) -> None:
    text = NO_COMMENTS.sub(lambda match: match["keep"] or " ", repo.read(name))
    file = PurePosixPath(name)
    folders = (
        folder for folder in file.parents if f"{folder}/Cargo.toml" in repo.files
    )
    crate = next(folders, file.parent)
    for how, path, targets in (
        *module_paths(text, file),
        *included_paths(text, file.parent, crate),
    ):
        if "\\" in path:
            repo.error(f"{name}: write the path of {how} without a backslash")
        # A missing file stops the compiler, in CI without the files of other owners.
        for target in targets:
            if (repo.root / target).exists():
                repo.use(name, target, how)


def check(repo: Repository) -> None:
    known = set(WORKSPACES)
    for manifest in WORKSPACES:
        if manifest in repo.files:
            known |= check_workspace(repo, manifest)
    for name in repo.files:
        file = PurePosixPath(name)
        if file.name == "Cargo.toml" and name not in known:
            repo.error(
                f"{name}: is in neither Cargo workspace, so nothing checks it. Cargo refuses"
                " a pattern without a match, so add its folder to members with the first crate"
            )
        elif file.parent.name == ".cargo" and file.name in {"config", "config.toml"}:
            if "cap-lints" in str(tomllib.loads(repo.read(name))):
                repo.error(f"{name}: remove --cap-lints")
        elif file.suffix == ".rs":
            check_source(repo, name)
