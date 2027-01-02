"""One process per trusted source. A local notification triggers an immediate full read."""

import fcntl
import hmac
import http.client
import http.server
import importlib
import json
import os
import re
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

from sealed import encode_feed, feed_lock, key, read_feed


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def client(origin, token):
    base = urllib.parse.urlsplit(origin)
    if (
        base.scheme != "https"
        or not base.hostname
        or base.username is not None
        or base.path not in ("", "/")
        or base.query
        or base.fragment
    ):
        raise ValueError("invalid origin")
    if (
        not token
        or not token.isascii()
        or any(ord(c) <= 32 or ord(c) >= 127 for c in token)
    ):
        raise ValueError("invalid token")
    opener = urllib.request.build_opener(NoRedirect)

    def get(url, *, headers=None, raw=False):
        target = urllib.parse.urlsplit(url)
        if (target.scheme, target.netloc) != (
            base.scheme,
            base.netloc,
        ) or target.fragment:
            raise ValueError("unexpected origin")
        req = urllib.request.Request(url, headers=headers or {})
        req.add_header("Authorization", "Bearer " + token)
        with opener.open(req, timeout=30) as response:
            data = response.read(8 * 1024 * 1024 + 1)
            if response.status != 200 or len(data) > 8 * 1024 * 1024:
                raise ValueError("incomplete response")
        return data if raw else json.loads(data)

    return get


def write(path, payload):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        try:
            out.write(payload)
            out.flush()
            os.fsync(out.fileno())
            with feed_lock(path.parent, publish=True):
                os.replace(out.name, path)
        finally:
            Path(out.name).unlink(missing_ok=True)


def authorized_client(config, origin):
    if "oauth" not in config:
        token = (
            Path(config["token_file"]).read_text().strip()
            if "token_file" in config
            else os.environ[config["token_env"]]
        )
        return client(origin, token)
    import oauth

    current = client(origin, oauth.access_token(config))

    def get(url, **kwargs):
        nonlocal current
        try:
            data = current(url, **kwargs)
        except urllib.error.HTTPError as error:
            if error.code != 401:
                raise
            error.close()
        else:
            if not (
                config.get("provider") == "slack"
                and isinstance(data, dict)
                and data.get("error") in ("token_expired", "invalid_auth")
            ):
                return data
        current = client(origin, oauth.access_token(config, force=True))
        return current(url, **kwargs)

    return get


def audience(config, get, items):
    if "principals" in config:
        import permissions

        acl = permissions.readers(config, get, items)
    elif (
        config["adapter"] == "drive"
        and config.get("service", "drive") == "drive"
        or config["adapter"] == "graph"
        and config.get("resource") == "files"
    ):
        raise ValueError("A file principal map is required")
    else:
        default = (
            [config["owner"].split(":", 1)[1]]
            if config["owner"].startswith("person:")
            else []
        )
        allowed = config.get("readers", default)
        acl = {item: allowed for item in items}
    if "acl_file" in config:
        policy = json.loads(Path(config["acl_file"]).read_bytes())
        if not isinstance(policy, dict):
            raise ValueError("Invalid document policy")
        for item in items:
            acl[item] = sorted(
                set(person_ids(acl[item])) & set(person_ids(policy.get(item, [])))
            )
    return {item: sorted(set(person_ids(acl[item]))) for item in items}


def person_ids(ids):
    if not isinstance(ids, list) or any(
        not isinstance(p, str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", p)
        for p in ids
    ):
        raise ValueError("Invalid reader IDs")
    return ids


def refresh(config, path, adapter):
    if "postgres_env" in config:
        import postgres_store
        import psycopg

        try:
            with postgres_store.writer(config) as store:
                publish(config, path, adapter, store)
        except psycopg.Error:
            raise ValueError("PostgreSQL sync failed") from None
    else:
        publish(config, path, adapter, None)


def publish(config, path, adapter, store):
    source, owner = config["source"], config["owner"]
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", source) or not re.fullmatch(
        r"(person|team):[A-Za-z0-9_-]{1,64}", owner
    ):
        raise ValueError("invalid binding")
    if config["adapter"] in ("icloud", "apple_notes") and not owner.startswith(
        "person:"
    ):
        raise ValueError("Apple sources require a personal owner")
    identity = json.dumps(
        [config["adapter"], adapter.identity(config), config.get("acl_file")],
        separators=(",", ":"),
    )
    binding = {"source": source, "owner": owner, "identity": identity}
    local = read_feed(config, path) if path.exists() else None
    old = store.load() if store is not None else local
    for previous in (local, old):
        if previous is not None and (
            not isinstance(previous, dict)
            or any(previous.get(k) != v for k, v in binding.items())
            or type(previous.get("generation")) is not int
            or not 0 < previous["generation"] < 2**64
            or not isinstance(previous.get("items"), dict)
        ):
            raise ValueError("source changed")
    if (
        local
        and store is not None
        and (not old or local["generation"] > old["generation"])
    ):
        raise ValueError("Restore the authoritative database before publishing")
    origin = adapter.origin(config)
    get = authorized_client(config, origin) if origin else None
    expires = None
    cursor = None
    if config.get("incremental"):
        import delta

        changed, cursor = delta.sync(
            config,
            get,
            dict(old["items"]) if old else {},
            old.get("cursor") if old else None,
        )
        rows = list(changed.values())
    elif config["adapter"] == "icloud" and config["kind"] in ("calendar", "reminders"):
        rows, expires = adapter.fetch_with_expiry(config)
    else:
        rows = adapter.fetch(config, get)
    if not isinstance(rows, list) or len(rows) > 100_000:
        raise ValueError("incomplete batch")
    items = {}
    for row in rows:
        item = {k: row[k] for k in ("id", "title", "text", "citation")}
        if (
            any(not isinstance(v, str) for v in item.values())
            or not item["id"]
            or item["id"] in items
            or not item["citation"]
        ):
            raise ValueError("invalid item")
        if any(
            len(item[k].encode()) > n
            for k, n in zip(item, (4096, 65536, 4194304, 8192))
        ):
            raise ValueError("oversize item")
        if "window" in row:
            window = row["window"]
            if (
                not isinstance(window, list)
                or len(window) != 2
                or any(type(value) is not int for value in window)
                or not 0 <= window[0] < window[1] <= 253402300799
            ):
                raise ValueError("invalid event window")
            item["window"] = window
        items[item["id"]] = item
    readers = audience(config, get, items)
    generation = old["generation"] if old else 0
    if not old or old["items"] != items or old["readers"] != readers:
        generation += 1
    deadline = int(time.time()) + config["interval"] * 2
    payload = dict(
        **binding,
        generation=generation,
        items=items,
        readers=readers,
        cursor=cursor,
        expires=deadline if expires is None else min(deadline, expires),
    )
    encoded = encode_feed(config, payload)
    if store is not None:
        store.save(payload)
    write(path, encoded)


def listener(port, secret, wake, config):
    if len(secret) < 32 or not secret.isascii():
        raise ValueError("invalid event secret")

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            upload = self.path == "/snapshot"
            if upload or self.path.partition("?")[0] == "/events":
                self.connection.settimeout(10)
                length = self.headers.get("Content-Length", "0")
                if (
                    not length.isdecimal()
                    or len(length) > 7
                    or int(length) > (8388608 if upload else 1048576)
                    or "Transfer-Encoding" in self.headers
                ):
                    self.send_error(400)
                    return
                body = self.rfile.read(int(length))
                if len(body) != int(length):
                    self.send_error(400)
                    return
                if upload:
                    from upload import handle

                    status, response, changed = handle(config, self.headers, body)
                else:
                    import events

                    status, response, changed = events.handle(
                        config, self.path, self.headers, body
                    )
                if changed:
                    wake.set()
                self.send_response(status)
                self.send_header("Cache-Control", "no-store")
                self.send_header(
                    "Content-Type",
                    "application/json"
                    if upload and status == 200
                    else "text/plain; charset=utf-8",
                )
                self.send_header("Content-Length", str(len(response)))
                self.end_headers()
                self.wfile.write(response)
                return
            auth = self.headers.get("Authorization", "").encode()
            if self.path != "/refresh" or not hmac.compare_digest(
                auth, ("Bearer " + secret).encode()
            ):
                self.send_error(403)
                return
            wake.set()
            self.send_response(202)
            self.end_headers()

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def expire_checkpoint(config, path):
    try:
        if path.exists():
            previous = read_feed(config, path)
            if previous["expires"] != 0:
                previous["expires"] = 0
                write(path, encode_feed(config, previous))
    except (OSError, ValueError, KeyError, TypeError):
        print(
            "Unreadable checkpoint, retaining for recovery",
            file=sys.stderr,
            flush=True,
        )


def main(config, path):
    with path.with_suffix(path.suffix + ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        try:
            run(config, path)
        except (ValueError, KeyError, TypeError, OSError, ImportError, OverflowError):
            expire_checkpoint(config, path)
            raise


def run(config, path):
    if config["adapter"] not in {
        "apple_notes",
        "graph",
        "drive",
        "icloud",
        "collaboration",
        "documents",
    }:
        raise ValueError("unknown adapter")
    key(config)
    adapter = importlib.import_module(config["adapter"])
    interval = config["interval"]
    if type(interval) is not int or not 1 <= interval <= 86400:
        raise ValueError("invalid interval")
    wake = threading.Event()
    if (
        config["adapter"] == "icloud"
        and config.get("kind") == "mail"
        and config["owner"].startswith("person:")
        and hasattr(adapter.imaplib.IMAP4, "idle")
    ):
        threading.Thread(
            target=adapter.watch_mail, args=(config, wake), daemon=True
        ).start()
    server = None
    while True:
        wake.clear()
        if "event_port" in config and server is None:
            try:
                server = listener(
                    config["event_port"],
                    os.environ[config["event_secret_env"]],
                    wake,
                    config,
                )
            except OSError as error:
                print(
                    "Listener unavailable, polling",
                    error.errno,
                    file=sys.stderr,
                    flush=True,
                )
        try:
            refresh(config, path, adapter)
        except (
            OSError,
            ValueError,
            TypeError,
            KeyError,
            EOFError,
            RuntimeError,
            http.client.HTTPException,
            OverflowError,
        ) as error:
            expire_checkpoint(config, path)
            print("Refresh failed", type(error).__name__, file=sys.stderr, flush=True)
        wake.wait(interval)


if __name__ == "__main__":
    main(json.loads(Path(sys.argv[1]).read_bytes()), Path(sys.argv[2]))
