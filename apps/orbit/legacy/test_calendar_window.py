import unittest
from unittest.mock import patch

import calendar_window
import drive
import graph
import icloud


class CalendarWindows(unittest.TestCase):
    def test_reject_fraction_beyond_datetime_precision(self):
        for suffix in (".0000001Z", ",00000001+09:00", "+00:00:00.0000001"):
            self.assertIsNone(calendar_window.timestamp("2027-03-01T12:00:00" + suffix))
        self.assertEqual(
            calendar_window.timestamp("2027-03-01T12:00:00.0000000Z"), 1803902400
        )

    def test_google_structured_offsets_and_cancelled(self):
        event = {
            "id": "a",
            "summary": "Meeting",
            "htmlLink": "https://calendar.google.com/a",
            "start": {"dateTime": "2026-03-01T12:00:00+02:00"},
            "end": {"dateTime": "2026-03-01T13:00:00+02:00"},
        }
        page = {
            "items": [event, {"id": "cancelled", "status": "cancelled"}],
            "nextSyncToken": "end",
        }
        rows = drive.fetch({"service": "calendar", "account": "me"}, lambda url: page)
        self.assertEqual(rows[0]["window"], [1772359200, 1772362800])
        self.assertEqual(len(rows), 1)

    def test_graph_utc_and_cancelled(self):
        event = {
            "id": "a",
            "subject": "Meeting",
            "webLink": "https://example.com/a",
            "body": {"contentType": "text", "content": "hi"},
            "start": {"dateTime": "2026-03-01T12:00:00", "timeZone": "UTC"},
            "end": {"dateTime": "2026-03-01T13:00:00", "timeZone": "UTC"},
        }
        rows = graph.fetch(
            {"resource": "calendar", "user": "u", "calendar": "c"},
            lambda *a, **kw: {"value": [event, {"isCancelled": True}]},
        )
        self.assertEqual(rows[0]["window"], [1772366400, 1772370000])
        self.assertEqual(len(rows), 1)

    def test_icloud_snapshot_times_and_unsupported_values(self):
        config = {"kind": "calendar", "path": "/tmp/snapshot", "calendars": ["a"]}
        with patch.object(
            icloud,
            "_snapshot",
            return_value=([
                {
                    "id": "a",
                    "title": "Meeting",
                    "text": "2026-03-01T12:00:00Z - 2026-03-01T13:00:00Z\nnotes",
                }
            ], 1772370900),
        ):
            self.assertEqual(
                icloud.fetch(config, None)[0]["window"], [1772366400, 1772370000]
            )
        self.assertIsNone(
            calendar_window.window("2026-03-01T12:00:00", "2026-03-01T13:00:00")
        )
        self.assertIsNone(
            calendar_window.window(
                "2026-11-01T01:30:00",
                "2026-11-01T02:30:00",
                "America/New_York",
                "America/New_York",
            )
        )
        self.assertIsNone(calendar_window.icloud("Friday"))

    def test_window_reaches_encrypted_feed_and_changes_generation(self):
        import tempfile
        from pathlib import Path
        from types import SimpleNamespace

        import sync
        from sealed import read_feed

        config = {
            "source": "cal",
            "owner": "person:ada",
            "adapter": "graph",
            "resource": "calendar",
            "interval": 60,
            "key_env": "WINDOW_TEST_KEY",
        }
        row = {
            "id": "a",
            "title": "Meeting",
            "text": "text",
            "citation": "https://example.com",
            "window": [1772366400, 1772370000],
        }
        adapter = SimpleNamespace(
            identity=lambda config: "identity",
            origin=lambda config: "",
            fetch=lambda config, get: [row],
        )
        with (
            tempfile.TemporaryDirectory() as directory,
            patch.dict("os.environ", {"WINDOW_TEST_KEY": "aa" * 32}),
        ):
            path = Path(directory) / "feed"
            sync.publish(config, path, adapter, None)
            first = read_feed(config, path)
            self.assertEqual(first["items"]["a"]["window"], row["window"])
            row["window"] = [1772366400, 1772373600]
            sync.publish(config, path, adapter, None)
            self.assertEqual(
                read_feed(config, path)["generation"], first["generation"] + 1
            )
