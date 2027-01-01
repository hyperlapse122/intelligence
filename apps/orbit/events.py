"""Authenticate provider notifications. Only a wake flag reaches the reader."""

import hmac
import json
import os
import time
from urllib.parse import parse_qs

DENIED = (403, b"", False)
IGNORED = (200, b"", False)
WAKE = (200, b"", True)


def _matches(value, expected):
    return (
        isinstance(value, str)
        and value.isascii()
        and hmac.compare_digest(value, expected)
    )


def _field(record, key):
    return record.get(key) if isinstance(record, dict) else None


def _graph(events, secret, query, body):
    if query:
        tokens = parse_qs(query, keep_blank_values=True, max_num_fields=1).get(
            "validationToken"
        )
        if tokens and tokens[0]:
            return 200, tokens[0].encode(), False
        return DENIED
    subscription = events.get("subscription_id")
    notices = _field(json.loads(body), "value")
    if not subscription or not isinstance(notices, list) or not notices:
        return DENIED
    for notice in notices:
        if _field(notice, "subscriptionId") != subscription or not _matches(
            _field(notice, "clientState"), secret
        ):
            return DENIED
    return WAKE


def _slack(config, secret, headers, body):
    timestamp = headers.get("x-slack-request-timestamp", "")
    if (
        not timestamp.isascii()
        or not timestamp.isdigit()
        or abs(time.time() - int(timestamp)) > 300
    ):
        return DENIED
    signed = b"v0:" + timestamp.encode() + b":" + body
    signature = "v0=" + hmac.digest(secret.encode(), signed, "sha256").hex()
    if not _matches(headers.get("x-slack-signature"), signature):
        return DENIED
    payload = json.loads(body)
    if _field(payload, "type") == "url_verification":
        challenge = payload.get("challenge")
        if isinstance(challenge, str) and challenge:
            return 200, challenge.encode(), False
        return DENIED
    if _field(payload, "type") != "event_callback":
        return IGNORED
    channel = _field(payload.get("event"), "channel")
    return WAKE if channel and channel == config.get("channel") else IGNORED


def handle(config, path, headers, body: bytes) -> tuple[int, bytes, bool]:
    """Return HTTP status, plain text response and whether to refresh the source."""
    route, _, query = path.partition("?")
    events = config.get("events")
    if route != "/events" or not isinstance(events, dict):
        return 404, b"", False
    secret = os.environ.get(config.get("event_secret_env", ""), "")
    if not secret.isascii() or len(secret) < 32:
        return DENIED
    provider = events.get("provider")
    fields = {name.lower(): value for name, value in headers.items()}
    try:
        if provider == "graph":
            return _graph(events, secret, query, body)
        if provider == "google":
            channel = events.get("channel_id")
            if (
                channel
                and fields.get("x-goog-channel-id") == channel
                and _matches(fields.get("x-goog-channel-token"), secret)
            ):
                return WAKE
        if provider == "slack":
            return _slack(config, secret, fields, body)
        if provider == "github":
            signature = "sha256=" + hmac.digest(secret.encode(), body, "sha256").hex()
            if _matches(fields.get("x-hub-signature-256"), signature):
                repository = _field(_field(json.loads(body), "repository"), "full_name")
                expected = config.get("repository")
                if (
                    expected
                    and isinstance(repository, str)
                    and repository.lower() == expected.lower()
                ):
                    return WAKE
        if provider == "gitlab" and _matches(fields.get("x-gitlab-token"), secret):
            project = _field(_field(json.loads(body), "project"), "path_with_namespace")
            if project and project == config.get("project"):
                return WAKE
    except (ValueError, RecursionError):
        return 400, b"", False
    return DENIED
