"""One scheduler tick. Run under the operator's timer, once per minute."""

import http.client
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

import psycopg

import life_store
from life import Personal, digest

FAILURES = (
    OSError,
    ValueError,
    TypeError,
    KeyError,
    IndexError,
    RuntimeError,
    OverflowError,
    subprocess.SubprocessError,
    http.client.HTTPException,
    psycopg.Error,
)


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def deliver(config, delivery_id, payload):
    url = config["url"]
    parts = urlsplit(url)
    if (
        parts.scheme != "https"
        or not parts.hostname
        or parts.username is not None
        or parts.fragment
    ):
        raise ValueError("Expected a private HTTPS notification endpoint")
    req = Request(
        url,
        data=json.dumps(payload, ensure_ascii=False).encode(),
        headers={
            "Content-Type": "application/json",
            "Idempotency-Key": delivery_id,
            "Authorization": "Bearer " + os.environ[config["token_env"]],
        },
    )
    with build_opener(NoRedirect()).open(req, timeout=20) as response:
        if not 200 <= response.status < 300:
            raise ValueError("Notification not accepted")


def _send(app, key, payload):
    app.require("notify", "read")
    dest = app.config["notification"]
    if dest["owner"] != "person:" + app.person:
        raise PermissionError("Wrong notification owner")
    with life_store.edit(app.config) as state:
        if key in state["jobs"]:
            return False
        state["jobs"][key] = {"status": "unknown"}
    deliver(dest, digest([app.person, key]), payload)
    with life_store.edit(app.config) as state:
        if state["jobs"][key]["status"] != "unknown":
            raise ValueError("Already reconciled")
        state["jobs"][key]["status"] = "sent"
    return True


def tick(app, local):
    app.require("schedule")
    schedule = app.config.get("schedule", {})
    errors = {}
    sent = []

    def attempt(name, fn):
        try:
            if fn():
                sent.append(name)
        except FAILURES as error:
            errors[name] = type(error).__name__

    with life_store.edit(app.config) as state:
        ready = [
            k.removeprefix("write:")
            for k, v in state["jobs"].items()
            if k.startswith("write:") and v["status"] == "ready"
        ]
        existing = set(state["jobs"])
    if "goals" in app.enabled:
        import goals

        attempt("goals", lambda: goals.tick(app))
        import autonomy

        attempt("autonomy", lambda: autonomy.tick(app))
    if "external" in app.enabled:
        for operation in ready:
            attempt("write:" + operation, lambda op=operation: app.dispatch(op))
    if (
        "extract" in app.enabled
        and "read" in app.enabled
        and "extract_minutes" in schedule
    ):
        interval = schedule["extract_minutes"]
        if type(interval) is not int or interval < 1:
            raise ValueError("Invalid extraction interval")
        slot = int(local.timestamp()) // (interval * 60)

        def extract():
            with life_store.edit(app.config) as state:
                if state.get("last_extract", -1) >= slot:
                    return False
            app.extract()
            with life_store.edit(app.config) as state:
                state["last_extract"] = max(slot, state.get("last_extract", -1))
            return True

        attempt("extract", extract)
    if {"notify", "read"} <= app.enabled and "notification" in app.config:
        for period in ("daily", "weekly"):
            at = schedule.get(period)
            if at is None:
                continue
            if not isinstance(at, str) or not re.fullmatch(
                r"(?:[01]\d|2[0-3]):[0-5]\d", at
            ):
                raise ValueError("Expected HH:MM")
            if local.strftime("%H:%M") < at or (
                period == "weekly" and local.weekday() != schedule.get("weekday", 6)
            ):
                continue
            key = period + ":" + local.date().isoformat()
            if key not in existing:
                attempt(
                    key,
                    lambda k=key, p=period: _send(
                        app, k, {"kind": p, "report": app.report(p == "weekly")}
                    ),
                )
        if schedule.get("due"):

            def reminders():
                with life_store.edit(app.config) as state:
                    report = app._host(state, "report", weekly=False)
                for row in report["overdue"] + report["agenda"]:
                    if not 0 <= int(local.timestamp()) - row["start"] < 3600:
                        continue
                    key = "due:" + digest([row["origin"], row["start"]])
                    if key not in existing:
                        attempt(
                            key,
                            lambda k=key, r=row: _send(
                                app, k, {"kind": "due", "item": r}
                            ),
                        )

            attempt("due", reminders)
    if app.config.get("fcm") and {"notify", "read"} <= app.enabled:
        import android_push

        attempt("fcm", lambda: android_push.flush(app))
    if app.config.get("apns") and {"notify", "read"} <= app.enabled:
        import native_push

        attempt("apns", lambda: native_push.flush(app))
    return {"sent": sent, "errors": errors}


def main(path):
    config = json.loads(Path(path).read_bytes())
    app = Personal(config, "Bearer " + os.environ[config["token_env"]])
    result = app.tick()
    print(
        json.dumps(
            {
                "processed": len(result["sent"]),
                "errors": list(result["errors"].values()),
            }
        )
    )
    return int(bool(result["errors"]))


if __name__ == "__main__":
    try:
        status = main(sys.argv[1])
    except FAILURES as exc:
        print("Personal automation failed", type(exc).__name__, file=sys.stderr)
        status = 1
    sys.exit(status)
