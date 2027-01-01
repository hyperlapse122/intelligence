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
            notification={"owner": "person:ada"},
        )
        with patch("life_delivery.deliver") as post:
            app = Personal(self.config, self.auth)
            self.assertFalse(app.tick()["errors"])
            self.assertFalse(app.tick()["sent"])
            self.assertEqual(post.call_count, 2)
        self.assertTrue(all(v["status"] == "sent" for v in app.history().values()))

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
        expected = app.pending()["extracted"][key]
        self.assertEqual(app.pending()["local"], {})
        publish([], 2)
        self.assertEqual(app.pending()["extracted"], {})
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
        self.assertEqual(goals.run(self.app, "batch")["error"], "step_failed")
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

    def test_korean_calendar_instruction_requires_explicit_personal_scope(self):
        import goals

        instruction = "조사: Atlas / 일정 추가: home 2027-04-05T09:00+09:00 2027-04-05T10:00+09:00 프로젝트 회의"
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
