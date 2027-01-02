"""Silent Android refresh signals over FCM HTTP v1."""

import os
import re
from pathlib import Path

import httpx
import life_store
from native_push import _notification_stamp


def register(device, token):
    if not isinstance(token, str) or not re.fullmatch(
        r"[A-Za-z0-9_:.=-]{1,4096}", token
    ):
        raise ValueError("Invalid notification registration")
    if device.get("fcm", {}).get("token") != token:
        device["fcm"] = {"token": token}
    return {"ok": True}


def _unregistered(response):
    if response.status_code != 404:
        return False
    try:
        details = response.json()["error"]["details"]
    except (ValueError, KeyError, TypeError):
        return False
    return isinstance(details, list) and any(
        isinstance(detail, dict)
        and detail.get("@type") == "type.googleapis.com/google.firebase.fcm.v1.FcmError"
        and detail.get("errorCode") == "UNREGISTERED"
        for detail in details
    )


def flush(app):
    app.require("notify", "read")
    config = app.config["fcm"]
    with life_store.edit(app.config) as state:
        version = _notification_stamp(state, app.person)
        pending = [
            (key, device["fcm"].copy())
            for key, device in state.get("devices", {}).items()
            if "fcm" in device and device["fcm"].get("notified") != version
        ]
    if not pending:
        return False

    project = config["project_id"]
    if not re.fullmatch(r"[a-zA-Z0-9_-]+", project):
        raise ValueError("Invalid FCM project")
    bearer = Path(os.environ[config["token_path_env"]]).read_text().strip()
    if not re.fullmatch(r"[A-Za-z0-9._~+/-]+=*", bearer):
        raise ValueError("Invalid FCM access token")
    failed = False
    with httpx.Client(timeout=10, trust_env=False, follow_redirects=False) as client:
        for key, registration in pending:
            app.require("notify", "read")
            with life_store.edit(app.config) as state:
                if state.get("devices", {}).get(key, {}).get("fcm") != registration:
                    continue
            try:
                response = client.post(
                    f"https://fcm.googleapis.com/v1/projects/{project}/messages:send",
                    headers={"Authorization": "Bearer " + bearer},
                    json={
                        "message": {
                            "token": registration["token"],
                            "data": {"refresh": "1"},
                            "android": {"collapse_key": "orbit-refresh"},
                        }
                    },
                )
            except httpx.HTTPError:
                failed = True
                continue
            with life_store.edit(app.config) as state:
                device = state.get("devices", {}).get(key, {})
                if device.get("fcm") != registration:
                    continue
                if response.status_code == 200:
                    device["fcm"]["notified"] = version
                elif _unregistered(response):
                    del device["fcm"]
                else:
                    failed = True
    if failed:
        raise RuntimeError("FCM delivery incomplete")
    return True
