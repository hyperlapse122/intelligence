"""Public and confidential OIDC clients with operator-bound identities and a local CLI check."""

import json
import os
import secrets
import subprocess
import time
from pathlib import Path
from uuid import UUID

import directory
import requests
from authlib.integrations.requests_client import OAuth2Session
from authlib.oidc.core import CodeIDToken
from joserfc import jwt
from joserfc.jwk import KeySet
from life import Personal


def metadata(provider, settings):
    if provider == "entra":
        tenant = str(UUID(settings["tenant"]))
        base = f"https://login.microsoftonline.com/{tenant}"
        return (
            base + "/v2.0",
            base + "/oauth2/v2.0/authorize",
            base + "/oauth2/v2.0/token",
            base + "/discovery/v2.0/keys",
        )
    if provider == "google":
        return (
            "https://accounts.google.com",
            "https://accounts.google.com/o/oauth2/v2/auth",
            "https://oauth2.googleapis.com/token",
            "https://www.googleapis.com/oauth2/v3/certs",
        )
    raise ValueError


def client(settings, callback):
    return OAuth2Session(
        settings["client_id"],
        os.environ[settings["secret_env"]] if "secret_env" in settings else None,
        scope="openid profile email",
        redirect_uri=callback,
        code_challenge_method="S256",
        token_endpoint_auth_method="client_secret_post"
        if "secret_env" in settings
        else "none",
    )


def begin(config, provider, origin):
    settings = config[provider]
    _, authorize, _, _ = metadata(provider, settings)
    nonce = secrets.token_urlsafe(32)
    verifier = secrets.token_urlsafe(48)
    callback = origin + "/callback/" + provider
    url, state = client(settings, callback).create_authorization_url(
        authorize, code_verifier=verifier, nonce=nonce
    )
    return url, (provider, state, nonce, verifier, callback, time.monotonic() + 300)


def finish(config, flow, provider, state, code):
    expected, key, nonce, verifier, callback, expires = flow
    if (
        provider != expected
        or expires < time.monotonic()
        or not secrets.compare_digest(key, state)
    ):
        raise PermissionError
    settings = config[provider]
    issuer, _, endpoint, keys = metadata(provider, settings)
    token = client(settings, callback).fetch_token(
        endpoint,
        grant_type="authorization_code",
        code=code,
        code_verifier=verifier,
        timeout=12,
    )
    response = requests.get(keys, timeout=12)
    response.raise_for_status()
    decoded = jwt.decode(
        token["id_token"], KeySet.import_key_set(response.json()), algorithms=["RS256"]
    )
    claims = CodeIDToken(
        decoded.claims,
        decoded.header,
        options={"iss": {"value": issuer}},
        params={
            "client_id": settings["client_id"],
            "nonce": nonce,
            "access_token": token["access_token"],
        },
    )
    claims.validate()
    if provider == "entra":
        if UUID(claims["tid"]) != UUID(settings["tenant"]):
            raise PermissionError
        return provider, str(UUID(claims["oid"]))
    if claims.get("hd") != settings["domain"] or not settings["domain"]:
        raise PermissionError
    return provider, claims["sub"]


def cli_identity(config):
    def query(*args):
        return subprocess.check_output(
            ["az", *args, "-o", "tsv"], text=True, timeout=25
        ).strip()

    tenant = UUID(config["entra"]["tenant"])
    if UUID(query("account", "show", "--query", "tenantId")) != tenant:
        raise PermissionError
    oid = query(
        "rest",
        "--url",
        "https://graph.microsoft.com/v1.0/me?$select=id",
        "--resource",
        "https://graph.microsoft.com/",
        "--query",
        "id",
    )
    if UUID(query("account", "show", "--query", "tenantId")) != tenant:
        raise PermissionError
    return "entra", str(UUID(oid))


def account(config, identity):
    provider, subject = identity
    data, _ = directory.read(config)
    matches = [p for p, u in data["users"].items() if u.get(provider) == subject]
    if not subject or len(matches) != 1 or not directory.member(data, matches[0]):
        raise PermissionError
    person = matches[0]
    profile = json.loads(Path(config["accounts"][person]).read_bytes())
    if (
        profile["person"] != person
        or profile["directory_file"] != config["directory_file"]
    ):
        raise PermissionError
    return Personal(profile, "Bearer " + os.environ[profile["token_env"]])
