"""Translate provider file permissions to an explicit local reader list."""

import re
from urllib.parse import unquote

import drive
import graph


def _drive_users(_config, get, key):
    if not re.fullmatch(r"[A-Za-z0-9_-]+", key):
        raise ValueError("Invalid Drive file ID")
    url = f"{drive.GOOGLE}/drive/v3/files/{key}/permissions"
    params = {
        "supportsAllDrives": "true",
        "pageSize": 100,
        "fields": (
            "nextPageToken,permissions(id,type,role,deleted,expirationTime,view,"
            "permissionDetails(inherited,role))"
        ),
    }
    roles = ("owner", "organizer", "fileOrganizer", "writer", "commenter", "reader")
    for grant in drive._items(get, url, params, "permissions"):
        if (
            grant.get("type") != "user"
            or grant.get("role") not in roles
            or grant.get("deleted", False) is not False
            or "expirationTime" in grant
            or "view" in grant
        ):
            continue
        if "permissionDetails" in grant:
            details = grant["permissionDetails"]
            if not isinstance(details, list) or not any(
                isinstance(detail, dict)
                and detail.get("inherited") is False
                and detail.get("role") in roles
                for detail in details
            ):
                continue
        yield grant["id"]


def _graph_grants(get, base):
    url = base
    pages = set()
    ids = set()
    while True:
        if url in pages or len(pages) >= 1024:
            raise ValueError("Invalid Graph permission pagination")
        pages.add(url)
        page = get(url)
        if (
            not isinstance(page, dict)
            or "error" in page
            or not isinstance(page.get("value"), list)
        ):
            raise ValueError("Incomplete Graph permissions")
        for grant in page["value"]:
            if not isinstance(grant, dict) or "@removed" in grant:
                raise ValueError("Invalid Graph permission")
            key = graph._string(grant.get("id"))
            if key in ids or len(ids) >= 1024:
                raise ValueError("Duplicate or excessive Graph permissions")
            ids.add(key)
            yield grant
        if "@odata.nextLink" not in page:
            return
        url = graph._string(page["@odata.nextLink"])
        # A page for a different item must never supply this item's readers.
        path, _, query = url.partition("?")
        if not query or "#" in url or path.replace("!", "%21") != base:
            raise ValueError("Unexpected Graph permissions URL")


def _graph_users(config, get, key):
    drive_id = graph._segment(config["drive"])
    # graph.fetch has already encoded the item ID as a path segment.
    if graph._segment(unquote(key)) != key:
        raise ValueError("Invalid Graph file ID")
    base = f"{graph.origin(config)}/v1.0/drives/{drive_id}/items/{key}/permissions"
    for grant in _graph_grants(get, base):
        roles = grant.get("roles")
        if (
            not isinstance(roles, list)
            or not roles
            or any(role not in ("read", "write", "owner") for role in roles)
            or any(k in grant for k in ("link", "invitation", "inheritedFrom"))
            or grant.get("expirationDateTime", "0001-01-01T00:00:00Z")
            != "0001-01-01T00:00:00Z"
        ):
            continue
        identity = grant.get("grantedToV2")
        if not isinstance(identity, dict) or any(
            k in identity for k in ("application", "group", "siteGroup", "device")
        ):
            continue
        user = identity.get("user")
        if isinstance(user, dict) and isinstance(user.get("id"), str):
            yield user["id"]


def readers(config, get, items):
    """Read a complete ACL snapshot, raising on any incomplete collection."""
    principals = config.get("principals")
    if not isinstance(principals, dict) or any(
        not isinstance(key, str)
        or not key.strip()
        or not isinstance(person, str)
        or not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", person)
        for key, person in principals.items()
    ):
        raise ValueError("Invalid file principal mapping")
    if config["adapter"] == "drive" and config.get("service", "drive") == "drive":
        users = _drive_users
    elif config["adapter"] == "graph" and config.get("resource") == "files":
        users = _graph_users
    else:
        raise ValueError("File permissions require Drive or Graph files")
    return {
        key: sorted(
            {principals[uid] for uid in users(config, get, key) if uid in principals}
        )
        for key in items
    }
