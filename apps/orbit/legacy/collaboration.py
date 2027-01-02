"""Read complete collections through the runner's authenticated GET transport."""

import re
from http.client import HTTPException
from urllib.parse import quote, urlencode, urlsplit


def _field(config, name, pattern):
    value = config.get(name)
    if not isinstance(value, str) or not re.fullmatch(pattern, value):
        raise ValueError(f"invalid {name}")
    return value


def _path(path):
    return all(
        part not in ("", ".", "..") and re.fullmatch(r"[A-Za-z0-9_.-]+", part)
        for part in path.split("/")
    )


def _gitlab_base(config):
    base = config.get("base_url", "https://gitlab.com")
    if not isinstance(base, str) or not re.fullmatch(
        r"https://[A-Za-z0-9./_:-]+", base
    ):
        raise ValueError("invalid GitLab base_url")
    url = urlsplit(base.rstrip("/"))
    if (
        not url.hostname
        or not re.fullmatch(r"[A-Za-z0-9.-]+(:[0-9]+)?", url.netloc)
        or url.port == 0
        or (url.path and not _path(url.path[1:]))
    ):
        raise ValueError("invalid GitLab host or installation path")
    return "https://" + url.netloc.lower() + url.path


def origin(config):
    provider = config.get("provider")
    if provider == "github":
        return "https://api.github.com"
    if provider == "slack":
        return "https://slack.com"
    if provider == "gitlab":
        return "https://" + urlsplit(_gitlab_base(config)).netloc
    raise ValueError("unknown collaboration provider")


def identity(config):
    server = origin(config)
    if config["provider"] == "github":
        repo = _field(config, "repository", r"[^/]+/[^/]+")
        if not _path(repo):
            raise ValueError("invalid repository")
        return f"{server}/repos/{repo.lower()}/issues"
    if config["provider"] == "gitlab":
        project = _field(config, "project", r".+/.+")
        if not _path(project):
            raise ValueError("invalid GitLab project path")
        return f"{_gitlab_base(config)}/api/v4/projects/{quote(project, safe='')}"
    workspace = _field(config, "workspace", r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")
    channel = _field(config, "channel", r"[A-Z0-9]+")
    return f"https://{workspace}.slack.com/archives/{channel}"


def _row(key, title, text, citation):
    if (
        not isinstance(title, str)
        or not title.strip()
        or not isinstance(text, str)
        or len(title.encode()) > 65536
        or len(text.encode()) > 65536
    ):
        raise ValueError("invalid or oversized collaboration text")
    return {"id": key, "title": title, "text": text, "citation": citation}


def _read(get, url):
    try:
        return get(url)
    except (OSError, HTTPException) as error:
        raise ValueError("collaboration request failed") from error


def _tickets(get, endpoint, web, kind):
    github = kind == "github"
    query = {"per_page": 100}
    if github:
        query.update(state="all", sort="created", direction="asc")
    else:
        query.update(scope="all", order_by="created_at", sort="asc")
    seen = set()
    for page in range(1, 1025):
        query["page"] = page
        records = _read(get, endpoint + "?" + urlencode(query))
        if not isinstance(records, list) or len(records) > 100:
            raise ValueError("invalid ticket page")
        for record in records:
            if not isinstance(record, dict) or not record:
                raise ValueError("invalid ticket")
            number = record.get("number" if github else "iid")
            if type(number) is not int or number <= 0 or number in seen:
                raise ValueError("invalid or repeated ticket number")
            seen.add(number)
            if github and "pull_request" in record:
                continue
            body = "body" if github else "description"
            if body not in record:
                raise ValueError("missing ticket body")
            key = str(number) if github else f"{kind}:{number}"
            text = record[body]
            yield _row(
                key,
                record.get("title"),
                "" if text is None else text,
                f"{web}/{number}",
            )
        if len(records) < 100:
            return
    raise ValueError("too many ticket pages")


def _history(get, server, web, channel):
    query = {"channel": channel, "limit": 100}
    cursors = set()
    for _ in range(1025):
        data = _read(get, f"{server}/api/conversations.history?{urlencode(query)}")
        if (
            not isinstance(data, dict)
            or data.get("ok") is not True
            or data.get("is_limited", False) is not False
            or not isinstance(data.get("messages"), list)
            or type(data.get("has_more")) is not bool
        ):
            raise ValueError("incomplete Slack history")
        for message in data["messages"]:
            if not isinstance(message, dict) or "ts" not in message:
                raise ValueError("invalid Slack message")
            ts = _field(message, "ts", r"[0-9]{1,19}\.[0-9]{6}")
            yield _row(
                ts, channel, message.get("text"), web + "/p" + ts.replace(".", "")
            )
        metadata = data.get("response_metadata", {})
        if not isinstance(metadata, dict) or (
            data["has_more"] and "next_cursor" not in metadata
        ):
            raise ValueError("invalid Slack pagination metadata")
        cursor = metadata.get("next_cursor", "")
        if (
            not isinstance(cursor, str)
            or cursor in cursors
            or (data["has_more"] and not cursor)
        ):
            raise ValueError("missing or repeated Slack cursor")
        if not cursor:
            return
        cursors.add(cursor)
        query["cursor"] = cursor
    raise ValueError("too many Slack pages")


def fetch(config, get):
    collection = identity(config)
    provider = config["provider"]
    if provider == "slack":
        streams = [_history(get, origin(config), collection, config["channel"])]
    elif provider == "github":
        web = f"https://github.com/{config['repository']}/issues"
        streams = [_tickets(get, collection, web, provider)]
    else:
        web = f"{_gitlab_base(config)}/{config['project']}/-"
        streams = [
            _tickets(get, f"{collection}/{kind}", f"{web}/{kind}", kind)
            for kind in ("issues", "merge_requests")
        ]
    rows = {}
    for stream in streams:
        for row in stream:
            if row["id"] in rows or len(rows) >= 1024:
                raise ValueError("duplicate or excessive collaboration items")
            rows[row["id"]] = row
    return list(rows.values())
