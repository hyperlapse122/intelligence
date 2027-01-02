import os
import secrets
import unittest
from unittest.mock import patch


@unittest.skipUnless(os.environ.get("TEST_POSTGRES_DSN"), "requires TEST_POSTGRES_DSN")
class PostgresStoreTests(unittest.TestCase):
    def setUp(self):
        import psycopg
        from postgres_store import writer

        self.writer = writer
        schema = "test_store_" + secrets.token_hex(12)
        dsn = os.environ["TEST_POSTGRES_DSN"]
        self.db = self.enterContext(psycopg.connect(dsn, autocommit=True))
        self.db.execute(f"CREATE SCHEMA {schema}")
        self.addCleanup(self.db.execute, f"DROP SCHEMA {schema} CASCADE")
        self.db.execute(f"SET search_path TO {schema}")
        self.enterContext(
            patch.dict(
                os.environ,
                {
                    "STORE_DSN": psycopg.conninfo.make_conninfo(
                        dsn, options=f"-c search_path={schema}"
                    ),
                    "STORE_KEY": secrets.token_hex(32),
                },
            )
        )
        self.config = {
            "source": schema,
            "postgres_env": "STORE_DSN",
            "key_env": "STORE_KEY",
        }
        self.payload = {
            "source": schema,
            "owner": "team:private",
            "identity": "private-account",
            "expires": 1234,
            "generation": 1,
            "cursor": "private-position",
            "items": {
                i: {
                    "id": i,
                    "title": "private-title",
                    "text": "private-body",
                    "citation": i,
                }
                for i in ("private-a", "private-b")
            },
            "readers": {"private-a": ["private-person"], "private-b": []},
        }

    def records(self):
        return self.db.execute(
            "SELECT token, record, xmin::text FROM intelligence_items ORDER BY token"
        ).fetchall()

    def test_lock_survives_commit_and_other_sources_can_write(self):
        with self.writer(self.config) as store:
            self.assertIsNone(store.load())
            store.save(self.payload)
            with (
                self.assertRaisesRegex(RuntimeError, "already has a writer"),
                self.writer(self.config),
            ):
                self.fail("competing writer entered")
            with self.writer(
                dict(self.config, source=self.config["source"] + "2")
            ) as other:
                self.assertIsNone(other.load())
        with self.writer(self.config) as store:
            self.assertEqual(store.load(), self.payload)

    def test_cursor_acl_and_deletion(self):
        with self.writer(self.config) as store:
            store.save(self.payload)
            before = self.records()
            head = self.db.execute(
                "SELECT metadata FROM intelligence_sources"
            ).fetchone()[0]
            self.assertNotIn(b"private-", head)
            self.assertEqual(len(before), 2)
            for token, record, _ in before:
                self.assertNotIn(b"private-", token + record)
            self.payload.update(cursor="next", expires=2345)
            store.save(self.payload)
            self.assertEqual(self.records(), before)
            self.assertEqual(store.load(), self.payload)
            self.payload["readers"]["private-a"].clear()
            self.payload["generation"] += 1
            store.save(self.payload)
            after = self.records()
            self.assertEqual([r[0] for r in before], [r[0] for r in after])
            self.assertEqual(len(set(before) & set(after)), 1)
            self.assertEqual(store.load(), self.payload)
            self.payload["items"].pop("private-b")
            self.payload["readers"].pop("private-b")
            self.payload["generation"] += 1
            store.save(self.payload)
            self.assertEqual(len(self.records()), 1)
        with self.writer(self.config) as store:
            self.assertEqual(store.load(), self.payload)

    def test_failed_write_rolls_back_cursor_deletion_and_acl(self):
        import psycopg

        with self.writer(self.config) as store:
            store.save(self.payload)
            self.db.execute(
                "ALTER TABLE intelligence_items ADD CHECK (false) NOT VALID"
            )
            changed = dict(
                self.payload,
                cursor="next",
                generation=2,
                items={"private-a": self.payload["items"]["private-a"]},
                readers={"private-a": []},
            )
            with self.assertRaises(psycopg.errors.CheckViolation):
                store.save(changed)
            self.assertEqual(store.load(), self.payload)

    def test_rejects_replay_of_a_valid_older_record(self):
        with self.writer(self.config) as store:
            store.save(self.payload)
            before = self.records()
            self.payload["items"]["private-a"]["text"] = "revised"
            self.payload["generation"] += 1
            store.save(self.payload)
            self.assertEqual(store.load(), self.payload)
            ((token, old, _),) = set(before) - set(self.records())
            self.db.execute(
                "UPDATE intelligence_items SET record = %s WHERE token = %s",
                (old, token),
            )
            with self.assertRaisesRegex(ValueError, "Inconsistent"):
                store.load()

    def test_rejects_missing_or_substituted_rows(self):
        with self.writer(self.config) as store:
            store.save(self.payload)
            (token, original, _), (_, replacement, _) = self.records()
            update = "UPDATE intelligence_items SET record = %s WHERE token = %s"
            self.db.execute(update, (replacement, token))
            with self.assertRaisesRegex(ValueError, "authentication"):
                store.load()
            self.db.execute(update, (original, token))
            self.db.execute("DELETE FROM intelligence_items WHERE token = %s", (token,))
            with self.assertRaisesRegex(ValueError, "Inconsistent"):
                store.load()

    def test_drive_cursor_survives_publication_failure_and_acl_only_change(self):
        import tempfile
        from pathlib import Path
        from urllib.parse import parse_qs, urlsplit

        import drive
        import sync
        from sealed import read_feed

        path = Path(self.enterContext(tempfile.TemporaryDirectory())) / "private.feed"
        config = dict(
            self.config,
            owner="team:work",
            adapter="drive",
            account="test",
            drive_id="shared",
            interval=60,
            incremental=True,
            principals={"user": "ada"},
        )
        permissions = [{"type": "user", "role": "reader", "id": "user"}]
        pages = [
            ("changes/startPageToken", None, {"startPageToken": "first"}),
            (
                "files",
                None,
                {
                    "files": [
                        {"id": "doc", "name": "private-name", "mimeType": "text/plain"}
                    ]
                },
            ),
            ("files/doc", None, b"private-body"),
            ("files/doc/permissions", None, {"permissions": permissions}),
            ("changes", "first", {"changes": [], "newStartPageToken": "second"}),
            ("files/doc/permissions", None, {"permissions": []}),
            ("changes", "second", {"changes": [], "newStartPageToken": "third"}),
            ("files/doc/permissions", None, {"permissions": []}),
            (
                "changes",
                "third",
                {
                    "changes": [
                        {"changeType": "file", "fileId": "doc", "removed": True}
                    ],
                    "newStartPageToken": "fourth",
                },
            ),
        ]

        def get(url, **kwargs):
            endpoint, cursor, result = pages.pop(0)
            parts = urlsplit(url)
            self.assertEqual(parts.path, "/drive/v3/" + endpoint)
            self.assertEqual(parse_qs(parts.query).get("pageToken", [None])[0], cursor)
            return result

        with patch.object(sync, "authorized_client", return_value=get):
            sync.refresh(config, path, drive)
            self.assertNotIn(b"private-body", path.read_bytes())
            self.assertEqual(read_feed(config, path)["readers"], {"doc": ["ada"]})
            with (
                patch.object(sync, "write", side_effect=OSError),
                self.assertRaises(OSError),
            ):
                sync.refresh(config, path, drive)
            sync.refresh(config, path, drive)
            state = read_feed(config, path)
            self.assertEqual((state["generation"], state["readers"]), (2, {"doc": []}))
            sync.refresh(config, path, drive)
            self.assertEqual(read_feed(config, path)["items"], {})
        self.assertEqual(pages, [])
