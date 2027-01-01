import unittest
from urllib.parse import parse_qs, urlsplit

from permissions import readers

DRIVE = {
    "adapter": "drive",
    "drive_id": "shared",
    "principals": {"1": "zoe", "2": "ada"},
}
GRAPH = {
    "adapter": "graph",
    "resource": "files",
    "drive": "b!a",
    "principals": {"u": "ada"},
}
BASE = "https://graph.microsoft.com/v1.0/drives/b%21a/items/a%21b/permissions"
USER = {"id": "1", "type": "user", "role": "reader"}
GRANT = {"id": "grant", "roles": ["read"], "grantedToV2": {"user": {"id": "u"}}}


class PermissionTests(unittest.TestCase):
    def test_shared_drive_per_file_pagination_and_revocation(self):
        items = {"report": {}, "draft": {}}
        first = dict(USER, permissionDetails=[{"inherited": False, "role": "reader"}])
        pages = {
            ("report", ""): {"permissions": [first], "nextPageToken": "a+b"},
            ("report", "a+b"): {"permissions": [dict(USER, id="2", role="writer")]},
            ("draft", ""): {"permissions": [dict(USER, id="3")]},
        }

        def get(url):
            parts = urlsplit(url)
            params = parse_qs(parts.query)
            self.assertEqual(params["supportsAllDrives"], ["true"])
            for field in ("expirationTime", "deleted", "view", "permissionDetails"):
                self.assertIn(field, params["fields"][0])
            key = parts.path.split("/")[-2]
            return pages[key, params.get("pageToken", [""])[0]]

        self.assertEqual(
            readers(DRIVE, get, items), {"report": ["ada", "zoe"], "draft": []}
        )
        pages["report", ""] = {"permissions": []}
        self.assertEqual(readers(DRIVE, get, items), {"report": [], "draft": []})

    def test_drive_rejects_ambiguous_and_temporary_access(self):
        for change in (
            {"type": "anyone"},
            {"type": "domain"},
            {"type": "group"},
            {"deleted": True},
            {"view": "metadata"},
            {"role": "unknown"},
            {"expirationTime": "2001-01-01T00:00:00Z"},
            {"expirationTime": "2099-01-01T00:00:00Z"},
            {"permissionDetails": [{"inherited": True, "role": "reader"}]},
        ):
            with self.subTest(change=change):
                page = {"permissions": [dict(USER, **change)]}
                self.assertEqual(
                    readers(DRIVE, lambda url, page=page: page, {"f": {}}), {"f": []}
                )

    def test_graph_identities_and_pagination(self):
        next_url = BASE.replace("%21", "!") + "?$skiptoken=A%2BB"
        pages = {
            BASE: {
                "value": [dict(GRANT, id="a", link={"scope": "anonymous"})],
                "@odata.nextLink": next_url,
            },
            next_url: {
                "value": [
                    dict(GRANT, expirationDateTime="0001-01-01T00:00:00Z"),
                    dict(GRANT, id="b", roles=["write"]),
                ]
            },
        }
        self.assertEqual(
            readers(GRAPH, pages.__getitem__, {"a%21b": {}}), {"a%21b": ["ada"]}
        )

    def test_graph_no_fallback_to_link_group_site_or_grant_id(self):
        changes = [
            {"link": {"scope": "anonymous"}},
            {"invitation": {}},
            {"inheritedFrom": {"id": "parent"}},
            {"roles": ["unknown"]},
            {"expirationDateTime": "2001-01-01T00:00:00Z"},
            {"grantedToV2": {"group": {"id": "u"}}},
            {"grantedToV2": {"siteUser": {"id": "u"}}},
            {"grantedToV2": {"user": {"email": "u"}}},
            {"grantedToV2": {}, "grantedTo": {"user": {"id": "u"}}},
            {"grantedToV2": {}},
        ]
        grants = [dict(GRANT, id=str(i), **change) for i, change in enumerate(changes)]
        cfg = dict(GRAPH, principals={"u": "ada", "9": "bob"})
        self.assertEqual(
            readers(cfg, lambda url: {"value": grants}, {"f": {}}), {"f": []}
        )

    def test_no_partial_permission_results(self):
        for config, page in (
            (DRIVE, {"permissions": [USER], "nextPageToken": "more"}),
            (GRAPH, {"value": [GRANT], "@odata.nextLink": BASE + "?more"}),
        ):
            with self.subTest(adapter=config["adapter"]):
                pages = iter([page, {"error": {"code": 403}}])
                with self.assertRaises(ValueError):
                    readers(
                        config,
                        lambda url, pages=pages: next(pages),
                        {"a%21b" if config is GRAPH else "report": {}},
                    )

    def test_graph_permissions_cannot_cross_files_or_repeat_pages(self):
        for link in (BASE.replace("a%21b", "other") + "?more", BASE + "?more"):
            page = {"value": [], "@odata.nextLink": link}
            with self.subTest(link=link), self.assertRaises(ValueError):
                pages = {BASE: page, BASE + "?more": page}
                readers(GRAPH, pages.__getitem__, {"a%21b": {}})

    def test_require_explicit_person_mapping_on_file_collections(self):
        for config in (
            dict(DRIVE, service="gmail"),
            dict(GRAPH, resource="list"),
            dict(DRIVE, principals={"1": "team:staff"}),
            dict(GRAPH, principals=None),
        ):
            with self.subTest(config=config), self.assertRaises(ValueError):
                readers(config, None, {})
