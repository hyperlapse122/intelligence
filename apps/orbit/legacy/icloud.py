"""Read a complete iCloud Mail folder or an atomic snapshot from the iOS host."""

import imaplib
import json
import os
import re
import ssl
import time
from email import policy
from email.parser import BytesParser
from html.parser import HTMLParser
from pathlib import Path

from sealed import key, unseal

HOST = "imap.mail.me.com"
MAX_BYTES = 8 * 1024 * 1024


def origin(config):
    return ""


def _required(config, key):
    value = config.get(key)
    if not isinstance(value, str) or not value.strip() or not value.isprintable():
        raise ValueError(f"invalid iCloud {key}")
    return value


def identity(config):
    kind = _required(config, "kind")
    if kind == "mail":
        username = _required(config, "username")
        mailbox = _required(config, "mailbox")
        if (
            not username.isascii()
            or not mailbox.isascii()
            or re.search(r'["\\]', mailbox)
        ):
            raise ValueError(
                "use an ASCII login and an IMAP wire-format mailbox without quotes or backslashes"
            )
        return json.dumps([HOST, username, mailbox])
    if kind in ("calendar", "reminders", "notes"):
        path = Path(_required(config, "path"))
        if path.is_absolute():
            if kind == "notes":
                return json.dumps([kind, str(path)])
            ids = config.get("calendars")
            if (
                isinstance(ids, list)
                and ids
                and all(isinstance(i, str) and i for i in ids)
                and len(set(ids)) == len(ids)
            ):
                return json.dumps([kind, str(path), sorted(ids)])
    raise ValueError("invalid iCloud kind or snapshot path")


class _HTMLText(HTMLParser):
    def __init__(self):
        super().__init__()
        self.parts = []
        self.hidden = False

    def handle_starttag(self, tag, attrs):
        if tag in ("script", "style"):
            self.hidden = True

    def handle_endtag(self, tag):
        if tag in ("script", "style"):
            self.hidden = False

    def handle_data(self, data):
        if not self.hidden:
            self.parts.append(data)


def _message(data):
    message = BytesParser(policy=policy.default).parsebytes(data)
    body = message.get_body(preferencelist=("plain", "html"))
    text = body.get_content(errors="strict") if body else ""
    if body and body.get_content_type() == "text/html":
        html = _HTMLText()
        html.feed(text)
        html.close()
        text = " ".join(html.parts)
    if message.defects or (body and body.defects):
        raise ValueError("malformed mail")
    headers = [
        f"{name}: {message[name]}" for name in ("From", "To", "Date") if message[name]
    ]
    return str(message["Subject"] or "").strip() or "No subject", "\n".join(
        headers + [text]
    )


def _ok(reply):
    status, data = reply
    if status != "OK" or not data:
        raise ValueError("iCloud Mail command failed")
    return data


def _uids(client):
    data = _ok(client.uid("SEARCH", None, "ALL"))
    if len(data) != 1 or not isinstance(data[0], bytes):
        raise ValueError("invalid mailbox search")
    uids = data[0].split()
    if (
        len(uids) > 1024
        or len(set(uids)) != len(uids)
        or any(not re.fullmatch(rb"[1-9][0-9]*", uid) for uid in uids)
    ):
        raise ValueError("invalid or oversized mailbox")
    return uids


def _mail(config):
    password = os.environ.get(_required(config, "token_env"))
    if not password:
        raise ValueError("missing iCloud Mail app-specific password")
    rows = []
    with imaplib.IMAP4_SSL(
        HOST, 993, ssl_context=ssl.create_default_context(), timeout=30
    ) as client:
        _ok(client.login(config["username"], password))
        count = _ok(client.select(f'"{config["mailbox"]}"', readonly=True))
        _, validity = client.response("UIDVALIDITY")
        if not validity or not validity[0] or not validity[0].isdigit():
            raise ValueError("missing UIDVALIDITY")
        uids = _uids(client)
        if count != [str(len(uids)).encode()]:
            raise ValueError("mailbox changed during search")
        for uid in uids:
            data = _ok(
                client.uid(
                    "FETCH", uid, f"(UID RFC822.SIZE BODY.PEEK[]<0.{MAX_BYTES}>)"
                )
            )
            parts = [part for part in data if isinstance(part, tuple)]
            if len(parts) != 1:
                raise ValueError("missing mail body")
            meta, raw = parts[0]
            # Servers may return UID and size after the body literal.
            meta = b" ".join(
                [meta] + [part for part in data if isinstance(part, bytes)]
            )
            if (
                re.findall(rb"\bUID (\d+)", meta, re.IGNORECASE) != [uid]
                or re.findall(rb"\bRFC822\.SIZE (\d+)", meta, re.IGNORECASE)
                != [str(len(raw)).encode()]
                or len(raw) > MAX_BYTES
            ):
                raise ValueError("incomplete or oversized mail")
            title, text = _message(raw)
            if len(text.encode()) > 65536 or len(title.encode()) > 65536:
                raise ValueError("oversized mail item")
            rows.append(
                {
                    "id": (validity[0] + b"-" + uid).decode(),
                    "title": title,
                    "text": text,
                }
            )
        if uids != _uids(client):
            raise ValueError("mailbox changed during fetch")
    return rows


def upload_aad(config):
    return b"upload:v1:" + config["source"].encode()


def read_snapshot(config):
    with open(config["path"], "rb") as file:
        raw = file.read(MAX_BYTES + 33)
    if len(raw) > MAX_BYTES + 32:
        raise ValueError("oversized iOS snapshot")
    return json.loads(unseal(raw, key(config), upload_aad(config)))


def _snapshot(config):
    data = read_snapshot(config)
    if (
        not isinstance(data, dict)
        or data.get("kind") != config["kind"]
        or not isinstance(data.get("items"), list)
        or data.get("complete") is not True
    ):
        raise ValueError("incomplete or mismatched iOS snapshot")
    if config["kind"] != "notes":
        created = data.get("created")
        if (
            data.get("calendars") != sorted(config["calendars"])
            or type(created) not in (int, float)
            or not 0 <= time.time() - created <= 900
        ):
            raise ValueError("stale or misbound EventKit snapshot")
    return data["items"], None if config["kind"] == "notes" else int(created) + 900


def fetch(config, get):
    return fetch_with_expiry(config)[0]


def fetch_with_expiry(config):
    """Bind EventKit rows and their deadline to one encrypted file revision."""
    identity(config)
    kind = config["kind"]
    try:
        rows, expires = (_mail(config), None) if kind == "mail" else _snapshot(config)
    except (imaplib.IMAP4.error, OSError, EOFError, LookupError, UnicodeError) as error:
        raise ValueError("iCloud read failed") from error
    seen = set()
    if len(rows) > 1024:
        raise ValueError("oversized iCloud collection")
    for row in rows:
        if not isinstance(row, dict) or set(row) != {"id", "title", "text"}:
            raise ValueError("invalid iCloud record")
        key = _required(row, "id")
        if (
            key in seen
            or not isinstance(row["title"], str)
            or not row["title"].strip()
            or not isinstance(row["text"], str)
            or len(row["text"].encode()) > 65536
        ):
            raise ValueError("invalid or duplicate iCloud record")
        seen.add(key)
        row["citation"] = f"icloud:{kind}:{key}"
        if kind == "calendar":
            from calendar_window import icloud

            event_window = icloud(row["text"])
            if event_window is not None:
                row["window"] = event_window
    return rows, expires


def watch_mail(config, wake):
    """Keep a read-only IDLE session separate from the complete mailbox reader."""
    import threading

    retry = threading.Event()
    identity(config)
    while True:
        try:
            with imaplib.IMAP4_SSL(
                HOST, 993, ssl_context=ssl.create_default_context(), timeout=30
            ) as client:
                _ok(client.login(config["username"], os.environ[config["token_env"]]))
                if b"IDLE" not in client.capabilities:
                    return
                _ok(client.select(f'"{config["mailbox"]}"', readonly=True))
                wake.set()
                while True:
                    with client.idle(duration=25 * 60) as changes:
                        for kind, _ in changes:
                            if kind in {"EXISTS", "EXPUNGE", "FETCH"}:
                                wake.set()
                            elif kind == "BYE":
                                raise EOFError
        except (imaplib.IMAP4.error, OSError, EOFError, ValueError, KeyError):
            retry.wait(max(30, min(config["interval"], 300)))
