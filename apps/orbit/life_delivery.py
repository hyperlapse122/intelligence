"""One scheduler tick. Run under the operator's timer, once per minute."""

import http.client
import json
import os
import re
import socket
import subprocess
import sys
from datetime import datetime
from pathlib import Path
from urllib.error import URLError
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

import life_policy
import life_store
import psycopg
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


def _request(config, delivery_id, payload):
    url = config["url"]
    parts = urlsplit(url)
    if (
        parts.scheme != "https"
        or not parts.hostname
        or parts.port == 0
        or not url.isascii()
        or not url.isprintable()
        or " " in url
        or parts.username is not None
        or parts.fragment
    ):
        raise ValueError("Expected a private HTTPS notification endpoint")
    token = os.environ[config["token_env"]]
    if not token.strip() or not token.isascii() or not token.isprintable():
        raise ValueError("Invalid notification token")
    return Request(
        url,
        data=json.dumps(payload, ensure_ascii=False).encode(),
        headers={
            "Content-Type": "application/json",
            "Idempotency-Key": delivery_id,
            "Authorization": "Bearer " + token,
        },
    )


def deliver(req):
    with build_opener(NoRedirect()).open(req, timeout=20) as response:
        if not 200 <= response.status < 300:
            raise ValueError("Notification not accepted")


def _send(app, key, payload):
    app.require("notify", "read")
    dest = app.config["notification"]
    if dest["owner"] != "person:" + app.person:
        raise PermissionError("Wrong notification owner")
    with life_store.edit(app.config) as state:
        if key in state["jobs"] and state["jobs"][key]["status"] != "not_sent":
            return False
        # Local configuration errors cannot have reached the recipient.
        req = _request(dest, digest([app.person, key]), payload)
        state["receipts"].pop(key, None)
        state["jobs"][key] = {"status": "unknown"}
    try:
        deliver(req)
    except OSError as exc:
        # A timeout or reset may follow acceptance. Only retry a failed
        # connection setup, or a delivery reconciled as never received.
        reason = exc.reason if isinstance(exc, URLError) else exc
        if isinstance(reason, (ConnectionRefusedError, socket.gaierror)):
            with life_store.edit(app.config) as state:
                job = state["jobs"][key]
                if job["status"] == "unknown":
                    job["status"] = "not_sent"
        raise
    with life_store.edit(app.config) as state:
        if state["jobs"][key]["status"] != "unknown":
            raise ValueError("Already reconciled")
        state["jobs"][key]["status"] = "sent"
    return True


def tick(app, local):
    personal = app.enabled
    schedule = app.config.get("schedule", {})
    errors = {}
    sent = []

    def attempt(name, fn):
        try:
            if fn():
                sent.append(name)
        except FAILURES as error:
            errors[name] = type(error).__name__

    # Each runner checks schedule and goals again against the stored scope.
    run_workflows = {"schedule", "goals"} <= personal
    if not run_workflows:
        for team in life_policy.member_teams(app.config):
            try:
                if {"schedule", "goals"} <= life_policy.enabled(app.config, team):
                    run_workflows = True
                    break
            except PermissionError:
                continue
    if run_workflows:
        import autonomy
        import goals

        attempt("goals", lambda: goals.tick(app))
        attempt("autonomy", lambda: autonomy.tick(app))
    if "schedule" not in personal:
        if not run_workflows:
            raise PermissionError("Feature disabled")
        return {"sent": sent, "errors": errors}

    with life_store.edit(app.config) as state:
        ready = []
        for key, job in state["jobs"].items():
            if not key.startswith("write:") or job["status"] != "ready":
                continue
            # Pre-upgrade approvals may have fractions that the provider
            # cannot serialize. No network attempt has started in ready.
            action = job["review"]["action"]
            if "external" in app.enabled and any(
                isinstance(value, float) and not value.is_integer()
                for value in (action.get("start"), action.get("end"))
            ):
                job["status"] = "not_sent"
                errors[key] = "SubsecondTimestamp"
                continue
            ready.append(key.removeprefix("write:"))
        existing = {k for k, v in state["jobs"].items() if v["status"] != "not_sent"}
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
                now = int(local.timestamp())
                earliest = now - 3599

                with app.read_projection(agenda=True) as state:
                    due = {}
                    times = [now]
                    if (
                        datetime.fromtimestamp(earliest, local.tzinfo).date()
                        != local.date()
                    ):
                        times.append(earliest)
                    for at in times:
                        for report, failure in app.agenda_reports(
                            state if at == now else dict(state), as_of=at
                        ):
                            if failure:
                                errors["due_feeds"] = failure
                            for row in report["agenda"] + (
                                report["overdue"] if at == now else []
                            ):
                                if earliest <= row["start"] <= now:
                                    key = "due:" + digest([row["origin"], row["start"]])
                                    due[key] = row
                for key, row in due.items():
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
