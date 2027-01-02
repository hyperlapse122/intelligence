import json
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path

import workspace_policy


class App:
    def __init__(self, path, person="ada"):
        self.config = {
            "person": person,
            "workspace_preferences": str(path),
            "teams": {"eng": {"members": ["ada", "bob"]}},
        }
        self.audits = []

    @contextmanager
    def edit(self, feature, team):
        yield {}
        self.audits.append((feature, team))


def change(app, team, feature, enabled, revision=None):
    return workspace_policy.update(
        app,
        team,
        {
            "action": "policy",
            "team": team,
            "revision": revision or workspace_policy.settings(app, team)["revision"],
            "feature": feature,
            "enabled": enabled,
        },
    )


class WorkspacePolicyTests(unittest.TestCase):
    def test_scopes_person_and_revision(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "preferences.json"
            ada = App(path)
            bob = App(path, "bob")
            original = workspace_policy.settings(ada)["revision"]
            result = change(ada, None, "graph", False)
            self.assertEqual(result["denied"], ["graph"])
            self.assertNotIn("graph", result["enabled"])
            self.assertEqual(workspace_policy.disabled(bob.config), set())
            self.assertEqual(workspace_policy.disabled(ada.config, "eng"), set())
            change(ada, "eng", "ask", False)
            self.assertEqual(workspace_policy.disabled(ada.config, "eng"), {"ask"})
            with self.assertRaises(FileExistsError):
                change(ada, None, "graph", True, original)
            self.assertEqual(workspace_policy.disabled(ada.config), {"graph"})
            self.assertEqual(ada.audits, [("policy", None), ("policy", "eng")])
            change(ada, None, "graph", True)
            self.assertEqual(workspace_policy.disabled(ada.config), set())

    def test_locked_features_and_nonmembers(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "preferences.json"
            app = App(path)
            app.config["permissions"] = {"graph": False}
            self.assertIn("graph", workspace_policy.settings(app)["locked"])
            with self.assertRaises(PermissionError):
                change(app, None, "graph", True)
            with self.assertRaises(PermissionError):
                workspace_policy.settings(app, "unknown")
            self.assertFalse(path.exists())

    def test_malformed_restrictions_fail_closed_and_unconfigured_is_read_only(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "preferences.json"
            app = App(path)
            path.write_text(
                json.dumps({"people": {"ada": {"personal": {"typo": False}}}})
            )
            with self.assertRaises(ValueError):
                workspace_policy.settings(app)
            del app.config["workspace_preferences"]
            self.assertFalse(workspace_policy.settings(app)["editable"])
            with self.assertRaises(PermissionError):
                change(app, None, "graph", False)


if __name__ == "__main__":
    unittest.main()
