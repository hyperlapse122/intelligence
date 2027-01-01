"""Read the logged-in Mac user's Notes library through Apple Events."""

import json
import os
import subprocess
from pathlib import Path


def origin(config):
    return ""


def _accounts(config):
    if "accounts" not in config:
        return []
    accounts = config["accounts"]
    if (
        not isinstance(accounts, list)
        or not accounts
        or not all(
            isinstance(a, str) and a.strip() and a.isprintable() for a in accounts
        )
        or len(set(accounts)) != len(accounts)
    ):
        raise ValueError("invalid Notes account selection")
    return sorted(accounts)


def identity(config):
    return json.dumps([os.getuid(), _accounts(config)])


def fetch(config, get):
    selection = json.dumps(_accounts(config))
    script = Path(__file__).with_name("apple") / "Notes.js"
    try:
        result = subprocess.run(
            ["/usr/bin/osascript", "-l", "JavaScript", str(script), selection],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=600,
            check=True,
        )
        if len(result.stdout) > 256 * 1024 * 1024:
            raise ValueError("oversized Apple Notes snapshot")
        snapshot = json.loads(result.stdout.decode())
    except (OSError, subprocess.SubprocessError, ValueError):
        raise ValueError("Apple Notes read failed") from None
    if (
        not isinstance(snapshot, dict)
        or snapshot.get("complete") is not True
        or not isinstance(snapshot.get("items"), list)
        or len(snapshot["items"]) > 100_000
    ):
        raise ValueError("incomplete Apple Notes snapshot")
    seen = set()
    for row in snapshot["items"]:
        if (
            not isinstance(row, dict)
            or set(row) != {"id", "title", "text"}
            or not all(isinstance(value, str) for value in row.values())
            or not row["id"].strip()
            or not row["id"].isprintable()
            or row["id"] in seen
            or len(row["text"].encode()) > 4 * 1024 * 1024
        ):
            raise ValueError("invalid Apple Notes record")
        seen.add(row["id"])
        row["title"] = row["title"] if row["title"].strip() else "Untitled note"
        row["citation"] = "apple_notes:" + row["id"]
    return snapshot["items"]
