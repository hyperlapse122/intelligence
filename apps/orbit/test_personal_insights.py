import json
import os
import secrets
import unittest
from datetime import UTC, datetime
from unittest.mock import patch

import psycopg

import personal_insights
import workspace_api
from life import Personal


@unittest.skipUnless(
    os.environ.get("TEST_POSTGRES_DSN") and os.environ.get("LIFE_HOST"),
    "requires PostgreSQL and Rust life_host",
)
class PersonalInsightsTests(unittest.TestCase):
    def setUp(self):
        dsn = os.environ["TEST_POSTGRES_DSN"]
        self.db = self.enterContext(psycopg.connect(dsn, autocommit=True))
        schema = "test_insights_" + secrets.token_hex(8)
        self.db.execute(f"CREATE SCHEMA {schema}")
        self.addCleanup(self.db.execute, f"DROP SCHEMA {schema} CASCADE")
        self.db.execute(f"SET search_path TO {schema}")
        self.enterContext(
            patch.dict(
                os.environ,
                {
                    "INSIGHTS_TEST_DB": psycopg.conninfo.make_conninfo(
                        dsn, options=f"-c search_path={schema}"
                    ),
                    "INSIGHTS_TEST_KEY": secrets.token_hex(32),
                    "INSIGHTS_TEST_TOKEN": secrets.token_hex(32),
                },
            )
        )
        self.config = {
            "person": "ada",
            "zone": "Asia/Seoul",
            "host": os.environ["LIFE_HOST"],
            "postgres_env": "INSIGHTS_TEST_DB",
            "key_env": "INSIGHTS_TEST_KEY",
            "token_env": "INSIGHTS_TEST_TOKEN",
            "teams": {"work": {"members": ["ada"]}},
            "permissions": {"ai": False, "recommend": False},
        }
        self.auth = "Bearer " + os.environ["INSIGHTS_TEST_TOKEN"]
        self.app = Personal(self.config, self.auth)

    def call(self, op, *, app=None, team=None, **fields):
        return personal_insights.dispatch(app or self.app, team, {"op": op, **fields})

    def save(self, kind, id_, **fields):
        return self.call("save", record={"kind": kind, "id": id_, **fields})

    def test_encrypted_records_and_access_scope(self):
        contact = self.save(
            "contact", "oma", name="A private name", relationship="family"
        )
        self.assertEqual(
            self.call("list", kind="contact", app=Personal(self.config, self.auth)),
            {"items": [contact]},
        )
        cipher = self.db.execute(
            "SELECT state FROM intelligence_life_state WHERE person = 'ada'"
        ).fetchone()[0]
        self.assertNotIn(b"A private name", cipher)
        self.assertEqual(
            self.call("list", app=Personal(dict(self.config, person="bob"), self.auth)),
            {"items": []},
        )
        with self.assertRaises(PermissionError):
            self.call("list", team="work")
        for feature in ("read", "local"):
            with self.subTest(feature=feature), self.assertRaises(PermissionError):
                self.call(
                    "list",
                    app=Personal(
                        dict(self.config, permissions={feature: False}), self.auth
                    ),
                )
        with self.assertRaises(PermissionError):
            self.call(
                "summary",
                app=Personal(
                    dict(self.config, permissions={"analyze": False}), self.auth
                ),
            )
        self.assertEqual(
            self.call("delete", kind="contact", id="oma"), {"deleted": True}
        )
        self.assertEqual(self.call("list"), {"items": []})

    def test_patterns_renewals_and_spending_windows(self):
        self.save("habit", "read", name="Read before bed")
        for number, day in enumerate(
            ("2027-03-04", "2027-03-10", "2027-03-11", "2027-03-11")
        ):
            self.save("habit_log", f"log-{number}", habit_id="read", date=day)
        for id_, amount, currency, day in (
            ("music", "0.10", "USD", "2027-03-11"),
            ("book", "0.20", "USD", "2027-03-11"),
            ("bus", 1400, "KRW", "2027-03-01"),
            ("past", 3000, "KRW", "2027-02-28"),
            ("future", 5000, "KRW", "2027-03-12"),
        ):
            self.save(
                "expense", id_, name=id_, amount=amount, currency=currency, date=day
            )
        self.save(
            "subscription",
            "paper",
            name="Newspaper",
            amount="9.00",
            currency="USD",
            cadence="monthly",
            next_date="2027-01-31",
        )
        summary = self.call("summary", date="2027-03-11")
        habit = summary["habits"][0]
        self.assertTrue(habit["completed_today"])
        self.assertEqual(habit["streak"], 2)
        self.assertEqual(habit["completed_last_7_days"], 2)
        self.assertEqual(habit["weekday_counts"], [0, 0, 1, 2, 0, 0, 0])
        self.assertEqual(summary["spending"], {"USD": "0.30", "KRW": "1400"})
        self.assertEqual(summary["subscriptions"][0]["renewal_date"], "2027-03-31")
        with self.assertRaises(ValueError):
            self.call("delete", kind="habit", id="read")

    def test_preview_health_formats_and_confirmed_replay(self):
        csv = '\ufeffdate,metric,value,unit,activity,minutes\r\n2026-02-01,"Mass, body",62.5,kg,,\r\n2026-02-01,,,,Walk,30'
        observation = {
            "resourceType": "Observation",
            "id": "weight.123",
            "effectiveDateTime": "2026-02-02T00:15:00+09:00",
            "code": {"coding": [{"display": "Weight"}]},
            "valueQuantity": {"value": 63, "code": "kg"},
        }
        bundle = {"resourceType": "Bundle", "entry": [{"resource": observation}]}

        def preview(text):
            return self.call("preview_health", text=text)["items"]

        with self.assertRaises(PermissionError):
            self.call("preview_health", team="work", text=csv)
        rows = preview(csv)
        self.assertEqual((rows[0]["metric"], rows[0]["value"]), ("Mass, body", 62.5))
        self.assertEqual((rows[1]["kind"], rows[1]["minutes"]), ("exercise", 30))
        measurements = preview(json.dumps(bundle))
        self.assertEqual(measurements, preview(json.dumps(observation)))
        self.assertEqual(measurements[0]["date"], "2026-02-02")
        self.assertEqual(preview(json.dumps(rows)), rows)
        self.assertEqual(self.call("list")["items"], [])
        self.call("import_health", records=rows + measurements)
        observation["valueQuantity"]["value"] = 64
        replacement = preview(csv) + preview(json.dumps(bundle))
        with self.assertRaises(FileExistsError):
            self.call("import_health", records=replacement)
        reviewed = self.call("preview_health", records=replacement)
        self.call("import_health", records=replacement, version=reviewed["version"])
        saved = self.call("list")["items"]
        self.assertEqual(len(saved), 3)
        self.assertIn(dict(measurements[0], value=64), saved)

    def test_bundle_identity_survives_separate_imports_and_updates(self):
        def entry(host, value):
            return {
                "fullUrl": f"https://{host}.invalid/fhir/Observation/weight",
                "resource": {
                    "resourceType": "Observation",
                    "id": "weight",
                    "code": {"text": "Weight"},
                    "effectiveDateTime": "2027-01-01",
                    "valueQuantity": {"value": value, "unit": "kg"},
                },
            }

        def preview(*entries):
            text = json.dumps({"resourceType": "Bundle", "entry": entries})
            return self.call("preview_health", text=text)

        a, b = entry("one", 60), entry("two", 61)
        pair = preview(a, b)["items"]
        self.assertNotEqual(pair[0]["id"], pair[1]["id"])
        self.assertNotIn(".invalid", json.dumps(pair))
        for source in (a, b):
            row = preview(source)
            self.assertEqual(row["existing"], [False])
            self.call("import_health", records=row["items"], version=row["version"])
        update = preview(entry("one", 62))
        self.assertEqual(update["existing"], [True])
        self.call("import_health", records=update["items"], version=update["version"])
        saved = self.call("list", kind="health")["items"]
        self.assertEqual(sorted(r["value"] for r in saved), [61, 62])
        for invalid in ("", 123, "relative/path", "urn:bad name"):
            with self.assertRaises(ValueError):
                preview(a | {"fullUrl": invalid})
        with self.assertRaises(ValueError):
            preview(a, a)

    def test_manual_noop_keeps_other_device_preview_current(self):
        row = self.save(
            "health", "a", date="2027-01-02", metric="weight", unit="kg", value=60.0
        )
        preview = self.call("preview_health", records=[dict(row, value=61)])
        browser = dict(row, value=60)
        self.call("save", record=browser, expected=browser, generation=0)
        result = self.call(
            "import_health", records=preview["items"], version=preview["version"]
        )
        self.assertEqual(result["items"], preview["items"])

    def test_integral_noop_preserves_preview_after_browser_round_trip(self):
        self.save(
            "health", "a", date="2027-01-02", metric="weight", unit="kg", value=60.0
        )
        text = "id,date,metric,unit,value\na,2027-01-02,weight,kg,60.0\n"
        preview = self.call("preview_health", text=text)
        records = [dict(preview["items"][0], value=60)]
        for _ in range(2):
            self.call("import_health", records=records, version=preview["version"])
        self.assertEqual(self.call("preview_health", text=text), preview)

    def test_initial_import_replay_after_receipt_upgrade(self):
        item = {
            "id": "old",
            "kind": "health",
            "metric": "weight",
            "value": 61,
            "unit": "kg",
            "date": "2027-01-01",
        }
        preview = self.call("preview_health", records=[item])
        args = {"records": preview["items"], "version": preview["version"]}
        expected = self.call("import_health", **args)
        with self.app.edit("test") as state:
            del state["health_import_receipts"]
        self.assertEqual(self.call("import_health", **args), expected)
        with self.assertRaises(FileExistsError):
            self.call("import_health", records=[item], version="a" * 64)
        with self.app.edit("test") as state:
            self.assertNotIn("health_import_receipts", state)

    def test_overlapping_import_preserves_accepted_batch_receipt(self):
        a = dict(
            kind="health",
            id="a",
            date="2027-01-02",
            metric="Weight",
            unit="kg",
            value=60,
        )
        b = dict(a, id="b", value=61)
        c = dict(a, id="c", value=62)

        def confirm(preview):
            return self.call(
                "import_health", records=preview["items"], version=preview["version"]
            )

        original = self.call("preview_health", records=[a, b])
        saved = confirm(original)
        for batch in ([a], [a, b], [a, c]):
            overlap = self.call("preview_health", records=batch)
            self.assertEqual(confirm(overlap)["items"], batch)
            self.assertEqual(confirm(original), saved)
            self.assertEqual(confirm(overlap)["items"], batch)
        self.call("delete", kind="health", id="a", expected=a)
        confirm(self.call("preview_health", records=[a]))
        with self.assertRaises(FileExistsError):
            confirm(original)
        with self.assertRaises(FileExistsError):
            confirm(overlap)

    def test_health_preview_binds_proposed_values(self):
        row = self.save(
            "health", "weight", date="2026-07-01", metric="Weight", value=60, unit="kg"
        )
        change = row | {"value": 61.0}
        preview = self.call("preview_health", records=[change])
        with self.assertRaises(FileExistsError):
            self.call(
                "import_health",
                records=[row | {"value": 62}],
                version=preview["version"],
            )
        self.assertEqual(self.call("list")["items"], [row])
        for _ in range(2):
            saved = self.call(
                "import_health",
                records=[row | {"value": 61}],
                version=preview["version"],
            )
            self.assertEqual(saved["items"], [change])

    def test_legacy_bundle_reconciliation(self):
        for key in ("link", "separate", "concurrent", "date-only"):
            source = {
                "resourceType": "Observation",
                "id": key,
                "effectiveDateTime": "2027-01-01",
                "code": {"text": "Weight"},
                "valueQuantity": {"value": 60, "unit": "kg"},
            }
            old = self.call("preview_health", text=json.dumps(source))["items"][0]
            self.call("import_health", records=[old])
            if key == "date-only":
                source["effectiveDateTime"] += "T08:14:23+09:00"
            entry = {
                "fullUrl": f"https://one.invalid/Observation/{key}",
                "resource": source,
            }
            text = json.dumps({"resourceType": "Bundle", "entry": [entry]})
            review = self.call("preview_health", text=text)
            self.assertEqual(review["existing"], [True])
            self.assertEqual(review["items"][0]["legacy_id"], old["id"])
            args = {
                "records": review["items"],
                "version": review["version"],
                "keep_separate": key == "separate",
            }
            if key == "concurrent":
                self.call("save", record=old | {"value": 61}, expected=old)
                with self.assertRaises(FileExistsError):
                    self.call("import_health", **args)
                self.assertEqual(
                    self.call("preview_health", text=text)["existing"], [False]
                )
                continue
            saved = self.call("import_health", **args)
            self.assertEqual(saved, self.call("import_health", **args))
            with self.assertRaises(FileExistsError):
                self.call(
                    "import_health",
                    **(args | {"keep_separate": not args["keep_separate"]}),
                )
            if key == "date-only":
                self.assertEqual(
                    saved["items"][0]["measured_at"], source["effectiveDateTime"]
                )
            self.assertNotIn("legacy_id", saved["items"][0])
            rows = self.call("list", kind="health")["items"]
            self.assertEqual(old in rows, key == "separate")
            self.assertEqual(
                self.call("preview_health", text=text)["items"], saved["items"]
            )
        self.assertEqual(len(self.call("list", kind="health")["items"]), 5)

    def test_preview_rejects_invalid_batches(self):
        for text in (
            "date,metric,value,unit\n2026-01-01,Weight,60,kg\n2026-01-02,Weight,nan,kg",
            "date,activity,minutes\n2026-01-01,Walk,20\n2026-01-01,Walk,20",
            '{"resourceType":"Bundle","entry":[{"resource":{"resourceType":"Patient"}}]}',
            '{"resourceType":"Observation","code":{},"valueQuantity":[]}',
        ):
            with self.subTest(text=text), self.assertRaises(ValueError):
                self.call("preview_health", text=text)
        self.assertEqual(self.call("list")["items"], [])

    def test_health_import_validation_replay_and_summary(self):
        health = {
            "kind": "health",
            "id": "step-1",
            "date": "2027-03-09",
            "metric": "steps",
            "value": 2000,
            "unit": "steps",
        }
        exercise = {
            "kind": "exercise",
            "id": "walk-1",
            "date": "2027-03-11",
            "activity": "Walk",
            "minutes": 40,
        }
        with self.assertRaises(ValueError):
            self.call("import_health", records=[exercise, dict(health, value="2000")])
        self.assertEqual(self.call("list"), {"items": []})
        latest = dict(health, id="step-2", date="2027-03-11", value=3000)
        for _ in range(2):
            self.call("import_health", records=[health, exercise, latest])
        self.assertEqual(self.call("list", kind="exercise"), {"items": [exercise]})
        self.assertEqual(self.call("list", kind="health"), {"items": [health, latest]})
        summary = self.call("summary", date="2027-03-11")
        self.assertEqual(summary["health"], [latest])
        self.assertEqual(summary["exercise"], {"sessions": [exercise], "minutes": 40})
        self.assertEqual(
            self.call("summary", date="2027-03-18")["exercise"]["minutes"], 0
        )

    def test_travel_plan_stages_exact_goal_action_until_life_approval(self):
        self.save(
            "trip",
            "nyc",
            location="New York",
            zone="America/New_York",
            start_date="2027-03-12",
            end_date="2027-03-16",
        )
        with self.assertRaises(ValueError):
            self.save(
                "trip",
                "other",
                location="Toronto",
                zone="America/Toronto",
                start_date="2027-03-16",
                end_date="2027-03-18",
            )
        self.save(
            "goal",
            "language",
            name="Learn French",
            action="Practice French",
            target_date="2027-12-31",
        )
        day = "2027-03-14"
        with self.assertRaises(ValueError):
            self.call("plan", goal_id="language", date=day, time="02:30")
        fields = {
            "goal_id": "language",
            "date": day,
            "time": "09:00",
            "operation": "french",
        }
        plan = self.call("plan", **fields)
        start = int(datetime(2027, 3, 14, 13, tzinfo=UTC).timestamp())
        change = {
            "Create": {
                "title": "Practice French",
                "start": start,
                "end": start + 1800,
                "repeat": "Once",
                "zone": "America/New_York",
            }
        }
        self.assertEqual(plan["change"], change)
        self.assertEqual(plan["location"], "New York")
        self.assertEqual(self.call("plan", **fields), plan)
        with self.assertRaises(ValueError):
            self.call("plan", **dict(fields, minutes=60))
        pending = self.app.pending()["local"]
        self.assertEqual(pending, {"french": change})
        approval = {
            "action": "decide",
            "team": None,
            "kind": "local",
            "id": "french",
            "expected": change,
            "approve": True,
        }
        with patch("life.time.time", return_value=start):
            self.assertEqual(self.app.report()["agenda"], [])
            workspace_api.dispatch(self.app, approval)
            self.assertEqual(self.app.report()["agenda"][0]["title"], "Practice French")
        self.assertTrue(plan.pop("pending"))
        self.assertEqual(self.call("plan", **fields), {**plan, "pending": False})
        self.assertEqual(self.app.pending()["local"], {})
        self.assertEqual(self.call("summary", date=day)["plans"], [plan])

    def test_preview_conflict_and_idempotent_retry(self):
        csv = "id,date,metric,value,unit\nx,2026-01-01,Weight,60,kg"
        preview = self.call("preview_health", text=csv)
        self.assertEqual(preview["existing"], [False])
        self.save(
            "health", "x", date="2026-01-02", metric="Pulse", value=78, unit="bpm"
        )
        for args in ({}, {"version": preview["version"]}):
            with self.assertRaises(FileExistsError):
                self.call("import_health", records=preview["items"], **args)
        reviewed = self.call("preview_health", text=csv)
        self.assertEqual(reviewed["existing"], [True])
        for _ in range(2):
            self.call(
                "import_health", records=reviewed["items"], version=reviewed["version"]
            )
        self.assertEqual(self.call("list")["items"], preview["items"])

    def test_observation_identity_and_offset(self):
        def preview(number, offset):
            obs = {
                "resourceType": "Observation",
                "status": "final",
                "effectiveDateTime": "2026-01-03T00:15:00" + offset,
                "code": {"text": "Weight"},
                "valueQuantity": {"value": number, "unit": "kg"},
            }
            return self.call("preview_health", text=json.dumps(obs))["items"][0]

        self.assertEqual(preview(60, "+09:00"), preview(60.0, "+09:00"))
        for offset in ("+00:99", "-14:01", "+15:00"):
            with self.assertRaises(ValueError):
                preview(60, offset)

    def test_competing_record_edits_and_lost_receipt(self):
        original = self.save(
            "health",
            "mass",
            date="2027-01-02",
            metric="weight",
            value=60,
            unit="kg",
            measured_at="2027-01-02T18:00:00Z",
        )
        updated = {**original, "value": 61}
        for _ in range(2):
            self.assertEqual(
                self.call("save", record=updated, expected=original), updated
            )
        for expected in (original, None):
            with self.assertRaises(FileExistsError):
                self.call("save", record={**original, "value": 62}, expected=expected)
        self.assertEqual(self.call("list", kind="health")["items"], [updated])
        self.call("delete", kind="health", id="mass", expected=updated, generation=1)
        with self.assertRaises(FileExistsError):
            self.call("save", record=original, expected=updated)

    def test_stale_removal(self):
        first = self.save("habit", "walk", name="Walk")
        latest = self.save("habit", "walk", name="Walk outside")
        with self.assertRaises(FileExistsError):
            self.call("delete", kind="habit", id="walk", expected=first)
        self.assertEqual(self.call("list")["items"], [latest])
        self.assertTrue(
            self.call("delete", kind="habit", id="walk", expected=latest, generation=1)[
                "deleted"
            ]
        )

    def test_measurement_order_preserves_fractional_seconds_across_offsets(self):
        day = "2027-01-01"
        for key, stamp, value in (
            ("z", "12:00:00.1234561+09:00", 60),
            ("a", "03:00:00.1234569Z", 61),
        ):
            self.save(
                "health",
                key,
                date=day,
                metric="Weight",
                unit="kg",
                value=value,
                measured_at=day + "T" + stamp,
            )
        self.assertEqual(self.call("summary", date=day)["health"][0]["value"], 61)

    def test_latest_measurement_uses_time_not_resource_id(self):
        for key, time, value in [("2", "18:00:00Z", 18), ("1", "19:00:00+09:00", 10)]:
            source = {
                "resourceType": "Observation",
                "id": key,
                "effectiveDateTime": "2026-01-02T" + time,
                "code": {"text": "Weight"},
                "valueQuantity": {"value": value, "unit": "kg"},
            }
            preview = self.call("preview_health", text=json.dumps(source))
            self.call(
                "import_health", records=preview["items"], version=preview["version"]
            )
        self.assertEqual(
            self.call("summary", date="2026-01-02")["health"][0]["value"], 18
        )

    def test_healthkit_edit_and_deletion_fence_retries(self):
        item = {
            "kind": "health",
            "id": "hk_1",
            "date": "2027-01-02",
            "metric": "weight",
            "unit": "kg",
            "value": 65,
        }
        batch = self.call("preview_health", records=[item])
        self.call("import_health", records=[item], version=batch["version"])
        unused = self.call("preview_health", records=[item])
        edited = self.call("save", record={**item, "value": 66}, expected=item)
        with self.assertRaises(FileExistsError):
            self.call("import_health", records=[item])
        self.call("delete", kind="health", id=item["id"], expected=edited, generation=1)
        with self.assertRaises(FileExistsError):
            self.call("import_health", records=[item], version=batch["version"])
        self.assertEqual(self.call("list")["items"], [])

        restore = self.call("preview_health", records=[item])
        self.assertTrue(
            self.call(
                "delete", kind="health", id=item["id"], expected=edited, generation=1
            )["deleted"]
        )
        restored = self.call(
            "import_health", records=[item], version=restore["version"]
        )
        for stale in (unused, batch):
            with self.assertRaises(FileExistsError):
                self.call("import_health", records=[item], version=stale["version"])
        self.assertEqual(
            self.call("import_health", records=[item], version=restore["version"]),
            restored,
        )
        with self.assertRaises(FileExistsError):
            self.call(
                "delete", kind="health", id=item["id"], expected=edited, generation=1
            )
        self.assertEqual(self.call("list")["items"], [item])

    def test_reproposal_after_rejection_and_retry(self):
        self.save("goal", "learn", name="French", action="Lesson")
        args = {"goal_id": "learn", "date": "2027-03-12", "time": "12:00"}
        first = self.call("plan", operation="first", **args)
        self.assertTrue(first["pending"])
        self.assertEqual(self.call("plan", operation="duplicate", **args), first)
        workspace_api.dispatch(
            self.app,
            {
                "action": "decide",
                "team": None,
                "kind": "local",
                "id": "first",
                "expected": first["change"],
                "approve": False,
            },
        )
        self.save("goal", "learn", name="French", action="Vocabulary")
        self.assertFalse(self.call("plan", operation="first", **args)["pending"])
        self.assertFalse(self.call("plan", operation="duplicate", **args)["pending"])
        second = self.call("plan", operation="second", **args)
        self.assertTrue(second["pending"])
        self.assertEqual(second["change"]["Create"]["title"], "Vocabulary")
        self.assertEqual(self.app.pending()["local"], {"second": second["change"]})

    def test_delayed_create_cannot_restore_deleted_record(self):
        item = {"kind": "habit", "id": "new", "name": "Walk"}
        self.call("save", record=item, expected=None)
        other = Personal(self.config, self.auth)
        self.call("delete", app=other, kind="habit", id="new", expected=item)
        with self.assertRaises(FileExistsError):
            self.call("save", record=item, expected=None)
        self.assertEqual(self.call("list")["items"], [])
        self.save("habit", "replacement", name="Walk")
        self.assertEqual(self.call("list")["items"][0]["id"], "replacement")
