import json
import os
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch
from urllib.parse import parse_qs

from oauth import access_token


class OAuthTests(unittest.TestCase):
    def setUp(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        self.cache = Path(directory) / "grant"
        self.enterContext(
            patch.dict(
                os.environ,
                {
                    "CLIENT": "reader",
                    "SECRET": "secret&value",
                    "INITIAL": "first+grant",
                    "KEY": "ab" * 32,
                },
            )
        )
        self.config = {
            "adapter": "drive",
            "key_env": "KEY",
            "owner": "person:ada",
            "oauth": {
                "client_id_env": "CLIENT",
                "client_secret_env": "SECRET",
                "refresh_token_env": "INITIAL",
                "cache_file": str(self.cache),
            },
        }
        self.https = self.enterContext(patch("http.client.HTTPSConnection"))
        self.connection = self.https.return_value
        self.response = self.connection.getresponse.return_value
        self.response.status = 200
        self.reply = {
            "access_token": "bearer-token",
            "refresh_token": "rotated-grant",
            "expires_in": 3600,
        }
        self.response.read.side_effect = lambda size: json.dumps(self.reply).encode()

    def test_provider_requests(self):
        for adapter, attrs, host, path in [
            ("drive", {}, "oauth2.googleapis.com", "/token"),
            ("graph", {}, "login.microsoftonline.com", "/org/oauth2/v2.0/token"),
            (
                "collaboration",
                {"provider": "slack"},
                "slack.com",
                "/api/oauth.v2.access",
            ),
            ("collaboration", {"provider": "gitlab"}, "gitlab.com", "/oauth/token"),
            (
                "collaboration",
                {"provider": "gitlab", "base_url": "https://lab.org:8443/sub/"},
                "lab.org:8443",
                "/sub/oauth/token",
            ),
        ]:
            with self.subTest(host=host):
                self.cache.unlink(missing_ok=True)
                config = dict(self.config, adapter=adapter, **attrs)
                config["oauth"].update(
                    tenant="org", redirect_uri="https://example.org/cb"
                )
                self.reply["ok"] = True
                self.assertEqual(access_token(config), "bearer-token")
                self.assertEqual(self.https.call_args.args[0], host)
                method, resource, body, headers = self.connection.request.call_args.args
                self.assertEqual((method, resource), ("POST", path))
                self.assertEqual(
                    headers["Content-Type"], "application/x-www-form-urlencoded"
                )
                expected = {
                    "grant_type": ["refresh_token"],
                    "refresh_token": ["first+grant"],
                    "client_id": ["reader"],
                    "client_secret": ["secret&value"],
                }
                if attrs.get("provider") == "gitlab":
                    expected["redirect_uri"] = ["https://example.org/cb"]
                self.assertEqual(parse_qs(body), expected)

    def test_shared_cache_expiry_and_rotation(self):
        with ThreadPoolExecutor(max_workers=4) as pool:
            tokens = list(pool.map(access_token, [self.config] * 4))
        self.assertEqual(tokens, ["bearer-token"] * 4)
        self.assertEqual(self.connection.request.call_count, 1)
        self.assertEqual(self.cache.stat().st_mode & 0o777, 0o600)
        for value in (b"first+grant", b"rotated-grant", b"bearer-token"):
            self.assertNotIn(value, self.cache.read_bytes())
        del os.environ["INITIAL"]
        del self.reply["refresh_token"]
        self.reply["access_token"] = "renewed"
        with patch("time.time", return_value=2**40):
            self.assertEqual(access_token(self.config), "renewed")
            self.reply["access_token"] = "forced"
            self.assertEqual(access_token(self.config, force=True), "forced")
        for call in self.connection.request.call_args_list[1:]:
            self.assertEqual(parse_qs(call.args[2])["refresh_token"], ["rotated-grant"])

    def test_invalid_cache_never_replays_bootstrap(self):
        access_token(self.config)
        with self.assertRaises(ValueError):
            access_token(dict(self.config, owner="person:bob"))
        self.cache.write_bytes(self.cache.read_bytes()[:-1])
        with self.assertRaises(ValueError):
            access_token(self.config)
        self.assertEqual(self.connection.request.call_count, 1)

    def test_redirect_and_provider_errors_preserve_cache(self):
        self.config.update(adapter="collaboration", provider="slack")
        self.reply["ok"] = True
        access_token(self.config)
        original = self.cache.read_bytes()
        for status, changes in [
            (307, {}),
            (200, {"ok": False, "error": "secret&value"}),
            (200, {"access_token": "bad\ntoken"}),
            (200, {"expires_in": False}),
        ]:
            self.response.status = status
            with (
                patch.dict(self.reply, changes),
                self.assertRaisesRegex(ValueError, "^OAuth credentials unavailable$"),
            ):
                access_token(self.config, force=True)
            self.assertEqual(self.cache.read_bytes(), original)
        self.assertEqual(self.connection.request.call_count, 5)

    def test_rejects_invalid_endpoints_before_sending_credentials(self):
        for changes in [
            {"adapter": "collaboration", "provider": "github"},
            {
                "adapter": "collaboration",
                "provider": "gitlab",
                "base_url": "http://lab.org",
            },
            {
                "adapter": "graph",
                "oauth": dict(self.config["oauth"], tenant="../example"),
            },
        ]:
            with self.assertRaises(ValueError):
                access_token(dict(self.config, **changes))
        self.https.assert_not_called()
