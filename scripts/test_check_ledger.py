import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

CHECK = Path(__file__).with_name("check_ledger.py")
LEDGER = "apps/orbit/tests/behaviors.tsv"
HEADER = "id\tsource\tbehavior\tsecurity\tpr\tstate\truns_on\tnote"
CARGO = """\
     Running unittests src/lib.rs (target/debug/deps/orbit_rules-0123456789abcdef)

running 4 tests
test merge::same_line_asks ... ok
test merge::empty - should panic ... ok
test merge::later ... ignored, needs PR 17
test merge::broken ... FAILED

   Doc-tests orbit_types
test src/lib.rs - id (line 3) ... ok
"""
JUNIT = """\
<testsuites><testsuite name="s">
<testcase classname="app.DraftTest" name="keeps the draft"/>
<testcase classname="app.DraftTest" name="off"><skipped/></testcase>
<testcase classname="app.DraftTest" name="bad"><failure message="x"/></testcase>
</testsuite></testsuites>
"""


def row(name, state="open", pr="17", security="none", runs_on="vectors"):
    return "\t".join((name, "t.py::t", "It works.", security, pr, state, runs_on, ""))


class LedgerTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        (self.root / LEDGER).parent.mkdir(parents=True)
        (self.root / "apps/orbit/tests/approved-changes.md").write_text(
            "| Item | Feature |\n| --- | --- |\n| A1 | Pairing |\n| B2 | Erasure |\n"
        )

    def write(self, *rows):
        (self.root / LEDGER).write_text("\n".join((HEADER, *rows)) + "\n")

    def report(self, name, text):
        (self.root / name).write_text(text)
        return str(self.root / name)

    def check(self, *args):
        return subprocess.run(
            [sys.executable, "-B", str(CHECK), "--root", str(self.root), *args],
            capture_output=True,
            text=True,
        )

    def assert_passes(self, *args):
        result = self.check(*args)
        self.assertEqual((result.returncode, result.stderr), (0, ""))

    def assert_fails(self, message, *args):
        result = self.check(*args)
        self.assertEqual(result.returncode, 1)
        self.assertIn(message, result.stderr)

    def git(self, *args):
        # The settings of the machine, such as hooks and signing, must not matter.
        subprocess.run(
            ["git", "-C", str(self.root), "-c", "user.name=t", "-c", "user.email=t"]
            + list(args),
            check=True,
            stdout=subprocess.DEVNULL,
            env={
                **os.environ,
                "GIT_CONFIG_GLOBAL": os.devnull,
                "GIT_CONFIG_NOSYSTEM": "1",
            },
        )

    def commit(self, *rows):
        self.write(*rows)
        self.git("add", "-A")
        self.git("commit", "-qm", "ledger")

    def test_valid_rows_pass(self):
        self.write(row("ABC-001", pr="01,35"), row("ABC-002", "removed:A1"))
        self.assert_passes()

    def test_invalid_rows_are_refused(self):
        for bad, message in (
            (row("ABC-001"), "ABC-001: id is used twice"),
            (row("abc"), "'abc' is not an id"),
            (row("ABC-002", "done"), "ABC-002: unknown state 'done'"),
            (row("ABC-002", "test:"), "ABC-002: unknown state 'test:'"),
            (row("ABC-002", "removed:A2"), "removed:A2 names no item"),
            (row("ABC-002", pr="36"), "owner PR '36' is not between 01 and 35"),
            (row("ABC-002", pr="17,00"), "owner PR '00' is not between 01 and 35"),
            (row("ABC-002", pr=""), "owner PR '' is not between 01 and 35"),
            (row("ABC-002", security="high"), "unknown security class 'high'"),
            (row("ABC-002", runs_on="moon"), "unknown place in runs_on 'moon'"),
            ("ABC-002\tonly", "Line 3: 2 columns instead of 8"),
        ):
            with self.subTest(row=bad):
                self.write(row("ABC-001"), bad)
                self.assert_fails(message)

    def test_rows_of_the_merge_base_cannot_vanish_or_reopen(self):
        self.git("init", "-q", "-b", "main")
        closed = row("ABC-002", "removed:A1")
        self.commit(row("ABC-001"), closed)
        self.git("switch", "-qc", "work")

        self.commit(row("ABC-001", "removed:B2"), closed, row("ABC-003"))
        self.assert_passes("--base", "main")
        self.write(row("ABC-001"), row("ABC-002"))
        self.assert_fails(
            "ABC-002: the row is open again, it was removed:A1", "--base", "main"
        )
        self.write(row("ABC-001"))
        self.assert_fails("ABC-002: the row vanished", "--base", "main")
        self.write(closed)
        self.assert_fails("ABC-001: the row vanished", "--base", "main")

        # A row that main closed later is not reopened by this branch.
        self.write(row("ABC-001"), closed)
        self.git("commit", "-qam", "reopen own row")
        self.git("switch", "-q", "main")
        self.commit(row("ABC-001", "removed:A1"), closed)
        self.git("switch", "-q", "work")
        self.assert_passes("--base", "main")
        self.assert_fails("Cannot read the merge base with gone", "--base", "gone")

    def test_named_tests_must_have_passed(self):
        cargo = self.report("cargo.txt", CARGO)
        junit = self.report("junit.xml", JUNIT)
        for name in (
            "orbit_rules::merge::same_line_asks",
            "orbit_rules::merge::empty",
            "orbit_types::src/lib.rs - id (line 3)",
            "app.DraftTest::keeps the draft",
            "orbit_rules::merge::empty test:app.DraftTest::keeps the draft",
        ):
            with self.subTest(passed=name):
                self.write(row("ABC-001", f"test:{name}"))
                self.assert_passes(cargo, junit)
        for name, message in (
            ("orbit_rules::merge::later", "did not pass in any report"),
            ("orbit_rules::merge::renamed", "did not pass in any report"),
            ("merge::same_line_asks", "did not pass in any report"),
            ("app.DraftTest::off", "did not pass in any report"),
            ("orbit_rules::merge::broken", "failed"),
            ("app.DraftTest::bad", "failed"),
            ("orbit_rules::merge::empty test:gone", "test gone did not pass"),
        ):
            with self.subTest(refused=name):
                self.write(row("ABC-001", f"test:{name}"))
                self.assert_fails(message, cargo, junit)
        self.write(row("ABC-001", "test:orbit_rules::merge::empty"))
        self.assert_fails("did not pass in any report")

    def test_report_without_a_passed_test_is_refused(self):
        self.write(row("ABC-001"))
        for name, text in (
            ("empty.txt", "running 0 tests\n"),
            ("empty.xml", "<testsuite/>"),
        ):
            with self.subTest(report=name):
                self.assert_fails("holds no passed test", self.report(name, text))
        self.assert_fails("Cannot read report", self.report("bad.xml", "<testsuite>"))

    def test_final_refuses_open_rows(self):
        self.write(row("ABC-001", "removed:A1"))
        self.assert_passes("--final")
        self.write(row("ABC-001", "removed:A1"), row("ABC-002"))
        self.assert_fails("1 rows are open: ABC-002", "--final")


if __name__ == "__main__":
    unittest.main()
