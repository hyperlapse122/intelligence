"""Exercise real loopback I/O without redirecting production FCM traffic."""

import json
import os
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from unittest.mock import patch

import httpx

import android_push
import test_native


@unittest.skipUnless(
    os.getenv("TEST_POSTGRES_DSN") and os.getenv("LIFE_HOST"),
    "requires PostgreSQL and life_host",
)
class RefreshDeliveryTests(unittest.TestCase):
    setUp = test_native.DeviceTests.setUp
    enroll = test_native.DeviceTests.enroll
    post = test_native.DeviceTests.post
    local = test_native.DeviceTests.local

    def test_loopback_delivery_and_authenticated_refresh(self):
        phone = self.enroll("phone")
        self.post(phone, "fcm", token="local-test")
        initial = self.post(phone, "corpus_delta", cursor="")
        received = []

        class Receiver(BaseHTTPRequestHandler):
            def do_POST(self):
                payload = json.loads(
                    self.rfile.read(int(self.headers["Content-Length"]))
                )
                received.append((self.path, payload["message"]))
                self.send_response(200)
                self.end_headers()

            def log_message(self, *args):
                pass

        server = HTTPServer(("127.0.0.1", 0), Receiver)
        self.addCleanup(server.server_close)
        worker = threading.Thread(
            target=server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True
        )
        worker.start()
        self.addCleanup(worker.join)
        self.addCleanup(server.shutdown)
        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / "fixture"
        path.write_text("local-only")
        self.enterContext(patch.dict(os.environ, {"ORBIT_TEST_FCM": str(path)}))
        self.app.config["fcm"] = {
            "project_id": "local",
            "token_path_env": "ORBIT_TEST_FCM",
        }
        self.app.knowledge(
            {
                "action": "remember",
                "key": "local",
                "value": "local document",
                "expected": 0,
            }
        )

        class LocalClient(httpx.Client):
            def post(self, url, **kwargs):
                target = httpx.URL(url)
                if target.host != "fcm.googleapis.com":
                    raise AssertionError("unexpected destination")
                return super().post(
                    f"http://127.0.0.1:{server.server_port}{target.path}", **kwargs
                )

        with patch("android_push.httpx.Client", LocalClient):
            self.assertTrue(android_push.flush(self.app))
            self.assertFalse(android_push.flush(self.app))
            self.app.knowledge(
                {
                    "action": "remember",
                    "key": "another",
                    "value": "New data",
                    "expected": 0,
                }
            )
            self.assertTrue(android_push.flush(self.app))
            self.assertEqual(received.pop(), received[0])
            self.post(
                phone,
                "personal_insights",
                op="save",
                record={"kind": "habit", "name": "Read", "id": "read"},
            )
            self.assertTrue(android_push.flush(self.app))
            self.assertEqual(received.pop(), received[0])
            self.post(phone, "autonomy", op="list")
            self.assertFalse(android_push.flush(self.app))
            self.post(phone, "autonomy", op="create", query="Research")
            self.assertTrue(self.local("activity")["research"])
            self.assertEqual(self.post(phone, "activity", team="lab")["research"], {})
            self.assertTrue(android_push.flush(self.app))
            self.assertEqual(received.pop(), received[0])
            self.assertFalse(android_push.flush(self.app))
        fixture = (
            Path(__file__).resolve().parents[1]
            / "android/src/test/resources/orbit-refresh.json"
        )
        self.assertEqual(
            received,
            [
                (
                    "/v1/projects/local/messages:send",
                    {
                        "token": "local-test",
                        "data": json.loads(fixture.read_text()),
                        "android": {"collapse_key": "orbit-refresh"},
                    },
                )
            ],
        )
        update = self.post(phone, "corpus_delta", cursor=initial["cursor"])
        self.assertIn("local document", [item["text"] for item in update["upserts"]])
