import io
import json
import os
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

import life_writes as writes


class Response:
    def __init__(self, data=b"", headers=None, status=200):
        self.data, self.headers, self.status = data, headers or {}, status

    def __enter__(self):
        return self

    def __exit__(self, *args):
        pass

    def read(self, n):
        return self.data


class Writes(unittest.TestCase):
    def setUp(self):
        self.env = patch.dict(
            os.environ, {"TOKEN": "secret", "USER": "person", "PASS": "password"}
        )
        self.env.start()
        self.addCleanup(self.env.stop)

    def request(self, target, action, response):
        with patch("urllib.request.OpenerDirector.open", return_value=response) as send:
            receipt = writes.send(target, action, "op-1")
        request = send.call_args.args[0]
        return request, receipt

    def test_reject_subsecond_events_before_approval(self):
        target = {"provider": "google", "calendar_id": "primary", "token_env": "TOKEN"}
        event = {"kind": "event", "verb": "create", "title": "Review"}
        for start, end in [(0.125, 0.875), (0.125, 1), (0, 1.5)]:
            with self.assertRaises(ValueError):
                writes.validate(target, dict(event, start=start, end=end))
        writes.validate(target, dict(event, start=0.0, end=1.0))

    def test_google_event_create(self):
        req, receipt = self.request(
            {"provider": "google", "calendar_id": "primary", "token_env": "TOKEN"},
            {
                "kind": "event",
                "verb": "create",
                "title": "Review",
                "start": 0,
                "end": 3600,
            },
            Response(b'{"id":"e1","etag":"v1"}'),
        )
        self.assertEqual(
            req.full_url,
            "https://www.googleapis.com/calendar/v3/calendars/primary/events",
        )
        self.assertEqual(req.method, "POST")
        self.assertEqual(
            json.loads(req.data)["start"]["dateTime"], "1970-01-01T00:00:00Z"
        )
        self.assertEqual((receipt["remote_id"], receipt["etag"]), ("e1", "v1"))

    def test_graph_complete_and_google_cancel(self):
        for provider, expected, verb, response in [
            (
                "graph",
                "https://graph.microsoft.com/v1.0/me/todo/lists/L/tasks/T",
                "complete",
                Response(b'{"id":"T"}'),
            ),
            (
                "google",
                "https://tasks.googleapis.com/tasks/v1/lists/L/tasks/T",
                "cancel",
                Response(),
            ),
        ]:
            with self.subTest(provider=provider):
                req, receipt = self.request(
                    {"provider": provider, "list_id": "L", "token_env": "TOKEN"},
                    {"kind": "task", "verb": verb, "remote_id": "T", "etag": '"v1"'},
                    response,
                )
                self.assertEqual(req.full_url, expected)
                self.assertEqual(req.get_header("If-match"), '"v1"')
                self.assertEqual(receipt["remote_id"], "T")
                if verb == "complete":
                    self.assertEqual(json.loads(req.data), {"status": "completed"})
                else:
                    self.assertEqual(req.method, "DELETE")

    def test_icloud_create_and_conditional_delete(self):
        target = {
            "provider": "icloud",
            "host": "p12-caldav.icloud.com",
            "calendar_id": "123/cal",
            "username_env": "USER",
            "password_env": "PASS",
        }
        req, receipt = self.request(
            target,
            {"kind": "event", "verb": "create", "title": "a,b", "start": 0, "end": 60},
            Response(headers={"ETag": '"v1"'}, status=201),
        )
        self.assertTrue(
            req.full_url.startswith("https://p12-caldav.icloud.com/123/cal/")
        )
        self.assertIn(b"SUMMARY:a\\,b\r\n", req.data)
        self.assertEqual(req.get_header("If-none-match"), "*")
        req, _ = self.request(
            target,
            {
                "kind": "event",
                "verb": "cancel",
                "remote_id": receipt["remote_id"],
                "etag": '"v1"',
            },
            Response(status=204),
        )
        self.assertEqual(req.get_header("If-match"), '"v1"')

    def test_icloud_conditional_update_preserves_fields_and_complete(self):
        from icalendar import Calendar

        target = {
            "provider": "icloud",
            "host": "p12-caldav.icloud.com",
            "list_id": "123/list",
            "username_env": "USER",
            "password_env": "PASS",
        }
        data = (
            b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\n"
            b"BEGIN:VTODO\r\nUID:task-1\r\nSUMMARY:Old\r\nDESCRIPTION:Keep me\r\n"
            b"DUE:20270102T120000Z\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\n"
            b"TRIGGER:-PT15M\r\nDESCRIPTION:Reminder\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        )
        for verb in ("update", "complete"):
            action = {
                "kind": "task",
                "verb": verb,
                "remote_id": "t.ics",
                "etag": '"v1"',
            }
            if verb == "update":
                action["title"] = "New"
            with (
                self.subTest(verb=verb),
                patch(
                    "urllib.request.OpenerDirector.open",
                    side_effect=[
                        Response(data, {"ETag": '"v1"'}),
                        Response(headers={"ETag": '"v2"'}),
                    ],
                ) as opened,
            ):
                receipt = writes.send(target, action, "op")
                get, put = [call.args[0] for call in opened.call_args_list]
                self.assertEqual((get.method, put.method), ("GET", "PUT"))
                self.assertEqual(put.get_header("If-match"), '"v1"')
                todo = Calendar.from_ical(put.data).walk("VTODO")[0]
                self.assertEqual(str(todo["DESCRIPTION"]), "Keep me")
                self.assertEqual(len(todo.walk("VALARM")), 1)
                self.assertIn("DUE", todo)
                if verb == "update":
                    self.assertEqual(str(todo["SUMMARY"]), "New")
                else:
                    self.assertEqual(str(todo["STATUS"]), "COMPLETED")
                    self.assertEqual(int(todo["PERCENT-COMPLETE"]), 100)
                    self.assertIn("COMPLETED", todo)
                self.assertEqual(receipt["etag"], '"v2"')

    def test_icloud_event_update_preserves_description(self):
        from icalendar import Calendar

        target = {
            "provider": "icloud",
            "host": "p12-caldav.icloud.com",
            "calendar_id": "123/cal",
            "username_env": "USER",
            "password_env": "PASS",
        }
        action = {
            "kind": "event",
            "verb": "update",
            "remote_id": "e.ics",
            "etag": '"v1"',
            "title": "New",
            "start": 0,
            "end": 60,
        }
        data = (
            b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Old\r\n"
            b"DESCRIPTION:Keep\r\nDTSTART:20270101T120000Z\r\nDTEND:20270101T130000Z\r\n"
            b"END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
        with patch(
            "urllib.request.OpenerDirector.open",
            side_effect=[Response(data, {"ETag": '"v1"'}), Response()],
        ) as opened:
            writes.send(target, action, "op")
        event = Calendar.from_ical(opened.call_args.args[0].data).walk("VEVENT")[0]
        self.assertEqual(str(event["SUMMARY"]), "New")
        self.assertEqual(str(event["DESCRIPTION"]), "Keep")
        self.assertEqual(event.decoded("DTSTART").timestamp(), 0)
        self.assertEqual(event.decoded("DTEND").timestamp(), 60)

    def test_icloud_refuses_changed_or_complex_resources(self):
        target = {
            "provider": "icloud",
            "host": "p12-caldav.icloud.com",
            "calendar_id": "123/cal",
            "username_env": "USER",
            "password_env": "PASS",
        }
        action = {
            "kind": "event",
            "verb": "update",
            "remote_id": "e.ics",
            "etag": '"v1"',
            "title": "New",
            "start": 0,
            "end": 60,
        }
        data = (
            b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:1\r\n"
            b"DTSTART:20270101T120000Z\r\nDTEND:20270101T130000Z\r\nRRULE:FREQ=DAILY\r\n"
            b"END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
        for response in (
            Response(data, {"ETag": '"v1"'}),
            Response(data, {"ETag": '"v2"'}),
            Response(data),
        ):
            with (
                self.subTest(headers=response.headers),
                patch(
                    "urllib.request.OpenerDirector.open", return_value=response
                ) as opened,
            ):
                with self.assertRaises(ValueError):
                    writes.send(target, action, "op")
                self.assertEqual(opened.call_count, 1)
        for etag in (None, "*", 'W/"v1"'):
            with (
                self.subTest(etag=etag),
                patch("urllib.request.OpenerDirector.open") as opened,
            ):
                with self.assertRaises(ValueError):
                    writes.send(target, dict(action, etag=etag), "op")
                opened.assert_not_called()

    def test_invalid_input_never_sends(self):
        with patch("urllib.request.OpenerDirector.open") as opened:
            for action in (
                {"kind": "event", "verb": "create", "title": "x", "start": 2, "end": 1},
                {"kind": "event", "verb": "cancel", "remote_id": ".."},
            ):
                with self.assertRaises(ValueError):
                    writes.send(
                        {
                            "provider": "google",
                            "calendar_id": "primary",
                            "token_env": "TOKEN",
                        },
                        action,
                        "op",
                    )
            opened.assert_not_called()

    def test_failure_is_not_retried(self):
        with patch(
            "urllib.request.OpenerDirector.open",
            side_effect=HTTPError("https://x", 412, "failed", {}, io.BytesIO()),
        ) as opened:
            with self.assertRaises(HTTPError):
                writes.send(
                    {"provider": "graph", "list_id": "L", "token_env": "TOKEN"},
                    {"kind": "task", "verb": "complete", "remote_id": "T"},
                    "op",
                )
            self.assertEqual(opened.call_count, 1)

    def test_redirect_refused(self):
        self.assertIsNone(
            writes._NoRedirect().redirect_request(
                None, None, 302, "", {}, "https://other.example"
            )
        )


if __name__ == "__main__":
    unittest.main()
