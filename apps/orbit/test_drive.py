import base64
import io
import unittest
import zipfile
from urllib.parse import parse_qs, urlsplit

import drive

ACCOUNT = {"account": "reader@example.com"}


def workbook():
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as archive:
        archive.writestr(
            "content.xml",
            """
            <root xmlns:t="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
                  xmlns:p="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
                <t:table t:name="A"><p:p>first</p:p></t:table>
                <t:table t:name="B"><p:p>last</p:p></t:table>
            </root>""",
        )
    return data.getvalue()


class WorkspaceTests(unittest.TestCase):
    def test_shared_drive_after_empty_page(self):
        def get(url, *, raw=False):
            parts = urlsplit(url)
            params = parse_qs(parts.query)
            self.assertEqual(parts.netloc, "www.googleapis.com")
            if parts.path == "/drive/v3/files":
                self.assertEqual(params["corpora"], ["drive"])
                self.assertEqual(params["driveId"], ["team"])
                self.assertEqual(params["includeItemsFromAllDrives"], ["true"])
                self.assertEqual(params["supportsAllDrives"], ["true"])
                self.assertEqual(
                    params["q"], ["trashed = false and (name contains 'A&B')"]
                )
                if "pageToken" not in params:
                    return {"files": [], "nextPageToken": "a+b&="}
                self.assertEqual(params["pageToken"], ["a+b&="])
                return {
                    "files": [
                        {
                            "id": k,
                            "name": k,
                            "mimeType": "application/vnd.google-apps." + k,
                        }
                        for k in ("document", "presentation", "spreadsheet", "folder")
                    ]
                    + [{"id": "note", "name": "note", "mimeType": "text/markdown"}]
                }
            self.assertTrue(raw)
            if parts.path == "/drive/v3/files/note":
                self.assertEqual(params["alt"], ["media"])
                return b"hello"
            if parts.path == "/drive/v3/files/spreadsheet/export":
                self.assertEqual(
                    params["mimeType"],
                    ["application/vnd.oasis.opendocument.spreadsheet"],
                )
                return workbook()
            self.assertEqual(params["mimeType"], ["text/plain"])
            return b"report"

        config = dict(ACCOUNT, drive_id="team", query="name contains 'A&B'")
        rows = drive.fetch(config, get)
        self.assertEqual(
            {r["id"]: r["text"] for r in rows},
            {
                "document": "report",
                "presentation": "report",
                "spreadsheet": "A\nfirst\nB\nlast",
                "note": "hello",
            },
        )
        self.assertEqual(
            rows[0]["citation"], "https://drive.google.com/open?id=document"
        )

    def test_refuses_partial_snapshots(self):
        file = {"id": "doc", "name": "doc", "mimeType": "text/plain"}
        for page in (
            {},
            {"files": [], "incompleteSearch": True},
            {"files": [], "nextPageToken": "cycle"},
            {"files": [file, file]},
            {"files": [], "nextPageToken": None},
            {"files": [dict(file, id=str(i)) for i in range(1025)]},
        ):
            with self.subTest(keys=list(page)), self.assertRaises(ValueError):
                drive.fetch(
                    ACCOUNT, lambda url, raw=False, page=page: b"text" if raw else page
                )
        with self.assertRaises(ValueError):
            drive.fetch(
                ACCOUNT,
                lambda url, raw=False: b"x" * 65537 if raw else {"files": [file]},
            )

    def test_gmail_reads_body_instead_of_snippet(self):
        config = dict(ACCOUNT, service="gmail", query="label:project")

        def get(url):
            self.assertTrue(
                url.startswith(
                    "https://gmail.googleapis.com/gmail/v1/users/reader%40example.com/messages"
                )
            )
            if url.endswith("/abcd?format=raw"):
                data = b"Subject: Reminder\r\n\r\nEntire message"
                return {"id": "abcd", "raw": base64.urlsafe_b64encode(data).decode()}
            return {"messages": [{"id": "abcd"}]}

        (row,) = drive.fetch(config, get)
        self.assertEqual((row["title"], row["text"]), ("Reminder", "Entire message"))
        self.assertEqual(drive.fetch(config, lambda url: {"resultSizeEstimate": 0}), [])

    def test_calendar_requires_complete_last_page(self):
        config = dict(ACCOUNT, service="calendar")
        page = {
            "items": [
                {
                    "id": "event1",
                    "summary": "Team day",
                    "start": {"date": "2027-03-01"},
                    "end": {"date": "2027-03-02"},
                    "htmlLink": "https://calendar.google.com/event?eid=test",
                }
            ]
        }
        with self.assertRaises(ValueError):
            drive.fetch(config, lambda url: page)
        page["nextSyncToken"] = "end"
        (row,) = drive.fetch(config, lambda url: page)
        self.assertEqual(row["text"], "2027-03-01\n2027-03-02")
        self.assertNotEqual(
            drive.identity(config), drive.identity(dict(config, calendar_id="other"))
        )
