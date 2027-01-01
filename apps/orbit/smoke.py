"""Exercise a fresh installation against a supplied disposable test database."""

import json
import os
import secrets
import subprocess
import sys
import tempfile
from pathlib import Path

import goals
import psycopg
from life import Personal


def verify():
    root = Path(__file__).resolve().parents[2]
    schema = "smoke_" + secrets.token_hex(10)
    dsn = os.environ["TEST_POSTGRES_DSN"]
    with (
        psycopg.connect(dsn, autocommit=True) as db,
        tempfile.TemporaryDirectory() as folder,
    ):
        db.execute(f"CREATE SCHEMA {schema}")
        try:
            os.environ.update(
                SMOKE_TOKEN=secrets.token_hex(32),
                SMOKE_KEY=secrets.token_hex(32),
                SMOKE_DB=psycopg.conninfo.make_conninfo(
                    dsn, options=f"-c search_path={schema}"
                ),
            )
            config = {
                "person": "smoke",
                "host": str(root / "bin/life_host"),
                "zone": "UTC",
                "key_env": "SMOKE_KEY",
                "token_env": "SMOKE_TOKEN",
                "postgres_env": "SMOKE_DB",
            }
            path = Path(folder) / "life.json"
            path.write_text(json.dumps(config))
            auth = "Bearer " + os.environ["SMOKE_TOKEN"]
            app = Personal(config, auth)
            for key, value in zip(
                "abc",
                [
                    "Alice | leads | Atlas",
                    "Atlas | owner | Ada",
                    "Ada | office | Seoul",
                ],
                strict=True,
            ):
                app.knowledge(
                    {"action": "remember", "key": key, "value": value, "expected": 0}
                )
            if (
                "Seoul"
                not in app.advanced({"action": "reason", "query": "Alice"})["answer"]
            ):
                raise RuntimeError("Missing path")
            goals.submit(app, "review", "review: Alice")
            for expected in (1, 0):
                output = subprocess.check_output(
                    [
                        sys.executable,
                        "-B",
                        str(Path(__file__).with_name("life_delivery.py")),
                        str(path),
                    ]
                )
                if json.loads(output)["processed"] != expected:
                    raise RuntimeError("Unexpected scheduler result")
            restored = Personal(config, auth)
            if (
                goals.status(restored, "review")["state"] != "completed"
                or not restored.advanced({"action": "index"})["cached"]
            ):
                raise RuntimeError("Recovery failed")
            print("PASS: three hops, scheduled goal, no duplicate, encrypted recovery")
        finally:
            db.execute(f"DROP SCHEMA {schema} CASCADE")


if __name__ == "__main__":
    verify()
