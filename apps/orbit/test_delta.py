import io
import json
import unittest
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit

import delta

DRIVE = {"adapter": "drive", "account": "reader", "incremental": True}
MAIL = {
    "adapter": "graph",
    "resource": "mail",
    "user": "u",
    "folder": "inbox",
    "incremental": True,
}
MAIL_BOX = "https://graph.microsoft.com/v1.0/users/u/mailFolders/inbox"
MESSAGES = MAIL_BOX + "/messages"
SELECT = "?$select=id,subject,body,webLink"
INITIAL = MESSAGES + "/delta" + SELECT
PREFER = 'IdType="ImmutableId", outlook.body-content-type="text"'


def file(key, **fields):
    return {"id": key, "name": key, "mimeType": "text/plain", **fields}


def change(key, **fields):
    return {"changeType": "file", "fileId": key, "file": file(key, **fields)}


def removed_file(key):
    return {"changeType": "file", "fileId": key, "removed": True}


def message(key, content):
    return {
        "id": key,
        "subject": key,
        "webLink": "https://outlook.office.com/mail/" + key,
        "body": {"contentType": "text", "content": content},
    }


def rows(**texts):
    return {
        key: {
            "id": key,
            "title": key,
            "text": content,
            "citation": "https://example.com/" + key,
        }
        for key, content in texts.items()
    }


def graph_link(token):
    # Graph can canonicalize the folder syntax on continuation.
    return MAIL_BOX.replace("/mailFolders/inbox", "/mailfolders('inbox')") + (
        "/messages/delta?" + token
    )


def error(status, code=None):
    return HTTPError(
        "", status, "", {}, io.BytesIO(json.dumps({"error": {"code": code}}).encode())
    )


class DeltaTests(unittest.TestCase):
    def google(self, expected):
        def get(url, *, raw=False):
            parts = urlsplit(url)
            self.assertEqual(parts.netloc, "www.googleapis.com")
            params = {key: values[0] for key, values in parse_qs(parts.query).items()}
            path = parts.path.removeprefix("/drive/v3/")
            if path in ("changes/startPageToken", "changes"):
                self.assertEqual(params["supportsAllDrives"], "true")
                if path == "changes":
                    self.assertEqual(params["includeRemoved"], "true")
                    self.assertEqual(params["includeItemsFromAllDrives"], "true")
            key = path, params.get("driveId"), params.get("pageToken")
            result = expected.pop(key)
            if isinstance(result, HTTPError):
                raise result
            self.assertIs(raw, isinstance(result, bytes))
            return result

        return get

    def graph(self, expected):
        def get(url, *, headers):
            self.assertEqual(headers.get("Prefer"), PREFER)
            result = expected.pop(url)
            if isinstance(result, HTTPError):
                raise result
            return result

        return get

    def test_shared_drive_bootstrap_and_paginated_changes(self):
        cfg = dict(DRIVE, drive_id="team")
        expected = {
            ("changes/startPageToken", "team", None): {"startPageToken": "start+&"},
            ("files", "team", None): {"files": [], "nextPageToken": "list+&"},
            ("files", "team", "list+&"): {
                "files": [file(k) for k in ("stay", "edit", "lost", "trash")],
            },
            **{
                ("files/" + key, None, None): key.encode()
                for key in ("stay", "edit", "lost", "trash")
            },
        }
        api = self.google(expected)

        def get(url, **kwargs):
            if urlsplit(url).path.endswith("/files"):
                self.assertNotIn(("changes/startPageToken", "team", None), expected)
            return api(url, **kwargs)

        before, cursor = delta.sync(cfg, get, {}, None)
        self.assertEqual(set(before), {"stay", "edit", "lost", "trash"})
        self.assertFalse(expected)

        expected.update(
            {
                ("changes", "team", "start+&"): {
                    "changes": [],
                    "nextPageToken": "next+",
                },
                ("changes", "team", "next+"): {
                    "changes": [
                        removed_file("lost"),
                        change("trash", trashed=True),
                        change("edit", name="new title"),
                        change("add"),
                    ],
                    "newStartPageToken": "done",
                },
                ("files/edit", None, None): b"updated",
                ("files/add", None, None): b"new",
            }
        )
        after, cursor = delta.sync(cfg, get, before, cursor)
        self.assertEqual(
            {k: r["text"] for k, r in after.items()},
            {"stay": "stay", "edit": "updated", "add": "new"},
        )
        self.assertEqual(after["edit"]["title"], "new title")
        self.assertEqual(set(before), {"stay", "edit", "lost", "trash"})
        self.assertFalse(expected)

        expected[("changes", "team", "done")] = {
            "changes": [],
            "newStartPageToken": "done",
        }
        self.assertEqual(delta.sync(cfg, get, after, cursor), (after, cursor))
        self.assertFalse(expected)

    def test_user_scope_tracks_member_drive_edits_and_membership(self):
        expected = {
            ("drives", None, None): {"drives": [], "nextPageToken": "more"},
            ("drives", None, "more"): {"drives": [{"id": "team"}]},
            ("changes/startPageToken", None, None): {"startPageToken": "u1"},
            ("changes/startPageToken", "team", None): {"startPageToken": "t1"},
            ("files", None, None): {"files": [file("mine"), file("teamdoc")]},
            ("files/mine", None, None): b"my note",
            ("files/teamdoc", None, None): b"first",
        }
        get = self.google(expected)
        before, cursor = delta.sync(DRIVE, get, {}, None)
        self.assertFalse(expected)

        expected.update(
            {
                ("drives", None, None): {"drives": [{"id": "team"}]},
                ("changes", None, "u1"): {"changes": [], "newStartPageToken": "u2"},
                ("changes", "team", "t1"): {
                    "changes": [change("teamdoc"), change("outside")],
                    "newStartPageToken": "t2",
                },
                ("files", None, None): {"files": [file("mine"), file("teamdoc")]},
                ("files/teamdoc", None, None): b"team edit",
            }
        )
        after, cursor = delta.sync(DRIVE, get, before, cursor)
        self.assertEqual(
            {k: r["text"] for k, r in after.items()},
            {"mine": "my note", "teamdoc": "team edit"},
        )
        self.assertFalse(expected)

        expected.update(
            {
                ("drives", None, None): {"drives": []},
                ("changes/startPageToken", None, None): {"startPageToken": "u3"},
                ("files", None, None): {"files": [file("mine")]},
                ("files/mine", None, None): b"my note",
            }
        )
        after, _ = delta.sync(DRIVE, get, after, cursor)
        self.assertEqual(set(after), {"mine"})
        self.assertFalse(expected)

    def test_drive_query_membership_comes_from_files_list(self):
        cfg = dict(DRIVE, drive_id="team", query="name contains 'red & blue'")
        expected = {
            ("changes/startPageToken", "team", None): {"startPageToken": "old"},
            ("files", "team", None): {"files": [file("stay"), file("left")]},
            ("files/stay", None, None): b"unchanged",
            ("files/left", None, None): b"old",
        }

        def get(url, **kwargs):
            parts = urlsplit(url)
            if parts.path.endswith("/files"):
                self.assertEqual(
                    parse_qs(parts.query)["q"],
                    ["trashed = false and (name contains 'red & blue')"],
                )
            return self.google(expected)(url, **kwargs)

        before, cursor = delta.sync(cfg, get, {}, None)
        expected.update(
            {
                ("changes", "team", "old"): {
                    "changes": [change("left"), change("entered")],
                    "newStartPageToken": "fresh",
                },
                ("files", "team", None): {"files": [file("stay"), file("entered")]},
                ("files/entered", None, None): b"new match",
            }
        )
        after, _ = delta.sync(cfg, get, before, cursor)
        self.assertEqual(
            {k: r["text"] for k, r in after.items()},
            {"stay": "unchanged", "entered": "new match"},
        )
        self.assertFalse(expected)

    def test_drive_expiry_discards_changes_and_reconciles(self):
        cfg = dict(DRIVE, drive_id="team")
        expected = {
            ("changes", "team", "old"): {
                "changes": [change("discard")],
                "nextPageToken": "two",
            },
            ("changes", "team", "two"): error(410),
            ("changes/startPageToken", "team", None): {"startPageToken": "fresh"},
            ("files", "team", None): {"files": [file("present")]},
            ("files/present", None, None): b"full",
        }
        after, cursor = delta.sync(
            cfg, self.google(expected), rows(stale="old"), '{"team":"old"}'
        )
        self.assertEqual({k: r["text"] for k, r in after.items()}, {"present": "full"})
        self.assertFalse(expected)
        expected[("changes", "team", "fresh")] = {
            "changes": [],
            "newStartPageToken": "fresh",
        }
        self.assertEqual(
            delta.sync(cfg, self.google(expected), after, cursor), (after, cursor)
        )

    def test_graph_bootstrap_merge_order_and_sparse_updates(self):
        first = graph_link("$deltatoken=first%2B")
        next_page = graph_link("$skiptoken=page%2B")
        last = graph_link("$deltatoken=last%2B")
        tombstone = {"@removed": {"reason": "deleted"}}
        expected = {
            INITIAL: {
                "value": [message("stay", "kept"), message("lost", "old")],
                "@odata.deltaLink": first,
            },
        }
        get = self.graph(expected)
        before, cursor = delta.sync(MAIL, get, {}, None)
        self.assertEqual(cursor, first)
        expected.update(
            {
                first: {
                    "value": [
                        dict(id="lost", **tombstone),
                        message("r=", "new"),
                        {"id": "stay", "isRead": True},
                    ],
                    "@odata.nextLink": next_page,
                },
                next_page: {
                    "value": [dict(id="r=", **tombstone), message("added", "hello")],
                    "@odata.deltaLink": last,
                },
                MESSAGES + "/r%3D" + SELECT: message("r=", "current"),
                MESSAGES + "/stay" + SELECT: message("stay", "kept"),
            }
        )
        after, cursor = delta.sync(MAIL, get, before, cursor)
        self.assertEqual(
            {k: r["text"] for k, r in after.items()},
            {"r%3D": "current", "stay": "kept", "added": "hello"},
        )
        self.assertEqual(cursor, last)
        self.assertEqual(set(before), {"stay", "lost"})
        self.assertFalse(expected)

    def test_graph_expiry_restarts_from_empty(self):
        first = graph_link("$deltatoken=expired")
        next_page = graph_link("$skiptoken=expired-later")
        final = graph_link("$deltatoken=fresh")
        for expired in (error(410), error(404, "syncStateNotFound")):
            with self.subTest(status=expired.code):
                expected = {
                    first: {
                        "value": [message("discard", "discard")],
                        "@odata.nextLink": next_page,
                    },
                    next_page: expired,
                    INITIAL: {
                        "value": [message("current", "fresh")],
                        "@odata.deltaLink": final,
                    },
                }
                after, cursor = delta.sync(
                    MAIL, self.graph(expected), rows(stale="old"), first
                )
                self.assertEqual(set(after), {"current"})
                self.assertEqual(cursor, final)
                self.assertFalse(expected)

    def test_graph_message_lookup_requires_folder_access_before_removal(self):
        cursor = graph_link("$deltatoken=old")
        next_cursor = graph_link("$deltatoken=new")
        prior = rows(gone="previous", kept="unchanged")
        for folder in ({"id": "inbox"}, error(404, "ErrorFolderNotFound")):
            with self.subTest(folder=folder):
                expected = {
                    cursor: {
                        "value": [{"id": "gone", "isRead": True}],
                        "@odata.deltaLink": next_cursor,
                    },
                    MESSAGES + "/gone" + SELECT: error(404, "ErrorItemNotFound"),
                    MAIL_BOX + "?$select=id": folder,
                }
                get = self.graph(expected)
                if isinstance(folder, HTTPError):
                    with self.assertRaises(HTTPError) as raised:
                        delta.sync(MAIL, get, prior, cursor)
                    self.assertIs(raised.exception, folder)
                    folder.close()
                else:
                    self.assertEqual(
                        delta.sync(MAIL, get, prior, cursor),
                        (rows(kept="unchanged"), next_cursor),
                    )
                self.assertEqual(prior, rows(gone="previous", kept="unchanged"))
                self.assertFalse(expected)

    def test_graph_failed_continuations_leave_previous_rows_usable(self):
        first = graph_link("$deltatoken=old")
        next_page = graph_link("$skiptoken=two")
        prior = rows(persisted="prior")
        for failed_page, failure in [
            ({"value": []}, ValueError),
            ({"value": [], "@odata.nextLink": first}, ValueError),
            (
                {
                    "value": [],
                    "@odata.deltaLink": "https://other.example/v1.0/messages/delta?a",
                },
                ValueError,
            ),
            (error(403), HTTPError),
        ]:
            with self.subTest(failure=failed_page):
                expected = {
                    first: {
                        "value": [message("unsaved", "new")],
                        "@odata.nextLink": next_page,
                    },
                    next_page: failed_page,
                }
                with self.assertRaises(failure):
                    delta.sync(MAIL, self.graph(expected), prior, first)
                self.assertEqual(prior, rows(persisted="prior"))
                self.assertFalse(expected)

    def test_drive_failed_download_and_incomplete_pagination_leave_prior_rows(self):
        cfg = dict(DRIVE, drive_id="team")
        prior = rows(persisted="prior")
        for final, downloads, failure in [
            ({"changes": [change("new")]}, {}, ValueError),
            ({"changes": [change("new")], "nextPageToken": "two"}, {}, ValueError),
            (
                {"changes": [change("new")], "newStartPageToken": "fresh"},
                {("files/new", None, None): error(404)},
                HTTPError,
            ),
        ]:
            with self.subTest(final=final):
                expected = {
                    ("changes", "team", "old"): {
                        "changes": [removed_file("persisted")],
                        "nextPageToken": "two",
                    },
                    ("changes", "team", "two"): final,
                    **downloads,
                }
                with self.assertRaises(failure):
                    delta.sync(cfg, self.google(expected), prior, '{"team":"old"}')
                self.assertEqual(prior, rows(persisted="prior"))
                self.assertFalse(expected)


if __name__ == "__main__":
    unittest.main()
