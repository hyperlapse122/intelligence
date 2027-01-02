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
import sealed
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

    def test_team_timer_respects_independent_workspace_preferences(self):
        with tempfile.TemporaryDirectory() as temp:
            self.app.config["workspace_preferences"] = str(
                Path(temp) / "preferences.json"
            )

            def scoped(action, **params):
                return workspace_api.dispatch(
                    self.app, dict(action=action, team="lab", **params)
                )

            for feature in ("goals", "schedule"):
                self.local(
                    "policy",
                    revision=self.local("bootstrap")["revision"],
                    feature=feature,
                    enabled=False,
                )
                scoped(
                    "submit",
                    title="Atlas report",
                    query="Atlas",
                    request_id=uuid4().hex,
                )
                auto = scoped("autonomy", op="create", query="Atlas research")
                self.assertFalse(self.app.tick()["errors"])
                self.assertTrue(all(item["spent"] for item in scoped("goals")["items"]))
                self.assertGreater(
                    scoped("autonomy", op="get", id=auto["id"])["spent"], 0
                )
                self.local(
                    "policy",
                    revision=self.local("bootstrap")["revision"],
                    feature=feature,
                    enabled=True,
                )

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

    def test_team_revocation_during_membership_refresh_is_scoped(self):
        import life_policy

        self.app.config["teams"]["retired"] = {"members": ["owner"]}
        phone = self.enroll("Phone")
        enabled = life_policy.enabled

        def current(config, team=None):
            if team == "retired":
                raise PermissionError
            return enabled(config, team)

        with patch("life_policy.enabled", side_effect=current):
            self.assertEqual(self.post(phone, "delta", cursor="")["teams"], ["lab"])

    def test_disconnect_before_capture_transaction_leaves_no_attachment(self):
        phone = self.enroll("phone")
        claim = uuid4().hex
        original = workspace_api.dispatch

        def disconnect_then_capture(app, body):
            if body["action"] == "capture":
                device, = self.local("devices")["devices"]
                self.local("revoke_device", id=device["id"])
            return original(app, body)

        with patch.object(workspace_api, "dispatch", side_effect=disconnect_then_capture):
            self.post(
                phone, "capture", request_id=claim, name="memo.txt",
                mime="text/plain", data="UGVyc29uYWwgbWVtbw==",
                description="Memo", status=403,
            )
        with self.assertRaises(KeyError):
            self.local("capture_get", id=claim)

    def test_unconfirmed_pairing_expires_without_evicting_a_same_name_device(self):
        import time

        now = int(time.time())
        with patch("native.time.time", return_value=now), patch("native.MAX_DEVICES", 2):
            active = self.enroll("Tablet")
            self.post(active, "delta", cursor="")
            unused = self.enroll("Tablet")
            records = self.local("devices")["devices"]
            self.assertEqual(sum(bool(d["confirm_by"]) for d in records), 1)
            with patch("native.time.time", return_value=now + 301):
                replacement = self.enroll("Tablet")
                self.post(unused, "delta", cursor="", status=403)
                listed = {d["id"] for d in self.local("devices")["devices"]}
                self.assertEqual(len(listed), 2)
                self.assertEqual(listed, {
                    self.post(token, "delta", cursor="")["device"]
                    for token in (active, replacement)
                })

    def test_owner_can_disconnect_without_restoring_personal_read(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.app.config["workspace_preferences"] = str(root / "prefs.json")
        phone = self.enroll("Phone")
        self.local(
            "policy",
            revision=self.local("bootstrap")["revision"],
            feature="read",
            enabled=False,
        )
        with self.assertRaises(PermissionError):
            self.local("pair_code")
        self.post(phone, "delta", team="lab", cursor="")
        (device,) = self.local("devices")["devices"]
        self.local("revoke_device", id=device["id"])
        self.assertEqual(self.local("devices")["devices"], [])
        self.post(phone, "delta", team="lab", cursor="", status=403)

    def test_target_equivalence_exposes_only_visible_names(self):
        phone = self.enroll("Apple")
        targets = self.app.config["targets"]
        targets["other"] = dict(targets["home"], list_id="different-tasks")
        action = dict(
            kind="event",
            verb="create",
            title="Review",
            start=1893456000,
            end=1893459600,
        )
        self.post(
            phone,
            "submit",
            request_id=uuid4().hex,
            query="Calendar review",
            title="Calendar review",
            steps=["reason"],
            writes=[dict(name=name, action=action) for name in ("home", "other")],
            status=400,
        )
        targets["work"] = dict(targets["home"], calendar_id="another")
        personal = self.post(phone, "delta", cursor="")
        self.assertEqual(
            personal["target_groups"], {"home": "home", "other": "home", "work": "work"}
        )
        self.assertEqual(
            self.post(phone, "delta", team="lab", cursor="")["target_groups"], {}
        )
        draft = self.local("draft", message="내일 운동 일정 추가해 줘")
        self.assertEqual(draft["target_groups"], personal["target_groups"])

    def test_personal_read_opt_out_resets_only_personal_replica(self):
        self.app.config["teams"]["other"] = {"members": ["other-user"]}
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.app.config["workspace_preferences"] = str(root / "prefs.json")
        phone = self.enroll("Phone")
        old = self.post(phone, "delta", cursor="")
        self.local(
            "policy",
            revision=self.local("bootstrap")["revision"],
            feature="read",
            enabled=False,
        )
        self.post(phone, "sync", status=403)
        self.post(phone, "push", platform="ios", token="ab" * 32, status=403)
        reset = self.post(phone, "delta", cursor=old["cursor"])
        self.assertTrue(reset["reset"])
        self.assertEqual(reset["teams"], ["lab"])
        for name in ("features", "upserts", "targets", "pending"):
            self.assertEqual(reset[name], [])
        self.assertEqual(reset["limits"]["offline_seconds"], 0)
        team = self.post(phone, "delta", team="lab", cursor="")
        self.assertIn("read", team["features"])
        self.app.config["permissions"] = {"read": False}
        self.post(phone, "delta", cursor="", status=403)
        self.post(phone, "delta", team="lab", cursor="", status=403)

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

    def test_approval_visibility_tracks_local_permission(self):
        phone = self.enroll("Phone")
        local = self.local(
            "propose", title="Brief", start=1825565412, end=1825565448, repeat="Once"
        )
        self.app.propose_write(
            "external",
            "home",
            {
                "kind": "event",
                "verb": "create",
                "title": "Review",
                "start": 1800000000,
                "end": 1800003600,
            },
        )
        with patch.dict(self.app.config, permissions={"local": False}):
            self.assertEqual(self.local("pending")["local"], {})
            self.assertEqual(self.local("activity")["approvals"], 1)
            self.assertEqual(
                [p["id"] for p in self.post(phone, "sync")["pending"]], ["external"]
            )
        self.assertIn(local["id"], self.local("pending")["local"])

    def test_local_decision_replay_from_second_device(self):
        phone, mac = self.enroll("phone"), self.enroll("mac")
        for approve in (True, False):
            key = "accept" if approve else "reject"
            change = {
                "Create": {
                    "title": "Meeting",
                    "start": 1800000000,
                    "end": 1800003600,
                    "repeat": "Once",
                    "zone": "UTC",
                }
            }
            self.app.propose(key, change)
            request = {
                "kind": "local",
                "id": key,
                "expected": change,
                "approve": approve,
            }
            self.assertEqual(self.post(phone, "decide", **request), {"ok": True})
            self.assertEqual(self.post(mac, "decide", **request), {"ok": True})
            self.post(mac, "decide", status=409, **(request | {"approve": not approve}))
            change["Create"]["title"] = "Other"
            self.post(mac, "decide", status=409, **request)

    def test_team_report_choices_follow_role_and_policy(self):
        phone = self.enroll("Phone")
        sync = self.post(phone, "sync", team="lab")
        self.assertFalse(sync["admin"])
        self.assertIn("pre", sync["reports"])
        self.assertNotIn("audit", sync["reports"])
        policy = self.post(phone, "team_insights", team="lab", op="policy")
        self.assertIn(
            {"kind": "policy", "title": "audit", "text": "Denied"}, policy["items"]
        )
        with patch.dict(self.app.config["teams"]["lab"], permissions={"ai": False}):
            delta = self.post(phone, "delta", team="lab", cursor="")
            self.assertEqual(delta["reports"], ["policy"])

    def test_feed_delta(self):
        import time

        phone = self.enroll("Phone")
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        feed = {"source": "notes", "key_env": "MOBILE_KEY", "path": str(root / "feed")}
        self.app.config["feeds"] = {"notes": feed}

        def write(generation, alpha):
            payload = {
                "source": "notes",
                "owner": "person:owner",
                "generation": generation,
                "identity": "work",
                "expires": int(time.time()) + 300,
                "items": {
                    key: {"id": key, "title": key, "text": text, "citation": key}
                    for key, text in {
                        "alpha": alpha,
                        "beta": "Unchanged budget plan",
                    }.items()
                },
                "readers": {"alpha": ["owner"], "beta": ["owner"]},
            }
            Path(feed["path"]).write_bytes(sealed.encode_feed(feed, payload))

        write(1, "Planning Monday")
        first = self.post(phone, "corpus_delta", cursor="")
        write(2, "Planning Tuesday")
        changed = self.post(phone, "corpus_delta", cursor=first["cursor"])
        actual = (
            changed["reset"],
            len(changed["deleted"]),
            sorted(r["title"] for r in changed["upserts"]),
        )
        self.assertEqual(actual, (False, 1, ["alpha"]))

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
        self.assertEqual(sync["zone"], self.local("bootstrap")["zone"])
        self.assertEqual(self.post(mac, "delta", cursor="")["zone"], sync["zone"])
        from life import projection_remaining

        original = self.app._host
        checked = []

        def observe(state, op, **kwargs):
            if kwargs.get("request", {}).get("action") == "corpus_page":
                checked.append((set(state), projection_remaining()))
            return original(state, op, **kwargs)

        with patch.object(self.app, "_host", side_effect=observe):
            answer = self.post(mac, "result", id=queued["id"])
        self.assertIn("Orbit", answer["results"]["reason"]["answer"])
        self.assertEqual(checked[0][0], {"snapshot"})
        self.assertGreater(checked[0][1], 0)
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

    def test_web_mutation_receipts(self):
        import time

        note = dict(key="Atlas", value="Alice leads Atlas.", request_id=uuid4().hex)
        self.assertEqual(self.local("remember", **note), self.local("remember", **note))
        with self.assertRaises(FileExistsError):
            self.local("remember", **dict(note, value="changed"))
        start = int(time.time()) + 600
        fields = dict(
            title="meeting",
            start=start,
            end=start + 1800,
            repeat="Once",
            request_id=uuid4().hex,
        )
        saved = self.local("propose", **fields)
        self.assertEqual(saved, self.local("propose", **fields))
        self.assertEqual(len(self.local("pending")["local"]), 1)
        self.local(
            "decide",
            kind="local",
            id=saved["id"],
            expected=saved["change"],
            approve=True,
        )
        self.assertEqual(saved, self.local("propose", **fields))
        origin = self.local("life", weekly=True)["agenda"][0]["origin"]
        cancel = dict(operation="Cancel", origin=origin, request_id=uuid4().hex)
        self.assertEqual(
            self.local("occurrence", **cancel), self.local("occurrence", **cancel)
        )
        self.assertEqual(len(self.local("pending")["local"]), 1)

    def test_one_shot_result_carries_the_publication_revision(self):
        phone = self.enroll("Phone")
        self.local("remember", key="Atlas", value="Alice leads Atlas.")
        before = self.post(phone, "delta", cursor="")
        goal = self.post(
            phone, "submit", query="Alice", title="Atlas", request_id=uuid4().hex
        )
        self.local("remember", key="Unrelated", value="Snow")
        answer = self.post(phone, "run", id=goal["id"])
        self.assertIn("Alice", answer["results"]["reason"]["answer"])
        after = self.post(phone, "delta", cursor=before["cursor"])
        self.assertNotEqual(before["evidence_revision"], answer["evidence_revision"])
        self.assertEqual(after["evidence_revision"], answer["evidence_revision"])
        self.assertNotIn("results", self.post(phone, "run", id=goal["id"]))

    def test_live_evidence_revision_without_offline_storage(self):
        import time

        phone = self.enroll("Phone")
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        feed = {"source": "notes", "key_env": "MOBILE_KEY", "path": str(root / "feed")}
        self.app.config["teams"]["lab"]["feeds"] = {"notes": feed}
        self.app.config["limits"] = {"offline_seconds": 0}

        def sample(generation, readers):
            payload = {
                "source": "notes",
                "owner": "team:lab",
                "generation": generation,
                "identity": "work",
                "expires": int(time.time()) + 300,
                "items": {
                    "alpha": {
                        "id": "alpha",
                        "title": "alpha",
                        "text": "Decision: Ship Friday",
                        "citation": "alpha",
                    }
                },
                "readers": {"alpha": readers},
            }
            Path(feed["path"]).write_bytes(sealed.encode_feed(feed, payload))
            delta = self.post(phone, "delta", team="lab", cursor="")
            activity = workspace_api.dispatch(
                self.app, dict(action="activity", team="lab")
            )
            self.assertEqual(delta["evidence_revision"], activity["evidence_revision"])
            return delta["evidence_revision"]

        self.app.config["permissions"] = {"graph": False}
        first = sample(1, ["owner"])
        self.assertTrue(first)
        self.assertEqual(
            first, workspace_api.activity(self.app, "lab")["evidence_revision"]
        )
        with patch("workspace_api.time.time", return_value=time.time() + 301):
            self.assertNotEqual(
                first, workspace_api.activity(self.app, "lab")["evidence_revision"]
            )
        self.assertEqual(first, sample(1, ["owner"]))
        self.assertNotEqual(first, sample(1, []))
        self.assertNotEqual(first, sample(2, []))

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

    def test_weekly_delta_excludes_historical_task_backlog(self):
        from datetime import UTC, datetime

        device = self.enroll("Phone")
        first = self.post(device, "delta", cursor="")
        task = {
            "Create": {
                "title": "Daily reminder",
                "start": int(datetime(1999, 1, 1, tzinfo=UTC).timestamp()),
                "end": None,
                "repeat": "DailyForever",
                "zone": "Asia/Seoul",
            }
        }
        self.app.propose("daily", task)
        self.app.decide("daily", task, approve=True)
        with patch("life.datetime") as clock:
            clock.now.return_value = datetime(2027, 1, 2, tzinfo=UTC)
            report = self.app.report(weekly=True)
            self.assertTrue(report["truncated"])
            delta = self.post(device, "delta", cursor=first["cursor"])
            rows = [
                row["value"]
                for row in delta["upserts"]
                if row["collection"] == "agenda"
            ]
            self.assertEqual(len(rows), 7)
            self.assertTrue(
                all(report["start"] <= row["start"] < report["end"] for row in rows)
            )
            self.assertEqual(
                self.post(device, "delta", cursor=delta["cursor"])["upserts"], []
            )

    def test_memory_change_during_feed_read_invalidates_answer(self):
        import workspace_api

        device = self.enroll("phone")
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        path = folder / "notes"
        path.touch()
        self.app.config["feeds"] = {
            "notes": {"path": str(path), "key_env": "MOBILE_KEY", "extract": False}
        }

        def change(*args):
            self.app.knowledge(
                {"action": "remember", "key": "Atlas", "value": "New", "expected": 0}
            )
            return 0, "expired"

        with patch.object(workspace_api, "_feed_revision", side_effect=change) as read:
            delta = self.post(device, "delta", cursor="")
            read.assert_called_once()
            self.assertEqual(delta["evidence_revision"], "")

    def test_delta_rechecks_goals_after_agenda_read(self):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.app.config["workspace_preferences"] = str(folder / "prefs.json")
        device = self.enroll("phone")
        self.post(device, "save_draft", revision="0", draft="edit", request_id=uuid4().hex)
        self.post(device, "submit", title="Atlas", query="Atlas", request_id=uuid4().hex)
        first = self.post(device, "delta", cursor="")
        self.assertEqual(first["draft"], "edit")
        original = self.app.agenda_reports
        revision = self.local("bootstrap")["revision"]

        def change(*args, **kwargs):
            if "goals" in self.app.enabled:
                self.local("policy", revision=revision, feature="goals", enabled=False)
            yield from original(*args, **kwargs)

        with patch.object(self.app, "agenda_reports", side_effect=change):
            delta = self.post(device, "delta", cursor=first["cursor"])
        self.assertNotIn("goals", delta["features"])
        self.assertEqual(delta["draft"], "")
        self.assertTrue(delta["reset"] or delta["deleted"])
        self.assertFalse(any(r["collection"] == "goals" for r in delta["upserts"]))

    def test_continuous_policy_change_stops_after_one_rebuild(self):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.app.config["workspace_preferences"] = str(folder / "prefs.json")
        device = self.enroll("phone")
        original = self.app.agenda_reports

        def change(*args, **kwargs):
            self.local(
                "policy",
                revision=self.local("bootstrap")["revision"],
                feature="goals",
                enabled="goals" not in self.app.enabled,
            )
            yield from original(*args, **kwargs)

        with patch.object(self.app, "agenda_reports", side_effect=change) as read:
            self.post(device, "sync", status=409)
            self.assertEqual(read.call_count, 2)

    def test_activity_does_not_reuse_unknown_evidence(self):
        with patch("workspace_api._bounded_revision", return_value="") as read:
            self.app.config["feeds"] = {"notes": {"path": "missing"}}
            first = self.local("activity")["evidence_revision"]
            second = self.local("activity")["evidence_revision"]
            self.assertNotEqual(first, second)
            self.assertEqual(read.call_count, 2)

    def test_stalled_evidence_revision_expires_live_answers(self):
        import workspace_api

        device = self.enroll("phone")
        release = threading.Event()
        entered = threading.Event()
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        path = folder / "missing"
        path.touch()
        self.app.config["feeds"] = {
            "notes": {"path": str(path), "key_env": "MOBILE_KEY"}
        }

        def slow(*args):
            entered.set()
            release.wait(6)
            raise OSError("storage stalled")

        try:
            with patch.object(workspace_api, "_feed_revision", side_effect=slow):
                delta = self.post(device, "delta", cursor="")
                self.assertTrue(entered.is_set())
                self.assertEqual(delta["evidence_revision"], "")
        finally:
            release.set()

    def test_calendar_edits_still_invalidate_agenda_reads(self):
        laptop = self.enroll("laptop")
        original = self.app.agenda_reports

        def propose(*args, **kwargs):
            self.app.propose("walk", {"Create": {
                "title": "Walk", "start": 1900000000, "repeat": "Once", "zone": "UTC",
            }})
            yield from original(*args, **kwargs)

        with patch.object(self.app, "agenda_reports", side_effect=propose):
            self.post(laptop, "delta", cursor="", status=409)

    def test_pending_projection_distinguishes_note_and_approval_changes(self):
        import time

        laptop, phone = self.enroll("laptop"), self.enroll("phone")
        original = self.app._host

        def propose():
            return self.local(
                "propose", title=uuid4().hex, start=int(time.time()) + 600,
                end=int(time.time()) + 1200, repeat="Once",
            )

        request = propose()
        cursor = self.post(laptop, "delta", cursor="")["cursor"]

        def during_pending(state, op, **kwargs):
            if op == "pending":
                change()
            return original(state, op, **kwargs)

        def change():
            self.post(
                phone, "capture", request_id=uuid4().hex, name="memo.txt",
                mime="text/plain", data="UGVyc29uYWwgbWVtbw==", description="Memo",
            )

        with patch.object(self.app, "_host", side_effect=during_pending):
            reply = self.post(laptop, "delta", cursor=cursor)
            self.assertEqual(reply["evidence_revision"], "")
            self.assertEqual([p["id"] for p in reply["pending"]], [request["id"]])
            change = propose
            self.post(laptop, "delta", cursor=cursor, status=409)

    def test_new_note_during_agenda_read_invalidates_only_live_evidence(self):
        laptop, phone = self.enroll("laptop"), self.enroll("phone")
        original = self.app.agenda_reports

        def save_note(*args, **kwargs):
            self.post(
                phone, "capture", request_id=uuid4().hex, name="memo.txt",
                mime="text/plain", data="UGVyc29uYWwgbWVtbw==", description="Memo",
            )
            yield from original(*args, **kwargs)

        with patch.object(self.app, "agenda_reports", side_effect=save_note):
            response = self.post(laptop, "delta", cursor="")
        self.assertEqual(response["evidence_revision"], "")
        self.assertFalse(response["agenda_incomplete"])

    def test_team_corpus_is_independent_of_personal_note_writes(self):
        laptop, phone = self.enroll("laptop"), self.enroll("phone")
        original = self.app._host
        writes = []

        def observe(state, op, **kwargs):
            if op == "knowledge" and kwargs.get("team") == "lab":
                self.assertEqual(state["snapshot"], {})
                writes.append(self.post(
                    phone, "capture", request_id=uuid4().hex,
                    name="memo.txt", mime="text/plain", data="UGVyc29uYWwgbWVtbw==",
                    description="Personal memo",
                ))
            return original(state, op, **kwargs)

        with patch.object(self.app, "_host", side_effect=observe):
            self.post(laptop, "team_insights", team="lab", op="pre")
            self.post(laptop, "corpus_delta", team="lab", cursor="")
        self.assertGreaterEqual(len(writes), 3)

    def test_team_report_read_allows_personal_sync_on_another_device(self):
        from life import projection_remaining

        laptop, phone = self.enroll("laptop"), self.enroll("phone")
        entered, release = threading.Event(), threading.Event()
        original = self.app._host

        def observe(state, op, **kwargs):
            if op == "knowledge" and kwargs.get("team") == "lab":
                self.assertIsNotNone(projection_remaining())
                entered.set()
                self.assertTrue(release.wait(8))
            return original(state, op, **kwargs)

        with patch.object(self.app, "_host", side_effect=observe), ThreadPoolExecutor(2) as pool:
            report = pool.submit(self.post, laptop, "team_insights", team="lab", op="pre")
            try:
                self.assertTrue(entered.wait(4))
                personal = pool.submit(self.post, phone, "personal_insights", op="list")
                self.assertEqual(personal.result(timeout=4), {"items": []})
                saved = pool.submit(
                    self.post, phone, "capture", request_id=uuid4().hex,
                    name="memo.txt", mime="text/plain", data="UGVyc29uYWwgbWVtbw==",
                    description="Personal memo",
                )
                saved.result(timeout=4)
            finally:
                release.set()
            self.assertEqual(report.result()["op"], "pre")

    def test_two_devices_do_not_serialize_read_only_host_calls(self):
        import subprocess

        devices = [self.enroll(name) for name in ("phone", "tablet")]
        original = subprocess.run
        entries = threading.Barrier(2, timeout=4)

        def observe(args, **kwargs):
            if json.loads(kwargs["input"])["command"]["op"] == "report":
                entries.wait()
            return original(args, **kwargs)

        with (
            patch("life.subprocess.run", side_effect=observe),
            ThreadPoolExecutor(2) as pool,
        ):
            jobs = [
                pool.submit(self.post, device, "delta", cursor="") for device in devices
            ]
            for job in jobs:
                self.assertFalse(job.result()["agenda_incomplete"])

    def test_special_feed_file_does_not_block_revision(self):
        import sealed

        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        fifo = folder / "feed"
        os.mkfifo(fifo)
        with self.assertRaisesRegex(ValueError, "regular feed"):
            sealed.read_feed({"key_env": "MOBILE_KEY"}, fifo)

    def test_slow_first_batch_reserves_time_for_later_sources(self):
        from life import native_projection_window, probe_sources

        with (
            patch("life.time.monotonic", side_effect=[0, 4, 6.5]),
            native_projection_window(),
        ):
            reads = list(probe_sources(range(5), lambda name, timeout: timeout))
        self.assertEqual(reads, [(name, 2.5) for name in range(5)])

    def test_calendar_retry_only_after_unambiguous_connection_failure(self):
        import socket
        from urllib.error import URLError

        device = self.enroll("tablet")
        for reason, retry in (
            (ConnectionRefusedError(), True),
            (socket.gaierror(), True),
            (ConnectionResetError(), False),
            (TimeoutError(), False),
        ):
            operation = uuid4().hex
            title = type(reason).__name__
            key = "write:" + operation
            expected = self.app.propose_write(
                operation,
                "home",
                {
                    "kind": "event",
                    "verb": "create",
                    "title": title,
                    "start": 1800000000,
                    "end": 1800003600,
                },
            )
            self.post(
                device,
                "decide",
                approve=True,
                kind="external",
                id=operation,
                expected=expected,
            )
            with (
                self.subTest(reason=title),
                patch.dict(os.environ, TEST_G="synthetic"),
                patch("life_writes.urllib.request.build_opener") as factory,
            ):
                send = factory.return_value.open
                send.side_effect = URLError(reason)
                self.app.tick()
                self.assertEqual(
                    self.app.history()[key]["status"], "ready" if retry else "unknown"
                )
                send.side_effect = None
                reply = send.return_value.__enter__.return_value
                reply.status = 200
                reply.read.return_value = b'{"id":"restored"}'
                reply.headers.get.return_value = None
                self.app.tick()
                self.assertEqual(
                    self.app.history()[key]["status"], "sent" if retry else "unknown"
                )
                self.assertEqual(send.call_count, 2 if retry else 1)

    def test_expired_research_evidence_does_not_block_unrelated_sync(self):
        import time
        from sync import expire_checkpoint

        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / "notes"
        feed = {"path": str(path), "key_env": "MOBILE_KEY"}
        payload = {
            "source": "notes",
            "identity": "notes",
            "owner": "person:owner",
            "generation": 1,
            "expires": int(time.time()) + 300,
            "items": {
                "entry": {
                    "id": "entry",
                    "title": "Atlas",
                    "text": "Atlas leads Orbit",
                    "citation": "entry",
                }
            },
            "readers": {"entry": ["owner"]},
        }
        path.write_bytes(sealed.encode_feed(feed, payload))
        self.app.config["feeds"] = {"notes": feed}
        phone, tablet = self.enroll("Phone"), self.enroll("Tablet")
        local = self.local(
            "propose",
            title="Independent appointment",
            start=int(time.time()) + 600,
            end=int(time.time()) + 1200,
            repeat="Once",
        )
        self.post(
            phone,
            "submit",
            title="Atlas",
            query="Atlas",
            request_id=uuid4().hex,
            writes=[
                {
                    "name": "home",
                    "action": {
                        "kind": "event",
                        "verb": "create",
                        "title": "Discuss Atlas",
                        "start": int(time.time()) + 600,
                        "end": int(time.time()) + 1200,
                    },
                }
            ],
        )
        goals.tick(self.app)
        before = self.post(tablet, "delta", cursor="")
        self.assertEqual({r["kind"] for r in before["pending"]}, {"local", "external"})
        expire_checkpoint(feed, path)
        after = self.post(tablet, "delta", cursor=before["cursor"])
        self.assertTrue(after["pending_incomplete"])
        self.assertEqual([r["id"] for r in after["pending"]], [local["id"]])
        for activity in (self.local("activity"), self.post(tablet, "activity")):
            self.assertEqual(activity["approvals"], 1)
            self.assertTrue(activity["pending_incomplete"])
        path.write_bytes(sealed.encode_feed(feed, payload))
        restored = self.post(phone, "delta", cursor="")
        self.assertFalse(restored["pending_incomplete"])
        self.assertEqual(restored["pending"], before["pending"])
        self.assertFalse(self.post(tablet, "activity")["pending_incomplete"])

    def test_partial_sync_with_pending_extraction(self):
        import time
        from sync import expire_checkpoint

        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        path = root / "mail"
        feed = {"path": str(path), "key_env": "MOBILE_KEY", "extract": True}
        item = {
            "id": "message",
            "title": "Invoice",
            "text": "Pay invoice by 2030-04-01 12:00",
            "citation": "message",
        }
        payload = {
            "source": "mail",
            "identity": "inbox",
            "owner": "person:owner",
            "generation": 1,
            "expires": int(time.time()) + 300,
            "items": {"message": item},
            "readers": {"message": ["owner"]},
        }
        path.write_bytes(sealed.encode_feed(feed, payload))
        other = dict(feed, path=str(root / "other"))
        Path(other["path"]).write_bytes(
            sealed.encode_feed(other, dict(payload, source="other", identity="other"))
        )
        self.app.config["feeds"] = {"mail": feed, "other": other}
        phone = self.enroll("phone")
        tablet = self.enroll("tablet")
        local = self.local("propose", title="Independent calendar request",
                           start=int(time.time()) + 600, end=int(time.time()) + 1200,
                           repeat="Once")
        first = self.post(phone, "delta", cursor="")
        self.app.extract()
        entries = self.app.pending()["extracted"]
        suggestions = {value["ref"][0]: key for key, value in entries.items()}
        suggestion = suggestions["mail"]
        first = self.post(phone, "delta", cursor=first["cursor"])
        self.assertTrue(any(row["id"] == suggestion for row in first["pending"]))
        # A blocked source must not hold the account lock or monopolize
        # the client's HTTP deadline. Simulate the host timeout deterministically.
        import subprocess

        started, release = threading.Event(), threading.Event()
        run = subprocess.run
        timeouts = []

        def stall(args, **kwargs):
            req = json.loads(kwargs["input"])
            if req["command"]["op"] == "documents" and "mail" in req["feeds"]:
                timeouts.append(kwargs["timeout"])
                started.set()
                if not release.wait(6):
                    raise AssertionError("draft save blocked by extraction")
                raise subprocess.TimeoutExpired(args, kwargs["timeout"])
            return run(args, **kwargs)

        with patch("life.subprocess.run", side_effect=stall), ThreadPoolExecutor(2) as pool:
            sync = pool.submit(self.post, phone, "delta", cursor=first["cursor"])
            try:
                self.assertTrue(started.wait(4))
                edit = pool.submit(self.post, tablet, "save_draft", revision="0",
                                   draft="Independent", request_id=uuid4().hex)
                self.assertEqual(edit.result(timeout=4)["draft"], "Independent")
            finally:
                release.set()
            partial = sync.result()
            self.assertTrue(partial["pending_incomplete"])
            self.assertEqual({r["id"] for r in partial["pending"]}, {local["id"], suggestions["other"]})
            self.assertTrue(timeouts and max(timeouts) <= 4)

        # When agenda and approvals share a stalled source, probing it
        # twice would consume the remaining device request budget.
        probes = []
        def shared_outage(args, **kwargs):
            req = json.loads(kwargs["input"])
            if "mail" in req["feeds"]:
                probes.append(req["command"]["op"])
                raise subprocess.TimeoutExpired(args, kwargs["timeout"])
            return run(args, **kwargs)

        with patch("life.subprocess.run", side_effect=shared_outage):
            partial = self.post(phone, "delta", cursor=first["cursor"])
            self.assertTrue(partial["pending_incomplete"])
            self.assertTrue(partial["agenda_incomplete"])
            self.assertEqual({r["id"] for r in partial["pending"]}, {local["id"], suggestions["other"]})
            self.assertEqual(probes, ["report", "report"])

        expire_checkpoint(feed, path)
        browser = self.local("life", weekly=True)
        self.assertTrue(browser["incomplete"])
        for name, device, cursor in (("phone", phone, first["cursor"]), ("tablet", tablet, "")):
            with self.subTest(device=name):
                delta = self.post(device, "delta", cursor=cursor)
                self.assertTrue(delta["agenda_incomplete"])
                self.assertEqual(
                    {row["id"] for row in delta["pending"]},
                    {local["id"], suggestions["other"]},
                )
        path.write_bytes(sealed.encode_feed(feed, payload))
        restored = self.post(phone, "delta", cursor=first["cursor"])
        self.assertFalse(restored["agenda_incomplete"])
        self.assertFalse(restored["pending_incomplete"])
        self.assertEqual({row["id"] for row in restored["pending"]}, {local["id"], *suggestions.values()})

    def test_expired_feed_marks_only_personal_agenda_incomplete(self):
        import time
        from sync import expire_checkpoint

        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        path = folder / "notes"
        feed = {"path": str(path), "key_env": "MOBILE_KEY"}
        data = {
            "source": "notes",
            "identity": "notes",
            "owner": "person:owner",
            "generation": 1,
            "expires": int(time.time()) + 300,
            "items": {},
            "readers": {},
        }
        healthy = {"path": str(folder / "calendar"), "key_env": "MOBILE_KEY"}

        def publish(feed, source, title, generation):
            item = {"id": "entry", "title": title, "text": title, "citation": "entry"}
            Path(feed["path"]).write_bytes(
                sealed.encode_feed(
                    feed,
                    dict(
                        data,
                        source=source,
                        identity=source,
                        generation=generation,
                        items={"entry": item},
                        readers={"entry": ["owner"]},
                    ),
                )
            )

        publish(feed, "notes", "expired", 1)
        publish(healthy, "calendar", "old", 1)
        self.app.config["feeds"] = {"notes": feed, "calendar": healthy}
        device = self.enroll("phone")
        first = self.post(device, "delta", cursor="")
        self.assertFalse(first["agenda_incomplete"])
        corpus = self.post(device, "corpus_delta", cursor="")
        import subprocess

        original = subprocess.run
        timeouts = []
        paired = threading.Barrier(2, timeout=3)
        projections = set()

        def slow_notes(args, **kwargs):
            payload = json.loads(kwargs["input"])
            sources = payload["feeds"]
            op = payload["command"]["op"]
            if len(sources) == 1 and op not in projections:
                paired.wait()
                projections.add(op)
            if "notes" in sources:
                timeouts.append(kwargs["timeout"])
                raise subprocess.TimeoutExpired(args, kwargs["timeout"])
            return original(args, **kwargs)

        tablet = self.enroll("slow feed")
        with patch("life.subprocess.run", side_effect=slow_notes):
            self.assertTrue(self.post(tablet, "delta", cursor="")["agenda_incomplete"])
            self.assertTrue(self.post(tablet, "corpus_delta", cursor="")["partial"])
        self.assertEqual(projections, {"report", "knowledge"})
        self.assertGreaterEqual(len(timeouts), 4)
        self.assertEqual(len(set(timeouts)), 1)
        self.assertLess(sum(timeouts), 18)
        with patch.dict(feed, key_env="ORBIT_MISSING_TEST_NOTES_KEY"):
            degraded = self.post(self.enroll("tablet"), "corpus_delta", cursor="")
            self.assertTrue(degraded["partial"])
            self.assertEqual([row["title"] for row in degraded["upserts"]], ["old"])
        expire_checkpoint(feed, path)
        publish(healthy, "calendar", "updated", 2)
        partial = self.post(device, "corpus_delta", cursor=corpus["cursor"])
        self.assertTrue(partial["partial"])
        self.assertEqual(len(partial["deleted"]), 2)
        self.assertEqual([row["title"] for row in partial["upserts"]], ["updated"])
        degraded = self.post(device, "delta", cursor=first["cursor"])
        self.assertTrue(degraded["agenda_incomplete"])
        self.assertFalse(
            self.post(device, "delta", team="lab", cursor="")["agenda_incomplete"]
        )
        self.app.config["feeds"].clear()
        restored = self.post(device, "delta", cursor=degraded["cursor"])
        self.assertFalse(restored["agenda_incomplete"])
        self.assertNotIn("partial", self.post(device, "corpus_delta", cursor=""))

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
