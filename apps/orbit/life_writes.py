"""Explicit, single-attempt calendar and task writes."""

import base64
import datetime as dt
import hashlib
import http.client
import json
import os
import re
import socket
import urllib.error
import urllib.parse
import urllib.request


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def _text(value, name):
    if (
        not isinstance(value, str)
        or not value.strip()
        or any(ord(c) < 32 or ord(c) == 127 for c in value)
    ):
        raise ValueError("invalid " + name)
    return value


def _segment(value, name):
    value = _text(value, name)
    if value in (".", ".."):
        raise ValueError("invalid " + name)
    return urllib.parse.quote(value, safe="")


def _collection_path(value):
    return "/".join(
        _segment(part, "collection path")
        for part in _text(value, "collection path").strip("/").split("/")
    )


def validate(target, action):
    if not isinstance(target, dict) or not isinstance(action, dict):
        raise TypeError("target and action must be objects")
    provider = target.get("provider")
    kind, verb = action.get("kind"), action.get("verb")
    if (
        provider not in ("google", "graph", "icloud")
        or kind not in ("event", "task")
        or verb not in ("create", "update", "cancel", "complete")
    ):
        raise ValueError("unsupported provider, kind or verb")
    if kind == "event" and verb == "complete":
        raise ValueError("events cannot be completed")
    collection = target.get("calendar_id" if kind == "event" else "list_id")
    if provider == "icloud":
        _collection_path(collection)
        if not re.fullmatch(r"p[0-9]+-caldav\.icloud\.com", target.get("host", "")):
            raise ValueError("invalid iCloud host")
    else:
        _segment(collection, "collection ID")
    if provider == "icloud" or "oauth" not in target:
        _text(
            target.get("token_env" if provider != "icloud" else "username_env"),
            "credential environment variable",
        )
    if provider == "icloud":
        _text(target.get("password_env"), "credential environment variable")
    if verb != "create":
        _segment(action.get("remote_id"), "remote ID")
    if provider == "icloud" and verb != "create":
        etag = _text(action.get("etag"), "etag")
        if not re.fullmatch(r'"[^"\x00-\x20\x7f]*"', etag):
            raise ValueError("iCloud mutations require a strong ETag")
    if "etag" in action:
        _text(action["etag"], "etag")
    if verb in ("create", "update"):
        _text(action.get("title"), "title")
        start, end = action.get("start"), action.get("end")
        for value in (start, end):
            if value is not None and (
                isinstance(value, bool)
                or not isinstance(value, (int, float))
                or (isinstance(value, float) and not value.is_integer())
            ):
                raise ValueError("invalid timestamp")
            if value is not None:
                try:
                    dt.datetime.fromtimestamp(value, dt.UTC)
                except (OverflowError, OSError, ValueError):
                    raise ValueError("invalid timestamp") from None
        if kind == "event" and (start is None or end is None or end <= start):
            raise ValueError("events require start and end")


def _time(value):
    return (
        dt.datetime.fromtimestamp(value, dt.UTC)
        .isoformat(timespec="seconds")
        .replace("+00:00", "Z")
    )


def _ical_time(value):
    return dt.datetime.fromtimestamp(value, dt.UTC).strftime("%Y%m%dT%H%M%SZ")


def _ical_escape(value):
    return (
        value.replace("\\", "\\\\")
        .replace(";", "\\;")
        .replace(",", "\\,")
        .replace("\n", "\\n")
    )


def _update_ical(data, action):
    from icalendar import Calendar

    try:
        calendar = Calendar.from_ical(data)
        if calendar.name != "VCALENDAR" or calendar.errors:
            raise ValueError("invalid calendar")
        components = [c for c in calendar.subcomponents if c.name != "VTIMEZONE"]
        expected = "VEVENT" if action["kind"] == "event" else "VTODO"
        if len(components) != 1 or components[0].name != expected:
            raise ValueError("unsupported calendar components")
        component = components[0]
        if any(c.name != "VALARM" for c in component.subcomponents):
            raise ValueError("unsupported nested component")
        if any(c.errors for c in calendar.walk()):
            raise ValueError("invalid calendar component")
        if any(
            key in component
            for key in ("RRULE", "RDATE", "EXDATE", "EXRULE", "RECURRENCE-ID")
        ):
            raise ValueError("recurring resources are unsupported")
        if not component.get("UID") or any(
            isinstance(value, list) for _, value in component.items()
        ):
            raise ValueError("unsupported calendar properties")
        if action["kind"] == "event" and (
            "DURATION" in component
            or any(
                key not in component
                or not isinstance(component.decoded(key), dt.datetime)
                for key in ("DTSTART", "DTEND")
            )
        ):
            raise ValueError("unsupported event dates")
        if action["verb"] == "complete":
            component["STATUS"] = "COMPLETED"
            component["PERCENT-COMPLETE"] = 100
            component.pop("COMPLETED", None)
            component.add("COMPLETED", dt.datetime.now(dt.UTC))
        else:
            component.pop("SUMMARY", None)
            component.add("SUMMARY", action["title"])
            for key, timestamp in (
                (
                    ("DTSTART" if action["kind"] == "event" else "DUE"),
                    action.get("start"),
                ),
                ("DTEND", action.get("end") if action["kind"] == "event" else None),
            ):
                if timestamp is not None:
                    component.pop(key, None)
                    component.add(key, dt.datetime.fromtimestamp(timestamp, dt.UTC))
        return calendar.to_ical()
    except (ValueError, TypeError, KeyError, UnicodeError, AttributeError) as exc:
        raise ValueError("unsupported or invalid iCalendar resource") from exc


class WriteNotStarted(ValueError):
    """No mutating provider request was attempted."""


class StaleCalendarWrite(ValueError):
    """The approved revision no longer matches. Obtain a new approval."""


def _open(opener, request):
    try:
        return opener.open(request, timeout=30)
    except urllib.error.HTTPError as exc:
        if request.has_header("If-match") and exc.code in {404, 410, 412}:
            exc.close()
            raise StaleCalendarWrite("Calendar revision no longer available") from exc
        raise
    except urllib.error.URLError as exc:
        # Redirects are disabled. DNS failure and a refused connection
        # precede delivery. Resets and timeouts remain indeterminate.
        if isinstance(exc.reason, (socket.gaierror, ConnectionRefusedError)):
            raise WriteNotStarted("Calendar provider connection unavailable") from exc
        raise


def event_destination(target):
    """List selection affects task writes only. Keep account and provider scope."""
    destination = {key: value for key, value in target.items() if key != "list_id"}
    if target.get("provider") == "icloud":
        destination["calendar_id"] = _collection_path(target["calendar_id"])
    return destination


def _prepare(target, action, operation_id):
    validate(target, action)
    _text(operation_id, "operation ID")
    provider, kind, verb = target["provider"], action["kind"], action["verb"]
    collection_id = target["calendar_id" if kind == "event" else "list_id"]
    collection = (
        _collection_path(collection_id)
        if provider == "icloud"
        else _segment(collection_id, "collection ID")
    )
    remote = _segment(action["remote_id"], "remote ID") if verb != "create" else None
    headers = {}
    body = None
    if provider == "icloud":
        username = os.environ[target["username_env"]]
        password = os.environ[target["password_env"]]
        _text(username, "username")
        _text(password, "password")
        headers["Authorization"] = (
            "Basic " + base64.b64encode((username + ":" + password).encode()).decode()
        )
        # Collection paths are encoded under the fixed origin.
        remote = remote or hashlib.sha256(operation_id.encode()).hexdigest() + ".ics"
        url = "https://" + target["host"] + "/" + collection + "/" + remote
        method = "DELETE" if verb == "cancel" else "PUT"
        if verb == "create":
            component = "VEVENT" if kind == "event" else "VTODO"
            lines = [
                "BEGIN:VCALENDAR",
                "VERSION:2.0",
                "PRODID:-//Life Writes//EN",
                "BEGIN:" + component,
                "UID:" + hashlib.sha256(operation_id.encode()).hexdigest(),
                "DTSTAMP:" + _ical_time(dt.datetime.now(dt.UTC).timestamp()),
                "SUMMARY:" + _ical_escape(action["title"]),
            ]
            if action.get("start") is not None:
                lines.append(
                    ("DTSTART:" if kind == "event" else "DUE:")
                    + _ical_time(action["start"])
                )
            if kind == "event":
                lines.append("DTEND:" + _ical_time(action["end"]))
            lines += ["END:" + component, "END:VCALENDAR", ""]
            body = "\r\n".join(lines).encode()
            headers.update(
                {"Content-Type": "text/calendar; charset=utf-8", "If-None-Match": "*"}
            )
        else:
            headers["If-Match"] = action["etag"]
            if verb in ("update", "complete"):
                request = urllib.request.Request(url, headers=headers, method="GET")
                with _open(
                    urllib.request.build_opener(_NoRedirect), request
                ) as response:
                    if response.headers.get("ETag") != action["etag"]:
                        raise StaleCalendarWrite("Calendar revision changed")
                    data = response.read(1024 * 1024 + 1)
                    if not 200 <= response.status < 300 or len(data) > 1024 * 1024:
                        raise ValueError("invalid or changed iCloud resource")
                body = _update_ical(data, action)
                headers["Content-Type"] = "text/calendar; charset=utf-8"
    else:
        if "oauth" in target:
            import oauth

            token = oauth.access_token(
                dict(target, adapter="drive" if provider == "google" else "graph")
            )
        else:
            token = os.environ[target["token_env"]]
        token = _text(token, "token")
        if not token.isascii() or any(ord(c) <= 32 for c in token):
            raise ValueError("invalid token")
        headers["Authorization"] = "Bearer " + token
        if provider == "google":
            url = (
                "https://www.googleapis.com/calendar/v3/calendars/"
                + collection
                + "/events"
                if kind == "event"
                else "https://tasks.googleapis.com/tasks/v1/lists/"
                + collection
                + "/tasks"
            )
        else:
            url = (
                "https://graph.microsoft.com/v1.0/me/calendars/"
                + collection
                + "/events"
                if kind == "event"
                else "https://graph.microsoft.com/v1.0/me/todo/lists/"
                + collection
                + "/tasks"
            )
        if remote:
            url += "/" + remote
        method = (
            "POST" if verb == "create" else "DELETE" if verb == "cancel" else "PATCH"
        )
        if action.get("etag"):
            headers["If-Match"] = action["etag"]
        if method != "DELETE":
            if verb == "complete":
                payload = {"status": "completed"}
            elif provider == "google" and kind == "event":
                payload = {
                    "summary": action["title"],
                    "start": {"dateTime": _time(action["start"])},
                    "end": {"dateTime": _time(action["end"])},
                }
            elif provider == "google":
                payload = {"title": action["title"]}
                if action.get("start") is not None:
                    payload["due"] = _time(action["start"])
            elif kind == "event":
                payload = {
                    "subject": action["title"],
                    "start": {"dateTime": _time(action["start"]), "timeZone": "UTC"},
                    "end": {"dateTime": _time(action["end"]), "timeZone": "UTC"},
                }
            else:
                payload = {"title": action["title"]}
                if action.get("start") is not None:
                    payload["dueDateTime"] = {
                        "dateTime": _time(action["start"]),
                        "timeZone": "UTC",
                    }
            body = json.dumps(payload).encode()
            headers["Content-Type"] = "application/json"
    request = urllib.request.Request(url, data=body, headers=headers, method=method)
    return request, remote


def send(target, action, operation_id):
    try:
        request, remote = _prepare(target, action, operation_id)
        opener = urllib.request.build_opener(_NoRedirect)
    except StaleCalendarWrite:
        raise
    except (
        http.client.HTTPException,
        KeyError,
        ValueError,
        OSError,
        RuntimeError,
        TypeError,
        OverflowError,
    ) as exc:
        raise WriteNotStarted("Calendar request preparation failed") from exc
    provider, kind, verb = target["provider"], action["kind"], action["verb"]
    with _open(opener, request) as response:
        data = response.read(1024 * 1024 + 1)
        if len(data) > 1024 * 1024 or not 200 <= response.status < 300:
            raise ValueError("invalid write response")
        result = json.loads(data) if data and provider != "icloud" else {}
        if not isinstance(result, dict):
            raise TypeError("invalid write response")
        returned_id = result.get("id") or (
            urllib.parse.unquote(remote) if remote else None
        )
        if not returned_id:
            raise ValueError("write response missing ID")
        return {
            "provider": provider,
            "kind": kind,
            "verb": verb,
            "operation_id": operation_id,
            "remote_id": returned_id,
            "etag": response.headers.get("ETag")
            or result.get("etag")
            or result.get("@odata.etag"),
        }
