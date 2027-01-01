"""Check every Cargo workspace member, including implicit path members."""

import json
from pathlib import Path
import subprocess
import sys
import tomllib

metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--locked"]
))
members = set(metadata["workspace_members"])
if not members:
    sys.exit("Expected at least one workspace member")

errors = []
for name in ("config", "config.toml"):
    config = Path(metadata["workspace_root"]) / ".cargo" / name
    if not config.is_file():
        continue
    with config.open("rb") as file:
        settings = tomllib.load(file)
    sections = [settings.get("build", {}), *settings.get("target", {}).values()]
    for section in sections:
        flags = section.get("rustflags", [])
        if isinstance(flags, str):
            flags = flags.split()
        if any(flag.split("=", 1)[0] == "--cap-lints" for flag in flags):
            errors.append(f"{config}: remove --cap-lints to preserve workspace lints")
            break

for package in metadata["packages"]:
    if package["id"] not in members:
        continue
    path = Path(package["manifest_path"])
    with path.open("rb") as file:
        manifest = tomllib.load(file)
    if package["publish"] != []:
        errors.append(f"{path}: inherit publish.workspace = true to disable publishing")
    if manifest.get("lints", {}).get("workspace") is not True:
        errors.append(f"{path}: set workspace = true under [lints]")

if errors:
    sys.exit("\n".join(errors))
