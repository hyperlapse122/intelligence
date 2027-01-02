import os
import secrets
import threading
import unittest
from contextlib import contextmanager
from copy import deepcopy
from unittest.mock import patch

import goals
import life_store


def calendar_write():
    return {
        "name": "calendar",
        "action": {
            "kind": "event",
            "verb": "create",
            "title": "sensitive",
            "start": 1800000000,
            "end": 1800003600,
        },
    }


class App:
    person = "ada"

    def __init__(self):
        self.config = {
            "person": self.person,
            "teams": {name: {"members": [self.person]} for name in ("travel", "lab")},
        }
        self.calls = []
        self.proposals = {}
        self.denied = set()
        self.ai = {}
        self.turn = 0

    def guard(self, feature, team):
        if feature not in {"goals", "schedule", "local"} or team in self.denied:
            raise PermissionError("Disabled")

    def validate_goal(self, team, results, *, state=None):
        self.guard("goals", team)

    def model_config(self, team):
        return self.ai

    def advanced(self, request, *, team=None):
        self.calls.append((team, request.copy()))
        if request["action"] == "reason":
            self.turn += 1
            return {
                "answer": f"private answer {self.turn}",
                "evidence": ["private evidence"],
                "conflicts": [],
                "paths": [],
                "extra": "unexpected private output",
            }
        return {"memories": ["private memories"]}

    def knowledge(self, request, *, team=None):
        self.calls.append((team, request.copy()))
        return {"suggestions": ["private suggestion"]}

    def _target(self, name):
        return {"provider": "google", "calendar_id": name, "token_env": "TEST_TOKEN"}

    def stage_goal(self, state, job):
        if job.get("write"):
            return self.propose_write(
                job["proposal_id"], job["write"]["name"], job["write"]["action"]
            )
        return self.propose(job["proposal_id"], job["change"])

    def propose_write(self, proposal_id, name, action):
        self.calls.append(("write", proposal_id))
        review = {"name": name, "action": deepcopy(action)}
        if self.proposals.setdefault(proposal_id, review) != review:
            raise ValueError("Proposal replay conflict")

    def propose(self, proposal_id, change):
        self.calls.append(("proposal", proposal_id))
        if self.proposals.setdefault(proposal_id, deepcopy(change)) != change:
            raise ValueError("Proposal replay conflict")


class GoalTests(unittest.TestCase):
    def setUp(self):
        self.state = {}
        self.audits = []
        self.app = App()
        mutex = threading.Lock()

        @contextmanager
        def edit(config, *, audit=None):
            with mutex:
                original = self.state.get(config["person"], {})
                copy = deepcopy(original)
                yield copy
                self.state[config["person"]] = copy
                if audit is not None:
                    self.audits.append(audit)

        self.enterContext(patch("goals.life_store.edit", edit))
        self.clock = self.enterContext(
            patch("goals.time.time", return_value=1800000000)
        )

    def test_grant_changes_preserve_receipts_and_budget(self):
        steps = ["reason", "recommend"]
        goals.submit(self.app, "first", "Atlas", steps=steps)
        self.app.config["permissions"] = {"recommend": False}
        with self.assertRaises(PermissionError):
            goals.submit(self.app, "new", "Atlas", steps=steps)
        with self.assertRaises(PermissionError):
            goals.run(self.app, "first")
        replay = goals.submit(self.app, "first", "Atlas", steps=steps)
        self.assertEqual(replay["spent"], 0)
        self.assertEqual(replay["state"], "pending")

    def test_team_plan_replay_returns_metadata_and_keeps_results_out_of_storage(self):
        queued = goals.submit(self.app, "trip", "plan: Trip", team="travel")
        self.assertEqual(queued["state"], "pending")
        first = goals.run(self.app, "trip")
        self.assertEqual(first["state"], "completed")
        self.assertEqual(
            first["results"]["recommend"], {"suggestions": ["private suggestion"]}
        )
        self.assertNotIn("extra", first["results"]["reason"])
        self.assertEqual(
            self.app.calls,
            [
                ("travel", {"action": "reason", "query": "Trip"}),
                ("travel", {"action": "recommend", "limit": 5}),
            ],
        )
        self.assertNotIn("private", repr(self.state))
        self.clock.return_value += 60
        again = goals.submit(self.app, "trip", "plan: Trip", team="travel")
        self.assertEqual(again["expires"], queued["expires"])
        self.assertEqual(goals.run(self.app, "trip"), again)
        with self.assertRaises(ValueError):
            goals.submit(self.app, "trip", "Changed", team="travel")
        self.assertEqual(len(self.app.calls), 2)
        self.assertEqual({audit["scope"] for audit in self.audits}, {"team:travel"})

    def test_one_tick_reports_retained_results_only(self):
        for number in range(17):
            goals.submit(self.app, str(number), "Research")
        reports = goals.tick(self.app)
        self.assertEqual(sum(r["has_result"] for r in reports), 16)
        for row in reports:
            self.assertEqual(
                row["has_result"], goals.status(self.app, row["id"])["has_result"]
            )

    def test_scheduler_retention_expires_and_evicts_oldest(self):
        for number in range(17):
            goals.submit(self.app, str(number), "Research")
            (report,) = goals.tick(self.app)
            self.assertNotIn("results", report)
            self.clock.return_value += 1
        with self.assertRaises(KeyError):
            goals.result(self.app, "0")
        self.assertTrue(goals.status(self.app, "1")["has_result"])
        self.clock.return_value += 86400
        self.assertEqual(goals.tick(self.app), [])
        self.assertNotIn("private answer", repr(self.state))
        self.assertFalse(goals.status(self.app, "16")["has_result"])

    def test_retry_reads_fresh_and_respects_total_budget(self):
        original = self.app.advanced

        def flaky(request, *, team):
            if request["action"] == "consolidate" and self.app.turn == 1:
                raise OSError("sensitive provider error")
            return original(request, team=team)

        self.app.advanced = flaky
        goals.submit(self.app, "review", "review: Sources", budget=4)
        failed = goals.run(self.app, "review")
        self.assertEqual(
            (failed["state"], failed["error"], failed["spent"]),
            ("pending", "step_failed", 2),
        )
        self.assertNotIn("results", failed)
        self.assertNotIn("sensitive provider error", repr(self.state))
        completed = goals.run(self.app, "review")
        self.assertEqual(completed["results"]["reason"]["answer"], "private answer 2")
        self.assertEqual(completed["spent"], 4)

        with patch.object(self.app, "advanced", side_effect=OSError("fail")) as read:
            goals.submit(self.app, "budget", "Research", budget=2)
            self.assertEqual(goals.run(self.app, "budget")["state"], "pending")
            self.assertEqual(goals.tick(self.app), [])
            self.assertEqual(goals.run(self.app, "budget")["state"], "exhausted")
            self.assertEqual(read.call_count, 2)

    def test_model_can_choose_only_step_names_and_never_receives_read_results(self):
        self.app.ai = {"ai": {"model": "available"}}
        for index, (content, steps) in enumerate(
            [
                (
                    '["reason","consolidate","recommend"]',
                    ["reason", "consolidate", "recommend"],
                ),
                ('["reason",{"type":"propose","change":{}}]', ["reason"]),
                ('["reason","reason"]', ["reason"]),
                ('["reason","send"]', ["reason"]),
            ]
        ):
            with (
                self.subTest(content=content),
                patch("goals.life_ai._completion", return_value=content) as model,
            ):
                goal_id = f"model-{index}"
                goals.submit(self.app, goal_id, "Sources")
                report = goals.run(self.app, goal_id)
                self.assertEqual(report["steps"], steps)
                self.assertEqual(report["spent"], len(steps) + 1)
                self.assertEqual(list(report["results"]), steps)
                self.assertEqual(
                    model.call_args.args[2],
                    {
                        "kind": "research",
                        "query": "Sources",
                        "max_steps": 3,
                    },
                )
        self.app.ai = {}
        with patch("goals.life_ai._completion") as model:
            goals.submit(self.app, "no-model", "Sources")
            self.assertEqual(goals.run(self.app, "no-model")["spent"], 1)
            model.assert_not_called()
        self.assertEqual(self.app.proposals, {})

    def test_personal_proposal_replays_same_id_and_payload_after_ambiguous_failure(
        self,
    ):
        change = {"Cancel": {"series": "trip", "index": 0}}
        with self.assertRaises(ValueError):
            goals.submit(self.app, "team", "Sources", team="travel", change=change)
        queued = goals.submit(self.app, "personal", "Sources", change=change)
        change["Cancel"]["index"] = 1
        original = self.app.propose

        def lost_result(proposal_id, payload):
            original(proposal_id, payload)
            raise OSError("lost proposal response")

        with patch.object(self.app, "propose", side_effect=lost_result):
            self.assertEqual(goals.run(self.app, "personal")["state"], "pending")
        completed = goals.run(self.app, "personal")
        self.assertTrue(completed["proposal_staged"])
        proposal_id = queued["proposal_id"]
        self.assertEqual(
            self.app.proposals,
            {proposal_id: {"Cancel": {"series": "trip", "index": 0}}},
        )
        self.assertEqual(
            [call for call in self.app.calls if call[0] == "proposal"],
            [("proposal", proposal_id), ("proposal", proposal_id)],
        )

    def test_external_write_is_personal_validated_and_only_staged(self):
        write = calendar_write()
        with self.assertRaises(ValueError):
            goals.submit(
                self.app, "teamwrite", "검토: sources", team="travel", write=write
            )
        with self.assertRaises(ValueError):
            goals.submit(
                self.app,
                "both",
                "sources",
                change={"Cancel": {"series": "a", "index": 0}},
                write=write,
            )
        queued = goals.submit(self.app, "write", "검토: sources", write=write)
        self.assertEqual(queued["kind"], "review")
        self.assertEqual(queued["approval_type"], "external_write")
        write["action"]["title"] = "changed"
        self.app.validate_goal = lambda team, results, **kwargs: (_ for _ in ()).throw(
            ValueError("expired evidence")
        )
        failed = goals.run(self.app, "write")
        self.assertEqual(failed["error"], "step_failed")
        self.assertFalse(self.app.proposals)
        self.assertNotIn("expired evidence", repr(failed))
        self.app.validate_goal = lambda team, results, **kwargs: None
        completed = goals.run(self.app, "write")
        self.assertTrue(completed["proposal_staged"])
        self.assertEqual(
            self.app.proposals[queued["proposal_id"]]["action"]["title"], "sensitive"
        )
        self.assertNotIn("sensitive", repr(self.state))
        self.assertEqual([call[0] for call in self.app.calls].count("write"), 1)

    def test_external_proposal_replay_after_lost_response(self):
        write = calendar_write()
        queued = goals.submit(self.app, "external-replay", "Sources", write=write)
        original = self.app.propose_write

        def lost(proposal_id, name, action):
            original(proposal_id, name, action)
            raise OSError("response lost")

        with patch.object(self.app, "propose_write", side_effect=lost):
            self.assertEqual(goals.run(self.app, "external-replay")["state"], "pending")
        result = goals.run(self.app, "external-replay")
        self.assertTrue(result["proposal_staged"])
        self.assertEqual(list(self.app.proposals), [queued["proposal_id"]])
        self.assertEqual(len([c for c in self.app.calls if c[0] == "write"]), 2)

    def test_truncated_read_never_stages_change(self):
        goals.submit(
            self.app,
            "partial",
            "Sources",
            write=calendar_write(),
        )
        original = self.app.advanced

        def partial(request, *, team):
            result = original(request, team=team)
            result.update(truncated=True, next_after=16, generation="g")
            return result

        with patch.object(self.app, "advanced", side_effect=partial):
            report = goals.run(self.app, "partial")
        self.assertEqual(report["error"], "step_failed")
        self.assertFalse(self.app.proposals)

    def test_partial_fields_visible_for_read_only_goal(self):
        goals.submit(self.app, "partialread", "검토: Sources")
        original = self.app.advanced

        def partial(request, *, team):
            result = original(request, team=team)
            if request["action"] == "consolidate":
                result.update(truncated=True, next_after=16, generation="g")
            return result

        with patch.object(self.app, "advanced", side_effect=partial):
            report = goals.run(self.app, "partialread")
        self.assertEqual(report["results"]["consolidate"]["next_after"], 16)
        self.assertTrue(report["results"]["consolidate"]["truncated"])

    def test_cancellation_before_publication_prevents_staging(self):
        goals.submit(
            self.app,
            "cancel-check",
            "Sources",
            write=calendar_write(),
        )

        execute = goals._execute

        def cancel_after_read(*args):
            execute(*args)
            goals.cancel(self.app, "cancel-check")

        with patch.object(goals, "_execute", side_effect=cancel_after_read):
            result = goals.run(self.app, "cancel-check")
        self.assertEqual(result["state"], "cancelled")
        self.assertFalse(self.app.proposals)

    def test_reviewed_workflow_is_immutable_and_runs_in_order(self):
        steps = ["reason", "recommend", "consolidate"]
        with self.assertRaises(ValueError):
            goals.submit(self.app, "wf", "example", steps=steps, budget=2)
        for invalid in (["recommend"], ["reason", "propose"], ["reason", "reason"]):
            with self.assertRaises(ValueError):
                goals.submit(self.app, "wf", "example", steps=invalid)
        queued = goals.submit(self.app, "wf", "example", steps=steps, title="My plan")
        self.assertEqual(
            queued,
            goals.submit(self.app, "wf", "example", steps=steps, title="My plan"),
        )
        with self.assertRaises(ValueError):
            goals.submit(self.app, "wf", "example", steps=steps[:1], title="My plan")
        done = goals.run(self.app, "wf")
        self.assertEqual(list(done["results"]), steps)
        self.assertEqual(done["spent"], 3)

    def test_scheduler_backoff_and_manual_retry(self):
        goals.submit(self.app, "backoff", "계획: private", budget=6)
        with patch.object(self.app, "advanced", side_effect=OSError("private failure")):
            failed = goals.run(self.app, "backoff")
            self.assertEqual(failed["next_attempt"], self.clock.return_value + 30)
            self.assertEqual(failed["history"][-1]["outcome"], "step_failed")
            self.assertEqual(goals.tick(self.app), [])
            self.clock.return_value += 30
            self.assertEqual(
                goals.tick(self.app)[0]["next_attempt"], self.clock.return_value + 60
            )
            self.assertNotIn("private failure", repr(goals.status(self.app, "backoff")))
        self.assertEqual(goals.run(self.app, "backoff")["state"], "completed")

    def test_scope_is_rechecked_before_each_step(self):
        original = self.app.advanced

        def revoke(request, *, team):
            result = original(request, team=team)
            self.app.denied.add(team)
            return result

        goals.submit(self.app, "revoked", "review: Sources", team="travel")
        with (
            patch.object(self.app, "advanced", side_effect=revoke),
            self.assertRaises(PermissionError),
        ):
            goals.run(self.app, "revoked")
        self.assertEqual(goals.tick(self.app), [])
        self.assertEqual(len(self.app.calls), 1)
        self.app.denied.clear()
        self.assertEqual(goals.status(self.app, "revoked")["spent"], 1)
        self.assertEqual(
            goals.run(self.app, "revoked")["results"]["reason"]["answer"],
            "private answer 2",
        )

    def test_expiry_and_cancellation_discard_an_in_flight_read(self):
        for action in ("expire", "cancel"):
            with self.subTest(action=action):
                now = self.clock.return_value
                goals.submit(self.app, action, "plan: Sources", expires=now + 1)
                original = self.app.advanced

                def interrupt(
                    request, *, team, action=action, now=now, original=original
                ):
                    if action == "expire":
                        self.clock.return_value = now + 1
                    else:
                        goals.cancel(self.app, action)
                    return original(request, team=team)

                with patch.object(self.app, "advanced", side_effect=interrupt):
                    report = goals.run(self.app, action)
                self.assertEqual(
                    report["state"],
                    {"expire": "expired", "cancel": "cancelled"}[action],
                )
                self.assertEqual(report["spent"], 1)
                self.assertNotIn("results", report)
                self.assertEqual(goals.run(self.app, action), report)

    def test_live_lease_prevents_duplicate_run_and_expired_lease_fences_old_worker(
        self,
    ):
        goals.submit(self.app, "lease", "Sources")
        entered, release = threading.Event(), threading.Event()
        old_reports = []
        original = self.app.advanced

        def read(request, *, team):
            result = original(request, team=team)
            if self.app.turn == 1:
                entered.set()
                if not release.wait(5):
                    raise TimeoutError("test did not release first worker")
            return result

        worker = threading.Thread(
            target=lambda: old_reports.append(goals.run(self.app, "lease"))
        )
        with patch.object(self.app, "advanced", side_effect=read):
            worker.start()
            try:
                self.assertTrue(entered.wait(5))
                self.assertEqual(goals.run(self.app, "lease")["state"], "running")
                self.assertEqual(len(self.app.calls), 1)
                self.clock.return_value += 301
                new_report = goals.run(self.app, "lease")
                self.assertEqual(
                    new_report["results"]["reason"]["answer"], "private answer 2"
                )
            finally:
                release.set()
                worker.join(5)
        self.assertFalse(worker.is_alive())
        self.assertEqual(old_reports, [goals.status(self.app, "lease")])
        self.assertEqual(old_reports[0]["spent"], 2)


@unittest.skipUnless(os.environ.get("TEST_POSTGRES_DSN"), "requires TEST_POSTGRES_DSN")
class GoalPostgresTests(unittest.TestCase):
    def test_resume_in_new_app_and_audit_team_scope(self):
        import psycopg

        dsn = os.environ["TEST_POSTGRES_DSN"]
        db = self.enterContext(psycopg.connect(dsn, autocommit=True))
        schema = "test_goals_" + secrets.token_hex(12)
        db.execute(f"CREATE SCHEMA {schema}")
        self.addCleanup(db.execute, f"DROP SCHEMA {schema} CASCADE")
        self.enterContext(
            patch.dict(
                os.environ,
                {
                    "GOALS_TEST_DSN": psycopg.conninfo.make_conninfo(
                        dsn, options=f"-c search_path={schema}"
                    ),
                    "GOALS_TEST_KEY": secrets.token_hex(32),
                },
            )
        )
        app = App()
        app.config.update(postgres_env="GOALS_TEST_DSN", key_env="GOALS_TEST_KEY")
        goals.submit(app, "trip", "Private itinerary", team="travel")

        restored = App()
        restored.config = app.config.copy()
        self.assertEqual(goals.tick(restored)[0]["state"], "completed")
        self.assertEqual(
            restored.calls,
            [("travel", {"action": "reason", "query": "Private itinerary"})],
        )
        self.assertNotIn("results", goals.status(app, "trip"))
        self.assertTrue(goals.status(app, "trip")["has_result"])
        self.assertEqual(
            goals.result(app, "trip", team="travel")["results"]["reason"]["answer"],
            "private answer 1",
        )
        with self.assertRaises(PermissionError):
            goals.result(app, "trip")
        with life_store.edit(restored.config) as state:
            self.assertNotIn("Private itinerary", repr(state))
        state = db.execute(
            f"SELECT state FROM {schema}.intelligence_life_state"
        ).fetchone()[0]
        self.assertNotIn(b"Private itinerary", state)
        self.assertNotIn(b"private answer", state)
        audit = life_store.audit_log(restored.config, scope="team:travel")
        self.assertTrue(audit)
        self.assertEqual(
            {(entry["feature"], entry["outcome"]) for entry in audit},
            {("goals", "allowed")},
        )
        self.assertEqual(life_store.audit_log(restored.config, scope="person:ada"), [])
