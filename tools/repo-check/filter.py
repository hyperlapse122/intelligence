"""Copy only what one app may use, so that a build proves that nothing else is needed."""

from __future__ import annotations

import json
import re
import shutil
import subprocess
import tomllib
from pathlib import Path

from owners import EXCEPTIONS, Repository, within

BUILD_FILES = {
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "package.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    # The crates below harness inherit from it.
    "harness/Cargo.toml",
}
# The client is the only part that an app may name. It needs the protocol.
INPUTS = ("platform", "assets", "harness/client", "harness/protocol")


def reduce_members(manifest: Path) -> None:
    """Drop the member patterns that match nothing in the copy. Cargo refuses them."""
    text = manifest.read_text("utf-8")
    kept = [
        pattern
        for pattern in tomllib.loads(text)["workspace"]["members"]
        if any(manifest.parent.glob(f"{pattern}/Cargo.toml"))
    ]
    text = re.sub(
        r"(?m)^members *= *\[[^\]]*\]",
        lambda _: f"members = {json.dumps(kept)}",
        text,
        count=1,
    )
    manifest.write_text(text, "utf-8")


def locked(lockfile: Path) -> set[tuple[str, ...]]:
    packages = tomllib.loads(lockfile.read_text("utf-8"))["package"]
    fields = ("name", "version", "source", "checksum")
    return {tuple(item.get(field, "") for field in fields) for item in packages}


def reduce_lockfile(folder: Path) -> None:
    """Let Cargo drop what the copy does not need, and refuse any other change."""
    before = locked(folder / "Cargo.lock")
    result = subprocess.run(
        ["cargo", "metadata", "--offline", "--format-version", "1"],
        cwd=folder,
        stdout=subprocess.DEVNULL,
    )
    if result.returncode:
        raise SystemExit(
            "Cargo cannot reduce the lockfile. Run `cargo fetch --locked` first"
        )
    if new := locked(folder / "Cargo.lock") - before:
        names = ", ".join(f"{name} {version}" for name, version, *_ in sorted(new))
        raise SystemExit(f"The reduced lockfile adds or changes {names}")


def copy(repo: Repository, app: str, destination: Path, rust: bool) -> None:
    if f"{app}/app.toml" not in repo.files:
        raise SystemExit(f"{app} is not an app")
    folders = [app, *INPUTS]
    folders += [target for source, target in EXCEPTIONS if within(source, app)]
    destination.mkdir(parents=True)
    for name in sorted({*repo.files, *repo.links}):
        if name in BUILD_FILES or any(within(name, folder) for folder in folders):
            (destination / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(repo.root / name, destination / name, follow_symlinks=False)
    for manifest in ("harness/Cargo.toml", "Cargo.toml"):
        if (destination / manifest).is_file():
            reduce_members(destination / manifest)
    if rust:
        reduce_lockfile(destination)
    else:
        (destination / "Cargo.lock").unlink()
