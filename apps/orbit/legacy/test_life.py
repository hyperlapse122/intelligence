import os
import secrets
import tempfile
import time
import unittest
from datetime import datetime
from pathlib import Path
from unittest.mock import patch
from zoneinfo import ZoneInfo

import goals
from life import Personal
from sealed import encode_feed


@unittest.skipUnless(
    os.environ.get("TEST_POSTGRES_DSN") and os.environ.get("LIFE_HOST"),
    "requires PostgreSQL and Rust life_host",
)
class PersonalTests(unittest.TestCase):
    def setUp(self):
        import psycopg

        self.db = self.enterContext(
            psycopg.connect(os.environ["TEST_POSTGRES_DSN"], autocommit=True)
        )
        schema = "ops_" + secrets.token_hex(8)
        self.db.execute(f"CREATE SCHEMA {schema}")
        self.addCleanup(self.db.execute, f"DROP SCHEMA {schema} CASCADE")
        self.enterContext(
            patch.dict(
                os.environ,
                {
                    "OPS_TOKEN": "x" * 32,
                    "OPS_KEY": secrets.token_hex(32),
                    "OPS_DB": psycopg.conninfo.make_conninfo(
                        os.environ["TEST_POSTGRES_DSN"],
                        options=f"-c search_path={schema}",
                    ),
                },
            )
        )
        self.config = {
            "person": "ada",
            "host": os.environ["LIFE_HOST"],
            "zone": "Asia/Seoul",
            "key_env": "OPS_KEY",
            "token_env": "OPS_TOKEN",
            "postgres_env": "OPS_DB",
            "targets": {
                "home": {
                    "provider": "google",
                    "owner": "person:ada",
                    "calendar_id": "primary",
                    "token_env": "GOOGLE_TOKEN",
                }
            },
        }
        self.auth = "Bearer " + "x" * 32
        self.app = Personal(self.config, self.auth)

    def test_reports_release_account_before_reading_feeds(self):
        from life_delivery import tick

        original = self.app._host
        checked = []

        def observe(state, op, **kwargs):
            if op == "report":
                free = self.db.execute(
                    "SELECT pg_try_advisory_xact_lock(hashtextextended(%s, 0))",
                    ("life:" + self.app.config["person"],),
                ).fetchone()[0]
                self.assertTrue(free)
                checked.append(op)
            return original(state, op, **kwargs)

        person = secrets.token_hex(8)
        self.app.config.update(person=person, schedule={"due": True}, notification={"owner": "person:" + person})
        with patch.object(self.app, "_host", side_effect=observe):
            self.app.report()
            tick(self.app, datetime(2027, 1, 2, 14, tzinfo=ZoneInfo("Asia/Seoul")))
        self.assertEqual(checked, ["report", "report"])

    def test_expired_feed_does_not_block_local_due_reminders(self):
        self._check_degraded_delivery(timeout=False)

    def test_feed_timeout_does_not_block_local_due_reminders(self):
        self._check_degraded_delivery(timeout=True)

    def _check_degraded_delivery(self, timeout):
        import json
        import subprocess

        from life_delivery import tick
        from sync import expire_checkpoint

        now = int(time.time())
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        feeds = {}
        for name in ("notes", "mail"):
            feed = {"path": str(folder / name), "key_env": "OPS_KEY"}
            feeds[name] = feed
            data = {
                "source": name,
                "identity": name,
                "owner": "person:ada",
                "generation": 1,
                "expires": now + 300,
                "items": {},
                "readers": {},
            }
            Path(feed["path"]).write_bytes(encode_feed(feed, data))
        self.app.config.update(
            feeds=feeds,
            schedule={"due": True},
            notification={
                "owner": "person:ada",
                "url": "https://notify.invalid/",
                "token_env": "TEST_ORBIT_NOTIFY",
            },
        )
        change = {
            "Create": {
                "title": "Local",
                "start": now,
                "repeat": "Once",
                "zone": "Asia/Seoul",
            }
        }
        self.app.propose("local", change)
        self.app.decide("local", self.app.pending()["local"]["local"], approve=True)
        if timeout:
            original = subprocess.run

            def stall_notes(args, **kwargs):
                if "notes" in json.loads(kwargs["input"])["feeds"]:
                    raise subprocess.TimeoutExpired(args, kwargs["timeout"])
                return original(args, **kwargs)

            self.enterContext(patch("life.subprocess.run", side_effect=stall_notes))
        else:
            expire_checkpoint(feeds["notes"], folder / "notes")
        with self.assertRaises(ValueError):
            self.app.report()
        with (
            patch.dict(os.environ, TEST_ORBIT_NOTIFY="test"),
            patch("life_delivery.deliver") as deliver,
        ):
            local = datetime.fromtimestamp(now, ZoneInfo("Asia/Seoul"))
            result = tick(self.app, local)
            self.assertIn("due_feeds", result["errors"])
            from workspace_api import dispatch

            for weekly in (False, True):
                report = dispatch(self.app, {"action": "life", "team": None, "weekly": weekly})
                self.assertTrue(report["incomplete"])
                items = report["agenda"] + report["overdue"]
                self.assertEqual([r["title"] for r in items].count("Local"), 1)
            self.assertEqual(len(result["sent"]), 1)
            del feeds["notes"]
            self.assertEqual(tick(self.app, local), {"sent": [], "errors": {}})
            deliver.assert_called_once()

    def test_due_retry_crosses_local_midnight(self):
        from life_delivery import tick

        zone = ZoneInfo("Asia/Seoul")
        start = int(datetime(2027, 1, 1, 23, 40, tzinfo=zone).timestamp())
        with patch("life.time.time", return_value=start - 3600):
            for key, duration in [("ended", 600), ("spanning", 3600)]:
                change = {
                    "Create": {
                        "title": key,
                        "start": start,
                        "end": start + duration,
                        "repeat": "Once",
                        "zone": zone.key,
                    }
                }
                self.app.propose(key, change)
                self.app.decide(key, change, approve=True)
        self.app.config.update(
            schedule={"due": True},
            notification={
                "owner": "person:ada",
                "url": "https://notify.invalid/",
                "token_env": "TEST_ORBIT_NOTIFY",
            },
        )
        for age, failure, attempts in [
            (900, ConnectionRefusedError(), 2),
            (2100, ConnectionRefusedError(), 2),
            (2200, None, 2),
            (2300, None, 0),
        ]:
            with (
                patch("life.time.time", return_value=start + age),
                patch.dict(os.environ, TEST_ORBIT_NOTIFY="test"),
                patch("life_delivery.deliver", side_effect=failure) as send,
            ):
                result = tick(self.app, datetime.fromtimestamp(start + age, zone))
                self.assertEqual(send.call_count, attempts)
                self.assertEqual(len(result["errors"]), attempts if failure else 0)

    def test_encrypted_host_restore_permissions_and_delivery(self):
        now = 1800000000
        self.enterContext(patch("life.time.time", return_value=now))
        self.enterContext(
            patch("life.datetime")
        ).now.return_value = datetime.fromtimestamp(now, ZoneInfo("Asia/Seoul"))
        create = {
            "Create": {
                "title": "진료 예약",
                "start": now - 5,
                "end": now + 1800,
                "repeat": "DailyForever",
                "zone": "Asia/Seoul",
            }
        }
        self.app.propose("doctor", create)
        restored = Personal(self.config, self.auth)
        self.assertEqual(restored.pending()["local"], {"doctor": create})
        restored.decide("doctor", create, approve=True)
        self.assertEqual(self.app.report()["agenda"][0]["title"], "진료 예약")
        with self.assertRaises(PermissionError):
            Personal(self.config, "Bearer " + "b" * 32)
        denied = Personal(dict(self.config, permissions={"read": False}), self.auth)
        with self.assertRaises(PermissionError):
            denied.report()
        self.config.update(
            schedule={"daily": "00:00", "due": True},
            notification={
                "owner": "person:ada",
                "url": "https://notify.invalid/",
                "token_env": "TEST_ORBIT_NOTIFY",
            },
        )
        with (
            patch.dict(os.environ, TEST_ORBIT_NOTIFY="test"),
            patch("life_delivery.deliver") as post,
        ):
            app = Personal(self.config, self.auth)
            self.assertFalse(app.tick()["errors"])
            self.assertFalse(app.tick()["sent"])
            self.assertEqual(post.call_count, 2)
        self.assertTrue(all(v["status"] == "sent" for v in app.history().values()))

    def test_changed_caldav_revision_requires_fresh_approval(self):
        from urllib.error import HTTPError

        from test_life_writes import Response

        self.app.config["targets"]["home"] = {
            "provider": "icloud",
            "owner": "person:ada",
            "host": "p12-caldav.icloud.com",
            "calendar_id": "123/cal",
            "username_env": "PROBE_USER",
            "password_env": "PROBE_PASS",
        }
        action = {
            "kind": "event",
            "verb": "update",
            "remote_id": "old.ics",
            "etag": '"v1"',
            "title": "Updated event",
            "start": 1800000000,
            "end": 1800003600,
        }
        old_review = self.app.propose_write("probe", "home", action)
        self.assertEqual(
            self.app.decide_write("probe", old_review, approve=True), "ready"
        )

        with (
            patch.dict(os.environ, PROBE_USER="fixture", PROBE_PASS="fixture"),
            patch(
                "urllib.request.OpenerDirector.open",
                side_effect=HTTPError(
                    "https://example.invalid", 412, "Changed", {}, None
                ),
            ) as provider,
        ):
            self.assertIn("write:probe", self.app.tick()["errors"])
            self.app.tick()
            provider.assert_called_once()
            history = self.app.history()["write:probe"]
            self.assertEqual(
                history, {"status": "not_sent", "receipt": {"reason": "stale_revision"}}
            )
            review = self.app.propose_write("fresh", "home", dict(action, etag='"v2"'))
            self.assertEqual(
                self.app.decide_write("fresh", review, approve=True), "ready"
            )
            provider.side_effect = None
            provider.return_value = Response(b"", {"ETag": '"v3"'})
            self.app.tick()
            self.assertEqual(self.app.history()["write:fresh"]["status"], "not_sent")

    def test_bad_caldav_get_never_started_write(self):
        from http.client import BadStatusLine

        from test_life_writes import Response

        self.app.config["targets"]["home"] = {
            "provider": "icloud",
            "owner": "person:ada",
            "host": "p12-caldav.icloud.com",
            "calendar_id": "123/cal",
            "username_env": "PROBE_USER",
            "password_env": "PROBE_PASS",
        }
        action = {
            "kind": "event",
            "verb": "update",
            "remote_id": "old.ics",
            "etag": '"v1"',
            "title": "Updated event",
            "start": 1800000000,
            "end": 1800003600,
        }
        review = self.app.propose_write("probe", "home", action)
        self.app.decide_write("probe", review, approve=True)
        key = "write:probe"
        with (
            patch.dict(os.environ, {"PROBE_USER": "user", "PROBE_PASS": "pass"}),
            patch(
                "urllib.request.OpenerDirector.open",
                side_effect=[
                    BadStatusLine("read"),
                    Response(
                        b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Old\r\n"
                        b"DTSTART:20270101T120000Z\r\nDTEND:20270101T130000Z\r\n"
                        b"END:VEVENT\r\nEND:VCALENDAR\r\n",
                        {"ETag": '"v1"'},
                    ),
                    BadStatusLine("write"),
                ],
            ) as send,
        ):
            self.assertIn(key, self.app.tick()["errors"])
            self.assertEqual(self.app.history()[key]["status"], "ready")
            self.assertIn(key, self.app.tick()["errors"])
            self.assertEqual(self.app.history()[key]["status"], "unknown")
            self.app.tick()
            self.assertEqual(
                [call.args[0].get_method() for call in send.call_args_list],
                ["GET", "GET", "PUT"],
            )
            self.assertEqual(send.call_args.args[0].get_header("If-match"), '"v1"')

    def test_approved_write_recovers_from_missing_local_token(self):
        app = self.app
        event = {
            "kind": "event",
            "verb": "create",
            "start": 1800000000,
            "end": 1800003600,
            "title": "test",
        }
        review = app.propose_write("retry-local", "home", event)
        app.decide_write("retry-local", review, approve=True)
        key = "write:retry-local"
        with (
            patch.dict(os.environ),
            patch("life_writes.urllib.request.build_opener") as build,
        ):
            os.environ.pop("GOOGLE_TOKEN", None)
            self.assertIn(key, app.tick()["errors"])
            self.assertEqual(app.history()[key]["status"], "ready")
            build.assert_not_called()
            os.environ["GOOGLE_TOKEN"] = "test"
            response = build.return_value.open.return_value.__enter__.return_value
            response.status = 200
            response.read.return_value = b'{"id":"event1","etag":"v1"}'
            response.headers = {}
            self.assertIn(key, app.tick()["sent"])
            self.assertEqual(app.history()[key]["status"], "sent")
            self.assertFalse(app.tick()["sent"])
            build.return_value.open.assert_called_once()

    def test_missing_notification_token_does_not_claim_delivery(self):
        self.app.config.update(
            schedule={"daily": "00:00"},
            notification={
                "owner": "person:ada",
                "url": "https://notify.invalid/",
                "token_env": "TEST_ORBIT_NOTIFY",
            },
        )
        with patch.dict(os.environ), patch("life_delivery.build_opener") as build:
            os.environ.pop("TEST_ORBIT_NOTIFY", None)
            send = build.return_value.open
            send.return_value.__enter__.return_value.status = 200
            key = next(iter(self.app.tick()["errors"]))
            self.assertNotIn(key, self.app.history())
            send.assert_not_called()
            os.environ["TEST_ORBIT_NOTIFY"] = "test"
            dest = self.app.config["notification"]
            for suffix in (":oops/", ":65536/", ":0/", "/bad path"):
                dest["url"] = "https://notify.invalid" + suffix
                self.assertIn(key, self.app.tick()["errors"])
                self.assertNotIn(key, self.app.history())
                send.assert_not_called()
            dest["url"] = "https://notify.invalid/"
            self.assertEqual(self.app.tick()["sent"], [key])
            self.assertEqual(self.app.history()[key]["status"], "sent")
            self.assertFalse(self.app.tick()["sent"])
            send.assert_called_once()

    def test_notification_retries_only_known_non_delivery(self):
        from urllib.error import URLError

        self.app.config.update(
            schedule={"daily": "00:00"},
            notification={
                "owner": "person:ada",
                "url": "https://notify.invalid/",
                "token_env": "TEST_ORBIT_NOTIFY",
            },
        )
        with (
            patch.dict(os.environ, TEST_ORBIT_NOTIFY="test"),
            patch(
                "life_delivery.deliver",
                side_effect=[URLError(ConnectionRefusedError()), TimeoutError(), None],
            ) as send,
        ):
            key = next(iter(self.app.tick()["errors"]))
            self.assertEqual(self.app.history()[key]["status"], "not_sent")
            self.assertIn(key, self.app.tick()["errors"])
            self.assertEqual(self.app.history()[key]["status"], "unknown")
            self.assertFalse(self.app.tick()["sent"])
            self.assertEqual(send.call_count, 2)
            self.app.reconcile(key, delivered=False)
            self.assertIn(key, self.app.tick()["sent"])
            self.assertFalse(self.app.tick()["sent"])
            self.assertEqual(send.call_count, 3)
            self.assertEqual(
                len(
                    {
                        call.args[0].get_header("Idempotency-key")
                        for call in send.call_args_list
                    }
                ),
                1,
            )

    def test_reconfigured_target_is_checked_before_workflow_reads(self):
        write = {
            "name": "home",
            "action": {
                "kind": "event",
                "verb": "create",
                "title": "Meeting",
                "start": 1800000000,
                "end": 1800003600,
            },
        }
        goals.submit(
            self.app, "event", "Atlas", steps=["reason"], budget=2, write=write
        )
        target = dict(self.config["targets"]["home"], list_id="tasks")
        del target["calendar_id"]
        with (
            patch.dict(self.app.config, targets={"home": target}),
            patch.object(self.app, "advanced") as reason,
        ):
            with self.assertRaises(PermissionError):
                goals.run(self.app, "event")
            reason.assert_not_called()
        self.assertEqual(goals.status(self.app, "event")["spent"], 0)
        self.assertEqual(goals.run(self.app, "event")["state"], "completed")

    def test_audit_page_streams_across_batches_and_checks_the_tail(self):
        for i in range(132):
            with self.app.edit(f"feature-{i}"):
                pass
        page = self.app.audit_log(after=127, limit=2)
        self.assertEqual([row["sequence"] for row in page], [128, 129])
        self.assertEqual(self.app.audit_log(after=132), [])
        import psycopg

        with psycopg.connect(os.environ["OPS_DB"]) as db:
            deleted = db.execute(
                "DELETE FROM intelligence_life_audit WHERE sequence = 131"
            )
            self.assertEqual(deleted.rowcount, 1)
        with self.assertRaisesRegex(ValueError, "Audit integrity"):
            self.app.audit_log(after=127, limit=2)

    def test_unavailable_approval_does_not_spend_workflow_budget(self):
        event = {"title": "Meeting", "start": 1800000000, "end": 1800003600}
        write = {"name": "home", "action": dict(event, kind="event", verb="create")}
        change = {"Create": dict(event, repeat="Once", zone="Asia/Seoul")}
        for key, intent in (
            ("external", {"write": write}),
            ("local", {"change": change}),
            ("removed", {"writes": [write]}),
        ):
            with self.subTest(key=key):
                goals.submit(self.app, key, key, steps=["reason"], budget=2, **intent)
                denied = (
                    {"targets": {}}
                    if key == "removed"
                    else {"permissions": {key: False}}
                )
                with (
                    patch.dict(self.app.config, denied),
                    self.assertRaises(PermissionError),
                ):
                    goals.run(self.app, key)
                self.assertEqual(goals.status(self.app, key)["spent"], 0)
                self.assertEqual(goals.run(self.app, key)["state"], "completed")

    def test_reproposal_after_list_change_requires_current_target(self):
        action = dict(
            kind="event",
            verb="create",
            title="Meeting",
            start=1800000000,
            end=1800003600,
        )
        write = {"name": "home", "action": action}
        goals.submit(self.app, "first", "Atlas", writes=[write])
        first = goals.run(self.app, "first")["proposal_id"]
        self.app.config["targets"]["home"]["list_id"] = "my-tasks"
        goals.submit(self.app, "retry", "Atlas", writes=[write])
        proposal = goals.run(self.app, "retry")["proposal_id"]
        pending = self.app.pending()["external"]
        self.assertNotEqual(first, proposal)
        self.assertNotIn(first, pending)
        self.assertEqual(
            self.app.decide_write(proposal, pending[proposal], approve=True), "ready"
        )

    def test_caldav_paths_identify_one_event_destination(self):
        canonical = dict(
            provider="icloud",
            owner="person:ada",
            host="p01-caldav.icloud.com",
            calendar_id="123/cal",
            username_env="FAKE_ICLOUD_USER",
            password_env="FAKE_ICLOUD_PASSWORD",
        )
        decorated = dict(canonical, calendar_id="/123/cal/")
        self.app.config["targets"] = {"home": canonical, "work": decorated}
        action = dict(
            kind="event",
            verb="create",
            title="Meeting",
            start=1800000000,
            end=1800003600,
        )
        with self.assertRaisesRegex(ValueError, "Duplicate event"):
            goals.submit(
                self.app,
                "alias",
                "Atlas",
                writes=[{"name": name, "action": action} for name in ("home", "work")],
            )
        self.assertEqual(decorated["calendar_id"], "/123/cal/")

    def test_fresh_goal_after_evidence_revocation(self):
        write = {
            "name": "home",
            "action": {
                "kind": "event",
                "verb": "create",
                "title": "Atlas review",
                "start": 1800000000,
                "end": 1800003600,
            },
        }
        app = self.app
        memory = {"action": "remember", "key": "atlas", "expected": 0}
        app.knowledge(memory | {"value": "Atlas | owner | Ada"})
        goals.submit(app, "first", "Who owns Atlas?", write=write, steps=["reason"])
        first = goals.run(app, "first")
        first_id = first["proposal_id"]
        self.assertIn(first_id, app.pending()["external"])
        app.knowledge(memory | {"value": "Atlas | owner | Mina", "expected": 1})
        self.assertNotIn(first_id, app.pending()["external"])
        fresh = goals.submit(
            app, "second", "Who owns Atlas?", write=write, steps=["reason"]
        )
        second = goals.run(app, "second")
        pending = list(app.pending()["external"])
        self.assertEqual(second["proposal_id"], fresh["proposal_id"])
        self.assertEqual(pending, [fresh["proposal_id"]])
        with app.edit("test") as state:
            self.assertEqual(state["jobs"]["write:" + first_id]["status"], "rejected")

    def test_new_goal_requires_approval_after_confirmed_non_delivery(self):
        item = {
            "name": "home",
            "action": {
                "kind": "event",
                "verb": "create",
                "title": "Meeting",
                "start": 1800000000,
                "end": 1800003600,
            },
        }
        app = self.app
        goals.submit(app, "first", "Atlas", write=item)
        first = goals.run(app, "first")["proposal_id"]
        app.decide_write(first, app.pending()["external"][first], approve=True)
        with (
            patch("life_writes.send", side_effect=TimeoutError),
            self.assertRaises(TimeoutError),
        ):
            app.dispatch(first)
        goals.submit(app, "uncertain", "Atlas", write=item)
        self.assertEqual(goals.run(app, "uncertain")["proposal_id"], first)
        self.assertEqual(app.pending()["external"], {})
        app.reconcile("write:" + first, delivered=False)
        fresh = goals.submit(app, "second", "Atlas", write=item)["proposal_id"]
        self.assertNotEqual(first, fresh)
        self.assertEqual(goals.run(app, "second")["proposal_id"], fresh)
        self.assertEqual(list(app.pending()["external"]), [fresh])
        with self.assertRaises(ValueError):
            app.dispatch(fresh)

    def test_legacy_fractional_approvals_are_not_dispatched(self):
        event = {
            "kind": "event",
            "verb": "create",
            "start": 100,
            "end": 101,
            "title": "Legacy",
        }
        app = self.app
        app.propose_write("old", "home", event)
        with app.edit("test") as state:
            job = state["jobs"]["write:old"]
            review = job["review"]
            review["action"].update(start=100.125, end=100.875)
        with self.assertRaises(ValueError):
            app.decide_write("old", review, approve=True)
        with app.edit("test") as state:
            state["jobs"]["write:old"]["status"] = "ready"
        with patch("life_writes.send") as send:
            self.assertEqual(app.tick()["errors"]["write:old"], "SubsecondTimestamp")
            self.assertNotIn("write:old", app.tick()["errors"])
            send.assert_not_called()
        with app.edit("test") as state:
            self.assertEqual(state["jobs"]["write:old"]["status"], "not_sent")

    def test_external_review_replay_and_ambiguous_failure(self):
        event = {
            "kind": "event",
            "verb": "create",
            "start": 100,
            "end": 200,
            "title": "Travel",
        }
        app = self.app
        expected = app.propose_write("trip", "home", event)
        with self.assertRaises(ValueError):
            app.dispatch("trip")
        with self.assertRaises(ValueError):
            app.decide_write(
                "trip", dict(expected, action=dict(event, end=300)), approve=True
            )
        app.decide_write("trip", expected, approve=True)
        with self.assertRaises(PermissionError):
            Personal(
                dict(self.config, permissions={"external": False}), self.auth
            ).dispatch("trip")
        with patch("life_writes.send", return_value={"remote_id": "123"}) as send:
            self.assertEqual(app.dispatch("trip"), app.dispatch("trip"))
            send.assert_called_once()
        expected = app.propose_write("next", "home", event)
        app.decide_write("next", expected, approve=True)
        with patch("life_writes.send", side_effect=TimeoutError) as send:
            with self.assertRaises(TimeoutError):
                app.dispatch("next")
            self.assertEqual(app.history()["write:next"]["status"], "unknown")
            with self.assertRaises(ValueError):
                app.dispatch("next")
            send.assert_called_once()
        app.reconcile("write:next", delivered=True, receipt={"remote_id": "recovered"})
        self.assertEqual(app.dispatch("next"), {"remote_id": "recovered"})

    def test_personal_extraction_rechecks_acl_before_acceptance(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        path = root / "mail"
        feed = {
            "source": "mail",
            "key_env": "OPS_KEY",
            "path": str(path),
            "extract": True,
        }
        app = Personal(dict(self.config, feeds={"mail": feed}), self.auth)

        def publish(readers, generation):
            item = {
                "id": "m",
                "title": "Invoice",
                "text": "Pay invoice by 2028-04-01 12:00",
                "citation": "m",
            }
            path.write_bytes(
                encode_feed(
                    feed,
                    {
                        "source": "mail",
                        "owner": "person:ada",
                        "generation": generation,
                        "identity": "inbox",
                        "expires": int(time.time()) + 300,
                        "items": {"m": item},
                        "readers": {"m": readers},
                    },
                )
            )

        publish(["ada"], 1)
        [key] = app.extract()
        import workspace_api

        expected = app.pending()["extracted"][key]
        with patch.dict(app.config, permissions={"local": False}):
            self.assertEqual(app.pending()["extracted"], {})
        poll = workspace_api.activity(app, None)
        self.assertEqual(poll["approvals"], 1)
        view = workspace_api.dispatch(
            app, {"action": "pending", "team": None, "with_revision": True}
        )
        self.assertEqual(poll["approval_revision"], view["approval_revision"])
        self.assertEqual(app.pending()["local"], {})
        publish([], 2)
        self.assertEqual(app.pending()["extracted"], {})
        revoked = workspace_api.activity(app, None)
        self.assertEqual(revoked["approvals"], 0)
        self.assertNotEqual(poll["approval_revision"], revoked["approval_revision"])
        with self.assertRaises(PermissionError):
            app.decide_extracted(key, expected, approve=True)
        publish(["ada"], 3)
        [key] = app.extract()
        updated = app.pending()["extracted"][key]
        app.decide_extracted(key, updated, approve=True)
        self.assertEqual(app.extract(), [])
        self.assertEqual(app.pending()["extracted"], {})

    def test_retry_extraction_in_same_interval_after_failure(self):
        app = Personal(dict(self.config, schedule={"extract_minutes": 60}), self.auth)
        with patch.object(app, "extract", side_effect=[RuntimeError(), []]) as extract:
            self.assertIn("extract", app.tick()["errors"])
            self.assertIn("extract", app.tick()["sent"])
            self.assertFalse(app.tick()["sent"])
            self.assertEqual(extract.call_count, 2)

    def test_export_checks_current_occurrence_before_sending(self):
        change = {
            "Create": {
                "title": "Flight",
                "start": 1800000000,
                "end": 1800000600,
                "repeat": "WeeklyForever",
                "zone": "Asia/Seoul",
            }
        }
        self.app.propose("trip", change)
        self.app.decide("trip", change, approve=True)
        review = self.app.propose_export("sync", "home", "trip", 400)
        self.assertEqual(self.app.pending()["external"]["sync"], review)
        self.assertEqual(review["action"]["start"], 1800000000 + 400 * 604800)
        self.app.decide_write("sync", review, approve=True)
        cancel = {"Cancel": {"series": "trip", "index": 400}}
        self.app.propose("cancel", cancel)
        self.app.decide("cancel", cancel, approve=True)
        with patch("life_writes.send") as send:
            with self.assertRaisesRegex(ValueError, "occurrence changed"):
                self.app.dispatch("sync")
            self.app.withdraw_write("sync")
            self.assertEqual(self.app.history()["write:sync"]["status"], "rejected")
            send.assert_not_called()

    def test_disabled_features_and_personal_snapshot_boundary(self):
        permissions = {
            "ai": False,
            "analyze": False,
            "local": False,
            "notify": False,
            "schedule": False,
        }
        restricted = Personal(dict(self.config, permissions=permissions), self.auth)
        with patch("life_ai.summarize") as summarize:
            self.assertNotIn("analysis", restricted.report())
            summarize.assert_not_called()
        with self.assertRaises(PermissionError):
            restricted.tick()
        with self.assertRaises(PermissionError):
            restricted.propose("x", {})
        other = dict(self.config, targets={"work": {"owner": "team:design"}})
        with self.assertRaises(PermissionError):
            Personal(other, self.auth).propose_write("x", "work", {})
        with self.assertRaises(ValueError):
            Personal(dict(self.config, permissions={"typo": False}), self.auth)

    def test_import_rejects_another_person_and_never_replaces_state(self):
        with self.assertRaises(ValueError):
            self.app.import_snapshot({"other": {"turns": [], "memory": {}}})
        self.app.import_snapshot({"ada": {"turns": [], "memory": {}}})
        with self.assertRaises(ValueError):
            self.app.import_snapshot({})

    def test_knowledge_uses_only_the_selected_authorized_team(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        path = root / "team"
        feed = {"source": "notes", "key_env": "OPS_KEY", "path": str(path)}

        def publish(readers):
            item = {
                "id": "todo",
                "title": "Roadmap",
                "text": "TODO: finish #Atlas launch",
                "citation": "team-doc",
            }
            path.write_bytes(
                encode_feed(
                    feed,
                    {
                        "source": "notes",
                        "owner": "team:eng",
                        "generation": 1 if readers else 2,
                        "identity": "work",
                        "expires": int(time.time()) + 300,
                        "items": {"todo": item},
                        "readers": {"todo": readers},
                    },
                )
            )

        publish(["ada"])
        config = dict(
            self.config,
            teams={
                "eng": {
                    "members": ["ada"],
                    "feeds": {"notes": feed},
                    "permissions": {"graph": False},
                }
            },
        )
        app = Personal(config, self.auth)
        ask = {"action": "ask", "query": "launch", "limit": 2}
        self.assertTrue(app.knowledge(ask)["answer"]["abstained"])
        with self.assertRaises(PermissionError):
            app.knowledge(ask, team="sales")
        with self.assertRaises(PermissionError):
            app.knowledge({"action": "graph", "query": "", "limit": 8}, team="eng")
        result = app.knowledge(ask, team="eng")["answer"]
        citation = result["evidence"][0]["citation"]
        self.assertEqual(citation["scope"], "team:eng")
        self.assertEqual(app.report()["suggestions"], [])
        history = Personal(config, self.auth).knowledge(
            {"action": "audit", "after": 0}, team="eng"
        )
        self.assertEqual(
            [e["outcome"] for e in history["audit"]], ["denied", "allowed"]
        )
        with self.assertRaises(PermissionError):
            app.advanced({"action": "index"}, team="eng")
        config["teams"]["eng"]["permissions"] = {}
        app = Personal(config, self.auth)
        self.assertEqual(app.advanced({"action": "index"}, team="eng")["documents"], 1)
        publish([])
        self.assertEqual(app.advanced({"action": "index"}, team="eng")["documents"], 0)
        self.assertTrue(app.knowledge(ask, team="eng")["answer"]["abstained"])
        with self.assertRaisesRegex(ValueError, "Missing"):
            app.knowledge({"action": "resolve", "citation": citation}, team="eng")

    def test_proactive_feedback_and_memory_survive_personal_restore(self):
        self.app.knowledge(
            {
                "action": "remember",
                "key": "book",
                "value": "할 일: 도서 반납",
                "expected": 0,
            }
        )
        [row] = self.app.report()["suggestions"]
        self.assertEqual(row["evidence"], "할 일: 도서 반납")
        feedback = {
            "action": "feedback",
            "citation": row["citation"],
            "signal": "dismiss",
        }
        self.app.knowledge(feedback)
        restored = Personal(self.config, self.auth)
        self.assertEqual(restored.report()["suggestions"], [])
        restored.knowledge(dict(feedback, signal="reset"))
        self.assertEqual(self.app.report()["suggestions"], [row])
        self.app.knowledge({"action": "forget", "key": "book", "expected": 1})
        self.assertEqual(restored.report()["suggestions"], [])
        with self.assertRaisesRegex(ValueError, "Missing"):
            restored.knowledge(feedback)

    def test_projection_and_learning_survive_restart(self):
        import goals

        for key, value in zip(
            "abcd",
            [
                "Alice | leads | Atlas",
                "Atlas | owner | Ada",
                "Ada | office | Seoul",
                "Ada | office | Seoul",
            ],
            strict=True,
        ):
            self.app.knowledge(
                {"action": "remember", "key": key, "value": value, "expected": 0}
            )
        import advanced

        graph = self.app.advanced({"action": "index"})
        memories = [
            m
            for batch in advanced.pages(self.app, "consolidate", limit=1)
            for m in batch["memories"]
            if m["subject"] == "Ada"
        ]
        self.assertEqual([m["corroborated"] for m in memories], [True, True])
        self.assertEqual(
            [e for batch in advanced.pages(self.app, limit=1) for e in batch["edges"]],
            graph["edges"],
        )
        app = Personal(self.config, self.auth)
        with patch("claims.extract", side_effect=AssertionError):
            self.assertTrue(app.advanced({"action": "index"})["cached"])
        app.knowledge({"action": "resolve", "citation": graph["edges"][0]["citation"]})
        self.assertGreater(app.advanced({"action": "interests"})["weights"]["alice"], 0)
        app.advanced({"action": "reset_learning"})
        self.assertFalse(app.advanced({"action": "interests"})["weights"])
        goals.submit(app, "research", "review: Alice")
        result = goals.run(app, "research")["results"]
        self.assertIn("Seoul", result["reason"]["answer"])
        self.assertTrue(
            any(m["corroborated"] for m in result["consolidate"]["memories"])
        )
        self.assertEqual(app.audit_log()[-1]["feature"], "goals")

    def test_stream_merges_split_groups_and_invalidates_learning(self):
        import json

        import advanced

        for key, value in (
            ("a", "Ada | owns | Atlas\nADA | owns | Atlas"),
            ("b", "Ada | owns | Atlas"),
        ):
            self.app.knowledge(
                {"action": "remember", "key": key, "value": value, "expected": 0}
            )
        rows = [
            json.loads(line)
            for line in advanced.ndjson(self.app, "consolidate", limit=1)
        ]
        self.assertEqual(
            [row["type"] for row in rows], ["evidence"] * 3 + ["memory", "end"]
        )
        self.assertEqual(sum(row["new_source"] for row in rows[:3]), 2)
        self.assertEqual(rows[3]["source_count"], 2)
        self.assertTrue(rows[3]["corroborated"])
        self.assertFalse(rows[-1]["source_truncated"])
        with patch("advanced.time.time", return_value=1800000000):
            for row in rows[:3]:
                if row["new_source"]:
                    self.app.knowledge(
                        {"action": "resolve", "citation": row["edge"]["citation"]}
                    )
            scores = list(advanced.stream(self.app, "interests", limit=1))
            self.assertCountEqual(
                [(r["name"], r["weight"]) for r in scores[:-1]],
                [("ada", 2), ("atlas", 2)],
            )
            batches = advanced.pages(self.app, "interests", limit=1)
            next(batches)
            self.app.advanced({"action": "reset_learning"})
            with self.assertRaises(FileExistsError):
                next(batches)

        export = advanced.stream(self.app, "consolidate", limit=1)
        self.assertEqual(next(export)["type"], "evidence")
        self.app.knowledge({"action": "forget", "key": "b", "expected": 1})
        with self.assertRaises(FileExistsError):
            next(export)

    def test_revocation_during_synthesis(self):
        self.app.knowledge(
            {
                "action": "remember",
                "key": "a",
                "value": "Alice | leads | Atlas",
                "expected": 0,
            }
        )

        def revoke(*args, **kwargs):
            self.app.knowledge({"action": "forget", "key": "a", "expected": 1})

        with (
            patch("reasoner.reason", side_effect=revoke),
            self.assertRaises(ValueError),
        ):
            self.app.advanced({"action": "reason", "query": "Alice"})
        self.assertFalse(self.app.advanced({"action": "index"})["edges"])
        policy = Path(self.enterContext(tempfile.TemporaryDirectory())) / "policy.json"
        policy.write_text("{}")
        app = Personal(dict(self.config, policy_file=str(policy)), self.auth)
        with (
            patch(
                "reasoner.reason",
                side_effect=lambda *a, **kw: policy.write_text(
                    '{"people":{"ada":{"reason":false}}}'
                ),
            ),
            self.assertRaises(PermissionError),
        ):
            app.advanced({"action": "reason", "query": "Alice"})
        self.assertEqual(app.audit_log()[-1]["outcome"], "denied")

    def test_workspace_review_task_and_isolation(self):
        from workspace_api import dispatch

        config = dict(self.config, teams={"eng": {"members": ["ada"]}})
        app = Personal(config, self.auth)

        def call(action, team=None, **args):
            return dispatch(app, {"action": action, "team": team, **args})

        call("remember", key="서재", value="다음에 읽을 책")
        result = call("search", query="서재")
        self.assertTrue(result["evidence"])
        self.assertFalse(call("search", "eng", query="서재")["evidence"])
        goal = call("submit", "eng", title="조사", query="Atlas")
        self.assertEqual(call("goals")["items"], [])
        self.assertEqual(call("goals", "eng")["items"][0]["title"], "조사")
        with self.assertRaises(PermissionError):
            call("cancel", id=goal["id"])
        proposal = call(
            "propose", title="독서", start=int(time.time()), end=None, repeat="Once"
        )
        decision = {
            "kind": "local",
            "id": proposal["id"],
            "expected": proposal["change"],
            "approve": True,
        }
        with self.assertRaises(PermissionError):
            call("decide", "eng", **decision)
        with self.assertRaises(FileExistsError):
            call("decide", **dict(decision, expected={}))
        call("decide", **decision)
        report = call("life")
        item = (report["agenda"] + report["overdue"])[0]
        completion = call("occurrence", origin=item["origin"], operation="Complete")
        self.assertEqual(call("pending")["titles"][completion["id"]], "독서")
        call(
            "decide",
            kind="local",
            id=completion["id"],
            expected=completion["change"],
            approve=True,
        )
        self.assertEqual(call("life")["completed"][0]["title"], "독서")

    def test_directory_and_live_acl(self):
        import json

        from workspace_api import dispatch

        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        roster = folder / "directory.json"
        feed = {"path": str(folder / "feed"), "key_env": "OPS_KEY", "source": "notes"}
        payload = {
            "source": "notes",
            "owner": "team:lab",
            "identity": "work",
            "generation": 1,
            "expires": int(time.time()) + 600,
            "items": {
                k: {"id": k, "title": k, "text": "Atlas | owner | Ada", "citation": k}
                for k in ("open", "private")
            },
            "readers": {"open": ["ada"], "private": ["bob"]},
        }
        (folder / "feed").write_bytes(encode_feed(feed, payload))
        roster.write_text(
            json.dumps(
                {
                    "organization": "Lab",
                    "teams": {
                        "lab": {"feeds": {"notes": feed}, "members": ["ada", "bob"]}
                    },
                    "users": {
                        "ada": {"active": True, "admin": True},
                        "bob": {"active": True},
                    },
                }
            )
        )
        config = dict(self.config, directory_file=str(roster))
        app = Personal(config, self.auth)
        bob = Personal(dict(config, person="bob"), self.auth)

        def run(client, action, team=None, **args):
            return dispatch(client, {"action": action, "team": team, **args})

        def docs(client):
            return [
                edge["citation"]["id"]
                for edge in run(client, "neighborhood", "lab")["edges"]
            ]

        self.assertEqual(docs(app), ["open"])
        self.assertEqual(docs(bob), ["private"])
        with self.assertRaises(PermissionError):
            run(bob, "admin")
        rev = run(app, "admin")["revision"]
        args = {
            "operation": "access",
            "group": "lab",
            "target": "ada",
            "source": "notes",
            "document": "open",
            "revision": rev,
            "value": False,
        }
        changed = run(app, "admin", **args)
        self.assertFalse(docs(app))
        self.assertEqual(docs(bob), ["private"])
        with self.assertRaises(FileExistsError):
            run(app, "admin", **args)
        args.update(revision=changed["revision"], value=True)
        changed = run(app, "admin", **args)
        self.assertEqual(docs(app), ["open"])
        run(
            app,
            "admin",
            operation="member",
            group="lab",
            target="bob",
            value=False,
            revision=changed["revision"],
        )
        with self.assertRaises(PermissionError):
            docs(bob)

    def test_paged_graph_revalidates_scope_and_generation(self):
        import graph_store
        import life_store
        from workspace_api import dispatch

        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        feed = {"path": str(root / "feed"), "key_env": "OPS_KEY", "source": "notes"}
        items = {
            f"d{i:03}": {
                "id": f"d{i:03}",
                "title": "Note",
                "text": f"Atlas | leads | Project{i:03}",
                "citation": str(i),
            }
            for i in range(220)
        }
        data = {
            "source": "notes",
            "identity": "lab",
            "owner": "team:lab",
            "generation": 1,
            "expires": int(time.time()) + 600,
            "items": items,
            "readers": {k: ["ada"] for k in items},
        }

        def publish():
            Path(feed["path"]).write_bytes(encode_feed(feed, data))

        publish()
        config = dict(
            self.config, teams={"lab": {"members": ["ada"], "feeds": {"notes": feed}}}
        )
        app = Personal(config, self.auth)
        with life_store.edit(config) as state:
            state["graphs"] = {"team:lab": {"edges": ["old"]}}

        def page(**args):
            return dispatch(
                app, {"action": "neighborhood", "team": "lab", "node": "Atlas", **args}
            )

        export = {"action": "graph", "team": "lab"}
        first_export = dispatch(app, export)
        self.assertEqual(len(first_export["edges"]), 200)
        cursor = dict(
            export,
            generation=first_export["generation"],
            after=first_export["next_after"],
        )
        last_export = dispatch(app, cursor)
        self.assertEqual(len(last_export["edges"]), 20)
        self.assertIsNone(last_export["next_after"])
        self.assertEqual(
            len(
                {
                    e["citation"]["id"]
                    for e in first_export["edges"] + last_export["edges"]
                }
            ),
            220,
        )
        with self.assertRaises(ValueError):
            page(offset=16)
        with patch("graph_store.edge_page", side_effect=AssertionError):
            first = page()
            with patch("claims.extract", side_effect=AssertionError):
                second = page(generation=first["generation"], offset=16)
                self.assertEqual(second["edges"][0]["citation"]["id"], "d016")
            self.assertEqual(first["links"], 220)
            with life_store.edit(config) as state:
                self.assertNotIn("graphs", state)
            data["generation"] += 1
            data["readers"]["d000"] = []
            publish()
            with self.assertRaises(FileExistsError):
                page(generation=first["generation"], offset=16)
            self.assertEqual(page()["links"], 219)
            original = graph_store.page

            def revoke(*a, **kwargs):
                result = original(*a, **kwargs)
                data["generation"] += 1
                data["readers"]["d001"] = []
                publish()
                return result

            with (
                patch("graph_store.page", side_effect=revoke),
                self.assertRaises(ValueError),
            ):
                page()
            self.assertEqual(page()["links"], 218)
        with self.assertRaises(FileExistsError):
            dispatch(app, cursor)

    def test_feed_replacement_serializes_with_goal_publication(self):
        import fcntl
        from concurrent.futures import ThreadPoolExecutor
        from threading import Event

        import sync

        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        path = root / "feed"
        feed = {"path": str(path), "key_env": "OPS_KEY"}
        item = {
            "id": "m",
            "title": "Atlas",
            "text": "Atlas | leads | Alice",
            "citation": "m",
        }
        data = {
            "source": "notes",
            "identity": "inbox",
            "owner": "person:ada",
            "generation": 1,
            "expires": int(time.time()) + 300,
            "items": {"m": item},
            "readers": {"m": ["ada"]},
        }
        sync.write(path, encode_feed(feed, data))
        app = Personal(dict(self.config, feeds={"notes": feed}), self.auth)
        write = {
            "name": "home",
            "action": {
                "kind": "event",
                "verb": "create",
                "title": "Atlas follow-up",
                "start": 1800000000,
                "end": 1800003600,
            },
        }
        approved = dict(write, action=dict(write["action"], title="Before revocation"))
        goals.submit(app, "before-revoke", "Atlas", write=approved)
        ready = goals.run(app, "before-revoke")["proposal_id"]
        app.decide_write(ready, app.pending()["external"][ready], approve=True)
        goals.submit(app, "feed-race", "Atlas", write=write)
        revoked = encode_feed(feed, dict(data, generation=2, readers={"m": []}))
        blocked = Event()
        flock = fcntl.flock
        validate = app.validate_goal

        def observe_lock(fd, operation):
            if operation == fcntl.LOCK_EX:
                try:
                    flock(fd, operation | fcntl.LOCK_NB)
                except BlockingIOError:
                    blocked.set()
                else:
                    raise AssertionError("Feed replacement overtook publication")
            flock(fd, operation)

        with ThreadPoolExecutor(1) as pool:

            def replace_after_validation(*args, **kwargs):
                references = validate(*args, **kwargs)
                nonlocal writer
                writer = pool.submit(sync.write, path, revoked)
                self.assertTrue(blocked.wait(5))
                return references

            writer = None
            with (
                patch("sealed.fcntl.flock", observe_lock),
                patch.object(app, "validate_goal", replace_after_validation),
            ):
                result = goals.run(app, "feed-race", _scheduled=True)
            writer.result(timeout=5)
        self.assertTrue(result["proposal_staged"])
        self.assertEqual(path.read_bytes(), revoked)
        with patch("life_writes.send") as send:
            with self.assertRaises(PermissionError):
                app.dispatch(ready)
            send.assert_not_called()
        operation = result["proposal_id"]
        self.assertNotIn(operation, app.pending()["external"])
        with app.edit("test") as state:
            review = state["jobs"]["write:" + operation]["review"]
        with self.assertRaises(PermissionError):
            app.decide_write(operation, review, approve=True)
        with self.assertRaises(PermissionError):
            goals.result(app, "feed-race")

        # Reverse the ordering. If revocation wins, no result or proposal
        # from the old evidence may be published.
        sync.write(path, encode_feed(feed, dict(data, generation=3)))
        write["action"]["title"] = "Second meeting"
        queued = goals.submit(app, "feed-revoked", "Atlas", write=write)
        encode = goals._encoded

        def revoke_before_publication(value):
            if isinstance(value, dict) and "reason" in value:
                sync.write(
                    path, encode_feed(feed, dict(data, generation=4, readers={"m": []}))
                )
            return encode(value)

        with (
            patch.object(goals, "_encoded", revoke_before_publication),
            self.assertRaises(PermissionError),
        ):
            goals.run(app, "feed-revoked", _scheduled=True)
        self.assertNotIn(queued["proposal_id"], app.pending()["external"])

    def test_concurrent_edit_invalidates_goal_before_publication(self):
        memory = {"action": "remember", "key": "atlas"}
        self.app.knowledge(memory | {"value": "Atlas | leads | Alice", "expected": 0})
        write = {
            "name": "home",
            "action": {
                "kind": "event",
                "verb": "create",
                "title": "Atlas follow-up",
                "start": 1800000000,
                "end": 1800003600,
            },
        }
        queued = goals.submit(self.app, "race", "Atlas", write=write)
        other = Personal(self.config, self.auth)
        edit = goals._edit
        encode = goals._encoded

        def edit_while_sizing_results(value):
            # Scheduled runs size their output after the last reservation
            # and just before acquiring the publication transaction.
            if isinstance(value, dict) and "reason" in value:
                other.knowledge(
                    memory | {"value": "Atlas | leads | Bob", "expected": 1}
                )
            return encode(value)

        with (
            patch.object(goals, "_encoded", edit_while_sizing_results),
            self.assertRaises(PermissionError),
        ):
            goals.run(self.app, "race", _scheduled=True)
        self.assertNotIn(queued["proposal_id"], self.app.pending()["external"])
        with edit(self.app, None) as state:
            goal = state["goals"]["race"]
            self.assertNotIn("result", goal)
            self.assertEqual(goal["error"], "permission_denied")

    def test_workflow_stages_once_before_manual_approval(self):
        from workspace_api import dispatch

        def call(action, **kwargs):
            return dispatch(self.app, {"action": action, "team": None, **kwargs})

        self.app.knowledge(
            {
                "action": "remember",
                "key": "a",
                "value": "Alice | leads | Atlas",
                "expected": 0,
            }
        )
        event = {
            "kind": "event",
            "verb": "create",
            "title": "Atlas",
            "start": 100,
            "end": 200,
        }
        queued = call(
            "submit", query="조사: Alice", write={"name": "home", "action": event}
        )
        with patch("life_writes.send", return_value={"remote_id": "123"}) as send:
            done = call("run", id=queued["id"])
            self.assertTrue(done["proposal_staged"])
            proposal = done["proposal_id"]
            self.assertNotIn("results", call("run", id=queued["id"]))
            expected = call("pending")["external"][proposal]
            self.assertEqual(expected["action"], event)
            send.assert_not_called()
            call(
                "decide", kind="external", id=proposal, expected=expected, approve=True
            )
            self.app.dispatch(proposal)
            self.app.dispatch(proposal)
            send.assert_called_once()

    def test_interest_page_prefix_dedup(self):
        import advanced

        edge = {"citation": {"id": "same"}, "subject": "A", "object": "B"}
        self.assertEqual(
            advanced._weights({}, [edge, edge], [1, 1], 0, ["a", "a"], True), {}
        )

    def test_calendar_batch_is_atomic_replayable_and_deduplicated(self):
        import goals

        writes = [
            {
                "name": "home",
                "action": {
                    "kind": "event",
                    "verb": "create",
                    "title": title,
                    "start": 1800000000 + i * 3600,
                    "end": 1800003600 + i * 3600,
                },
            }
            for i, title in enumerate(["Review", "Plan"])
        ]
        self.config["targets"]["work"] = dict(
            self.config["targets"]["home"], calendar_id="work"
        )
        app = Personal(self.config, self.auth)
        writes[1]["name"] = "work"
        for options in ({"team": "lab"}, {"write": writes[0]}, {"budget": 2}):
            with self.assertRaises(ValueError):
                goals.submit(app, "batch", "Atlas", writes=writes, **options)
        with self.assertRaises(ValueError):
            goals.submit(app, "batch", "Atlas", writes=[writes[0]] * 2)
        queued = goals.submit(app, "batch", "Atlas", writes=writes)
        with self.assertRaises(ValueError):
            goals.submit(app, "batch", "Atlas", writes=writes[::-1])
        with self.assertRaises(PermissionError):
            goals.run(self.app, "batch")
        self.assertEqual(goals.status(app, "batch")["spent"], 0)
        # The second target disappears after preflight, during staging.
        with patch.object(app, "stage_goal", self.app.stage_goal):
            self.assertEqual(goals.run(app, "batch")["error"], "step_failed")
        self.assertFalse(app.pending()["external"])
        first, second = queued["proposal_ids"]
        done = goals.run(app, "batch")
        self.assertTrue(done["proposal_staged"])
        self.assertEqual(done["proposal_ids"], [first, second])
        goals.submit(app, "duplicate", "Atlas", writes=writes)
        self.assertEqual(goals.run(app, "duplicate")["proposal_ids"], [first, second])
        pending = app.pending()["external"]
        self.assertEqual(set(pending), {first, second})
        self.assertEqual(app.decide_write(first, pending[first], approve=True), "ready")
        self.assertEqual(
            app.decide_write(second, pending[second], approve=False), "rejected"
        )
        self.assertEqual(
            goals.submit(app, "batch", "Atlas", writes=writes)["state"], "completed"
        )
        self.assertFalse(app.pending()["external"])

    def test_full_batch_budget_and_cancellation(self):
        import goals

        writes = [
            {
                "name": "home",
                "action": {
                    "kind": "event",
                    "verb": "create",
                    "title": "Daily",
                    "start": 1800000000 + day * 86400,
                    "end": 1800003600 + day * 86400,
                },
            }
            for day in range(21)
        ]
        steps = ["reason", "recommend", "consolidate"]
        goals.submit(self.app, "cancelled", "Atlas", writes=writes, steps=steps)
        goals.cancel(self.app, "cancelled")
        self.assertFalse(goals.run(self.app, "cancelled")["proposal_staged"])
        self.assertFalse(self.app.pending()["external"])
        goals.submit(self.app, "days", "Atlas", writes=writes, steps=steps)
        done = goals.run(self.app, "days")
        self.assertEqual(done["spent"], 24)
        self.assertEqual(len(self.app.pending()["external"]), 21)

    def test_scheduler_result_rechecks_policy_and_evidence(self):
        import goals

        self.app.knowledge(
            {
                "action": "remember",
                "key": "a",
                "value": "Atlas | owner | Ada",
                "expected": 0,
            }
        )
        goals.submit(self.app, "trip", "review: Atlas")
        (report,) = goals.tick(self.app)
        self.assertTrue(report["has_result"])
        self.assertIn(
            "Ada", goals.result(self.app, "trip")["results"]["reason"]["answer"]
        )
        disabled = Personal(
            dict(self.config, permissions={"consolidate": False}), self.auth
        )
        with self.assertRaises(PermissionError):
            goals.result(disabled, "trip")
        self.app.knowledge({"action": "forget", "key": "a", "expected": 1})
        with self.assertRaises(PermissionError):
            goals.result(self.app, "trip")

    def test_review_integral_floats_after_json_roundtrip(self):
        event = {
            "kind": "event",
            "verb": "create",
            "title": "Meeting",
            "start": 100.0,
            "end": 200.0,
        }
        for approve in (True, False):
            operation = "yes" if approve else "no"
            saved = self.app.propose_write(operation, "home", event)
            expected = dict(saved, action=dict(event, start=100, end=200))
            with self.assertRaises(ValueError):
                self.app.decide_write(
                    operation, dict(expected, name="other"), approve=approve
                )
            status = self.app.decide_write(operation, expected, approve=approve)
            self.assertEqual(status, "ready" if approve else "rejected")

    def _shared_goal(self, approve_first):
        event = {
            "name": "home",
            "action": {
                "kind": "event",
                "verb": "create",
                "title": "Review",
                "start": 1800000000,
                "end": 1800003600,
            },
        }

        def remember(name, version):
            self.app.knowledge(
                {
                    "action": "remember",
                    "key": name.lower(),
                    "value": f"{name} | owner | {version}",
                    "expected": version,
                }
            )

        ids = []
        for name in ("Atlas", "Beacon"):
            remember(name, 0)
            goals.submit(
                self.app, name, f"Who owns {name}?", write=event, steps=["reason"]
            )
            ids.append(goals.run(self.app, name)["proposal_id"])
            if approve_first and name == "Atlas":
                self.app.decide_write(
                    ids[0], self.app.pending()["external"][ids[0]], approve=True
                )
        self.assertEqual(ids[0], ids[1])
        remember("Atlas", 1)
        return ids, remember

    def test_approved_goal_keeps_independent_evidence(self):
        ids, _ = self._shared_goal(True)
        with patch("life_writes.send", return_value={"id": "fixture"}) as provider:
            for operation in ids:
                self.assertEqual(self.app.dispatch(operation), {"id": "fixture"})
            provider.assert_called_once()

    def test_approved_goal_requires_one_complete_proof(self):
        ids, remember = self._shared_goal(True)
        remember("Beacon", 1)
        with patch("life_writes.send") as provider:
            with self.assertRaises(PermissionError):
                self.app.dispatch(ids[0])
            provider.assert_not_called()

    def test_pending_goal_keeps_independent_evidence(self):
        ids, remember = self._shared_goal(False)
        review = self.app.pending()["external"][ids[0]]
        remember("Beacon", 1)
        self.assertFalse(self.app.pending()["external"])
        with self.assertRaises(PermissionError):
            self.app.decide_write(ids[0], review, approve=True)

    def test_calendar_receipt_upgrades_and_numeric_equivalence(self):
        text = "Atlas / 일정 추가: home 2027-04-05T09:00+09:00 2027-04-05T10:00+09:00 Meeting"
        old = text.replace("09:00+", "09:00:00.0000001+")
        first = goals.submit(self.app, "existing", text)
        with self.assertRaises(ValueError):
            goals.submit(self.app, "existing", old)
        with self.app.edit("test") as state:
            entry = state["goals"]["existing"]
            del entry["whole_seconds"]
            write = entry["write"]
        self.assertEqual(goals.submit(self.app, "existing", old)["id"], first["id"])
        with self.assertRaises(ValueError):
            goals.submit(self.app, "existing", old + " changed")
        one = goals.run(self.app, "existing")
        for field in ("start", "end"):
            write["action"][field] = float(write["action"][field])
        goals.submit(self.app, "second", "Atlas", write=write)
        two = goals.run(self.app, "second")
        self.assertEqual(one["proposal_id"], two["proposal_id"])
        self.assertEqual(len(self.app.pending()["external"]), 1)

    def test_korean_calendar_instruction_requires_explicit_personal_scope(self):
        import goals

        instruction = "조사: Atlas / 일정 추가: home 2027-04-05T09:00+09:00 2027-04-05T10:00+09:00 프로젝트 회의"
        with self.assertRaises(ValueError):
            goals.submit(
                self.app, "fraction", instruction.replace("09:00+", "09:00:00.0000001+")
            )
        with self.assertRaises(ValueError):
            goals.submit(self.app, "team-write", instruction, team="lab")
        with self.assertRaises(ValueError):
            goals.submit(self.app, "no-zone", instruction.replace("+09:00", ""))
        queued = goals.submit(self.app, "calendar", instruction)
        self.assertEqual(queued["approval_type"], "external_write")
        self.assertTrue(goals.run(self.app, "calendar")["proposal_staged"])
        review = self.app.pending()["external"][queued["proposal_id"]]
        self.assertEqual(review["action"]["title"], "프로젝트 회의")
        self.assertEqual(review["action"]["end"] - review["action"]["start"], 3600)

    def test_reviewed_plan_follows_korean_entity_and_excludes_other_subjects(self):
        import reasoner
        from workspace_api import dispatch

        self.assertFalse(reasoner._mentioned("Atlas", "Atlas의자"))
        for key, value in [
            ("a", "Atlas | owner | Mina"),
            ("b", "Orion | owner | Jean"),
        ]:
            self.app.knowledge(
                {"action": "remember", "key": key, "value": value, "expected": 0}
            )
        request = {
            "action": "submit",
            "team": None,
            "query": "Atlas의 담당자를 정리해 줘",
            "request_id": "a" * 32,
            "steps": ["reason", "consolidate"],
            "title": "Atlas",
        }
        goal = dispatch(self.app, request)
        self.assertEqual(dispatch(self.app, request), goal)
        with self.assertRaises(ValueError):
            dispatch(self.app, dict(request, steps=["reason"]))
        result = dispatch(self.app, {"action": "run", "id": goal["id"], "team": None})[
            "results"
        ]
        self.assertIn("Mina", result["reason"]["answer"])
        self.assertEqual(
            [m["subject"] for m in result["consolidate"]["memories"]], ["Atlas"]
        )
