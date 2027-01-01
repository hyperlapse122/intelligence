import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import readiness


class ReadinessTests(unittest.TestCase):
    def test_offline_findings_and_redaction(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            directory = root / "directory.json"
            users = {
                "alice": {"active": True, "admin": True, "google": "private-sub"},
                "bob": {"active": False, "admin": True, "google": "private-sub"},
                "orphan": {"active": True, "entra": "not-a-uuid"},
            }
            directory.write_text(
                json.dumps({"users": users, "teams": {"t": {"members": ["unknown"]}}})
            )
            accounts = {}
            for person in ("alice", "bob"):
                path = root / person
                path.write_text(
                    json.dumps(
                        {
                            "person": "wrong" if person == "bob" else person,
                            "directory_file": str(directory),
                            "token_env": "SHARED_TOKEN",
                            "feeds": {"private": {"key_env": "MISSING_KEY"}},
                        }
                    )
                )
                accounts[person] = str(path)
            with patch.dict(
                os.environ, {"SHARED_TOKEN": "sensitive-token"}, clear=True
            ):
                findings = readiness.inspect_config(
                    {"directory_file": str(directory), "accounts": accounts}
                )
            codes = {f["code"] for f in findings}
            self.assertTrue(
                {
                    "duplicate_google_subject",
                    "invalid_entra_subject",
                    "inactive_admin",
                    "user_without_account",
                    "unknown_team_member",
                    "person_mismatch",
                    "reused_env",
                    "missing_env",
                }
                <= codes
            )
            self.assertNotIn("private-sub", str(findings))
            self.assertNotIn("sensitive-token", str(findings))
            self.assertNotIn("MISSING_KEY", str(findings))

    def test_valid_and_broken_inputs(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            directory, profile = root / "directory", root / "profile"
            directory.write_text(
                json.dumps(
                    {
                        "users": {
                            "a": {"active": True, "admin": True, "google": "123"}
                        },
                        "teams": {"t": {"members": ["a"]}},
                    }
                )
            )
            profile.write_text(
                json.dumps(
                    {
                        "person": "a",
                        "directory_file": str(directory),
                        "token_env": "TOKEN",
                        "key_env": "KEY",
                    }
                )
            )
            config = {
                "directory_file": str(directory),
                "accounts": {"a": str(profile)},
                "google": {
                    "client_id": "client",
                    "domain": "example.test",
                    "secret_env": "CLIENT_SECRET",
                },
            }
            with patch.dict(
                os.environ,
                {"TOKEN": "t" * 32, "KEY": "a" * 64, "CLIENT_SECRET": "s"},
                clear=True,
            ):
                self.assertEqual(readiness.inspect_config(config), [])
            profile.write_text(
                json.dumps(
                    {
                        "person": "a",
                        "directory_file": "wrong",
                        "token_env": [],
                        "key_env": {},
                    }
                )
            )
            codes = {f["code"] for f in readiness.inspect_config(config)}
            self.assertTrue({"directory_mismatch", "invalid_env_name"} <= codes)
            directory.write_text("broken")
            self.assertEqual(
                readiness.inspect_config(config),
                [{"level": "error", "code": "invalid_directory"}],
            )

    def test_root_credentials_and_shared_feed(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            directory = root / "directory"
            users = {
                name: {"active": True, "google": name, "admin": name == "a"}
                for name in ("a", "b")
            }
            directory.write_text(json.dumps({"users": users, "teams": {}}))
            accounts = {}
            for person in users:
                profile = root / person
                profile.write_text(
                    json.dumps(
                        {
                            "person": person,
                            "directory_file": str(directory),
                            "token_env": person + "_TOKEN",
                            "key_env": person + "_KEY",
                            "feeds": {"shared": {"key_env": "SHARED_FEED"}},
                        }
                    )
                )
                accounts[person] = str(profile)
            config = {
                "directory_file": str(directory),
                "accounts": accounts,
                "google": {
                    "client_id": "client",
                    "domain": "example.test",
                    "secret_env": "CLIENT_SECRET",
                },
            }
            env = {
                "a_TOKEN": "t" * 32,
                "b_TOKEN": "u" * 32,
                "a_KEY": "a" * 64,
                "b_KEY": "b" * 64,
                "SHARED_FEED": "c" * 64,
                "CLIENT_SECRET": "s",
            }
            with patch.dict(os.environ, env, clear=True):
                self.assertEqual(readiness.inspect_config(config), [])
                os.environ["b_TOKEN"] = os.environ["a_TOKEN"]
                os.environ["b_KEY"] = os.environ["a_KEY"].upper()
                findings = readiness.inspect_config(config)
                self.assertEqual(
                    {f["account"] for f in findings if f["code"] == "reused_token"},
                    {"a", "b"},
                )
                self.assertEqual(
                    {f["account"] for f in findings if f["code"] == "reused_key"},
                    {"a", "b"},
                )
                self.assertNotIn("reused_env", {f["code"] for f in findings})
                os.environ["a_TOKEN"] = "short"
                os.environ["a_KEY"] = "invalid"
                codes = {f["code"] for f in readiness.inspect_config(config)}
                self.assertTrue({"invalid_token", "invalid_key"} <= codes)
            profile = Path(accounts["a"])
            data = json.loads(profile.read_text())
            del data["key_env"]
            profile.write_text(json.dumps(data))
            users["a"]["active"] = False
            directory.write_text(json.dumps({"users": users, "teams": {}}))
            del config["google"]
            with patch.dict(os.environ, env, clear=True):
                codes = {f["code"] for f in readiness.inspect_config(config)}
            self.assertTrue(
                {
                    "missing_key_env",
                    "missing_google_config",
                    "inactive_admin",
                    "no_active_admin",
                }
                <= codes
            )


if __name__ == "__main__":
    unittest.main()
