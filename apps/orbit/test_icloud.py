import json
import os
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

import icloud
from sealed import seal


class ICloudTests(unittest.TestCase):
    def setUp(self):
        self.config = {
            "kind": "mail",
            "username": "a@icloud.com",
            "mailbox": "Test Folder",
            "token_env": "MAIL_TEST",
        }
        self.enterContext(
            patch.dict(os.environ, TEST_KEY="aa" * 32, MAIL_TEST="dummy-password")
        )
        self.client = self.enterContext(
            patch("icloud.imaplib.IMAP4_SSL")
        ).return_value.__enter__.return_value
        self.client.login.return_value = ("OK", [b"logged in"])
        self.client.select.return_value = ("OK", [b"1"])
        self.client.response.return_value = ("UIDVALIDITY", [b"27"])
        self.search = ("OK", [b"36"])
        raw = b"Subject: =?UTF-8?Q?Caf=C3=A9?=\r\nContent-Type: text/html\r\n\r\n<b>Launch</b>"
        self.body = (
            "OK",
            [(b"1 (BODY[]<0> {60}", raw), b" UID 36 RFC822.SIZE %d)" % len(raw)],
        )

    def test_read_only_mailbox(self):
        self.client.uid.side_effect = [self.search, self.body, self.search]
        self.assertEqual(
            icloud.fetch(self.config, None),
            [
                {
                    "id": "27-36",
                    "title": "Café",
                    "text": "Launch",
                    "citation": "icloud:mail:27-36",
                }
            ],
        )
        self.client.select.assert_called_once_with('"Test Folder"', readonly=True)
        self.assertIn("BODY.PEEK[]", self.client.uid.call_args_list[1].args[2])

    def test_partial_mail_and_concurrent_changes_never_clear_source(self):
        for replies in (
            [("OK", [b""])],
            [self.search, ("NO", [b"failure"])],
            [self.search, ("OK", [(b"1 (UID 36 RFC822.SIZE 500 BODY[]<0>", b"short")])],
            [self.search, self.body, ("OK", [b"37"])],
        ):
            with self.subTest(replies=replies), self.assertRaises(ValueError):
                self.client.uid.side_effect = replies
                icloud.fetch(self.config, None)

    def test_complete_bound_snapshot(self):
        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / "calendar.json"
        config = {
            "source": "iphone",
            "key_env": "TEST_KEY",
            "kind": "calendar",
            "path": str(path),
            "calendars": ["a"],
        }
        row = {"id": "123", "title": "Launch", "text": "Friday"}
        snapshot = {
            "kind": "calendar",
            "complete": True,
            "calendars": ["a"],
            "created": time.time(),
            "items": [row],
        }
        path.write_bytes(
            seal(
                json.dumps(snapshot).encode(),
                bytes.fromhex("aa" * 32),
                icloud.upload_aad(config),
            )
        )
        self.assertEqual(
            icloud.fetch(config, None), [dict(row, citation="icloud:calendar:123")]
        )
        for change in (
            {"complete": False},
            {"calendars": ["b"]},
            {"kind": "notes"},
            {"created": time.time() - 901},
            {"items": [row, row]},
            {"items": [dict(row, text="é" * 32769)]},
        ):
            path.write_bytes(
                seal(
                    json.dumps(snapshot | change).encode(),
                    bytes.fromhex("aa" * 32),
                    icloud.upload_aad(config),
                )
            )
            with self.assertRaises(ValueError):
                icloud.fetch(config, None)
