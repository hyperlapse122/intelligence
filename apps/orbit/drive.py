"""Read one bounded Google Workspace collection with a caller-supplied HTTP client."""

import base64
import io
import json
import re
import zipfile
from email import policy
from email.parser import BytesParser
from urllib.error import HTTPError
from urllib.parse import quote, urlencode
from xml.etree import ElementTree

GOOGLE = "https://www.googleapis.com"
GMAIL = "https://gmail.googleapis.com"
ODS = "application/vnd.oasis.opendocument.spreadsheet"
EXPORTS = {
    "application/vnd.google-apps.document": "text/plain",
    "application/vnd.google-apps.spreadsheet": ODS,
    "application/vnd.google-apps.presentation": "text/plain",
}


def _require(value, expected):
    if type(value) is not expected:
        raise ValueError("Invalid field in Google Workspace response")


def _string(value):
    if not isinstance(value, str) or not value.strip():
        raise ValueError("Missing Google Workspace field")
    return value


def origin(config):
    service = _string(config.get("service", "drive"))
    if service not in ("drive", "gmail", "calendar"):
        raise ValueError("Unknown Google Workspace service")
    return GMAIL if service == "gmail" else GOOGLE


def identity(config):
    server = origin(config)
    service = config.get("service", "drive")
    account = _string(config.get("account"))
    if "drive_id" in config and service != "drive":
        raise ValueError("drive_id requires Drive")
    if "calendar_id" in config and service != "calendar":
        raise ValueError("calendar_id requires Calendar")
    scope = None
    if "drive_id" in config:
        scope = _string(config["drive_id"])
    elif service == "calendar":
        scope = _string(config.get("calendar_id", "primary"))
    if account in (".", "..") or scope in (".", ".."):
        raise ValueError("Invalid Google Workspace scope")
    query = _string(config["query"]) if "query" in config else ""
    return json.dumps([server, service, account, scope, query])


def _items(get, url, params, field):
    tokens = set()
    ids = set()
    while True:
        page = get(url + "?" + urlencode(params))
        if (
            not isinstance(page, dict)
            or "error" in page
            or page.get("incompleteSearch", False) is not False
        ):
            raise ValueError("Incomplete Google Workspace search")
        # Gmail omits messages when a search returns no matches.
        items = page.get(field)
        if (
            field == "messages"
            and field not in page
            and page.get("resultSizeEstimate") == 0
        ):
            items = []
        _require(items, list)
        for item in items:
            _require(item, dict)
            key = _string(item.get("id"))
            if not re.fullmatch(r"[A-Za-z0-9_-]+", key) or key in ids:
                raise ValueError("Invalid or repeated Google Workspace ID")
            ids.add(key)
            if len(ids) > 1024:
                raise ValueError("Google Workspace search exceeds 1024 items")
            yield item
        if "nextPageToken" not in page:
            if field == "items":
                _string(page.get("nextSyncToken"))
            return
        token = _string(page["nextPageToken"])
        if token in tokens or len(tokens) >= 1024:
            raise ValueError("Invalid Google Workspace pagination")
        tokens.add(token)
        params["pageToken"] = token


def _sheet(data):
    # CSV and TSV only contain the first tab. Read display text from every table.
    table = "{urn:oasis:names:tc:opendocument:xmlns:table:1.0}"
    text = "{urn:oasis:names:tc:opendocument:xmlns:text:1.0}"
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            info = archive.getinfo("content.xml")
            if info.file_size > 8 * 1024 * 1024:
                raise ValueError("Spreadsheet XML exceeds 8 MiB")
            xml = archive.read(info).decode("utf-8")
            if "<!DOCTYPE" in xml or "\0" in xml:
                raise ValueError("Unsupported spreadsheet XML")
            root = ElementTree.fromstring(xml)
    except (
        KeyError,
        zipfile.BadZipFile,
        ElementTree.ParseError,
        RuntimeError,
    ) as error:
        raise ValueError("Invalid Google Sheets export") from error
    lines = []
    for tab in root.iter(table + "table"):
        lines.append(_string(tab.get(table + "name")))
        lines.extend("".join(p.itertext()) for p in tab.iter(text + "p"))
    if not lines:
        raise ValueError("Missing spreadsheet tabs")
    return "\n".join(lines)


def _drive_files(config, get):
    url = GOOGLE + "/drive/v3/files"
    params = {
        "corpora": "user",
        "supportsAllDrives": "true",
        "includeItemsFromAllDrives": "true",
        "fields": "nextPageToken,incompleteSearch,files(id,name,mimeType)",
        "pageSize": 100,
        "q": "trashed = false",
    }
    if "drive_id" in config:
        params.update(corpora="drive", driveId=config["drive_id"])
    if "query" in config:
        params["q"] += " and (" + config["query"] + ")"
    return _items(get, url, params, "files")


def _drive_file(item, get):
    key = item["id"]
    mime = _string(item.get("mimeType"))
    title = _string(item.get("name"))
    path = GOOGLE + "/drive/v3/files/" + key
    if mime in EXPORTS:
        path += "/export?" + urlencode({"mimeType": EXPORTS[mime]})
    elif mime.startswith("text/") or mime in ("application/json", "application/xml"):
        path += "?alt=media&supportsAllDrives=true"
    else:
        return None
    try:
        data = get(path, raw=True)
    except HTTPError as error:
        error.close()
        raise
    _require(data, bytes)
    body = _sheet(data) if EXPORTS.get(mime) == ODS else data.decode("utf-8-sig")
    return key, title, body, "https://drive.google.com/open?id=" + key


def _drive(config, get):
    for item in _drive_files(config, get):
        row = _drive_file(item, get)
        if row is not None:
            yield row


def _gmail(config, get):
    account = quote(config["account"], safe="")
    url = GMAIL + "/gmail/v1/users/" + account + "/messages"
    params = {"maxResults": 100, "q": config.get("query", "")}
    for item in _items(get, url, params, "messages"):
        key = item["id"]
        message = get(url + "/" + key + "?format=raw")
        if not isinstance(message, dict) or message.get("id") != key:
            raise ValueError("Mismatched Gmail message")
        raw = _string(message.get("raw"))
        data = base64.b64decode(
            raw + "=" * (-len(raw) % 4), altchars=b"-_", validate=True
        )
        mail = BytesParser(policy=policy.default).parsebytes(data)
        body = mail.get_body(preferencelist=("plain", "html"))
        try:
            content = body.get_content(errors="strict") if body else ""
        except LookupError as error:
            raise ValueError("Unknown Gmail encoding") from error
        if mail.defects or (body and body.defects):
            raise ValueError("Malformed Gmail message")
        title = str(mail.get("Subject") or "(no subject)")
        headers = [str(mail[name]) for name in ("From", "Date") if mail[name]]
        yield (
            key,
            title,
            "\n".join([*headers, content]),
            "https://mail.google.com/mail/u/" + account + "/#all/" + key,
        )


def _calendar(config, get):
    calendar = quote(config.get("calendar_id", "primary"), safe="")
    url = GOOGLE + "/calendar/v3/calendars/" + calendar + "/events"
    params = {"maxResults": 250, "showDeleted": "false"}
    if "query" in config:
        params["q"] = config["query"]
    for event in _items(get, url, params, "items"):
        if event.get("status") == "cancelled":
            continue
        link = _string(event.get("htmlLink"))
        if not link.startswith(
            ("https://calendar.google.com/", "https://www.google.com/calendar/")
        ):
            raise ValueError("Invalid Google Calendar citation")
        lines = []
        for field in ("start", "end"):
            when = event.get(field)
            _require(when, dict)
            lines.append(_string(when.get("dateTime", when.get("date"))))
        lines.extend(
            _string(event[k]) for k in ("location", "description") if event.get(k)
        )
        from calendar_window import window

        start, end = event["start"], event["end"]
        event_window = window(
            start.get("dateTime", start.get("date")),
            end.get("dateTime", end.get("date")),
            start.get("timeZone", config.get("calendar_zone")),
            end.get("timeZone", config.get("calendar_zone")),
        )
        yield (
            event["id"],
            _string(event.get("summary") or "(untitled event)"),
            "\n".join(lines),
            link,
            event_window,
        )


def fetch(config, get):
    identity(config)
    reader = {"drive": _drive, "gmail": _gmail, "calendar": _calendar}[
        config.get("service", "drive")
    ]
    return [_row(row) for row in reader(config, get)]


def _row(row):
    key, title, text, citation = row[:4]
    if len(text.encode()) > 65536:
        raise ValueError("Google Workspace text exceeds 65536 bytes")
    result = {"id": key, "title": title, "text": text, "citation": citation}
    if len(row) > 4 and row[4] is not None:
        result["window"] = row[4]
    return result
