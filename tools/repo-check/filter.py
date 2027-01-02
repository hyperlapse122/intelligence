"""Copy only what one owner may use, so that a build proves that nothing else is needed."""

from __future__ import annotations

import json
import re
import shutil
import subprocess
import tomllib
from pathlib import Path

from owners import EXCEPTIONS, ROOT_FILES, SHARED_WITH_APPS, Repository, within

# The client is the only part of the harness that an app may name. It needs the
# protocol, and the crates below harness inherit from the manifest.
CLIENT_NEEDS = ("harness/protocol", "harness/Cargo.toml")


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


def copy(repo: Repository, owner: str, destination: Path, rust: bool) -> None:
    kept = [owner, *ROOT_FILES]
    if f"{owner}/app.toml" in repo.files:
        kept += [*SHARED_WITH_APPS, *CLIENT_NEEDS]
        kept += [target for source, target in EXCEPTIONS if within(source, owner)]
    elif owner == "platform":
        kept += ["Cargo.toml", "Cargo.lock"]
    elif owner != "harness":
        raise SystemExit(f"{owner} is neither an app, platform nor harness")
    destination.mkdir(parents=True)
    for name in sorted({*repo.files, *repo.links}):
        if any(within(name, path) for path in kept):
            (destination / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(repo.root / name, destination / name, follow_symlinks=False)
    for manifest in ("harness/Cargo.toml", "Cargo.toml"):
        if (destination / manifest).is_file():
            reduce_members(destination / manifest)
    if rust:
        reduce_lockfile(destination)
    else:
        (destination / "Cargo.lock").unlink(missing_ok=True)
