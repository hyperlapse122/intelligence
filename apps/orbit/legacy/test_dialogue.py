import base64
import unittest

import test_native


@unittest.skipUnless(
    test_native.os.getenv("TEST_POSTGRES_DSN") and test_native.os.getenv("LIFE_HOST"),
    "needs life host",
)
class DialogueTests(unittest.TestCase):
    setUp = test_native.DeviceTests.setUp
    post = test_native.DeviceTests.post
    enroll = test_native.DeviceTests.enroll
    local = test_native.DeviceTests.local

    def test_unicode_capture_keeps_original_when_search_excerpt_is_clipped(self):
        phone = self.enroll("phone")
        record = {
            "name": "notes.txt",
            "mime": "text/plain",
            "description": "📝" * 2048,
            "data": base64.b64encode(("😀" * 2048).encode()).decode(),
        }
        saved = self.post(phone, "capture", request_id="d" * 32, **record)
        self.assertEqual(self.local("capture_get", **saved), record)
        self.assertEqual(self.post(phone, "capture", request_id="d" * 32, **record), saved)

    def test_capture_and_chat(self):
        phone = self.enroll("phone")
        data = {
            "data": base64.b64encode(b"Atlas timeline").decode(),
            "name": "note.txt",
            "mime": "text/plain",
            "description": "",
            "request_id": "a" * 32,
        }
        saved = self.post(phone, "capture", **data)
        self.assertEqual(saved, self.post(phone, "capture", **data))
        self.post(phone, "capture", status=409, **{**data, "name": "edited"})
        self.assertEqual(self.local("capture_get", **saved)["data"], data["data"])
        turn = self.post(phone, "chat", query="Atlas")
        self.assertIn("timeline", turn["sources"][0]["text"])
        self.assertEqual(self.local("chat_history")["items"], [turn])
        self.post(phone, "capture", **{**data, "request_id": "b" * 32})
        self.assertFalse(self.local("chat_history")["items"])
        self.post(phone, "fcm", token="example")
        self.post(phone, "admin", status=403)
        self.post(phone, "activity")
        self.app.config["permissions"] = {"memory": False}
        self.post(phone, "capture_get", status=403, **saved)

    def test_optional_model_and_local_fallback(self):
        from unittest.mock import patch

        self.app.knowledge(
            {
                "action": "remember",
                "key": "atlas",
                "value": "Atlas timeline",
                "expected": 0,
            }
        )
        self.app.config["ai"] = {"chat": True}
        with patch("life_ai._completion", return_value="Summary") as model:
            self.assertEqual(self.local("chat", query="Atlas")["text"], "Summary")
            self.app.config["permissions"] = {"ai": False}
            self.assertNotEqual(self.local("chat", query="Atlas")["text"], "Summary")
            model.assert_called_once()

    def test_device_boundaries(self):
        phone = self.enroll("phone")
        self.post(phone, "capture", team="lab", status=403)
        self.post(phone, "capture_get", team="lab", status=403)
        self.post(phone, "neighborhood", offset=0)
        self.post(phone, "chat_history", team="lab")
        self.app.config["permissions"] = {"notify": False}
        self.post(phone, "fcm", token="disabled", status=403)
