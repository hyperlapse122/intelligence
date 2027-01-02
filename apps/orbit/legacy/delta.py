"""Read a complete provider delta round before returning rows and its cursor."""

import json
import re
from urllib.error import HTTPError
from urllib.parse import urlencode, urlsplit

import drive
import graph

_DRIVE = drive.GOOGLE + "/drive/v3"
_PAGE_LIMIT = 4096
_ITEM_LIMIT = 1024


class _ResetCursor(Exception):
    pass


def _get_page(get, url, *, reset_on=(), headers=None):
    try:
        return get(url, **({"headers": headers} if headers else {}))
    except HTTPError as error:
        with error:
            if reset_on and error.code == 410:
                raise _ResetCursor from None
            if reset_on and error.code in (400, 404):
                try:
                    body = json.loads(error.read(65537))
                except (ValueError, TypeError):
                    body = {}
                detail = body.get("error") if isinstance(body, dict) else None
                if isinstance(detail, dict):
                    codes = [detail.get("code")]
                    errors = detail.get("errors")
                    if isinstance(errors, list):
                        codes.extend(
                            e.get("reason") for e in errors if isinstance(e, dict)
                        )
                    if any(
                        isinstance(code, str) and code.lower() in reset_on
                        for code in codes
                    ):
                        raise _ResetCursor from None
        raise


def _page_rows(page, field):
    if (
        not isinstance(page, dict)
        or "error" in page
        or not isinstance(page.get(field), list)
    ):
        raise ValueError("Invalid delta response")
    return page[field]


def _visit(seen, continuation):
    if continuation in seen or len(seen) >= _PAGE_LIMIT:
        raise ValueError("Invalid delta pagination")
    seen.add(continuation)


def _drive_scopes(config, get):
    if "drive_id" in config:
        return {config["drive_id"]}
    # Member drives have changes that never reach the user change log.
    params = {"pageSize": 100, "fields": "nextPageToken,drives(id)"}
    members = drive._items(get, _DRIVE + "/drives", params, "drives")
    return {"", *(item["id"] for item in members)}


def _drive_params(scope):
    params = {"supportsAllDrives": "true"}
    if scope:
        params["driveId"] = scope
    return params


def _drive_start(get, scope):
    page = get(_DRIVE + "/changes/startPageToken?" + urlencode(_drive_params(scope)))
    if not isinstance(page, dict) or "error" in page:
        raise ValueError("Invalid Drive start token response")
    return drive._string(page.get("startPageToken"))


def _drive_changes(get, scope, token):
    params = _drive_params(scope)
    params.update(
        includeItemsFromAllDrives="true",
        includeRemoved="true",
        pageSize=100,
        fields=(
            "nextPageToken,newStartPageToken,"
            "changes(changeType,removed,fileId,file(id,name,mimeType,trashed))"
        ),
    )
    seen = set()
    changed = {}
    drive_changed = False
    while True:
        _visit(seen, token)
        params["pageToken"] = token
        page = _get_page(
            get,
            _DRIVE + "/changes?" + urlencode(params),
            reset_on=("pagetokenexpired", "invalidpagetoken"),
        )
        for change in _page_rows(page, "changes"):
            drive._require(change, dict)
            kind = change.get("changeType")
            if kind == "drive":
                drive_changed = True
                continue
            key = drive._string(change.get("fileId"))
            if kind != "file" or not re.fullmatch(r"[A-Za-z0-9_-]+", key):
                raise ValueError("Invalid Drive change")
            removed = change.get("removed", False)
            drive._require(removed, bool)
            item = None
            if not removed:
                item = change.get("file")
                if not isinstance(item, dict) or item.get("id") != key:
                    raise ValueError("Missing or mismatched Drive change file")
                trashed = item.get("trashed", False)
                drive._require(trashed, bool)
                if trashed:
                    item = None
            changed[key] = item
        if "nextPageToken" not in page:
            return changed, drive_changed, drive._string(page.get("newStartPageToken"))
        if "newStartPageToken" in page:
            raise ValueError("Ambiguous Drive continuation")
        token = drive._string(page["nextPageToken"])


def _drive_sync(config, get, old_items, cursor):
    scopes = _drive_scopes(config, get)
    tokens = None if cursor is None else json.loads(cursor)
    if cursor is not None and (
        not isinstance(tokens, dict)
        or not tokens
        or not all(
            isinstance(token, str) and token.strip() for token in tokens.values()
        )
    ):
        raise ValueError("Invalid Drive cursor")

    full = tokens is None or tokens.keys() != scopes
    changed = {}
    next_tokens = {}
    if not full:
        try:
            for scope in sorted(scopes):
                changes, drive_changed, token = _drive_changes(
                    get, scope, tokens[scope]
                )
                changed.update(changes)
                full |= drive_changed
                next_tokens[scope] = token
        except _ResetCursor:
            full = True
            next_tokens.clear()

    if full:
        if not next_tokens:
            next_tokens = {scope: _drive_start(get, scope) for scope in sorted(scopes)}
        items = {row["id"]: row for row in drive.fetch(config, get)}
    elif "query" in config or ("" in scopes and len(scopes) > 1 and changed):
        # The changes feed has no q parameter and cannot determine membership
        # in files.list's user corpus. Let files.list evaluate that scope.
        items = {}
        for item in drive._drive_files(config, get):
            key = item["id"]
            if key in old_items and key not in changed:
                items[key] = old_items[key]
            else:
                _apply_drive_file(items, key, item, get)
    else:
        items = old_items.copy()
        for key, item in changed.items():
            _apply_drive_file(items, key, item, get)
    return items, json.dumps(next_tokens, separators=(",", ":"))


def _apply_drive_file(items, key, item, get):
    record = None if item is None else drive._drive_file(item, get)
    if record is None:
        items.pop(key, None)
    else:
        items[key] = drive._row(record)


def _graph_link(config, url):
    url = graph._string(url)
    target = urlsplit(url)
    if (
        not url.startswith(graph.origin(config) + "/v1.0/")
        or not target.path.lower().endswith("/messages/delta")
        or not target.query
        or target.fragment
        or any(ord(char) <= 32 or ord(char) == 127 for char in url)
    ):
        raise ValueError("Invalid Microsoft Graph delta link")
    return url


def _graph_round(config, get, base, cursor, old_items):
    url = (
        base + "/delta" + graph.MAIL_QUERY
        if cursor is None
        else _graph_link(config, cursor)
    )
    headers = {"Prefer": graph.OUTLOOK_PREFER}
    seen = set()
    updates = {}
    resolve = set()
    while True:
        _visit(seen, url)
        page = _get_page(
            get,
            url,
            headers=headers,
            reset_on=("syncstatenotfound", "errorsyncstatenotfound"),
        )
        for item in _page_rows(page, "value"):
            if not isinstance(item, dict):
                raise TypeError("Invalid Graph delta record")
            key = graph._segment(item.get("id"))
            removed = "@removed" in item
            if removed and not isinstance(item["@removed"], dict):
                raise ValueError("Invalid Graph delta removal")
            value = None if removed else item
            # Graph can repeat IDs in any order and can emit property-only
            # updates. Read current folder membership and content in those cases.
            if (key in updates and updates[key] != value) or (
                not removed and not {"subject", "body", "webLink"} <= item.keys()
            ):
                resolve.add(key)
            updates[key] = value
        if "@odata.nextLink" not in page:
            next_cursor = _graph_link(config, page.get("@odata.deltaLink"))
            break
        if "@odata.deltaLink" in page:
            raise ValueError("Ambiguous Graph delta continuation")
        url = _graph_link(config, page["@odata.nextLink"])

    items = old_items.copy()
    for key, item in updates.items():
        if key in resolve:
            try:
                item = get(base + "/" + key + graph.MAIL_QUERY, headers=headers)
            except HTTPError as error:
                with error:
                    if error.code != 404:
                        raise
                # A missing folder also returns 404. Confirm access before
                # interpreting this lookup as a message leaving the folder.
                folder = get(
                    base.removesuffix("/messages") + "?$select=id", headers=headers
                )
                if not isinstance(folder, dict) or "error" in folder:
                    raise ValueError("Invalid Graph folder response")
                graph._string(folder.get("id"))
                item = None
            else:
                if not isinstance(item, dict) or graph._segment(item.get("id")) != key:
                    raise ValueError("Mismatched Graph message")
        if item is None:
            items.pop(key, None)
        else:
            items[key] = graph._row("mail", item, key, config)
    return items, next_cursor


def _graph_sync(config, get, old_items, cursor):
    base = graph.identity(config)
    if cursor is not None:
        try:
            return _graph_round(config, get, base, cursor, old_items)
        except _ResetCursor:
            pass
    try:
        return _graph_round(config, get, base, None, {})
    except _ResetCursor:
        raise ValueError("Graph rejected a full delta read") from None


def sync(config, get, old_items, cursor):
    """Return the complete updated item map and its next opaque cursor."""
    if config.get("incremental") is not True:
        raise ValueError("Incremental sync is disabled")
    if config.get("adapter") == "drive" and config.get("service", "drive") == "drive":
        drive.identity(config)
        items, next_cursor = _drive_sync(config, get, old_items, cursor)
    elif config.get("adapter") == "graph" and config.get("resource") == "mail":
        items, next_cursor = _graph_sync(config, get, old_items, cursor)
    else:
        raise ValueError(
            "Incremental sync requires Google Drive or a Graph mail folder"
        )
    if len(items) > _ITEM_LIMIT:
        raise ValueError("Delta collection exceeds 1024 items")
    return items, next_cursor
