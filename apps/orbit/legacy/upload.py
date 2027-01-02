"""Receive one personal iOS snapshot on a dedicated source listener."""

import fcntl
import hashlib
import hmac
import json
import os
import re
import tempfile
import time
from pathlib import Path

import icloud
from sealed import key, seal, unseal

DENIED = (403, b"", False)
CONFLICT = (409, b"", False)


def receive(config, headers, body) -> bool:
    return handle(config, headers, body)[0] == 202


def handle(config, headers, body):
    """Return status, response and refresh flag for POST /snapshot."""
    try:
        if (
            config["adapter"] != "icloud"
            or config["kind"] not in ("calendar", "reminders", "notes")
            or not re.fullmatch(r"person:[A-Za-z0-9_-]{1,64}", config["owner"])
            or len(body) > icloud.MAX_BYTES
        ):
            return DENIED
        secret = os.environ[config["upload_secret_env"]]
        auth = [v for k, v in headers.items() if k.lower() == "authorization"]
        if (
            not re.fullmatch(r"[!-~]{32,}", secret)
            or secret == os.environ.get(config.get("event_secret_env", ""))
            or len(auth) != 1
            or not auth[0].isascii()
            or not hmac.compare_digest(auth[0], "Bearer " + secret)
        ):
            return DENIED
        icloud.identity(config)
        policy = config.get("upload_policy", "single")
        bases = [v for k, v in headers.items() if k.lower() == "x-snapshot-revision"]
        if policy == "revision":
            if body and (
                len(bases) != 1 or not re.fullmatch(r"empty|[0-9a-f]{64}", bases[0])
            ):
                return CONFLICT
            if not body and bases:
                return DENIED
        elif policy != "single" or bases or not body:
            return DENIED
        path = Path(config["path"])
        # Lock a stable inode across atomic file replacement and reader processes.
        directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(directory, fcntl.LOCK_EX)
            return _store(config, path, body, bases)
        finally:
            os.close(directory)
    except (KeyError, OSError, TypeError, ValueError, OverflowError, RecursionError):
        return DENIED


def _store(config, path, body, bases):
    previous = None
    revision = b"empty"
    if path.exists():
        with path.open("rb") as file:
            raw = file.read(icloud.MAX_BYTES + 33)
        if len(raw) > icloud.MAX_BYTES + 32:
            return DENIED
        previous = unseal(raw, key(config), icloud.upload_aad(config))
        # The encrypted envelope includes a fresh nonce even for recurring content.
        revision = hashlib.sha256(raw).hexdigest().encode()
    if not body:
        return (
            200,
            b'{"revision":"'
            + revision
            + b'","snapshot":'
            + (previous or b"null")
            + b"}",
            False,
        )
    if body == previous and bases:
        return 202, revision, False
    if bases and bases[0] != revision.decode():
        return CONFLICT
    data = json.loads(body.decode())
    fields = {"kind", "calendars", "created", "complete"}
    if data["complete"] is True:
        fields.add("items")
    elif data["complete"] is not False:
        return DENIED
    created = data["created"]
    calendars = [] if config["kind"] == "notes" else sorted(config["calendars"])
    if (
        set(data) != fields
        or data["kind"] != config["kind"]
        or data["calendars"] != calendars
        or type(created) not in (int, float)
        or not 0 <= time.time() - created <= 900
    ):
        return DENIED
    if body == previous:
        return 202, b"", True
    if previous and not bases and created <= json.loads(previous)["created"]:
        return DENIED
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        try:
            raw = seal(body, key(config), icloud.upload_aad(config))
            out.write(raw)
            out.flush()
            if data["complete"]:
                rows = icloud.fetch(dict(config, path=out.name), None)
                if any(
                    len(row["id"].encode()) > 4096 or len(row["title"].encode()) > 65536
                    for row in rows
                ):
                    return DENIED
            os.fsync(out.fileno())
            os.replace(out.name, path)
            return 202, hashlib.sha256(raw).hexdigest().encode() if bases else b"", True
        finally:
            Path(out.name).unlink(missing_ok=True)
