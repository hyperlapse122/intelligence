import hashlib
import hmac
import json
import os
import unittest
from unittest.mock import patch

import events

SECRET = "0123456789abcdef" * 2


def sign(data):
    return hmac.new(SECRET.encode(), data, hashlib.sha256).hexdigest()


class NotificationTests(unittest.TestCase):
    def setUp(self):
        env = patch.dict(os.environ, {"SOURCE_SECRET": SECRET})
        env.start()
        self.addCleanup(env.stop)
        self.config = {"event_secret_env": "SOURCE_SECRET"}

    def post(self, provider, headers=None, body=b"", path="/events", **options):
        config = dict(self.config, events=dict(provider=provider, **options))
        return events.handle(config, path, headers or {}, body)

    def test_graph_challenge_can_precede_subscription(self):
        self.assertEqual(
            self.post("graph", path="/events?validationToken=a%2Bb%20c"),
            (200, b"a+b c", False),
        )

    def test_graph_checks_every_notice_before_wake(self):
        valid = {
            "clientState": SECRET,
            "subscriptionId": "mail",
            "resourceData": {"id": "x"},
        }

        def deliver(notices, **options):
            return self.post(
                "graph", body=json.dumps({"value": notices}).encode(), **options
            )

        self.assertEqual(deliver([valid], subscription_id="mail"), (200, b"", True))
        self.assertFalse(deliver([valid])[2])
        for notices in (
            [],
            [valid, dict(valid, clientState="wrong")],
            [dict(valid, subscriptionId="other")],
            [None],
        ):
            self.assertEqual(
                deliver(notices, subscription_id="mail"), (403, b"", False)
            )
        self.assertEqual(self.post("graph", body=b"{"), (400, b"", False))

    def test_google_requires_channel_and_token_even_for_empty_body(self):
        headers = {"X-Goog-Channel-ID": "drive", "X-Goog-Channel-Token": SECRET}
        self.assertEqual(
            self.post("google", headers, channel_id="drive"), (200, b"", True)
        )
        self.assertFalse(self.post("google", headers, channel_id="other")[2])
        self.assertFalse(
            self.post("google", headers, path="/refresh", channel_id="drive")[2]
        )
        del headers["X-Goog-Channel-Token"]
        self.assertFalse(self.post("google", headers, channel_id="drive")[2])

    def test_gitlab_project_and_secret(self):
        self.config["project"] = "group/app"
        body = b'{"project":{"path_with_namespace":"group/app"}}'
        headers = {"X-Gitlab-Token": SECRET}
        self.assertTrue(self.post("gitlab", headers, body)[2])
        self.assertFalse(self.post("gitlab", {}, body)[2])
        self.assertFalse(
            self.post("gitlab", headers, body.replace(b"app", b"other"))[2]
        )

    def test_github_checks_raw_bytes_and_repository(self):
        self.config["repository"] = "Org/App"
        body = b'{"repository": {"full_name":"org/app"}}'
        headers = {"X-Hub-Signature-256": "sha256=" + sign(body)}
        self.assertTrue(self.post("github", headers, body)[2])
        self.assertFalse(self.post("github", headers, body + b" ")[2])
        self.config["repository"] = "org/other"
        self.assertFalse(self.post("github", headers, body)[2])

    @patch("events.time.time", return_value=1700000000)
    def test_slack_authenticates_challenges_and_filters_channels(self, clock):
        self.config["channel"] = "C1"

        def deliver(body, received=None):
            headers = {
                "X-Slack-Request-Timestamp": "1700000000",
                "X-Slack-Signature": "v0=" + sign(b"v0:1700000000:" + body),
            }
            return self.post("slack", headers, received or body)

        challenge = b'{"type":"url_verification","challenge":"abc"}'
        self.assertEqual(deliver(challenge), (200, b"abc", False))
        self.assertEqual(deliver(challenge, challenge + b" "), (403, b"", False))
        body = b'{"type":"event_callback","event":{"channel":"C1"}}'
        self.assertTrue(deliver(body)[2])
        self.assertEqual(deliver(body.replace(b"C1", b"C2")), (200, b"", False))
        clock.return_value += 301
        self.assertEqual(deliver(body), (403, b"", False))
