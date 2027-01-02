"""APNs background invalidations. The payload never contains workspace content."""

import os
import time
from pathlib import Path

import httpx
from joserfc import jwt
from joserfc.jwk import ECKey

import life_store
from life import digest


def _notification_stamp(state, person):
    # Ignore device heartbeats and logs to avoid waking devices on every poll.
    return digest(
        [
            state.get("handoff", {}),
            state.get("knowledge_revision", 0),
            state.get("personal_records", {}),
            state.get("personal_plans", {}),
            {
                scope: {
                    key: [plan["revision"], plan["spent"], plan["status"]]
                    for key, plan in plans.items()
                }
                for scope, plans in state.get("autonomy", {}).items()
                if plans
            },
            {
                k: [g["state"], g["spent"], "result" in g]
                for k, g in state.get("goals", {}).items()
            },
            {k: j.get("status") for k, j in state["jobs"].items()},
            state["proposals"],
            state["snapshot"].get(person, {}).get("life", {}),
        ]
    )


def _authorization(config):
    private = Path(os.environ[config["key_path_env"]]).read_bytes()
    return jwt.encode(
        {"kid": config["key_id"], "alg": "ES256"},
        {"iss": config["team_id"], "iat": int(time.time())},
        ECKey.import_key(private),
    )


def flush(app):
    app.require("notify", "read")
    config = app.config["apns"]
    if config["environment"] not in ("production", "sandbox"):
        raise ValueError("Invalid APNs environment")
    domain = (
        "api.sandbox.push.apple.com"
        if config["environment"] == "sandbox"
        else "api.push.apple.com"
    )
    with life_store.edit(app.config) as state:
        version = _notification_stamp(state, app.person)
        pending = [
            (device, d["push"])
            for device, d in state.get("devices", {}).items()
            if "push" in d and d.get("notified") != version
        ]
    if not pending:
        return False
    failures = 0
    auth = _authorization(config)
    with httpx.Client(
        http2=True, timeout=10, trust_env=False, follow_redirects=False
    ) as client:
        for key, registration in pending:
            app.require("notify", "read")
            with life_store.edit(app.config) as state:
                current = state.get("devices", {}).get(key, {})
                if (
                    current.get("push") != registration
                    or current.get("notified") == version
                ):
                    continue
            try:
                response = client.post(
                    f"https://{domain}/3/device/{registration['token']}",
                    headers={
                        "authorization": "bearer " + auth,
                        "apns-push-type": "background",
                        "apns-priority": "5",
                        "apns-topic": config["topics"][registration["platform"]],
                        "apns-collapse-id": "orbit-refresh",
                    },
                    json={"aps": {"content-available": 1}},
                )
            except httpx.HTTPError:
                failures += 1
                continue
            with life_store.edit(app.config) as state:
                current = state.get("devices", {}).get(key, {})
                if current.get("push") != registration:
                    continue
                if response.status_code == 200:
                    current["notified"] = version
                elif response.status_code == 410:
                    current.pop("push", None)
                else:
                    failures += 1
    if failures:
        raise RuntimeError("APNs delivery incomplete")
    return True
