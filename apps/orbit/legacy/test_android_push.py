import os
import tempfile
import unittest
from contextlib import nullcontext
from pathlib import Path
from unittest.mock import Mock, patch

import android_push
import httpx


def unregistered():
    detail = {
        "@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError",
        "errorCode": "UNREGISTERED",
    }
    return httpx.Response(404, json={"error": {"details": [detail]}})


class AndroidPushTests(unittest.TestCase):
    def setUp(self):
        self.path = Path(self.enterContext(tempfile.TemporaryDirectory())) / "token"
        self.path.write_text("first\n")
        self.enterContext(patch.dict(os.environ, {"TEST_ACCESS_FILE": str(self.path)}))
        self.app = Mock(
            person="owner",
            config={
                "fcm": {"project_id": "sample", "token_path_env": "TEST_ACCESS_FILE"}
            },
        )
        self.device = {"push": {"token": "apple"}, "notified": "previous"}
        android_push.register(self.device, "one:abc")
        self.state = {
            "devices": {"phone": self.device},
            "snapshot": {},
            "jobs": {},
            "proposals": {"private": "content"},
        }
        self.enterContext(
            patch("life_store.edit", return_value=nullcontext(self.state))
        )
        client = self.enterContext(patch("android_push.httpx.Client"))
        self.post = client.return_value.__enter__.return_value.post
        self.post.return_value = httpx.Response(200)

    def test_opaque_refresh_and_rotation(self):
        self.assertTrue(android_push.flush(self.app))
        self.post.assert_called_once_with(
            "https://fcm.googleapis.com/v1/projects/sample/messages:send",
            headers={"Authorization": "Bearer first"},
            json={
                "message": {
                    "token": "one:abc",
                    "data": {"refresh": "1"},
                    "android": {"collapse_key": "orbit-refresh"},
                }
            },
        )
        android_push.register(self.device, "one:abc")
        self.assertFalse(android_push.flush(self.app))
        self.state["jobs"]["job"] = {"status": "done"}
        self.assertTrue(android_push.flush(self.app))
        android_push.register(self.device, "two")
        self.assertTrue(android_push.flush(self.app))
        self.assertEqual(self.post.call_args.kwargs["json"]["message"]["token"], "two")
        self.assertEqual(self.device["notified"], "previous")

    def test_retry_only_failed_device_with_fresh_bearer(self):
        other = self.state["devices"]["tablet"] = {}
        android_push.register(other, "tablet")
        self.post.side_effect = [
            httpx.Response(429),
            httpx.Response(200),
            httpx.ReadTimeout("timeout"),
            httpx.Response(404, text="missing project"),
            httpx.Response(200),
        ]
        for _ in range(3):
            with self.assertRaisesRegex(RuntimeError, "FCM delivery incomplete"):
                android_push.flush(self.app)
        self.path.write_text("second")
        self.assertTrue(android_push.flush(self.app))
        self.assertFalse(android_push.flush(self.app))
        self.assertEqual(
            self.post.call_args.kwargs["headers"]["Authorization"], "Bearer second"
        )
        self.assertEqual(
            [c.kwargs["json"]["message"]["token"] for c in self.post.call_args_list],
            ["one:abc", "tablet", "one:abc", "one:abc", "one:abc"],
        )

    def test_unregistered_only_removes_matching_token(self):
        def rotate(*args, **kwargs):
            android_push.register(self.device, "replacement")
            return unregistered()

        self.post.side_effect = rotate
        android_push.flush(self.app)
        self.assertEqual(self.device["fcm"]["token"], "replacement")
        self.post.side_effect = None
        self.post.return_value = unregistered()
        android_push.flush(self.app)
        self.assertEqual(
            self.device, {"push": {"token": "apple"}, "notified": "previous"}
        )
        self.assertFalse(android_push.flush(self.app))

    def test_invalid_registration_preserves_device(self):
        for value in (None, "", "a b", "x\n", "a" * 4097):
            with self.assertRaises(ValueError):
                android_push.register(self.device, value)
        self.assertEqual(self.device["fcm"]["token"], "one:abc")
