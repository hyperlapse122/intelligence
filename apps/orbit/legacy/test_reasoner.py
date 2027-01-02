import json
import unittest
from unittest.mock import patch

import reasoner


def claim(subject, predicate, obj):
    return {
        "subject": subject,
        "predicate": predicate,
        "object": obj,
        "citation": {"source": "example"},
        "field": "text",
        "start": 0,
        "end": 10,
        "quote": "example text",
        "method": "local",
    }


class ReasonTests(unittest.TestCase):
    def test_multihop_paths_and_evidence(self):
        claims = [
            claim("Alice", "leads", "Atlas"),
            claim("Atlas", "owner", "Ada"),
            claim("Ada", "office", "Seoul"),
            claim("Other", "office", "Rome"),
        ]
        result = reasoner.reason({}, claims, "Where is Alice's project owner?", hops=3)
        self.assertIn(["0", "1", "2"], result["paths"])
        self.assertEqual(result["evidence_ids"], ["0", "1", "2"])
        self.assertEqual(result["evidence"], claims[:3])
        self.assertFalse(result["abstained"])
        self.assertIn("Seoul", result["answer"])
        self.assertNotIn(
            ["0", "1", "2"], reasoner.reason({}, claims, "Alice", hops=2)["paths"]
        )

    def test_conflicts_and_nonexclusive_relations(self):
        claims = [claim("Alice", "owner", "Ada"), claim("Alice", "owner", "Bob")]
        result = reasoner.reason({}, claims, "Alice")
        self.assertTrue(result["abstained"])
        self.assertEqual(result["conflicts"], [["0", "1"]])
        claims = [
            claim("Alice", "leads", "Atlas"),
            claim("Alice", "not leads", "Atlas"),
        ]
        self.assertTrue(reasoner.reason({}, claims, "Alice")["conflicts"])
        claims[1] = claim("Alice", "leads", "Boreal")
        self.assertFalse(reasoner.reason({}, claims, "Alice")["conflicts"])

    def test_model_citations_must_be_selected(self):
        claims = [claim("Alice", "leads", "Atlas"), claim("Bob", "leads", "Boreal")]
        with patch.object(
            reasoner.life_ai,
            "_completion",
            return_value=json.dumps({"answer": "Unsupported", "citations": ["1"]}),
        ):
            result = reasoner.reason({}, claims, "Alice")
        self.assertNotIn("Unsupported", result["answer"])
        with patch.object(
            reasoner.life_ai,
            "_completion",
            return_value=json.dumps(
                {"answer": "Alice leads Atlas.", "citations": ["0"]}
            ),
        ):
            self.assertEqual(
                reasoner.reason({}, claims, "Alice")["answer"], "Alice leads Atlas."
            )

    def test_no_match_and_hop_limit(self):
        self.assertTrue(
            reasoner.reason({}, [claim("Alice", "leads", "Atlas")], "Bob")["abstained"]
        )
        for hops in (0, 7, True):
            with self.assertRaises(ValueError):
                reasoner.reason({}, [], "Alice", hops=hops)


if __name__ == "__main__":
    unittest.main()


class ProbeRegressionTests(unittest.TestCase):
    def test_false_answer_negation_and_self_reference(self):
        rows = [claim("Alice", "is owner", "Atlas")]
        with patch.object(
            reasoner.life_ai,
            "_completion",
            return_value=json.dumps(
                {"answer": "Alice owns the Moon.", "citations": ["0"]}
            ),
        ):
            self.assertFalse(reasoner.reason({}, rows, "Alice")["generated"])
        rows.append(claim("Alice", "is not owner", "Atlas"))
        self.assertTrue(reasoner.reason({}, rows, "Alice")["abstained"])
        self.assertEqual(
            reasoner.reason({}, [claim("Alice", "knows", "Alice")], "Alice")["paths"],
            [["0"]],
        )
