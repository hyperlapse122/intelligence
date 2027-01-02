import unittest
from contextlib import contextmanager
from copy import deepcopy
from unittest.mock import Mock, patch

import goals
import limits
import studio
from test_goals import App


class LimitsTests(unittest.TestCase):
    def setUp(self):
        state = {}

        @contextmanager
        def edit(config, *, audit=None):
            person = config["person"]
            updated = deepcopy(state.get(person, {}))
            yield updated
            state[person] = updated

        self.app = App()
        self.enterContext(patch("goals.life_store.edit", edit))
        self.clock = self.enterContext(
            patch("goals.time.time", return_value=1800000000)
        )

    def test_retry_after_limit_increase(self):
        self.app.config["limits"] = {"budget": 2}
        receipt = goals.submit(self.app, "user", "Research")
        self.app.config["limits"] = {"budget": 24}
        self.assertEqual(receipt, goals.submit(self.app, "user", "Research"))

    def test_offline_duration_accepts_zero_and_rejects_invalid_overrides(self):
        self.assertEqual(limits.get({})["offline_seconds"], 86400)
        self.assertEqual(
            limits.get({"limits": {"offline_seconds": 0}})["offline_seconds"], 0
        )
        for override in (
            None,
            {"offline_seconds": 86401},
            {"offline_seconds": -1},
            {"offline_seconds": True},
            {"result_bytes": "512"},
            {"unknown": 3},
        ):
            with self.subTest(override=override), self.assertRaises(ValueError):
                limits.get({"limits": override})

    def test_retention_count_and_shortened_ttl_apply_across_scopes(self):
        self.app.config["limits"] = {"result_count": 1, "result_ttl": 60}
        goals.submit(self.app, "personal", "Research")
        self.assertTrue(goals.tick(self.app)[0]["has_result"])
        self.clock.return_value += 5
        goals.submit(self.app, "group", "Research", team="lab")
        self.assertTrue(goals.tick(self.app)[0]["has_result"])
        self.assertFalse(goals.status(self.app, "personal")["has_result"])
        self.assertIn("reason", goals.result(self.app, "group", team="lab")["results"])
        self.app.config["limits"]["result_ttl"] = 10
        self.clock.return_value += 10
        with self.assertRaises(KeyError):
            goals.result(self.app, "group", team="lab")

    def test_configured_byte_limit_blocks_staging_but_manual_run_can_finish(self):
        self.app.config["limits"] = {"result_bytes": 64}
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
        goals.submit(self.app, "oversized", "Research", write=write)
        (report,) = goals.tick(self.app)
        self.assertEqual(report["error"], "step_failed")
        self.assertFalse(report["proposal_staged"])
        self.assertFalse(report["has_result"])
        self.assertTrue(goals.run(self.app, "oversized")["proposal_staged"])

    def test_disabled_retention_completes_scheduled_work_without_saving_results(self):
        self.app.config["limits"] = {"result_bytes": 1, "result_count": 0}
        goals.submit(self.app, "unsaved", "Research")
        (report,) = goals.tick(self.app)
        self.assertEqual(report["state"], "completed")
        self.assertFalse(report["has_result"])

    def test_account_can_raise_calendar_and_budget_limits(self):
        target = {
            "provider": "google",
            "calendar_id": "home",
            "token_env": "TEST_TOKEN",
        }
        self.app._target = Mock(return_value=target)
        writes = [
            {
                "name": "home",
                "action": {
                    "kind": "event",
                    "verb": "create",
                    "title": f"Meeting {i}",
                    "start": 1800000000,
                    "end": 1800003600,
                },
            }
            for i in range(22)
        ]
        with self.assertRaises(ValueError):
            goals.submit(self.app, "default", "Research", writes=writes)
        self.app.config["limits"] = {"events": 22, "budget": 25}
        queued = goals.submit(self.app, "larger", "Research", writes=writes)
        self.assertEqual(len(queued["proposal_ids"]), 22)
        self.assertEqual(queued["budget"], 25)
        with self.assertRaises(ValueError):
            goals.submit(self.app, "over", "Research", budget=26)

    def test_lower_budget_caps_studio_event_count_and_read_steps(self):
        app = Mock(person="ada", zone="Asia/Seoul")
        app.config = {
            "person": "ada",
            "teams": {"lab": {"members": ["ada"]}},
            "limits": {"events": 3, "budget": 2},
            "targets": {"home": {"owner": "person:ada", "calendar_id": "primary"}},
        }
        app.model_config.return_value = {}
        request = "내일 09:00~10:00 회의 일정 추가해 줘"
        draft = studio.draft(app, None, {"message": "자료를 정리하고 " + request})
        self.assertEqual(draft["steps"], ["reason"])
        self.assertEqual(draft["write"]["action"]["title"], "회의")
        draft = studio.draft(
            app, None, {"message": request + "\n모레 09:00~10:00 독서 일정 추가해 줘"}
        )
        self.assertIsNone(draft["write"])
        self.assertNotIn("writes", draft)
        self.assertIn("1개", draft["reply"])

    def test_zero_event_limit_rejects_single_event_but_allows_reads(self):
        self.app.config["limits"] = {"events": 0, "budget": 2}
        write = {"name": "home", "action": {"kind": "event"}}
        with self.assertRaises(ValueError):
            goals.submit(self.app, "blocked", "Research", write=write, budget=2)
        self.app.config["limits"]["budget"] = 1
        self.assertEqual(goals.submit(self.app, "read", "Research")["budget"], 1)
        self.assertEqual(goals.run(self.app, "read")["state"], "completed")
