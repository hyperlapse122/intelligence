"""Refresh a delegated OAuth grant shared by local readers."""

import fcntl
import http.client
import json
import os
import re
import tempfile
import time
from pathlib import Path
from urllib.parse import urlencode, urlsplit

from collaboration import _gitlab_base
from sealed import key, seal, unseal

SLACK_ENDPOINT = "https://slack.com/api/oauth.v2.access"


def _endpoint(config, oauth):
    adapter = config["adapter"]
    if adapter == "graph":
        tenant = oauth["tenant"]
        if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9.-]*", tenant):
            raise ValueError("invalid tenant")
        return f"https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"
    if adapter == "drive":
        return "https://oauth2.googleapis.com/token"
    if adapter == "collaboration":
        if config["provider"] == "gitlab":
            return _gitlab_base(config) + "/oauth/token"
        if config["provider"] == "slack":
            return SLACK_ENDPOINT
    raise ValueError("unsupported OAuth adapter")


def _token(value):
    if not isinstance(value, str) or not re.fullmatch(r"[!-~]+", value):
        raise ValueError("invalid OAuth credential")
    return value


def _exchange(endpoint, fields):
    url = urlsplit(endpoint)
    connection = http.client.HTTPSConnection(url.netloc, timeout=30)
    try:
        connection.request(
            "POST",
            url.path,
            urlencode(fields),
            {"Content-Type": "application/x-www-form-urlencoded"},
        )
        response = connection.getresponse()
        if response.status != 200:
            raise ValueError("OAuth request failed")
        raw = response.read(65537)
        if len(raw) > 65536:
            raise ValueError("oversized OAuth response")
        result = json.loads(raw)
    finally:
        connection.close()
    if not isinstance(result, dict) or "error" in result:
        raise ValueError("OAuth request failed")
    if endpoint == SLACK_ENDPOINT and result.get("ok") is not True:
        raise ValueError("Slack rejected refresh")
    lifetime = result["expires_in"]
    if type(lifetime) is not int or lifetime <= 0:
        raise ValueError("invalid OAuth lifetime")
    return {
        "access": _token(result["access_token"]),
        "refresh": _token(result.get("refresh_token", fields["refresh_token"])),
        "expires": int(time.time()) + lifetime,
    }


def _save(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        try:
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
            os.replace(out.name, path)
            directory = os.open(path.parent, os.O_DIRECTORY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        finally:
            Path(out.name).unlink(missing_ok=True)


def _access_token(config, force):
    oauth = config["oauth"]
    endpoint = _endpoint(config, oauth)
    client_id = _token(os.environ[oauth["client_id_env"]])
    cache = Path(oauth["cache_file"])
    secret = key(config)
    aad = json.dumps(
        [
            "oauth-v1",
            endpoint,
            client_id,
            config["owner"],
            oauth["refresh_token_env"],
            config.get("account"),
            config.get("workspace"),
        ]
    ).encode()
    # The lock inode stays put when the encrypted cache is replaced.
    with cache.with_name(cache.name + ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            data = cache.read_bytes()
        except FileNotFoundError:
            refresh = _token(os.environ[oauth["refresh_token_env"]])
        else:
            saved = json.loads(unseal(data, secret, aad))
            if not force and saved["expires"] > time.time() + 60:
                return _token(saved["access"])
            refresh = _token(saved["refresh"])
        fields = {
            "grant_type": "refresh_token",
            "client_id": client_id,
            "refresh_token": refresh,
        }
        if "client_secret_env" in oauth or endpoint == SLACK_ENDPOINT:
            fields["client_secret"] = _token(os.environ[oauth["client_secret_env"]])
        if config["adapter"] == "collaboration" and config["provider"] == "gitlab":
            fields["redirect_uri"] = _token(oauth["redirect_uri"])
        tokens = _exchange(endpoint, fields)
        _save(cache, seal(json.dumps(tokens).encode(), secret, aad))
        return tokens["access"]


def access_token(config, *, force=False):
    """Return a cached token or rotate the grant, suppressing provider error data."""
    try:
        return _access_token(config, force)
    except (
        OSError,
        http.client.HTTPException,
        ValueError,
        KeyError,
        TypeError,
        RecursionError,
        OverflowError,
    ):
        raise ValueError("OAuth credentials unavailable") from None
