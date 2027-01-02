import http.client
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from contextlib import closing
from pathlib import Path

from sealed import unseal

SYNC = Path(__file__).with_name("sync.py")
EVENT_SECRET = "test-secret-for-local-refresh-only"
TIMEOUT = 5


class LiveSyncTests(unittest.TestCase):
    def setUp(self):
        workspace = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.root = workspace / "documents"
        self.root.mkdir()
        self.document = self.root / "notes.md"
        self.document.write_text("Initial notes", encoding="utf8")
        self.config_path = workspace / "source.json"
        self.snapshot = workspace / "snapshot.json"
        self.log_path = workspace / "sync.log"
        self.port = None

    def start_sync(self, *, interval=60, event=False, **binding):
        config = {
            "adapter": "documents",
            "readers": ["ada"],
            "key_env": "TEST_FEED_KEY",
            "root": str(self.root),
            "source": "notes",
            "owner": "team:docs",
            "interval": interval,
        }
        config.update(binding)
        if event:
            with socket.socket() as reserved:
                reserved.bind(("127.0.0.1", 0))
                self.port = reserved.getsockname()[1]
            config.update(event_port=self.port, event_secret_env="SYNC_TEST_SECRET")
        self.config_path.write_text(json.dumps(config), encoding="utf8")
        env = dict(
            os.environ,
            SYNC_TEST_SECRET=EVENT_SECRET,
            TEST_FEED_KEY="ab" * 32,
            UPLOAD_TEST_SECRET="u" * 32,
            PYTHONDONTWRITEBYTECODE="1",
        )
        with self.log_path.open("wb") as log:
            self.process = subprocess.Popen(
                [sys.executable, str(SYNC), str(self.config_path), str(self.snapshot)],
                env=env,
                stderr=log,
            )
        self.addCleanup(self.stop_sync, self.process)

    @staticmethod
    def stop_sync(process):
        if process.poll() is None:
            process.terminate()
        try:
            process.wait(timeout=TIMEOUT)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=TIMEOUT)

    def wait_for_snapshot(self, matches, description):
        deadline = time.monotonic() + TIMEOUT
        poll = threading.Event()
        payload = None
        while self.process.poll() is None:
            try:
                payload = json.loads(
                    unseal(
                        self.snapshot.read_bytes(), bytes.fromhex("ab" * 32), b"feed:v1"
                    )
                )
            except FileNotFoundError:
                pass
            else:
                if matches(payload):
                    return payload
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            poll.wait(min(0.02, remaining))
        log = self.log_path.read_text(encoding="utf8")
        self.fail(
            f"Waiting for {description}, exit={self.process.poll()}, "
            f"snapshot={payload!r}, stderr={log!r}"
        )

    def request_refresh(self, *, secret=EVENT_SECRET, path="/refresh"):
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=TIMEOUT)
        try:
            connection.request(
                "POST", path, headers={"Authorization": f"Bearer {secret}"}
            )
            with connection.getresponse() as response:
                response.read()
                return response.status
        finally:
            connection.close()

    def test_device_upload_reaches_personal_feed(self):
        self.start_sync(
            event=True,
            adapter="icloud",
            kind="notes",
            owner="person:ada",
            path=str(self.root / "shared.json"),
            upload_secret_env="UPLOAD_TEST_SECRET",
        )
        payload = {
            "kind": "notes",
            "created": time.time(),
            "calendars": [],
            "complete": True,
            "items": [{"id": "1", "title": "Plans", "text": "Friday"}],
        }
        deadline = time.monotonic() + TIMEOUT
        while True:
            try:
                with closing(
                    http.client.HTTPConnection("127.0.0.1", self.port, timeout=TIMEOUT)
                ) as connection:
                    connection.request(
                        "POST",
                        "/snapshot",
                        json.dumps(payload),
                        {"Authorization": "Bearer " + "u" * 32},
                    )
                    self.assertEqual(connection.getresponse().status, 202)
                    break
            except ConnectionRefusedError:
                if time.monotonic() >= deadline or self.process.poll() is not None:
                    self.fail(self.log_path.read_text())
                threading.Event().wait(0.02)
        result = self.wait_for_snapshot(
            lambda batch: batch["expires"] > 0, "shared note"
        )
        self.assertEqual(result["items"]["1"]["text"], "Friday")
        self.assertEqual(result["owner"], "person:ada")

    def test_graph_notification_wakes_reader_with_no_event_content_imported(self):
        self.start_sync(
            event=True, events={"provider": "graph", "subscription_id": "inbox"}
        )
        self.wait_for_snapshot(lambda batch: True, "initial read")
        self.document.write_text("new version", encoding="utf8")
        with closing(
            http.client.HTTPConnection("127.0.0.1", self.port, timeout=TIMEOUT)
        ) as connection:
            payload = {
                "value": [
                    {
                        "subscriptionId": "inbox",
                        "clientState": EVENT_SECRET,
                        "body": "ignored",
                    }
                ]
            }
            connection.request("POST", "/events", json.dumps(payload))
            self.assertEqual(connection.getresponse().status, 200)
        result = self.wait_for_snapshot(
            lambda batch: batch["generation"] == 2, "notification"
        )
        self.assertEqual(result["items"]["notes.md"]["text"], "new version")

    def test_malformed_checkpoint_retries_after_repair(self):
        self.snapshot.write_text("{")
        self.start_sync(interval=1)
        deadline = time.monotonic() + TIMEOUT
        while "Unreadable checkpoint" not in self.log_path.read_text():
            if self.process.poll() is not None or time.monotonic() >= deadline:
                self.fail(self.log_path.read_text())
            threading.Event().wait(0.02)
        self.assertEqual(self.snapshot.read_text(), "{")
        self.snapshot.unlink()
        self.wait_for_snapshot(lambda batch: batch["generation"] == 1, "recovery")

    def test_periodic_refresh_renews_unchanged_generation_and_reads_edits(self):
        self.start_sync(interval=1)
        initial = self.wait_for_snapshot(lambda batch: True, "initial publication")
        self.assertEqual(initial["generation"], 1)
        self.assertEqual(
            initial["items"],
            {
                "notes.md": {
                    "id": "notes.md",
                    "title": "notes.md",
                    "text": "Initial notes",
                    "citation": "notes.md",
                },
            },
        )

        renewed = self.wait_for_snapshot(
            lambda batch: batch["expires"] > initial["expires"],
            "renewed expiry",
        )
        self.assertEqual(renewed, dict(initial, expires=renewed["expires"]))

        edited = self.root / "notes.next"
        edited.write_text("Edited notes", encoding="utf8")
        edited.replace(self.document)
        updated = self.wait_for_snapshot(
            lambda batch: batch["items"]["notes.md"]["text"] == "Edited notes",
            "edited notes",
        )
        self.assertEqual(updated["generation"], 2)

    def test_authenticated_loopback_event_publishes_addition_and_deletion(self):
        self.start_sync(event=True)
        initial = self.wait_for_snapshot(lambda batch: True, "initial publication")
        extra = self.root / "extra.txt"
        extra.write_text("More notes", encoding="utf8")
        self.assertEqual(self.request_refresh(secret="wrong-secret"), 403)
        self.assertEqual(self.request_refresh(path="/wrong-path"), 403)
        self.assertEqual(self.request_refresh(), 202)
        added = self.wait_for_snapshot(
            lambda batch: "extra.txt" in batch["items"], "added document"
        )
        self.assertEqual(added["items"]["extra.txt"]["text"], "More notes")
        self.assertEqual(added["generation"], initial["generation"] + 1)

        extra.unlink()
        self.document.unlink()
        self.assertEqual(self.request_refresh(), 202)
        deleted = self.wait_for_snapshot(
            lambda batch: batch["items"] == {}, "empty document directory"
        )
        self.assertEqual(deleted["generation"], added["generation"] + 1)

    def test_removed_policy_and_invalid_startup_expire_the_feed(self):
        policy = self.root.parent / "acl.json"
        policy.write_text("{}")
        self.start_sync(acl_file=str(policy))
        self.wait_for_snapshot(lambda b: b["readers"] == {"notes.md": []}, "denied")
        self.stop_sync(self.process)
        self.start_sync()
        self.wait_for_snapshot(lambda b: b["expires"] == 0, "removed policy")
        self.stop_sync(self.process)
        self.start_sync(acl_file=str(policy))
        self.wait_for_snapshot(lambda b: b["expires"] > 0, "recovered")
        self.stop_sync(self.process)
        self.start_sync(interval=0, acl_file=str(policy))
        self.assertNotEqual(self.process.wait(timeout=TIMEOUT), 0)
        self.assertEqual(
            json.loads(
                unseal(self.snapshot.read_bytes(), bytes.fromhex("ab" * 32), b"feed:v1")
            )["expires"],
            0,
        )

    def test_invalid_source_or_changed_owner_expires_existing_binding(self):
        for invalid_binding in (
            {"source": "new-id"},
            {"owner": "invalid/owner"},
            {"owner": "team:other"},
        ):
            with self.subTest(binding=invalid_binding):
                self.start_sync()
                initial = self.wait_for_snapshot(
                    lambda batch: batch["expires"] > 0, "valid binding"
                )
                self.assertEqual(
                    (initial["source"], initial["owner"]), ("notes", "team:docs")
                )
                self.stop_sync(self.process)

                self.start_sync(**invalid_binding)
                expired = self.wait_for_snapshot(
                    lambda batch: batch["expires"] == 0, "binding rejection"
                )
                self.assertEqual(expired, dict(initial, expires=0))
                self.stop_sync(self.process)

    def test_failed_document_read_expires_snapshot_and_recovery_keeps_generation(self):
        self.start_sync(event=True)
        initial = self.wait_for_snapshot(lambda batch: True, "initial publication")
        unreadable = self.root / "invalid.md"
        unreadable.write_bytes(b"\xff")
        self.assertEqual(self.request_refresh(), 202)
        expired = self.wait_for_snapshot(
            lambda batch: batch["expires"] == 0, "expired snapshot"
        )
        self.assertEqual(expired, dict(initial, expires=0))

        unreadable.unlink()
        self.assertEqual(self.request_refresh(), 202)
        recovered = self.wait_for_snapshot(
            lambda batch: batch["expires"] > int(time.time()),
            "fresh snapshot after recovery",
        )
        self.assertEqual(recovered, dict(initial, expires=recovered["expires"]))
