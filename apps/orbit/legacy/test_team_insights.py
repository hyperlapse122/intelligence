import json
import os
import tempfile
import time
import unittest
from pathlib import Path

import life
import sealed
import team_insights
import test_life


@unittest.skipUnless(
    os.environ.get("TEST_POSTGRES_DSN") and os.environ.get("LIFE_HOST"),
    "requires PostgreSQL and life_host",
)
class TeamInsightsTests(unittest.TestCase):
    setUp = test_life.PersonalTests.setUp

    def app_for_team(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        feed = {"source": "notes", "key_env": "OPS_KEY", "path": str(root / "notes")}
        items = {
            "meeting": "Agenda: Launch\nDecision: Ship Friday\nAction: Ada drafts notes\nAtlas | owner | Ada\nAtlas | depends on | Billing\nGuide: Read the charter",
            "private": "Decision: classified",
            "other": "Decision: Delay hiring",
        }
        Path(feed["path"]).write_bytes(
            sealed.encode_feed(
                feed,
                {
                    "source": "notes",
                    "owner": "team:eng",
                    "generation": 1,
                    "identity": "work",
                    "expires": int(time.time()) + 300,
                    "items": {
                        key: {"id": key, "title": key, "text": value, "citation": key}
                        for key, value in items.items()
                    },
                    "readers": {
                        key: ["bob" if key == "private" else "ada"] for key in items
                    },
                },
            )
        )
        self.directory = root / "directory"
        self.roster = {
            "organization": "Acme",
            "users": {"ada": {"active": True, "admin": True}, "bob": {"active": True}},
            "teams": {"eng": {"members": ["ada", "bob"], "feeds": {"notes": feed}}},
        }
        self.directory.write_text(json.dumps(self.roster))
        self.policy = root / "policy"
        self.policy.write_text("{}")
        return life.Personal(
            dict(
                self.config,
                directory_file=str(self.directory),
                policy_file=str(self.policy),
            ),
            self.auth,
        )

    def test_contact_requires_a_complete_assertion(self):
        for line in (
            "Ada leads Billing-API",
            "Ada owns Billing only if Bob leaves.",
            "We don't know if Ada leads Billing.",
            "Ada leads Billing?",
        ):
            with self.subTest(line=line):
                doc = {
                    "title": "Weekly",
                    "text": "Atlas | depends on | Billing\n" + line,
                    "citation": {},
                }
                rows = team_insights._view([doc], "risks", "atlas", {"ada"})
                self.assertEqual(rows[0]["kind"], "risk")
                mapped = team_insights._view([doc], "map", "", {"ada"})
                self.assertNotIn("expertise", [item["kind"] for item in mapped])

    def test_project_lead_direction(self):
        for claim in (
            "Billing: lead: Ada",
            "Billing | lead | Ada",
            "Ada | leads | Billing",
            "Ada leads Billing",
            "- Ada leads Billing.",
            "- Ada leads Billing.",
            "Billing: manager: Ada",
        ):
            doc = {
                "title": "Review",
                "text": "Atlas | depends on | Billing\n" + claim,
                "citation": {},
            }
            rows = team_insights._view([doc], "risks", "atlas", {"ada"})
            self.assertEqual([r["kind"] for r in rows], ["dependency"], claim)

    def test_dependency_matches_complete_target_across_sources(self):
        for label in (
            "Atlas | depends on | Billing: Invoices",
            "Dependency: Billing: Invoices",
            "의존：Billing: Invoices",
        ):
            source = {"title": "Atlas", "text": label, "citation": {"id": "a"}}
            for name, expected in (
                ("Billing: Invoices", "dependency"),
                ("Invoices", "risk"),
            ):
                owner = {
                    "title": "Other",
                    "text": f"{name} | owner | Ada",
                    "citation": {"id": "b"},
                }
                rows = team_insights._view([source, owner], "risks", "atlas", {"ada"})
                self.assertEqual([row["kind"] for row in rows], [expected], label)
                self.assertEqual(rows[0]["text"], label)
                self.assertEqual(rows[0]["citation"], source["citation"])
                self.assertEqual(set(rows[0]), {"kind", "title", "text", "citation"})

    def test_late_relationships(self):
        document = {
            "title": "status",
            "text": "x" * 16001 + "\nAtlas | owner | Ada\nAtlas | depends on | Billing",
            "citation": {"id": "note"},
        }
        for op, kind in [("map", "expertise"), ("risks", "risk")]:
            items = team_insights._view([document], op, "atlas", {"ada"})
            self.assertIn(kind, [row["kind"] for row in items])

    def test_cited_views_and_project_filter(self):
        app = self.app_for_team()
        app.knowledge(
            {
                "action": "remember",
                "key": "meeting",
                "value": "Decision: personal",
                "expected": 0,
            }
        )
        for op, kinds in {
            "map": {"expertise", "relationship", "source"},
            "pre": {"agenda", "action", "decision", "risk", "expertise", "source"},
            "post": {"action", "decision", "risk"},
            "decisions": {"decision"},
            "risks": {"risk"},
            "onboarding": {"guide", "source", "expertise", "decision", "action"},
        }.items():
            with self.subTest(op=op):
                items = team_insights.dispatch(
                    app, "eng", {"op": op, "query": "meeting"}
                )["items"]
                self.assertEqual({item["kind"] for item in items}, kinds)
                self.assertEqual(
                    {item["citation"]["scope"] for item in items}, {"team:eng"}
                )
                if op == "decisions":
                    self.assertEqual(
                        [item["text"] for item in items], ["Decision: Ship Friday"]
                    )
                    doc = app.knowledge(
                        {"action": "resolve", "citation": items[0]["citation"]},
                        team="eng",
                    )["document"]
                    self.assertIn(items[0]["text"], doc["text"])
                if op == "onboarding":
                    self.assertEqual(items[0]["kind"], "guide")
        rows = team_insights.dispatch(app, "eng", {"op": "decisions"})["items"]
        self.assertEqual(
            {row["text"] for row in rows},
            {"Decision: Ship Friday", "Decision: Delay hiring"},
        )

    def test_audit_limit_counts_only_visible_entries(self):
        app = self.app_for_team()
        for feature in (
            "team_insights.audit",
            "other",
            "team_insights.pre",
            "team_insights.policy",
        ):
            with app.edit(feature, "eng"):
                pass
        page = app.audit_log(
            team="eng", limit=1, include=lambda feature: feature == "team_insights.pre"
        )
        self.assertEqual([entry["feature"] for entry in page], ["team_insights.pre"])
        items = team_insights.dispatch(app, "eng", {"op": "audit"})["items"]
        self.assertEqual(
            [item["title"] for item in items],
            ["team_insights.pre", "team_insights.policy"],
        )

    def test_policy_denial_audit_and_roster_revocation(self):
        app = self.app_for_team()
        for team in (None, "other"):
            with self.assertRaises(PermissionError):
                team_insights.dispatch(app, team, {"op": "map"})
        self.policy.write_text(json.dumps({"teams": {"eng": {"ai": False}}}))
        with self.assertRaises(PermissionError):
            team_insights.dispatch(app, "eng", {"op": "pre", "query": "sensitive"})
        self.assertIn(
            {"kind": "policy", "title": "external", "text": "Denied"},
            team_insights.dispatch(app, "eng", {"op": "policy"})["items"],
        )
        self.assertIn(
            {"kind": "policy", "title": "ai", "text": "Denied"},
            team_insights.dispatch(app, "eng", {"op": "policy"})["items"],
        )
        events = team_insights.dispatch(app, "eng", {"op": "audit"})["items"]
        self.assertEqual(events[0]["title"], "team_insights.pre")
        self.assertIn("denied", events[0]["text"])
        self.assertNotIn("sensitive", str(events))
        for _ in range(2):
            page = team_insights.dispatch(
                app, "eng", {"op": "audit", "after": events[-1]["sequence"]}
            )
            self.assertEqual(page["items"], [])
        self.roster["users"]["ada"]["admin"] = False
        self.directory.write_text(json.dumps(self.roster))
        with self.assertRaises(PermissionError):
            team_insights.dispatch(app, "eng", {"op": "audit"})
        self.roster["users"]["ada"]["active"] = False
        self.directory.write_text(json.dumps(self.roster))
        with self.assertRaises(PermissionError):
            team_insights.dispatch(app, "eng", {"op": "policy"})

    def test_directory_exclusions_apply_to_every_view(self):
        original = self.app_for_team()
        self.roster["teams"]["eng"]["deny"] = {
            "ada": {"notes": {"documents": ["meeting"]}}
        }
        self.directory.write_text(json.dumps(self.roster))
        app = life.Personal(original.config, self.auth)
        for op in ("map", "pre", "post", "risks", "decisions", "onboarding"):
            with self.subTest(op=op):
                self.assertEqual(
                    team_insights.dispatch(app, "eng", {"op": op, "query": "meeting"})[
                        "items"
                    ],
                    [],
                )

    def test_incomplete_map_excerpt_is_not_a_ranked_quote(self):
        from unittest.mock import patch

        app = self.app_for_team()
        app.config["ai"] = {"team_reports": True}
        text = "Launch approved".rjust(300, "x") + " only after the freeze is lifted."
        doc = {"title": "Review", "text": text, "citation": {}}
        items = team_insights._view([doc], "map", "", set())
        self.assertTrue(items[0]["text"].endswith("…"))
        with patch("life_ai._completion") as model:
            self.assertEqual(team_insights._synthesize(app, "eng", "map", items), [])
            model.assert_not_called()

    def test_complete_multiline_source_can_be_ranked(self):
        from unittest.mock import patch

        app = self.app_for_team()
        app.config["ai"] = {"team_reports": True}
        text = "Launch approved\nonly after the freeze is lifted."
        doc = {"title": "Review", "text": text, "citation": {}}
        rows = [{"index": 0, "quote": text, "summary": text}]
        with patch("life_ai._completion", return_value=json.dumps(rows)):
            ranked = team_insights._synthesize(app, "eng", "map", [doc])
            self.assertEqual(ranked[0]["text"], f"“{text}”")

    def test_model_report_has_scoped_evidence_and_fallback(self):
        from unittest.mock import patch

        app = self.app_for_team()
        app.config["ai"] = {"team_reports": True}
        body = {"op": "decisions", "query": "meeting"}

        def answer(cfg, prompt, data):
            if not cfg:
                return None
            self.assertEqual(data["excerpts"], ["Decision: Ship Friday"])
            return json.dumps(
                [
                    {
                        "index": 0,
                        "quote": "Ship Friday",
                        "summary": "Delay shipment until Monday.",
                    }
                ]
            )

        with patch("life_ai._completion", side_effect=answer) as model:
            plain = team_insights.dispatch(app, "eng", body)["items"]
            self.assertFalse(any(c.args[0] for c in model.call_args_list))
            body["synthesize"] = True
            items = team_insights.dispatch(app, "eng", body)["items"]
            self.assertEqual(items[0]["kind"], "synthesis")
            self.assertEqual(items[0]["text"], "“Decision: Ship Friday”")
            self.assertEqual(items[0]["citation"], plain[0]["citation"])
            self.assertEqual(items[1:], plain)
            for invalid in (
                "bad",
                json.dumps(
                    [{"index": 0, "quote": "Ship Friday", "summary": chr(0xD800)}]
                ),
                '[{"index":1,"quote":"Ship Friday","summary":"invented"}]',
                '[{"index":0,"quote":"not present","summary":"invented"}]',
            ):
                model.side_effect = lambda cfg, *args, invalid=invalid: (
                    invalid if cfg else None
                )
                self.assertEqual(
                    team_insights.dispatch(app, "eng", body)["items"], plain
                )

            def revoke(cfg, *args):
                if cfg:
                    self.roster["teams"]["eng"]["members"].remove("ada")
                    self.directory.write_text(json.dumps(self.roster))

            model.side_effect = revoke
            with self.assertRaises(PermissionError):
                team_insights.dispatch(app, "eng", body)
