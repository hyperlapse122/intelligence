import unittest
from urllib.parse import parse_qs, urlsplit

from collaboration import fetch, identity, origin

GITHUB = {"provider": "github", "repository": "org/app"}
GITLAB = {"provider": "gitlab", "project": "org/sub/app"}
SLACK = {"provider": "slack", "workspace": "acme", "channel": "C123"}


class Collaboration(unittest.TestCase):
    def test_gitlab_combines_project_issues_and_merge_requests(self):
        for base in ("https://gitlab.com", "https://git.example:8443/lab"):
            config = (
                GITLAB if base.endswith(".com") else dict(GITLAB, base_url=base + "/")
            )
            self.assertEqual(origin(config), base.split("/lab")[0])
            self.assertEqual(
                identity(config), base + "/api/v4/projects/org%2Fsub%2Fapp"
            )

            def get(url, base=base):
                path, query = url.split("?")
                self.assertEqual(parse_qs(query)["scope"], ["all"])
                kind = path.rsplit("/", 1)[1]
                self.assertEqual(
                    path, base + "/api/v4/projects/org%2Fsub%2Fapp/" + kind
                )
                return [{"iid": 7, "title": kind, "description": None}]

            self.assertEqual(
                fetch(config, get),
                [
                    {
                        "id": kind + ":7",
                        "title": kind,
                        "text": "",
                        "citation": f"{base}/org/sub/app/-/{kind}/7",
                    }
                    for kind in ("issues", "merge_requests")
                ],
            )

    def test_github_pull_requests_fill_first_page(self):
        def get(url):
            parsed = urlsplit(url)
            self.assertEqual(parsed.netloc, "api.github.com")
            self.assertEqual(parsed.path, "/repos/org/app/issues")
            query = parse_qs(parsed.query)
            self.assertEqual(query["state"], ["all"])
            if query["page"] == ["1"]:
                return [{"number": i, "pull_request": {}} for i in range(1, 101)]
            self.assertEqual(query["page"], ["2"])
            return [{"number": 101, "title": "Closed", "body": "Details"}]

        self.assertEqual(
            fetch(GITHUB, get),
            [
                {
                    "id": "101",
                    "title": "Closed",
                    "text": "Details",
                    "citation": "https://github.com/org/app/issues/101",
                }
            ],
        )

    def test_slack_follows_short_page_cursor_and_preserves_timestamp(self):
        def get(url):
            self.assertTrue(
                url.startswith("https://slack.com/api/conversations.history?")
            )
            params = parse_qs(urlsplit(url).query)
            self.assertEqual(params["channel"], ["C123"])
            if "cursor" not in params:
                return {
                    "ok": True,
                    "messages": [],
                    "has_more": True,
                    "response_metadata": {"next_cursor": "a+/="},
                }
            self.assertEqual(params["cursor"], ["a+/="])
            return {
                "ok": True,
                "messages": [{"ts": "123.000005", "text": "Hi"}],
                "has_more": False,
            }

        self.assertEqual(
            fetch(SLACK, get),
            [
                {
                    "id": "123.000005",
                    "title": "C123",
                    "text": "Hi",
                    "citation": "https://acme.slack.com/archives/C123/p123000005",
                }
            ],
        )

    def test_incomplete_history_and_cycles(self):
        page = {"ok": True, "messages": [], "has_more": False}
        for change in (
            {"ok": False},
            {"is_limited": True},
            {"has_more": True},
            {"response_metadata": {"next_cursor": "loop"}},
            {"messages": [{"ts": "1.2", "text": "bad timestamp"}]},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                fetch(SLACK, lambda url, change=change: page | change)

    def test_gitlab_failure_after_issues(self):
        def get(url):
            if "/issues?" in url:
                return [{"iid": 1, "title": "a", "description": "b"}]
            raise TimeoutError()

        with self.assertRaises(ValueError):
            fetch(GITLAB, get)

    def test_reject_invalid_config(self):
        for config in (
            dict(GITLAB, base_url="http://git.example"),
            dict(GITLAB, base_url="https://user:pass@git.example"),
            dict(GITLAB, project="org/../app"),
            dict(GITHUB, repository="org/a?b"),
            dict(SLACK, workspace="wrong.host"),
        ):
            with self.subTest(config=config), self.assertRaises(ValueError):
                identity(config)

    def test_ticket_bounds_and_repeated_pages(self):
        def many(url):
            start = (int(parse_qs(urlsplit(url).query)["page"][0]) - 1) * 100
            return [
                {"number": i, "title": "title", "body": None}
                for i in range(start + 1, min(start + 100, 1025) + 1)
            ]

        repeated = many("https://api.github.com/?page=1")
        for get in (
            many,
            lambda url: repeated,
            lambda url: {"error": "failed"},
            lambda url: [{"number": 1, "title": "a", "body": "é" * 32769}],
            lambda url: [{"number": 1, "title": "a"}],
        ):
            with self.subTest(get=get), self.assertRaises(ValueError):
                fetch(GITHUB, get)
