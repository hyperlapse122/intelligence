import json
import os
import secrets
import time
import unittest
from unittest.mock import patch

import autonomy
from life import Personal


@unittest.skipUnless(
    os.getenv("TEST_POSTGRES_DSN") and os.getenv("LIFE_HOST"),
    "requires PostgreSQL and life_host",
)
class AutonomyTests(unittest.TestCase):
    def setUp(self):
        import psycopg

        dsn = os.environ["TEST_POSTGRES_DSN"]
        db = self.db = self.enterContext(psycopg.connect(dsn, autocommit=True))
        schema = "autonomy_" + secrets.token_hex(10)
        db.execute(f"CREATE SCHEMA {schema}")
        self.addCleanup(db.execute, f"DROP SCHEMA {schema} CASCADE")
        db.execute(f"SET search_path TO {schema}")
        self.enterContext(
            patch.dict(
                os.environ,
                {
                    "AUTO_KEY": secrets.token_hex(32),
                    "AUTO_TOKEN": "x" * 32,
                    "AUTO_DB": psycopg.conninfo.make_conninfo(
                        dsn, options=f"-c search_path={schema}"
                    ),
                },
            )
        )
        self.auth = "Bearer " + "x" * 32
        self.app = Personal(
            {
                "person": "ada",
                "zone": "UTC",
                "key_env": "AUTO_KEY",
                "token_env": "AUTO_TOKEN",
                "postgres_env": "AUTO_DB",
                "host": os.environ["LIFE_HOST"],
                "teams": {"red": {"members": ["ada"]}},
            },
            self.auth,
        )

    def call(self, op, **args):
        return autonomy.dispatch(self.app, None, dict(op=op, **args))

    def test_missing_research_prerequisite_does_not_spend_last_attempt(self):
        key = self.call("create", query="Atlas", budget=2)["id"]
        prerequisites = ("reason", "ask", "graph", "index", "resolve")
        for feature in prerequisites:
            self.app.config["permissions"] = {feature: False}
            with self.assertRaises(PermissionError):
                self.call("run", id=key)
            self.assertEqual(self.call("get", id=key)["spent"], 0)
        self.app.config["permissions"] = {}
        planned = self.call("run", id=key)
        for feature in prerequisites:
            self.app.config["permissions"] = {feature: False}
            with self.assertRaises(PermissionError):
                self.call("run", id=key)
            current = self.call("get", id=key)
            for field in ("spent", "status", "steps"):
                self.assertEqual(current[field], planned[field])
        self.app.config["permissions"] = {}
        self.assertEqual(self.call("run", id=key)["steps"][1]["status"], "completed")

    def test_completed_results_survive_revision_deadline(self):
        goal = self.call("create", query="Alice", horizon_days=1, budget=16)
        for _ in range(4):
            goal = self.call("run", id=goal["id"])
        self.assertEqual(goal["status"], "completed")
        self.assertTrue(goal["can_revise"])
        with patch("autonomy.time.time", return_value=goal["deadline"]):
            result = self.call("get", id=goal["id"])
            self.assertFalse(result["can_revise"])
            self.assertEqual(result["steps"], goal["steps"])
            self.assertEqual(result["status"], "completed")
            for op in ("replan", "feedback"):
                with self.assertRaisesRegex(ValueError, "Goal closed"):
                    self.call(op, id=goal["id"], text="follow up")

    def test_restore_and_revalidate(self):
        self.app.knowledge(
            {
                "action": "remember",
                "key": "alice",
                "value": "Alice | leads | Atlas",
                "expected": 0,
            }
        )
        key = self.call("create", query="Alice")["id"]
        for _ in range(4):
            self.app = Personal(self.app.config, self.auth)
            report = autonomy.tick(self.app)
            self.assertNotIn("Alice", str(report))
        goal = self.call("get", id=key)
        self.assertEqual(goal["status"], "completed")
        self.assertIn("Atlas", goal["steps"][1]["result"]["answer"])
        self.assertNotIn(
            b"Alice",
            self.db.execute("SELECT state FROM intelligence_life_state").fetchone()[0],
        )
        with self.assertRaises(KeyError):
            autonomy.dispatch(self.app, "red", {"op": "get", "id": key})
        self.app.config["permissions"] = {"reason": False}
        with self.assertRaises(PermissionError):
            self.call("get", id=key)
        self.assertFalse(self.call("list")["goals"])

    def test_route_replan_and_feedback(self):
        self.app.config["ai"] = {
            "endpoint": "https://example.invalid",
            "model": "default",
            "routes": [{"model": "large", "cost": 10}, {"model": "small", "cost": 2}],
        }
        key = self.call("create", query="project", budget=6)["id"]
        with patch("life_ai.http.client.HTTPSConnection") as provider:
            connection = provider.return_value
            response = connection.getresponse.return_value.__enter__.return_value
            response.status = 200
            response.read.return_value = json.dumps(
                {"choices": [{"message": {"content": '["Alice","Atlas"]'}}]}
            ).encode()
            goal = self.call("run", id=key)
            self.assertEqual(
                json.loads(connection.request.call_args.kwargs["body"])["model"],
                "small",
            )
            self.assertEqual(goal["spent"], 2)
            self.assertEqual(goal["steps"][2]["query"], "Atlas")
            self.call("feedback", id=key, text="Bob")
            goal = self.call("run", id=key)
            self.assertEqual(goal["steps"][1]["query"], "Bob")
            self.assertEqual(provider.call_count, 1)
            self.assertEqual(self.call("pause", id=key)["status"], "paused")
            self.assertFalse(autonomy.tick(self.app))
            self.call("resume", id=key)
            self.call("run", id=key)
            self.assertIn("Bob", self.call("list")["recommendations"][0])
            self.assertEqual(self.call("cancel", id=key)["status"], "cancelled")

    def test_crash_and_stale_worker(self):
        self.app.config["ai"] = {"model": "remote"}
        key = self.call("create", query="Alice")["id"]
        with patch("autonomy.time.time", return_value=time.time()) as clock:
            with (
                patch("life_ai._completion", side_effect=KeyboardInterrupt),
                self.assertRaises(KeyboardInterrupt),
            ):
                self.call("run", id=key)
            self.assertEqual(self.call("run", id=key)["spent"], 2)
            clock.return_value += 301
            goal = self.call("run", id=key)
            self.assertEqual(goal["spent"], 3)
            self.assertEqual(goal["steps"][0]["model"], "local")
        with patch.object(
            Personal,
            "advanced",
            side_effect=lambda *a, **k: self.call("cancel", id=key),
        ):
            self.assertEqual(self.call("run", id=key)["status"], "cancelled")

    def test_failure_budget_and_expiry(self):
        key = self.call("create", query="Alice", budget=2)["id"]
        self.call("run", id=key)
        with patch.object(Personal, "advanced", side_effect=RuntimeError("sensitive")):
            goal = self.call("run", id=key)
        self.assertEqual(goal["status"], "exhausted")
        self.assertNotIn("sensitive", str(goal))
        self.assertEqual(self.call("run", id=key)["spent"], 2)
        goal = self.call("create", query="Bob")
        with patch("autonomy.time.time", return_value=goal["deadline"]):
            self.assertEqual(self.call("run", id=goal["id"])["status"], "expired")

    def test_team_policy_and_recovery(self):
        self.app.config["ai"] = {"model": "remote"}
        team = self.app.config["teams"]["red"]
        team["permissions"] = {"ai": False, "feedback": False, "schedule": False}
        key = autonomy.dispatch(self.app, "red", {"op": "create", "query": "Alice"})[
            "id"
        ]
        self.assertEqual(autonomy.tick(self.app), [])
        with self.assertRaises(PermissionError):
            autonomy.dispatch(
                self.app, "red", {"op": "feedback", "id": key, "text": "Bob"}
            )
        with patch("life_ai._completion") as provider:
            goal = autonomy.dispatch(self.app, "red", {"op": "run", "id": key})
            self.assertEqual(goal["steps"][0]["model"], "local")
            provider.assert_not_called()
        team["members"] = []
        with self.assertRaises(PermissionError):
            autonomy.dispatch(self.app, "red", {"op": "get", "id": key})

    def test_invalid_plan_falls_back_without_repeating_provider(self):
        self.app.config["ai"] = {"model": "remote"}
        key = self.call("create", query="Alice")["id"]
        with patch(
            "life_ai._completion", return_value='{"action":"write"}'
        ) as provider:
            failed = self.call("run", id=key)
            recovered = self.call("run", id=key)
            self.assertEqual(provider.call_count, 1)
            self.assertGreater(failed["revision"], 1)
            self.assertEqual(recovered["steps"][1]["query"], "Alice")
            self.assertEqual(recovered["spent"], 3)

    def test_changed_source_keeps_goal_visible_for_replanning(self):
        self.app.knowledge(
            {
                "action": "remember",
                "key": "alice",
                "value": "Alice | leads | Atlas",
                "expected": 0,
            }
        )
        key = self.call("create", query="Alice")["id"]
        for _ in range(4):
            goal = self.call("run", id=key)
        self.assertIn("Atlas", goal["steps"][1]["result"]["answer"])
        self.app.knowledge(
            {
                "action": "remember",
                "key": "alice",
                "value": "Alice | leads | Beta",
                "expected": 1,
            }
        )
        (listed,) = self.call("list")["goals"]
        self.assertEqual(listed, self.call("get", id=key))
        self.assertTrue(listed["stale"])
        self.assertEqual(listed["steps"], [])
        self.assertEqual(listed["recommendations"], [])
        self.call("replan", id=key)
        self.call("run", id=key)
        goal = self.call("run", id=key)
        self.assertIn("Beta", goal["steps"][1]["result"]["answer"])

    def test_disabled_followups_leave_budget_for_more_questions(self):
        self.app.config["permissions"] = {"consolidate": False, "recommend": False}
        key = self.call("create", query="Alice\nBob", budget=3)["id"]
        for _ in range(3):
            goal = self.call("run", id=key)
        self.assertEqual(goal["status"], "completed")
        self.assertEqual(goal["spent"], 3)
        self.assertEqual([s["query"] for s in goal["steps"][1:]], ["Alice", "Bob"])

    def test_full_queue_reclaims_exhausted_feedback_after_deadline(self):
        goal = self.call("create", query="Review", budget=1)
        self.call("feedback", id=goal["id"], text="Check latest")
        self.assertEqual(self.call("run", id=goal["id"])["status"], "exhausted")
        with self.app.edit("goals") as state:
            plans = state["autonomy"][self.app.scope(None)]
            for i in range(63):
                plans[str(i)] = dict(plans[goal["id"]], id=str(i))
        self.app.config["permissions"] = {"feedback": False}
        self.assertFalse(self.call("list")["goals"])
        with patch("autonomy.time.time", return_value=goal["deadline"] + 1):
            self.assertEqual(self.call("create", query="New review")["status"], "ready")
            self.assertTrue(
                all(not row["feedback"] for row in self.call("list")["goals"])
            )

    def test_full_queue_reuses_expired_goal_without_prior_list(self):
        for _ in range(64):
            goal = self.call("create", query="Alice", horizon_days=1)
        with patch("autonomy.time.time", return_value=goal["deadline"] + 1):
            goal = self.call("create", query="Bob")
            self.assertEqual(goal["status"], "ready")

    def test_tick_continues_when_queued_goal_is_cancelled_and_replaced(self):
        keys = [self.call("create", query="Alice")["id"] for _ in range(64)]
        guard = self.app.guard
        replaced = False

        def replace_during_tick(feature, team=None):
            nonlocal replaced
            if feature == "schedule" and not replaced:
                replaced = True
                self.call("cancel", id=keys[0])
                self.call("create", query="Bob")
            return guard(feature, team)

        with patch.object(self.app, "guard", side_effect=replace_during_tick):
            reports = autonomy.tick(self.app)
        self.assertEqual([report["id"] for report in reports], keys[1:])
        self.assertTrue(all(report["spent"] == 1 for report in reports))

    def test_retry_and_stale_step_across_devices(self):
        body = {"op": "create", "request_id": "phone", "query": "Atlas"}
        first = autonomy.dispatch(self.app, None, body)
        second = autonomy.dispatch(self.app, None, body)
        self.assertEqual(first, second)
        with self.assertRaises(FileExistsError):
            autonomy.dispatch(self.app, None, {**body, "budget": 9})
        run = {
            "op": "run",
            "id": first["id"],
            "expected": [first["revision"], 0, "ready"],
        }
        autonomy.dispatch(self.app, None, run)
        with self.assertRaises(FileExistsError):
            autonomy.dispatch(self.app, None, run)
        plans = autonomy.dispatch(self.app, None, {"op": "list"})["goals"]
        self.assertEqual([g["spent"] for g in plans], [1])

    def test_team_schedule_denial_preserves_manual_work(self):
        import goals

        self.app.config["teams"]["red"]["permissions"] = {"schedule": False}
        goals.submit(self.app, "manual", "Atlas", team="red")
        self.app.tick()
        self.assertEqual(goals.status(self.app, "manual")["spent"], 0)
        self.assertEqual(goals.run(self.app, "manual")["spent"], 1)

    def test_stale_evidence_does_not_consume_last_unit(self):
        self.app.knowledge(
            {
                "action": "remember",
                "key": "alice",
                "value": "Alice leads Atlas",
                "expected": 0,
            }
        )
        key = self.call("create", query="Alice", budget=3)["id"]
        for _ in range(2):
            self.call("run", id=key)
        self.app.knowledge(
            {
                "action": "remember",
                "key": "alice",
                "value": "Alice leads Beta",
                "expected": 1,
            }
        )
        self.assertEqual(autonomy.tick(self.app), [])
        goal = self.call("get", id=key, expected=[1, 0, "ready"])
        self.assertTrue(goal["stale"])
        self.assertEqual((goal["status"], goal["spent"]), ("paused", 2))
        self.assertEqual(self.call("replan", id=key)["status"], "ready")

    def test_account_budget_applies_to_new_research(self):
        self.app.config["limits"] = {"budget": 1}
        with self.assertRaises(ValueError):
            self.call("create", query="Atlas", budget=2)
        goal = self.call("create", query="Atlas")
        self.assertEqual(goal["budget"], 1)
        self.assertEqual(self.call("run", id=goal["id"])["status"], "exhausted")

    def test_pause_resume_fences_old_device(self):
        goal = self.call("create", query="Atlas")
        key = goal["id"]
        self.call("pause", id=key)
        self.call("resume", id=key)
        with self.assertRaises(FileExistsError):
            self.call("run", id=key, expected=[goal["revision"], 0, "ready"])
        self.assertEqual(self.call("get", id=key)["spent"], 0)

    def test_cancel_during_validation_skips_model_and_spend(self):
        self.app.config["ai"] = {"model": "remote"}
        key = self.call("create", query="Atlas")["id"]
        validate = autonomy._validate

        def before_start(app, team, goal, **kwargs):
            result = validate(app, team, goal, **kwargs)
            if goal["status"] == "running":
                self.call("cancel", id=key)
            return result

        with (
            patch("autonomy._validate", side_effect=before_start),
            patch("life_ai._completion") as model,
        ):
            result = self.call("run", id=key)
        model.assert_not_called()
        self.assertEqual((result["status"], result["spent"]), ("cancelled", 0))
