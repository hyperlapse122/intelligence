import os
import tracemalloc
import unittest
from unittest.mock import patch
from uuid import uuid4

import graph_store
import workspace_api


@unittest.skipUnless(os.environ.get("TEST_POSTGRES_DSN"), "PostgreSQL required")
class GraphStoreTests(unittest.TestCase):
    def setUp(self):
        os.environ["GRAPH_TEST_KEY"] = "ab" * 32
        self.config = {
            "person": "test_" + uuid4().hex,
            "key_env": "GRAPH_TEST_KEY",
            "postgres_env": "TEST_POSTGRES_DSN",
        }
        self.scope = "personal"

    def tearDown(self):
        graph_store.discard(self.config, self.scope, "v1")
        graph_store.discard(self.config, self.scope, "v2")

    def test_compatibility_and_rollback(self):
        edges = [
            {"subject": "Alpha", "object": "Beta", "predicate": "knows"},
            {"subject": "Alpha", "object": "Alpha", "predicate": "is"},
            {"subject": "alpha", "object": "Ω", "predicate": "sees"},
        ]
        graph_store.replace(self.config, self.scope, "v1", [(edges, True)])
        self.assertEqual(
            graph_store.edge_page(self.config, self.scope, "v1")["edges"],
            edges,
        )
        self.assertIsNone(graph_store.edge_page(self.config, self.scope, "v2"))
        self.assertEqual(
            graph_store.page(
                self.config, self.scope, "v1", {"filter": None, "node": None}
            ),
            graph_store.page(self.config, self.scope, "v1", {}),
        )
        for body in ({"filter": 1}, {"node": []}, {"offset": 2**63}, {"offset": True}):
            with self.subTest(body=body), self.assertRaises(ValueError):
                graph_store.page(self.config, self.scope, "v1", body)
        for body in (
            {},
            {"filter": "AL", "offset": 1},
            {"node": "Alpha"},
            {"node": "missing"},
        ):
            self.assertEqual(
                graph_store.page(self.config, self.scope, "v1", body),
                workspace_api.neighborhood({"edges": edges, "truncated": True}, body),
            )
        self.assertEqual(
            graph_store.stats(self.config, self.scope), {"nodes": 4, "edges": 3}
        )

        def broken():
            # Fail after crossing a pipeline sync boundary.
            yield edges * 50, False
            raise RuntimeError("broken")

        with self.assertRaises(RuntimeError):
            graph_store.replace(self.config, self.scope, "v2", broken())
        self.assertIsNotNone(graph_store.page(self.config, self.scope, "v1", {}))
        self.assertIsNone(graph_store.page(self.config, self.scope, "v2", {}))
        graph_store.discard(self.config, self.scope, "v2")
        self.assertIsNotNone(graph_store.page(self.config, self.scope, "v1", {}))

    def test_encrypted_summary_reuse_and_replacement(self):
        edge = {
            "subject": "Alpha",
            "object": "Beta",
            "predicate": "links",
            "quote": "x" * 70000,
        }
        args = self.config, self.scope, "v1"
        graph_store.replace(*args, [([edge], False)])
        self.assertEqual(graph_store.edge_page(*args)["edges"], [edge])
        self.assertEqual(graph_store.group_page(*args, "facts")["edges"], [edge])
        with patch("graph_store.unseal", wraps=graph_store.unseal) as decode:
            first = graph_store.page(*args, {})
            self.assertEqual(first["names"], ["Alpha", "Beta"])
            decode.reset_mock()
            second = graph_store.page(*args, {"node": "Beta"})
            self.assertEqual(second["names"], first["names"])
            self.assertFalse(
                any(b'"name"' in call.args[2] for call in decode.call_args_list)
            )
            self.assertEqual(
                graph_store.page(*args, {"filter": "bet"})["names"], ["Beta"]
            )
            graph_store.replace(*args, [([], False)])
            self.assertEqual(graph_store.page(*args, {})["names"], [])

    def test_large_page_peak_memory(self):
        edges = [
            {"subject": f"node-{i}", "object": "hub", "predicate": "links"}
            for i in range(10000)
        ]
        graph_store.replace(self.config, self.scope, "v1", [(edges, False)])
        tracemalloc.start()
        try:
            result = graph_store.page(self.config, self.scope, "v1", {"node": "hub"})
            _, peak = tracemalloc.get_traced_memory()
        finally:
            tracemalloc.stop()
        print(f"10k-edge page Python peak: {peak} bytes")
        self.assertLess(peak, 5_000_000)
        self.assertEqual(
            result,
            workspace_api.neighborhood(
                {"edges": edges, "truncated": False}, {"node": "hub"}
            ),
        )

    def test_bounded_reachable_edges(self):
        edges = [
            {"subject": a, "object": b, "predicate": p}
            for a, b, p in [
                ("Beta", "Gamma", "links"),
                ("Alpha", "BETA", "links"),
                ("Gamma", "Delta", "not links"),
                ("Delta", "E", "links"),
                ("Other", "Alpha", "links"),
            ]
        ]
        graph_store.replace(self.config, self.scope, "v1", [(edges, False)])
        result = graph_store.reachable(self.config, self.scope, "v1", "Alpha", 4)
        self.assertEqual(result["edges"], edges[:3])
        self.assertEqual(
            graph_store.reachable(self.config, self.scope, "v1", "Alpha", 1)["edges"],
            [edges[1]],
        )
        graph_store.replace(self.config, self.scope, "v2", [([edges[1]] * 1001, False)])
        self.assertEqual(
            graph_store.reachable(self.config, self.scope, "v2", "Alpha", 1),
            {"edges": [], "truncated": True},
        )

    def test_continuation_generation_and_group_order(self):
        edges = [
            {"subject": "A", "predicate": "p", "object": "a", "citation": {"id": "x"}},
            {"subject": "A", "predicate": "p", "object": "B", "citation": {"id": "x"}},
            {"subject": "A", "predicate": "p", "object": "B", "citation": {"id": "y"}},
        ]
        graph_store.replace(self.config, self.scope, "v1", [(edges, True)])
        result = graph_store.edge_page(self.config, self.scope, "v1", limit=2)
        self.assertEqual(result["edges"], edges[:2])
        self.assertTrue(result["truncated"])
        tail = graph_store.edge_page(
            self.config,
            self.scope,
            "v1",
            after=result["next_after"],
            generation=result["generation"],
        )
        self.assertEqual(tail["edges"], edges[2:])
        with self.assertRaises(ValueError):
            graph_store.edge_page(self.config, self.scope, "v1", after=1)
        generation = None
        cursor = None
        seen = []
        continued = []
        while True:
            part = graph_store.group_page(
                self.config,
                self.scope,
                "v1",
                "names",
                after=cursor,
                generation=generation,
                limit=1,
            )
            generation = part["generation"]
            seen += list(zip(part["names"], part["ordinals"]))
            continued.append(part["continued"])
            cursor = part["next_after"]
            if cursor is None:
                break
        self.assertEqual(set(seen), {("a", 1), ("a", 2), ("a", 3), ("b", 2), ("b", 3)})
        self.assertEqual(len(seen), 5)
        self.assertIn(True, continued)
        graph_store.replace(self.config, self.scope, "v1", [(edges, False)])
        with self.assertRaises(FileExistsError):
            graph_store.edge_page(
                self.config, self.scope, "v1", after=1, generation=generation
            )
        with self.assertRaises(FileExistsError):
            graph_store.group_page(
                self.config, self.scope, "v1", "names", generation=generation
            )

    def test_fact_groups_and_byte_bound(self):
        a = {
            "subject": "Straße",
            "predicate": "LINKS",
            "object": "B",
            "citation": {"id": "a"},
        }
        b = {
            "subject": "STRASSE",
            "predicate": "links",
            "object": "b",
            "citation": {"id": "b"},
        }
        graph_store.replace(self.config, self.scope, "v1", [([a, b], False)])
        first = graph_store.group_page(self.config, self.scope, "v1", "facts", limit=1)
        second = graph_store.group_page(
            self.config,
            self.scope,
            "v1",
            "facts",
            after=first["next_after"],
            generation=first["generation"],
            limit=1,
        )
        expected = graph_store.group_token(
            self.config, self.scope, "facts", ["strasse", "links", "b"]
        )
        self.assertEqual(first["corroborated"], {expected})
        self.assertEqual(second["corroborated"], {expected})
        self.assertEqual(first["groups"], [expected])
        self.assertEqual(second["groups"], [expected])
        with self.assertRaises(ValueError):
            graph_store.group_page(
                self.config, self.scope, "v1", "names", after="broken"
            )
        giant = {**a, "quote": "x" * (2 * 1024 * 1024)}
        graph_store.replace(self.config, self.scope, "v2", [([giant], False)])
        with self.assertRaisesRegex(ValueError, "byte limit"):
            graph_store.edge_page(self.config, self.scope, "v2")
