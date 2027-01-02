import os
from pathlib import Path


def origin(config):
    return ""


def identity(config):
    return str(Path(config["root"]).resolve(strict=True))


def fetch(config, get):
    root = Path(identity(config))
    rows = []
    for directory, _, files in os.walk(root, onerror=raise_error):
        for name in files:
            path = Path(directory) / name
            if path.is_symlink() or path.suffix.lower() not in {".txt", ".md"}:
                continue
            if not path.is_file() or path.stat().st_size > 65536 or len(rows) >= 1024:
                raise ValueError("invalid document")
            key = path.relative_to(root).as_posix()
            rows.append(
                {
                    "id": key,
                    "title": name,
                    "text": path.read_text(encoding="utf8"),
                    "citation": key,
                }
            )
    return rows


def raise_error(error):
    raise error
