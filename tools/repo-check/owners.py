"""Who owns a file, and who may use what. See "Ownership rules" in docs/architecture/README.md."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

APP_FOLDERS = ("apps", "examples")
# Root build files that belong to nobody.
ROOT_FILES = (
    "rust-toolchain.toml",
    "package.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
)
# The root Cargo workspace excludes the harness.
SHARED_WITH_APPS = (
    "platform",
    "assets",
    "harness/client",
    "Cargo.toml",
    "Cargo.lock",
)
# Until PR 34 deletes the embedded agent host. Both sides are the exact crate directories.
EXCEPTIONS = {
    ("apps/orbit/legacy/crates/intelligence", "harness/crates/intelligence-core")
}


def within(path: str, folder: str) -> bool:
    return path == folder or path.startswith(f"{folder}/")


def owner(path: str) -> str:
    """Return the owner of a real path relative to the repository."""
    parts = path.split("/")
    return "/".join(parts[:2] if parts[0] in APP_FOLDERS else parts[:1])


def is_app(name: str) -> bool:
    return name.startswith(tuple(f"{folder}/" for folder in APP_FOLDERS))


def may_use(source: str, target: str) -> bool:
    if owner(source) == owner(target) or (source, target) in EXCEPTIONS:
        return True
    if target in ROOT_FILES:
        return True
    return is_app(owner(source)) and any(
        within(target, folder) for folder in SHARED_WITH_APPS
    )


class Repository:
    def __init__(self, root: Path):
        self.root = Path(os.path.realpath(root))
        listing = subprocess.run(
            ["git", "-C", str(self.root), "ls-files", "-z"],
            check=True,
            stdout=subprocess.PIPE,
        )
        names = sorted(name for name in listing.stdout.decode().split("\0") if name)
        self.links = [name for name in names if (self.root / name).is_symlink()]
        self.files = [name for name in names if (self.root / name).is_file()]
        self.errors: list[str] = []

    def named(self, *endings: str) -> list[str]:
        return [name for name in self.files if name.endswith(endings)]

    def read(self, name: str) -> str:
        return (self.root / name).read_text("utf-8")

    def relative(self, path: str | Path) -> str | None:
        """Return the real path relative to the repository, or None outside of it."""
        real = os.path.relpath(os.path.realpath(self.root / path), self.root)
        return None if within(real, "..") else real

    def ignored(self, path: str | Path) -> bool:
        """Tell whether Git ignores a path, so that a build may create it."""
        command = ["git", "-C", str(self.root), "check-ignore", "-q", f"{path}"]
        return subprocess.run(command, stderr=subprocess.DEVNULL).returncode == 0

    def error(self, message: str) -> None:
        if message not in self.errors:
            self.errors.append(message)

    def use(self, source: str | Path, target: str | Path, how: str) -> None:
        """Record that source uses target. Relative paths start at the repository root."""
        start, end = self.relative(source), self.relative(target)
        if end is None:
            self.error(f"{start}: {how} leaves the repository: {target}")
        elif start is None or not may_use(start, end):
            self.error(f"{start}: {how} must not use {end}")
