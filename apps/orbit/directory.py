"""Local organization roster. Operator controls account bindings and feed paths."""

import hashlib
import json
import os
import re
import tempfile
from pathlib import Path

from workspace_policy import _locked


def read(config):
    raw = Path(config["directory_file"]).read_bytes()
    return json.loads(raw), hashlib.sha256(raw).hexdigest()


def member(data, person, team=None):
    user = data["users"].get(person)
    return bool(
        user
        and user.get("active") is True
        and (team is None or person in data["teams"].get(team, {}).get("members", []))
    )


def profile(config):
    data, _ = read(config)
    person = config["person"]
    if not member(data, person):
        raise PermissionError
    config["teams"] = {
        name: item for name, item in data["teams"].items() if member(data, person, name)
    }
    return data["users"][person].get("admin") is True


def restrictions(config, team):
    if "directory_file" not in config or team is None:
        return {}
    data, _ = read(config)
    if not member(data, config["person"], team):
        raise PermissionError
    return data["teams"][team].get("deny", {}).get(config["person"], {})


def public(data, revision):
    return {
        "organization": data["organization"],
        "revision": revision,
        "users": {
            k: {"admin": v.get("admin", False), "active": v["active"]}
            for k, v in data["users"].items()
        },
        "teams": {
            k: {
                "members": v["members"],
                "sources": sorted(v.get("feeds", {})),
                "deny": v.get("deny", {}),
            }
            for k, v in data["teams"].items()
        },
    }


def admin(app, body):
    path = Path(app.config["directory_file"])
    with _locked(path):
        data, revision = read(app.config)
        if (
            not member(data, app.person)
            or data["users"][app.person].get("admin") is not True
        ):
            raise PermissionError
        op = body.get("operation")
        if not op:
            return public(data, revision)
        if revision != body["revision"]:
            raise FileExistsError
        target = body.get("target")
        name = body.get("group")
        value = body.get("value")
        if op == "rename":
            if not isinstance(value, str) or not 1 <= len(value.strip()) <= 80:
                raise ValueError
            data["organization"] = value.strip()
        elif op == "create":
            if (
                not isinstance(name, str)
                or not re.fullmatch("[A-Za-z0-9_-]{1,64}", name)
                or name in data["teams"]
            ):
                raise ValueError
            data["teams"][name] = {"members": []}
        else:
            if type(value) is not bool or target not in data["users"]:
                raise ValueError
            if op in ("admin", "active"):
                if target == app.person:
                    raise PermissionError
                data["users"][target][op] = value
            elif op == "member":
                group = data["teams"][name]
                members = set(group["members"])
                (members.add if value else members.discard)(target)
                group["members"] = sorted(members)
            elif op == "access":
                group = data["teams"][name]
                source = body["source"]
                if source not in group["feeds"] or target not in group["members"]:
                    raise ValueError
                rules = (
                    group.setdefault("deny", {})
                    .setdefault(target, {})
                    .setdefault(source, {"blocked": False, "documents": []})
                )
                document = body.get("document")
                if document is None:
                    rules["blocked"] = not value
                else:
                    if (
                        not isinstance(document, str)
                        or not document.strip()
                        or len(document) > 1024
                    ):
                        raise ValueError
                    ids = set(rules["documents"])
                    (ids.discard if value else ids.add)(document)
                    rules["documents"] = sorted(ids)
            else:
                raise ValueError
        raw = json.dumps(data, ensure_ascii=False, sort_keys=True).encode()
        with app.edit("admin." + op):
            pass
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
            f.write(raw)
            f.flush()
            os.fsync(f.fileno())
        os.replace(f.name, path)
        return public(data, hashlib.sha256(raw).hexdigest())
