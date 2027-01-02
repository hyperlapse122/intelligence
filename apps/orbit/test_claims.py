import json
import unittest
from unittest.mock import patch

import claims


class ClaimTests(unittest.TestCase):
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
