import http.client
import json
import threading
import unittest
from unittest.mock import patch

import workspace


class WorkspaceHTTPTests(unittest.TestCase):
    def setUp(self):
        self.server = workspace.WorkspaceServer(0, object())
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.addCleanup(self.close_server)

    def close_server(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()

    def request(self, path, body, cookie=None, origin=None):
        connection = http.client.HTTPConnection("127.0.0.1", self.server.server_port)
        headers = {
            "Origin": origin or self.server.origin,
            "Content-Type": "application/json",
        }
        if cookie:
            headers["Cookie"] = cookie
        connection.request("POST", path, json.dumps(body), headers)
        response = connection.getresponse()
        result = (
            response.status,
            json.loads(response.read()),
            response.getheader("Set-Cookie"),
        )
        connection.close()
        return result

    def session(self):
        status, _, cookie = self.request("/session", {"secret": self.server.secret})
        self.assertEqual(status, 200)
        self.assertIn("HttpOnly", cookie)
        self.assertIn("SameSite=Strict", cookie)
        return cookie.split(";", 1)[0]

    def test_origin_session_and_logout_boundaries(self):
        secret = self.server.secret
        self.assertEqual(
            self.request("/session", {"secret": secret}, origin="http://evil.example")[
                0
            ],
            403,
        )
        cookie = self.session()
        self.assertEqual(self.request("/session", {"secret": secret})[0], 403)
        with patch("builtins.print"):
            self.assertEqual(self.request("/logout", {}, cookie)[0], 200)
        self.assertEqual(self.request("/api", {}, cookie)[0], 403)
        self.assertEqual(self.request("/session", {"secret": secret})[0], 403)
        self.session()

    def test_export_discards_tail_after_session_revocation(self):
        cookie = self.session()

        def records(*args, **kwargs):
            yield b'{"type":"edge"}\n'
            with self.server.lock:
                self.server.sessions.clear()
            yield b'{"type":"end"}\n'

        with patch("advanced.ndjson", side_effect=records):
            client = http.client.HTTPConnection("127.0.0.1", self.server.server_port)
            self.addCleanup(client.close)
            client.request(
                "POST",
                "/api",
                json.dumps({"action": "export", "team": None}),
                {
                    "Content-Type": "application/json",
                    "Origin": self.server.origin,
                    "Cookie": cookie,
                },
            )
            response = client.getresponse()
            self.assertEqual(response.status, 200)
            self.assertEqual(response.read(), b'{"type":"edge"}\n')
        self.assertEqual(
            self.request("/api", {"action": "export", "team": None}, cookie)[0], 403
        )

    def test_export_rejects_invalid_kind_before_headers(self):
        self.assertEqual(
            self.request(
                "/api",
                {"action": "export", "kind": "write", "team": None},
                self.session(),
            )[0],
            400,
        )

    def test_api_error_mapping(self):
        cookie = self.session()
        for error, status, code in [
            (PermissionError(), 403, "forbidden"),
            (ValueError(), 400, "invalid_request"),
            (KeyError(), 400, "invalid_request"),
            (FileExistsError(), 409, "stale"),
        ]:
            with (
                self.subTest(error=error),
                patch.object(workspace.workspace_api, "dispatch", side_effect=error),
            ):
                actual_status, body, _ = self.request("/api", {}, cookie)
                self.assertEqual((actual_status, body), (status, {"error": code}))
        with patch.object(
            workspace.workspace_api, "dispatch", return_value={"result": 3}
        ):
            self.assertEqual(
                self.request("/api", {"action": "read"}, cookie)[:2],
                (200, {"result": 3}),
            )


if __name__ == "__main__":
    unittest.main()
