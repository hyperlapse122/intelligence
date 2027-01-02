import http.client
import json
import os
import secrets
import tempfile
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch
from uuid import uuid4

import psycopg
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric import ec

import goals
import native_push
import workspace
import workspace_api
from life import Personal, digest


@unittest.skipUnless(
    os.getenv("TEST_POSTGRES_DSN") and os.getenv("LIFE_HOST"),
    "requires a disposable database and life_host",
)
class DeviceTests(unittest.TestCase):
    def setUp(self):
        db = self.enterContext(
            psycopg.connect(os.environ["TEST_POSTGRES_DSN"], autocommit=True)
        )
        schema = "device_" + secrets.token_hex(8)
        db.execute(f"CREATE SCHEMA {schema}")
        self.addCleanup(db.execute, f"DROP SCHEMA {schema} CASCADE")
        self.enterContext(
            patch.dict(
                os.environ,
                {
                    "MOBILE_DB": psycopg.conninfo.make_conninfo(
                        os.environ["TEST_POSTGRES_DSN"],
                        options=f"-c search_path={schema}",
                    ),
                    "MOBILE_KEY": secrets.token_hex(32),
                    "MOBILE_AUTH": "a" * 32,
                },
            )
        )
        self.app = Personal(
            {
                "person": "owner",
                "zone": "Asia/Seoul",
                "host": os.environ["LIFE_HOST"],
                "postgres_env": "MOBILE_DB",
                "key_env": "MOBILE_KEY",
                "token_env": "MOBILE_AUTH",
                "teams": {"lab": {"members": ["owner"]}},
                "targets": {
                    "home": {
                        "provider": "google",
                        "owner": "person:owner",
                        "calendar_id": "primary",
                        "token_env": "TEST_G",
                    }
                },
            },
            "Bearer " + os.environ["MOBILE_AUTH"],
        )
        self.server = workspace.WorkspaceServer(0, self.app)
        thread = threading.Thread(
            target=self.server.serve_forever,
            kwargs={"poll_interval": 0.02},
            daemon=True,
        )
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def local(self, action, **params):
        return workspace_api.dispatch(
            self.app, dict(action=action, team=None, **params)
        )

    def post(self, credential, action, team=None, status=200, **params):
        client = http.client.HTTPConnection(
            "127.0.0.1", self.server.server_port, timeout=10
        )
        headers = {"Content-Type": "application/json"}
        if credential:
            headers["Authorization"] = "Bearer " + credential
        try:
            client.request(
                "POST",
                "/native",
                json.dumps(dict(action=action, team=team, **params)),
                headers,
            )
            response = client.getresponse()
            data = json.loads(response.read())
            if status:
                self.assertEqual(response.status, status, (action, data))
            else:
                return response.status, data
            return data
        finally:
            client.close()

    def enroll(self, name):
        code = self.local("pair_code")["code"]
        return self.post(None, "pair", code=code, name=name)["token"]

    def test_code_replay_revocation_and_isolation(self):
        code = self.local("pair_code")["code"]
        with ThreadPoolExecutor(2) as pool:
            results = list(
                pool.map(
                    lambda n: self.post(None, "pair", name=n, code=code, status=None),
                    ["Mac", "Phone"],
                )
            )
        self.assertEqual(sorted(r[0] for r in results), [200, 403])
        info = next(r for status, r in results if status == 200)
        self.assertNotIn(info["token"], repr(self.local("devices")))
        self.post(info["token"], "sync", team="other", status=403)
        self.post(info["token"], "devices", status=400)
        self.local("revoke_device", id=info["device"])
        self.post(info["token"], "sync", status=403)

    def test_optional_permissions_do_not_revoke_device(self):
        phone = self.enroll("Phone")
        self.app.config["permissions"] = {"notify": False, "goals": False}
        self.app.config["teams"]["lab"]["permissions"] = {"read": False}
        sync = self.post(phone, "sync")
        self.assertNotIn("lab", sync["teams"])
        self.assertNotIn("notify", sync["features"])
        self.assertNotIn("goals", sync["features"])
        self.post(phone, "push", platform="ios", token="ab" * 32, status=403)
        self.post(
            phone,
            "save_draft",
            revision="0",
            draft="draft",
            request_id=uuid4().hex,
            status=403,
        )
        self.assertEqual(self.post(phone, "sync")["person"], "owner")

    def test_lost_personal_delete_response(self):
        phone, tablet = self.enroll("Phone"), self.enroll("Tablet")
        item = {"kind": "habit", "id": "walk", "name": "Walk"}
        self.post(phone, "personal_insights", op="save", record=item, expected=None)
        args = {"op": "delete", "kind": "habit", "id": "walk", "expected": item}
        for device in (phone, phone, tablet):
            self.assertEqual(
                self.post(device, "personal_insights", **args), {"deleted": True}
            )
        self.post(
            tablet,
            "personal_insights",
            status=409,
            **(args | {"expected": item | {"name": "Run"}}),
        )
        self.assertEqual(self.post(tablet, "personal_insights", op="list")["items"], [])

    def test_upgraded_client_receives_authoritative_save_version(self):
        phone = self.enroll("Apple")
        original = {"kind": "habit", "id": "walk", "name": "Walk"}
        changed = original | {"name": "Walk outside"}

        def save(record, expected, generation):
            return self.post(
                phone,
                "personal_insights",
                op="save",
                record=record,
                expected=expected,
                generation=generation,
                include_generation=True,
            )

        self.assertEqual(save(original, None, 0), {"record": original, "generation": 0})
        for _ in range(2):
            result = save(changed, original, 0)
            self.assertEqual(result, {"record": changed, "generation": 1})
        self.assertEqual(save(changed, changed, 1), result)
        self.assertEqual(save(original, changed, 1)["generation"], 2)

    def test_old_edit_cannot_overwrite_a_deliberate_revert(self):
        phone, tablet = self.enroll("Phone"), self.enroll("Tablet")

        def call(device, op, **args):
            return self.post(device, "personal_insights", op=op, **args)

        original = {"kind": "habit", "id": "walk", "name": "Walk"}
        edited = original | {"name": "Walk outside"}
        call(phone, "save", record=original, expected=None)
        for _ in range(2):
            call(phone, "save", record=edited, expected=original, generation=0)
        self.assertEqual(call(tablet, "list")["generations"]["habit:walk"], 1)
        call(tablet, "save", record=original, expected=edited, generation=1)
        call(phone, "save", record=edited, expected=original, generation=0, status=409)
        call(
            phone,
            "delete",
            kind="habit",
            id="walk",
            expected=original,
            generation=0,
            status=409,
        )
        self.assertEqual(
            call(tablet, "list"),
            {"items": [original], "generations": {"habit:walk": 2}},
        )

    def test_restored_measurement_requires_current_delete_generation(self):
        phone, tablet = self.enroll("Phone"), self.enroll("Tablet")

        def call(device, op, **args):
            return self.post(device, "personal_insights", op=op, **args)

        item = {
            "kind": "health",
            "id": "mass",
            "date": "2027-01-02",
            "metric": "Weight",
            "value": 60,
            "unit": "kg",
        }
        call(phone, "import_health", records=[item])
        deletion = {"kind": "health", "id": "mass", "expected": item}
        self.assertTrue(call(phone, "delete", **deletion)["deleted"])
        restore = call(tablet, "preview_health", records=[item])
        imported = call(
            tablet, "import_health", records=[item], version=restore["version"]
        )
        generation = imported["generations"]["health:mass"]
        self.assertEqual(
            call(tablet, "import_health", records=[item], version=restore["version"]),
            imported,
        )
        self.assertTrue(call(phone, "delete", **deletion)["restored"])
        call(phone, "delete", kind="health", id="mass", status=409)
        listing = call(tablet, "list")
        self.assertEqual(listing["items"], [item])
        self.assertEqual(listing, imported)
        self.assertEqual(generation, 1)
        changed = item | {"value": 65}
        call(phone, "save", record=changed, expected=item, status=409)
        self.assertEqual(call(tablet, "list")["items"], [item])
        for _ in range(2):
            self.assertEqual(
                call(
                    tablet, "save", record=changed, expected=item, generation=generation
                ),
                changed,
            )
        call(
            tablet,
            "delete",
            generation=generation,
            status=409,
            **(deletion | {"expected": changed}),
        )
        generation = call(tablet, "list")["generations"]["health:mass"]
        self.assertEqual(generation, 2)
        deletion["expected"] = changed
        self.assertTrue(
            call(tablet, "delete", generation=generation, **deletion)["deleted"]
        )
        self.assertTrue(
            call(tablet, "delete", generation=generation, **deletion)["deleted"]
        )
        call(phone, "delete", status=409, **deletion)
        self.assertEqual(call(phone, "list")["items"], [])

    def test_pre_merge_draft_receipt_replays_only_original_submission(self):
        phone = self.enroll("Phone")
        other = self.enroll("Tablet")
        key = phone.split(".")[1]
        request = dict(revision="0", draft="Before upgrade", request_id=uuid4().hex)
        revision = uuid4().hex
        with self.app.edit("handoff", None) as state:
            state["handoff"] = {
                self.app.scope(None): {
                    **request,
                    "revision": revision,
                    "intent": digest(
                        [key, request["request_id"], "0", request["draft"]]
                    ),
                }
            }
        for _ in range(2):
            self.assertEqual(
                self.post(phone, "save_draft", **request),
                {"revision": revision, "draft": request["draft"]},
            )
        self.post(other, "save_draft", status=409, **request)
        for change in (
            {"draft": "changed"},
            {"base_draft": ""},
            {"revision": revision},
        ):
            self.post(phone, "save_draft", status=409, **(request | change))
        self.assertEqual(self.post(other, "sync")["revision"], revision)

    def test_simultaneous_drafts_and_stale_replay(self):
        mac, phone = self.enroll("Mac"), self.enroll("Phone")
        base = self.post(mac, "sync")["revision"]

        def save(token):
            return self.post(
                token,
                "save_draft",
                draft=token[:12],
                request_id=uuid4().hex,
                revision=base,
                status=None,
            )

        with ThreadPoolExecutor(2) as pool:
            responses = list(pool.map(save, [mac, phone]))
        self.assertEqual(sorted(r[0] for r in responses), [200, 409])
        self.assertEqual(
            self.post(mac, "sync")["draft"], self.post(phone, "sync")["draft"]
        )
        self.assertEqual(self.post(mac, "sync", team="lab")["draft"], "")
        next_edit = {
            "draft": "reconciled",
            "request_id": uuid4().hex,
            "revision": self.post(phone, "sync")["revision"],
        }
        self.assertEqual(
            self.post(phone, "save_draft", **next_edit),
            self.post(phone, "save_draft", **next_edit),
        )
        self.assertEqual(self.post(mac, "sync")["draft"], "reconciled")
        self.post(mac, "save_draft", **next_edit, status=409)

    def test_calendar_instruction_keeps_workspace_title_and_identity(self):
        phone = self.enroll("Phone")
        request = {
            "request_id": uuid4().hex,
            "title": "Research Atlas",
            "query": "Atlas / 일정 추가: home 2027-04-05T09:00+09:00 2027-04-05T10:00+09:00 Staff meeting",
        }
        receipt = self.post(phone, "submit", **request)
        self.assertEqual(
            self.post(phone, "sync")["goals"][0]["title"], request["title"]
        )
        self.assertEqual(self.post(phone, "submit", **request), receipt)
        self.post(phone, "submit", status=409, **(request | {"title": "Different"}))
        self.post(
            phone,
            "submit",
            status=409,
            **(request | {"query": request["query"] + " changed"}),
        )

    def test_upgrade_calendar_receipt_binds_recovered_title_once(self):
        phone = self.enroll("Phone")
        request = {
            "request_id": uuid4().hex,
            "title": "Staff meeting",
            "query": "Atlas / 일정 추가: home 2027-04-05T09:00+09:00 2027-04-05T10:00+09:00 Staff meeting",
        }
        receipt = self.post(phone, "submit", **request)
        retry = request | {"title": "Research Atlas"}
        self.post(phone, "submit", status=409, **retry)
        # Recreate the old stored fingerprint, which used the event title.
        with goals._edit(self.app, None) as state:
            state["goals"][receipt["id"]].pop("title_version")
        self.post(
            phone,
            "submit",
            status=409,
            **(retry | {"query": "Other " + retry["query"]}),
        )
        for _ in range(2):
            self.assertEqual(self.post(phone, "submit", **retry)["id"], receipt["id"])
        self.post(phone, "submit", status=409, **request)
        saved = self.post(phone, "sync")["goals"]
        self.assertEqual([entry["title"] for entry in saved], ["Research Atlas"])

    def test_studio_replays_receipt_after_target_removal(self):
        phone = self.enroll("Phone")
        request = {
            "request_id": uuid4().hex,
            "title": "Studio",
            "query": "Atlas",
            "steps": ["reason"],
            "write": {
                "name": "home",
                "action": {
                    "kind": "event",
                    "verb": "create",
                    "title": "Meeting",
                    "start": 100,
                    "end": 160,
                },
            },
        }
        receipt = self.post(phone, "submit", **request)
        with patch.dict(self.app.config, targets={}):
            self.assertEqual(self.post(phone, "submit", **request), receipt)
            self.post(
                phone, "submit", status=400, **(request | {"request_id": uuid4().hex})
            )
            self.post(phone, "submit", status=409, **(request | {"title": "Different"}))
            self.assertEqual(len(self.local("goals")["items"]), 1)

    def test_batch_scheduled_results_and_competing_approvals(self):
        mac, phone = self.enroll("Mac"), self.enroll("Phone")
        self.app.knowledge(
            {
                "action": "remember",
                "key": "a",
                "value": "Atlas | leads | Orbit",
                "expected": 0,
            }
        )
        events = [
            {
                "name": "home",
                "action": {
                    "kind": "event",
                    "verb": "create",
                    "title": str(i),
                    "start": 100 + i * 120,
                    "end": 160 + i * 120,
                },
            }
            for i in range(2)
        ]
        request = {
            "query": "Atlas",
            "title": "test",
            "request_id": uuid4().hex,
            "writes": events,
        }
        queued = self.post(phone, "submit", **request)
        self.assertEqual(queued, self.post(mac, "submit", **request))
        with patch.dict(self.app.config, limits={"events": 0, "budget": 1}):
            self.assertEqual(queued, self.post(phone, "submit", **request))
            self.post(
                mac, "submit", status=400, **(request | {"request_id": uuid4().hex})
            )
            self.post(mac, "submit", status=409, **(request | {"title": "different"}))
            self.assertEqual(len(self.local("goals")["items"]), 1)
        self.assertNotIn("results", goals.tick(self.app)[0])
        sync = self.post(mac, "sync")
        self.assertTrue(sync["goals"][0]["has_result"])
        with patch.dict(self.app.config, targets={}):
            receipt = self.post(phone, "submit", **request)
            self.assertEqual(receipt["state"], "completed")
            self.assertEqual(receipt["proposal_ids"], queued["proposal_ids"])
            self.post(
                phone, "submit", status=400, **(request | {"request_id": uuid4().hex})
            )
            self.post(mac, "submit", status=409, **(request | {"title": "changed"}))
            self.assertEqual(len(self.local("goals")["items"]), 1)
        self.assertEqual(len(sync["pending"]), 2)
        self.assertIn(
            "Orbit",
            self.post(mac, "result", id=queued["id"])["results"]["reason"]["answer"],
        )
        self.post(mac, "result", team="lab", id=queued["id"], status=403)
        item = sync["pending"][0]
        with ThreadPoolExecutor(2) as pool:
            results = list(
                pool.map(
                    lambda t: self.post(
                        t, "decide", **item, approve=t == mac, status=None
                    ),
                    [mac, phone],
                )
            )
        self.assertEqual(sorted(r[0] for r in results), [200, 409])
        self.assertEqual(len(self.post(phone, "sync")["pending"]), 1)

    def test_opaque_push_coalesces_and_drops_retired_token(self):
        mac = self.enroll("Mac")
        self.post(mac, "push", platform="macos", token="12" * 32)
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        key = folder / "fixture.p8"
        key.write_bytes(
            ec.generate_private_key(ec.SECP256R1()).private_bytes(
                serialization.Encoding.PEM,
                serialization.PrivateFormat.PKCS8,
                serialization.NoEncryption(),
            )
        )
        os.environ["APNS_PATH"] = str(key)
        self.app.config["apns"] = {
            "environment": "sandbox",
            "team_id": "test",
            "key_id": "test",
            "key_path_env": "APNS_PATH",
            "topics": {"macos": "test.orbit"},
        }
        with patch("native_push.httpx.Client") as client:
            post = client.return_value.__enter__.return_value.post
            post.return_value.status_code = 200
            self.assertTrue(native_push.flush(self.app))
            self.assertFalse(native_push.flush(self.app))
            self.assertEqual(
                post.call_args.kwargs["json"], {"aps": {"content-available": 1}}
            )
            self.post(
                mac,
                "save_draft",
                revision="0",
                draft="private text",
                request_id=uuid4().hex,
            )
            post.return_value.status_code = 410
            native_push.flush(self.app)
            self.assertFalse(native_push.flush(self.app))
            self.assertEqual(post.call_count, 2)
            self.assertNotIn("private text", repr(post.call_args))

    def test_offline_corpus_replacement_scope_and_revocation(self):
        mac = self.enroll("Mac")

        def page(**kwargs):
            return self.post(mac, "corpus", **kwargs)

        for i in range(65):
            self.app.knowledge(
                {
                    "action": "remember",
                    "key": f"a{i}",
                    "value": f"private {i}",
                    "expected": 0,
                }
            )
        first = page(offset=0, stamp="")
        stamp = first["stamp"]
        self.assertEqual(first["next"], 64)
        last = page(offset=64, stamp=stamp)
        self.assertEqual(len(last["documents"]), 1)
        self.assertIsNone(last["next"])
        self.assertTrue(page(offset=0, stamp=stamp)["unchanged"])
        self.assertEqual(page(team="lab", offset=0, stamp=stamp)["documents"], [])
        self.app.knowledge(
            {"action": "remember", "key": "new", "value": "changed", "expected": 0}
        )
        page(offset=64, stamp=stamp, status=409)
        self.app.config["permissions"] = {"resolve": False}
        page(offset=0, stamp=stamp, status=403)

    def test_delta_updates_deletes_and_resets_on_other_device(self):
        import time

        phone = self.enroll("Phone")
        other = self.enroll("Mac")
        now = int(time.time())
        change = {
            "Create": {
                "title": "Flight",
                "start": now,
                "end": now + 60,
                "repeat": "WeeklyForever",
                "zone": "Asia/Seoul",
            }
        }
        self.app.propose("trip", change)
        self.app.decide("trip", change, approve=True)
        initial = self.post(phone, "delta", cursor="")
        self.assertTrue(initial["reset"])
        self.assertTrue(initial["upserts"])
        key = initial["upserts"][0]["key"]
        cursor = initial["cursor"]
        self.assertEqual(self.post(phone, "delta", cursor=cursor)["upserts"], [])
        self.assertTrue(self.post(other, "delta", cursor=cursor)["reset"])
        cancel = {"Cancel": {"series": "trip", "index": 0}}
        self.app.propose("cancel", cancel)
        self.app.decide("cancel", cancel, approve=True)
        goal = self.post(
            phone, "submit", query="Trip", title="Trip", request_id=uuid4().hex
        )
        delta = self.post(phone, "delta", cursor=cursor)
        self.assertEqual(delta["deleted"], [key])
        self.assertEqual(delta["upserts"][0]["value"]["id"], goal["id"])
        self.assertTrue(self.post(phone, "delta", cursor=cursor)["reset"])
        self.assertEqual(
            self.post(phone, "delta", team="lab", cursor=cursor)["upserts"], []
        )

    def test_incomplete_report_does_not_advance_device_cursor(self):
        device = self.enroll("phone")
        initial = self.post(device, "delta", cursor="")
        with patch.object(
            self.app, "_host", return_value={"agenda": [], "truncated": True}
        ):
            self.post(device, "delta", cursor=initial["cursor"], status=500)
        self.assertFalse(self.post(device, "delta", cursor=initial["cursor"])["reset"])

    def test_incremental_documents_scopes_and_policy(self):
        phone = self.enroll("Phone")
        self.app.config["limits"] = {"offline_seconds": 120, "events": 40, "budget": 50}
        self.assertEqual(
            self.post(phone, "delta", cursor="")["limits"]["offline_seconds"], 120
        )

        def fetch(cursor=""):
            return self.post(phone, "corpus_delta", cursor=cursor)

        def put(key, value, expected=0):
            self.app.knowledge(
                {"action": "remember", "key": key, "value": value, "expected": expected}
            )

        put("alpha", "project timeline")
        put("beta", "Tuesday")
        first = fetch()
        self.assertEqual(len(first["upserts"]), 2)
        self.assertEqual(fetch(first["cursor"])["upserts"], [])
        put("alpha", "project timeline changed", 1)
        change = fetch(first["cursor"])
        self.assertEqual(len(change["upserts"]), 1)
        self.assertEqual(len(change["deleted"]), 1)
        self.assertTrue(fetch(first["cursor"])["reset"])
        self.app.config["search_aliases"] = {"schedule": "timeline"}
        result = self.post(phone, "hybrid", query="schedule")
        self.assertIn("timeline", result["items"][0]["text"])
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        model = folder / "model.txt"
        model.write_text("3 2\ntimeline 1 0\nroadmap 1 0\ntuesday 0 1\n")
        self.app.config["embedding_file"] = str(model)
        semantic = self.post(phone, "hybrid", query="roadmap")
        self.assertEqual(len(semantic["items"]), 1)
        self.assertIn("timeline", semantic["items"][0]["text"])
        self.assertEqual(
            self.post(phone, "corpus_delta", team="lab", cursor=first["cursor"])[
                "upserts"
            ],
            [],
        )
        self.app.config["permissions"] = {"index": False}
        self.post(phone, "corpus_delta", cursor="", status=403)

    def test_disjoint_merge_validates_original_and_replay(self):
        a, b = self.enroll("one"), self.enroll("two")

        def save(device, revision, draft, base, **kwargs):
            return self.post(
                device,
                "save_draft",
                revision=revision,
                draft=draft,
                base_draft=base,
                request_id=uuid4().hex,
                **kwargs,
            )

        base = "first\nsecond"
        rev = save(a, "0", base, "")["revision"]
        save(a, rev, "one\nsecond", base)
        save(b, rev, "first\ntwo", "forged", status=409)
        save(b, rev, "clash\nsecond", base, status=409)
        body = {
            "revision": rev,
            "draft": "first\ntwo",
            "base_draft": base,
            "request_id": uuid4().hex,
        }
        reply = self.post(b, "save_draft", **body)
        self.assertEqual(reply["draft"], "one\ntwo")
        self.assertEqual(reply, self.post(b, "save_draft", **body))
        save(a, reply["revision"], base, reply["draft"])
        self.post(b, "save_draft", status=409, **body)

    def test_scheduled_research_from_phone(self):
        phone = self.enroll("phone")
        plan = self.post(phone, "autonomy", op="create", query="Atlas")
        self.assertEqual(plan["spent"], 0)
        self.app.tick()
        saved = self.local("autonomy", op="get", id=plan["id"])
        self.assertEqual(saved["spent"], 1)
        self.assertEqual(
            self.post(phone, "autonomy", team="lab", op="list")["goals"], []
        )
        self.post(phone, "autonomy", op="cancel", id=plan["id"])

    def test_personal_records_stay_out_of_team_scope(self):
        phone = self.enroll("phone")
        record = {"kind": "habit", "id": "walk", "name": "Walk"}
        self.post(phone, "personal_insights", op="save", record=record)
        self.assertEqual(self.local("personal_insights", op="list")["items"], [record])
        self.post(phone, "personal_insights", op="list", team="lab", status=403)
        self.app.config["permissions"] = {"local": False}
        self.post(phone, "personal_insights", op="list", status=403)

    def test_reports_require_active_team(self):
        phone = self.enroll("phone")
        self.post(phone, "team_insights", op="map", status=403)
        self.post(phone, "team_insights", op="audit", team="lab", status=403)
        self.assertTrue(
            self.post(phone, "team_insights", op="policy", team="lab")["items"]
        )
        self.app.config["teams"]["lab"]["members"] = []
        self.post(phone, "team_insights", op="policy", team="lab", status=403)
