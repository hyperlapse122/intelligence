import json
import os
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

import icloud
import sealed
import sync
import upload


class UploadTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(
            patch.dict(os.environ, TEST_KEY="aa" * 32, UPLOAD="u" * 32, EVENT="e" * 32)
        )
        self.headers = {"Authorization": "Bearer " + os.environ["UPLOAD"]}
        self.path = (
            Path(self.enterContext(tempfile.TemporaryDirectory())) / "calendar.json"
        )
        self.config = {
            "adapter": "icloud",
            "source": "iphone",
            "key_env": "TEST_KEY",
            "owner": "person:ada",
            "kind": "calendar",
            "calendars": ["a"],
            "path": str(self.path),
            "upload_secret_env": "UPLOAD",
            "event_secret_env": "EVENT",
        }
        self.created = time.time() - 30
        self.row = {"id": "event", "title": "Launch", "text": "Friday"}
        self.snapshot = {
            "kind": "calendar",
            "calendars": ["a"],
            "created": self.created,
            "complete": True,
            "items": [self.row],
        }

    def send(self, **changes):
        return upload.receive(
            self.config, self.headers, json.dumps(self.snapshot | changes).encode()
        )

    def test_only_personal_snapshot_with_separate_upload_credential(self):
        body = json.dumps(self.snapshot).encode()
        for change in [
            {"adapter": "drive"},
            {"owner": "team:ada"},
            {"kind": "mail"},
            {"upload_secret_env": "MISSING"},
            {"event_secret_env": "UPLOAD"},
        ]:
            with self.subTest(change=change):
                self.assertFalse(
                    upload.receive(self.config | change, self.headers, body)
                )
        for headers in [{}, {"Authorization": "Bearer " + os.environ["EVENT"]}]:
            self.assertFalse(upload.receive(self.config, headers, body))
        self.assertFalse(self.path.exists())

    def test_feed_expiry_and_events_share_one_upload_revision(self):
        self.assertTrue(self.send())
        config = self.config | {"interval": 900}
        feed = self.path.with_name("feed")
        with patch.object(icloud, "read_snapshot", wraps=icloud.read_snapshot) as read:
            sync.publish(config, feed, icloud, None)
            read.assert_called_once_with(config)
        saved = sealed.read_feed(config, feed)
        self.assertEqual(saved["items"]["event"]["title"], "Launch")
        self.assertEqual(saved["expires"], int(self.created) + 900)

    def test_rejected_upload_cannot_replace_complete_file(self):
        self.assertTrue(self.send())
        previous = self.path.read_bytes()
        self.snapshot["created"] += 1
        for change in [
            {"kind": "notes"},
            {"calendars": ["b"]},
            {"path": "elsewhere"},
            {"created": time.time() + 100},
            {"complete": False},
            {"items": [self.row] * 2},
            {"items": [dict(self.row, title="é" * 32769)]},
        ]:
            with self.subTest(change=change):
                self.assertFalse(self.send(**change))
                self.assertEqual(self.path.read_bytes(), previous)
        self.assertEqual(list(self.path.parent.iterdir()), [self.path])

    def test_withdrawal_blocks_delayed_exports_until_new_snapshot(self):
        self.assertTrue(self.send())
        self.assertEqual(
            icloud.fetch(self.config, None),
            [dict(self.row, citation="icloud:calendar:event")],
        )
        marker = {
            "kind": "calendar",
            "calendars": ["a"],
            "created": self.created + 1,
            "complete": False,
        }
        self.assertTrue(
            upload.receive(self.config, self.headers, json.dumps(marker).encode())
        )
        self.assertFalse(self.send())
        self.assertFalse(self.send(created=marker["created"]))
        with self.assertRaises(ValueError):
            icloud.fetch(self.config, None)
        self.assertTrue(self.send(created=self.created + 2, items=[]))
        self.assertEqual(icloud.fetch(self.config, None), [])

    def test_notes_must_be_fresh_at_delivery_only(self):
        self.config.update(kind="notes", calendars=[])
        self.snapshot.update(kind="notes", calendars=[])
        self.assertFalse(self.send(created=time.time() - 901))
        self.assertTrue(self.send())
        with patch("time.time", return_value=self.created + 3600):
            self.assertEqual(icloud.fetch(self.config, None)[0]["title"], "Launch")

    def test_revision_conflict_requires_reconciliation_even_for_newer_capture(self):
        self.assertEqual(upload.handle(self.config, self.headers, b"")[0], 403)
        self.config["upload_policy"] = "revision"
        self.assertEqual(upload.handle(self.config, {}, b"")[0], 403)
        status, data, wake = upload.handle(self.config, self.headers, b"")
        self.assertEqual(
            (status, json.loads(data), wake),
            (200, {"revision": "empty", "snapshot": None}, False),
        )
        base = self.headers | {"X-Snapshot-Revision": "empty"}
        original = json.dumps(self.snapshot).encode()
        status, revision, wake = upload.handle(self.config, base, original)
        self.assertEqual((status, wake), (202, True))
        self.assertEqual(
            upload.handle(self.config, base, original), (202, revision, False)
        )
        newer = json.dumps(
            dict(self.snapshot, created=self.created + 1, items=[])
        ).encode()
        for headers in (self.headers, base):
            self.assertEqual(
                upload.handle(self.config, headers, newer), (409, b"", False)
            )
        current = json.loads(upload.handle(self.config, self.headers, b"")[1])
        self.assertEqual(
            current, {"revision": revision.decode(), "snapshot": self.snapshot}
        )
        marker = dict(self.snapshot, complete=False)
        del marker["items"]
        status, withdrawn, _ = upload.handle(
            self.config,
            self.headers | {"X-Snapshot-Revision": current["revision"]},
            json.dumps(marker).encode(),
        )
        self.assertEqual(status, 202)
        self.assertNotEqual(revision, withdrawn)
        self.assertEqual(upload.handle(self.config, base, original)[0], 409)
        self.assertEqual(icloud.read_snapshot(self.config), marker)

    def test_only_one_process_can_commit_from_the_same_revision(self):
        from concurrent.futures import ProcessPoolExecutor
        from multiprocessing import get_context

        self.config["upload_policy"] = "revision"
        headers = self.headers | {"X-Snapshot-Revision": "empty"}
        with ProcessPoolExecutor(
            max_workers=2, mp_context=get_context("spawn")
        ) as pool:
            futures = [
                pool.submit(
                    upload.handle,
                    self.config,
                    headers,
                    json.dumps(
                        dict(self.snapshot, items=[dict(self.row, title=title)])
                    ).encode(),
                )
                for title in ("phone", "tablet")
            ]
            replies = [future.result(timeout=15) for future in futures]
        self.assertEqual(sorted(reply[0] for reply in replies), [202, 409])
        winner = next(i for i, reply in enumerate(replies) if reply[0] == 202)
        self.assertEqual(
            icloud.fetch(self.config, None)[0]["title"], ("phone", "tablet")[winner]
        )
