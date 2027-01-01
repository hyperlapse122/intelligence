import os
import secrets
import threading
import unittest
from unittest.mock import patch


@unittest.skipUnless(os.environ.get("TEST_POSTGRES_DSN"), "requires TEST_POSTGRES_DSN")
class LifeStoreTests(unittest.TestCase):
    def setUp(self):
        import psycopg
        from life_store import audit_log, edit

        self.edit = edit
        self.audit_log = audit_log
        schema = "test_life_" + secrets.token_hex(12)
        dsn = os.environ["TEST_POSTGRES_DSN"]
        self.db = self.enterContext(psycopg.connect(dsn, autocommit=True))
        self.db.execute(f"CREATE SCHEMA {schema}")
        self.addCleanup(self.db.execute, f"DROP SCHEMA {schema} CASCADE")
        self.db.execute(f"SET search_path TO {schema}")
        self.enterContext(
            patch.dict(
                os.environ,
                {
                    "LIFE_DSN": psycopg.conninfo.make_conninfo(
                        dsn, options=f"-c search_path={schema}"
                    ),
                    "LIFE_KEY": secrets.token_hex(32),
                },
            )
        )
        self.config = {
            "person": "ada",
            "postgres_env": "LIFE_DSN",
            "key_env": "LIFE_KEY",
        }

    def test_commit_rollback_and_binding(self):
        with self.edit(self.config) as state:
            self.assertEqual(
                state, {"snapshot": {}, "jobs": {}, "receipts": {}, "proposals": {}}
            )
            state["snapshot"]["note"] = "private content"
        cipher = self.db.execute(
            "SELECT state FROM intelligence_life_state"
        ).fetchone()[0]
        self.assertNotIn(b"private content", cipher)
        with (
            self.assertRaisesRegex(RuntimeError, "abort"),
            self.edit(self.config) as state,
        ):
            state["snapshot"].clear()
            raise RuntimeError("abort")
        with self.edit(self.config) as state:
            self.assertEqual(state["snapshot"], {"note": "private content"})
        self.db.execute(
            "INSERT INTO intelligence_life_state VALUES (%s, %s)", ("bob", cipher)
        )
        with (
            self.assertRaisesRegex(ValueError, "authentication"),
            self.edit(dict(self.config, person="bob")),
        ):
            pass

    def test_concurrent_first_insert(self):
        entered, finished, errors = threading.Event(), threading.Event(), []

        def second():
            try:
                entered.set()
                with self.edit(self.config) as state:
                    state["jobs"]["second"] = True
            except Exception as exc:  # noqa: BLE001 - relay thread failures to the test
                errors.append(exc)
            finally:
                finished.set()

        with self.edit(self.config) as state:
            state["jobs"]["first"] = True
            worker = threading.Thread(target=second)
            worker.start()
            self.assertTrue(entered.wait(5))
            self.assertFalse(finished.wait(0.2))
        worker.join(5)
        self.assertFalse(worker.is_alive())
        self.assertEqual(errors, [])
        with self.edit(self.config) as state:
            self.assertEqual(state["jobs"], {"first": True, "second": True})

    def test_audit_persistence_pagination_isolation_and_rollback(self):
        audit = {"scope": "private-scope", "feature": "initial", "outcome": "pending"}
        for index in range(520):
            with self.edit(self.config, audit=audit) as state:
                state["snapshot"]["number"] = index
                audit["feature"] = "feature-" + str(index)
                audit["outcome"] = "completed"
        page = self.audit_log(self.config, scope="private-scope", after=510, limit=20)
        self.assertEqual([item["sequence"] for item in page], list(range(511, 521)))
        self.assertEqual(page[-1]["feature"], "feature-519")
        self.assertEqual(page[-1]["outcome"], "completed")
        self.assertTrue(page[-1]["at"])
        self.assertEqual(self.audit_log(self.config, scope="other"), [])
        self.assertEqual(
            self.audit_log(dict(self.config, person="bob"), scope="private-scope"), []
        )
        with (
            self.assertRaises(RuntimeError),
            self.edit(self.config, audit=audit) as state,
        ):
            state["snapshot"]["number"] = -1
            raise RuntimeError("abort")
        self.assertEqual(
            len(self.audit_log(self.config, scope="private-scope", after=510)), 10
        )
        with self.edit(self.config) as state:
            self.assertEqual(state["snapshot"]["number"], 519)
        cipher = self.db.execute(
            "SELECT entry FROM intelligence_life_audit LIMIT 1"
        ).fetchone()[0]
        self.assertNotIn(b"feature-", cipher)
        self.assertNotIn(b"private-scope", cipher)

    def test_audit_tamper_detection(self):
        audit = {"scope": "scope", "feature": "test", "outcome": "ok"}
        for index in range(3):
            with self.edit(self.config, audit=audit) as state:
                state["snapshot"]["number"] = index
        original = self.db.execute(
            "SELECT entry FROM intelligence_life_audit WHERE sequence = 3"
        ).fetchone()[0]
        damaged = original[:-1] + bytes([original[-1] ^ 1])
        self.db.execute(
            "UPDATE intelligence_life_audit SET entry = %s WHERE sequence = 3",
            (damaged,),
        )
        with self.assertRaisesRegex(ValueError, "authentication"):
            self.audit_log(self.config, scope="scope")
        with (
            self.assertRaisesRegex(ValueError, "authentication"),
            self.edit(self.config, audit=audit) as state,
        ):
            state["snapshot"]["number"] = -1
        with self.edit(self.config) as state:
            self.assertEqual(state["snapshot"]["number"], 2)
        self.db.execute(
            "UPDATE intelligence_life_audit SET entry = %s WHERE sequence = 3",
            (original,),
        )
        self.db.execute("DELETE FROM intelligence_life_audit WHERE sequence = 2")
        with self.assertRaisesRegex(ValueError, "integrity"):
            self.audit_log(self.config, scope="scope")

    def test_invalid_person(self):
        for person in ("person:ada", "", "../ada", "a" * 65):
            with (
                self.subTest(person=person),
                self.assertRaises(ValueError),
                self.edit(dict(self.config, person=person)),
            ):
                pass
