import unittest
from contextlib import contextmanager
from unittest.mock import Mock, patch

import workspace_api
from life import Personal


class WorkspaceTests(unittest.TestCase):
    def setUp(self):
        self.app = Mock()
        self.app.person = "ada"
        self.app.zone = "UTC"
        self.app.config = {"person": "ada", "teams": {"team": {"members": ["ada"]}}}

    def test_scoped_search_and_direct_resolve(self):
        self.app.knowledge.return_value = {
            "answer": {"text": "answer"},
            "document": {"title": "doc"},
        }
        self.assertEqual(
            workspace_api.dispatch(
                self.app, {"action": "search", "team": "team", "query": "q"}
            ),
            {"text": "answer"},
        )
        self.app.knowledge.assert_called_with(
            {"action": "ask", "query": "q", "limit": 10}, team="team"
        )
        self.assertEqual(
            workspace_api.dispatch(
                self.app, {"action": "resolve", "team": None, "citation": {}}
            ),
            {"title": "doc"},
        )
        with self.assertRaises(PermissionError):
            workspace_api.dispatch(self.app, {"action": "life", "team": "team"})
        with self.assertRaises(PermissionError):
            workspace_api.dispatch(
                self.app, {"action": "search", "team": "other", "query": "q"}
            )

    def test_local_rejection_checks_exact_proposal_under_lock(self):
        @contextmanager
        def edit(_feature):
            yield {}

        self.app.edit.side_effect = edit
        self.app.decide = Personal.decide.__get__(self.app)
        self.app._host.return_value = {"p": {"Create": {"title": "old"}}}
        body = {
            "action": "decide",
            "team": None,
            "kind": "local",
            "id": "p",
            "expected": {"Create": {"title": "new"}},
            "approve": False,
        }
        with self.assertRaises(FileExistsError):
            workspace_api.dispatch(self.app, body)
        self.app._host.assert_called_once_with({}, "pending")

    def test_goal_scope_checked_before_execution(self):
        with (
            patch("workspace_api.goals._team", return_value="team"),
            patch("workspace_api.goals.run") as run,
        ):
            with self.assertRaises(PermissionError):
                workspace_api.dispatch(
                    self.app, {"action": "run", "team": None, "id": "goal"}
                )
            run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
