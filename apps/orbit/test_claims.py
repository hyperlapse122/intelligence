import json
import unittest
from unittest.mock import patch

import claims


class ClaimTests(unittest.TestCase):
    def test_skip_unrelated_lines_without_losing_korean_verbs(self):
        doc = {
            "title": "",
            "text": "Decision: " + "A" * 1000,
            "citation": {"id": "doc"},
        }
        with patch.object(claims, "_KOREAN") as pattern:
            self.assertEqual(claims.extract({}, [doc]), [])
            pattern.finditer.assert_not_called()
        for verb in ("이끈다", "이끕니다", "관리한다", "관리합니다"):
            doc["text"] = f"민수는 Atlas를 {verb}"
            (row,) = claims.extract({}, [doc])
            self.assertEqual((row["subject"], row["object"]), ("민수", "Atlas"))

    def test_korean_subject_starts_at_word_boundary(self):
        text = (
            "A" * 15900
            + " 관리한다. prefix민수는 Atlas를 관리한다. 민수는 Vega를 관리한다"
        )
        (row,) = claims.extract({}, [{"text": text, "citation": {}}])
        self.assertEqual((row["subject"], row["object"]), ("민수", "Vega"))

    def test_model_and_local_lead_labels_agree(self):
        for text in (
            "Billing | lead | Ada",
            "Billing: lead: Ada",
            "Billing – Lead：Ada",
        ):
            with self.subTest(text=text):
                self.assert_lead_label(text)

    def assert_lead_label(self, text):
        proposal = {
            "document": 0,
            "field": "text",
            "subject": "Billing",
            "predicate": "leads",
            "object": "Ada",
            "quote": text,
        }
        with patch("claims.life_ai._completion", return_value=json.dumps([proposal])):
            (row,) = claims.extract({}, [{"text": text, "citation": {}}])
        self.assertEqual(
            (row["subject"], row["predicate"], row["object"]),
            ("Ada", "leads", "Billing"),
        )
        self.assertEqual(row["method"], "model")

    def test_local_relationships_and_utf8_offsets(self):
        text = (
            "서론\nAlice | leads | Atlas\nAtlas: owner: Ada\n민수는 아틀라스를 관리한다"
        )
        doc = {"citation": {"id": "one"}, "title": "", "text": text, "weight": 1}
        with patch("claims.life_ai._completion", return_value=None):
            rows = claims.extract({}, [doc])
        self.assertEqual(
            [(r["subject"], r["predicate"], r["object"]) for r in rows],
            [
                ("Alice", "leads", "Atlas"),
                ("Atlas", "owner", "Ada"),
                ("민수", "manages", "아틀라스"),
            ],
        )
        for row in rows:
            self.assertEqual(
                text.encode()[row["start"] : row["end"]].decode(), row["quote"]
            )
            self.assertEqual(row["citation"], {"id": "one"})

    def test_model_evidence_is_scoped_to_field_and_document(self):
        docs = [
            {
                "citation": {"id": "a"},
                "title": "Alice",
                "text": "Alice leads Atlas",
                "weight": 1,
            },
            {
                "citation": {"id": "b"},
                "title": "",
                "text": "Ada leads Vega",
                "weight": 1,
            },
        ]
        proposals = [
            {
                "document": 0,
                "field": "text",
                "subject": "Alice",
                "predicate": "leads",
                "object": "Atlas",
                "quote": "Alice leads Atlas",
            },
            {
                "document": 0,
                "field": "text",
                "subject": "Alice",
                "predicate": "leads",
                "object": "Vega",
                "quote": "Alice leads Atlas",
            },
            {
                "document": 1,
                "field": "text",
                "subject": "Alice",
                "predicate": "leads",
                "object": "Atlas",
                "quote": "Alice leads Atlas",
            },
        ]
        with patch("claims.life_ai._completion", return_value=json.dumps(proposals)):
            rows = claims.extract({}, docs)
        self.assertEqual(len([r for r in rows if r["method"] == "model"]), 1)
        self.assertFalse(
            any(r["subject"] == "Alice" and r["object"] == "Vega" for r in rows)
        )


if __name__ == "__main__":
    unittest.main()
