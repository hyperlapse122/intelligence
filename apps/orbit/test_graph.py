import unittest
from urllib.error import HTTPError

import graph

BASE = "https://graph.microsoft.com/v1.0"
MAIL = {"resource": "mail", "user": "u", "folder": "inbox"}
MESSAGE = {
    "id": "123",
    "subject": "Review",
    "webLink": "https://outlook.office.com/mail/123",
    "body": {"contentType": "text", "content": "A < B"},
}


class GraphTests(unittest.TestCase):
    def test_list_indexes_selected_columns_only(self):
        cfg = {
            "resource": "list",
            "site": "site",
            "list": "tasks",
            "fields": ["Title", "Status"],
        }

        def page(url, **kwargs):
            self.assertEqual(
                url,
                BASE
                + "/sites/site/lists/tasks/items?expand=fields(select=Title,Status)",
            )
            return {
                "value": [
                    {
                        "id": "7",
                        "webUrl": "https://example.sharepoint.com/7",
                        "fields": {
                            "Title": "Plan",
                            "Status": "ready",
                            "Extra": "hidden",
                        },
                    }
                ]
            }

        (row,) = graph.fetch(cfg, page)
        self.assertEqual(
            (row["title"], row["text"]), ("Plan", "Title: Plan\nStatus: ready")
        )

    def test_mail_preserves_pagination_and_body(self):
        next_page = (
            BASE + "/users/u/mailFolders/inbox/messages?$skip=20&$skiptoken=a%2Bb"
        )
        pages = {
            BASE
            + "/users/u/mailFolders/inbox/messages?$select=id,subject,body,webLink": {
                "value": [],
                "@odata.nextLink": next_page,
            },
            next_page: {"value": [MESSAGE]},
        }
        rows = graph.fetch(MAIL, lambda url, **kw: pages[url])
        self.assertEqual(
            rows,
            [
                {
                    "id": "123",
                    "title": "Review",
                    "text": "A < B",
                    "citation": MESSAGE["webLink"],
                }
            ],
        )

    def test_channel_includes_replies_and_excludes_deleted_messages(self):
        team = {"resource": "teams", "team": "t", "channel": "19:x@y"}
        messages = BASE + "/teams/t/channels/19%3Ax%40y/messages"
        post = {
            "id": "1",
            "webUrl": "https://teams.microsoft.com/l/message/1",
            "body": {"contentType": "html", "content": "<p>R&amp;D</p>"},
        }
        pages = {
            messages: {"value": [post]},
            messages + "/1/replies": {
                "value": [
                    dict(post, id="2"),
                    {"id": "3", "deletedDateTime": "2025-01-01T00:00:00Z"},
                ]
            },
        }
        rows = graph.fetch(team, lambda url, **kw: pages[url])
        self.assertEqual(
            [(r["id"], r["text"]) for r in rows], [("1", "R&D"), ("1/2", "R&D")]
        )

    def test_calendar_retains_time_and_timezone(self):
        config = {"resource": "calendar", "user": "u", "calendar": "c"}
        event = dict(
            MESSAGE,
            start={"dateTime": "2026-03-01T12:00:00", "timeZone": "UTC"},
            end={"dateTime": "2026-03-01T13:00:00", "timeZone": "UTC"},
        )
        rows = graph.fetch(config, lambda *a, **kw: {"value": [event]})
        self.assertEqual(
            rows[0]["text"], "2026-03-01T12:00:00 UTC to 2026-03-01T13:00:00 UTC\nA < B"
        )

    def test_files_ignore_folders_and_preauthorized_urls(self):
        config = {"resource": "files", "drive": "d", "folder": "f"}
        file = {
            "id": "x",
            "name": "plan.md",
            "file": {},
            "description": "Project outline",
            "webUrl": "https://example.sharepoint.com/plan.md",
        }
        file["@microsoft.graph.downloadUrl"] = "https://example.com/private"
        rows = graph.fetch(
            config, lambda *a, **kw: {"value": [file, {"id": "y", "folder": {}}]}
        )
        self.assertEqual(
            rows,
            [
                {
                    "id": "x",
                    "title": "plan.md",
                    "text": "Project outline",
                    "citation": file["webUrl"],
                }
            ],
        )

    def test_failed_continuation_never_returns_first_page(self):
        next_page = BASE + "/users/u/mailFolders/inbox/messages?$skip=10"
        initial = {"value": [MESSAGE], "@odata.nextLink": next_page}
        for page in [
            {"error": {"code": "InvalidAuthenticationToken"}, "value": []},
            {"value": [], "@odata.nextLink": next_page},
            {"value": [], "@odata.nextLink": "https://example.com/"},
            {"value": [], "@odata.nextLink": None},
            {"value": [MESSAGE]},
            {"value": [{"id": "2"}]},
            {
                "value": [
                    dict(
                        MESSAGE,
                        id="2",
                        body={"contentType": "text", "content": "é" * 32769},
                    )
                ]
            },
            {"value": [dict(MESSAGE, id=str(i + 1000)) for i in range(1024)]},
        ]:
            pages = iter([initial, page])
            with self.assertRaises(ValueError):
                graph.fetch(MAIL, lambda *a, pages=pages, **kw: next(pages))

    def test_auth_failure_does_not_publish_an_empty_collection(self):
        def denied(url, **kwargs):
            raise HTTPError(url, 403, "Access denied", {}, None)

        with self.assertRaisesRegex(ValueError, "denied access"):
            graph.fetch(MAIL, denied)

    def test_distinct_scopes_cannot_reuse_identity(self):
        self.assertNotEqual(
            graph.identity(MAIL), graph.identity(dict(MAIL, folder="other"))
        )
        with self.assertRaises(ValueError):
            graph.identity(dict(MAIL, user=".."))
