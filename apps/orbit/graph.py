"""Complete, read-only Microsoft Graph collections for the live source runner."""

import re
from html.parser import HTMLParser
from urllib.error import HTTPError
from urllib.parse import quote, urlsplit

MAIL_QUERY = "?$select=id,subject,body,webLink"
OUTLOOK_PREFER = 'IdType="ImmutableId", outlook.body-content-type="text"'


def origin(config):
    return "https://graph.microsoft.com"


def _string(value):
    if not isinstance(value, str) or not value.strip():
        raise ValueError("Missing Microsoft Graph field")
    return value


def _segment(value):
    if _string(value) in (".", ".."):
        raise ValueError("Invalid Microsoft Graph identifier")
    return quote(value, safe="")


def identity(config):
    resource = config.get("resource")
    base = origin(config) + "/v1.0"
    if resource == "list":
        site = _segment(config.get("site"))
        listing = _segment(config.get("list"))
        fields = config.get("fields")
        if (
            not isinstance(fields, list)
            or not fields
            or not all(
                isinstance(field, str) and re.fullmatch(r"[A-Za-z0-9_]+", field)
                for field in fields
            )
        ):
            raise ValueError("Specify SharePoint internal column names")
        return f"{base}/sites/{site}/lists/{listing}/items?expand=fields(select={','.join(fields)})"
    if resource == "teams":
        team = _segment(config.get("team"))
        channel = _segment(config.get("channel"))
        return f"{base}/teams/{team}/channels/{channel}/messages"
    if resource == "files":
        drive = _segment(config.get("drive"))
        folder = _segment(config.get("folder"))
        return f"{base}/drives/{drive}/items/{folder}/children"
    if resource == "mail":
        user = _segment(config.get("user"))
        folder = _segment(config.get("folder"))
        return f"{base}/users/{user}/mailFolders/{folder}/messages"
    if resource == "calendar":
        user = _segment(config.get("user"))
        calendar = _segment(config.get("calendar"))
        return f"{base}/users/{user}/calendars/{calendar}/events"
    raise ValueError("Unknown Microsoft Graph resource")


class _Body(HTMLParser):
    def __init__(self):
        super().__init__()
        self.parts = []

    def handle_data(self, data):
        if self.cdata_elem not in ("script", "style"):
            self.parts.append(data)


def _body(item):
    body = item.get("body")
    if (
        not isinstance(body, dict)
        or "contentType" not in body
        or not isinstance(body.get("content"), str)
    ):
        raise ValueError("Missing Microsoft Graph message body")
    content = body["content"]
    kind = _string(body.get("contentType")).lower()
    if kind == "text":
        return content
    if kind == "html":
        parser = _Body()
        parser.feed(content)
        parser.close()
        return " ".join(parser.parts).strip()
    raise ValueError("Unsupported Microsoft Graph body format")


def _time(value):
    if not isinstance(value, dict) or "dateTime" not in value:
        raise ValueError("Missing Microsoft Graph event time")
    return _string(value.get("dateTime")) + " " + _string(value.get("timeZone"))


def _row(resource, item, key, config):
    link = "webUrl" if resource in ("teams", "files", "list") else "webLink"
    citation = _string(item.get(link))
    url = urlsplit(citation)
    if url.scheme != "https" or not url.hostname or url.username is not None:
        raise ValueError("Invalid Microsoft Graph citation")
    if resource == "list":
        fields = item.get("fields")
        if not isinstance(fields, dict):
            raise ValueError("Missing list columns")
        values = []
        for name in config["fields"]:
            value = fields.get(name)
            if value is not None:
                if not isinstance(value, (str, int, float, bool)):
                    raise ValueError("Only scalar column values are supported")
                values.append(f"{name}: {value}")
        title = str(fields.get("Title") or key) if "Title" in config["fields"] else key
        text = "\n".join(values)
    elif resource == "files":
        title = _string(item.get("name"))
        text = item.get("description") or title
    else:
        title = (
            item.get("subject")
            or {
                "teams": "Channel message",
                "mail": "Mail message",
                "calendar": "Event",
            }[resource]
        )
        text = _body(item)
        if resource == "calendar":
            text = f"{_time(item.get('start'))} to {_time(item.get('end'))}\n{text}"
    if isinstance(text, str) and not text.strip():
        text = title
    text = _string(text)
    if len(text.encode()) > 65536:
        raise ValueError("Microsoft Graph item exceeds the text limit")
    row = {"id": key, "title": _string(title), "text": text, "citation": citation}
    if resource == "calendar":
        from calendar_window import window

        start, end = item["start"], item["end"]
        event_window = window(
            start.get("dateTime"),
            end.get("dateTime"),
            start.get("timeZone"),
            end.get("timeZone"),
        )
        if event_window is not None:
            row["window"] = event_window
    return row


def fetch(config, get):
    base = identity(config)
    resource = config["resource"]
    query = {
        "mail": MAIL_QUERY,
        "calendar": "?$select=id,subject,body,start,end,webLink,isCancelled",
        "files": "?$select=id,name,description,file,folder,package,remoteItem,webUrl",
        "teams": "",
        "list": "",
    }[resource]
    headers = {}
    if resource in ("mail", "calendar"):
        headers["Prefer"] = OUTLOOK_PREFER
        if resource == "calendar":
            headers["Prefer"] += ', outlook.timezone="UTC"'

    seen_pages = set()
    seen_items = set()
    rows = []

    def collection(url, prefix=""):
        while True:
            if (
                not url.startswith(origin(config) + "/v1.0/")
                or url in seen_pages
                or len(seen_pages) >= 4096
            ):
                raise ValueError("Invalid Microsoft Graph pagination")
            seen_pages.add(url)
            try:
                page = get(url, headers=headers)
            except HTTPError as error:
                error.close()
                if error.code in (401, 403):
                    raise ValueError("Microsoft Graph denied access") from None
                raise ValueError("Microsoft Graph request failed") from None
            if (
                not isinstance(page, dict)
                or "error" in page
                or not isinstance(page.get("value"), list)
            ):
                raise ValueError("Microsoft Graph collection request failed")
            for item in page["value"]:
                if not isinstance(item, dict) or "@removed" in item:
                    raise ValueError("Invalid Microsoft Graph record")
                if resource == "calendar" and item.get("isCancelled") is True:
                    continue
                key = prefix + _segment(item.get("id"))
                if key in seen_items or len(seen_items) >= 1024:
                    raise ValueError("Duplicate or excessive Microsoft Graph records")
                seen_items.add(key)
                if resource == "files" and not isinstance(item.get("file"), dict):
                    if not any(
                        isinstance(item.get(facet), dict)
                        for facet in ("folder", "package", "remoteItem")
                    ):
                        raise ValueError("Missing Microsoft Graph drive item type")
                    continue
                if resource != "teams" or item.get("deletedDateTime") is None:
                    rows.append(_row(resource, item, key, config))
                if resource == "teams" and not prefix:
                    collection(f"{base}/{key}/replies", key + "/")
            if "@odata.nextLink" not in page:
                return
            url = _string(page["@odata.nextLink"])

    collection(base + query)
    return rows
