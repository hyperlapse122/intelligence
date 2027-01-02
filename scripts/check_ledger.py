"""Check the behavior ledger of Orbit. See apps/orbit/tests/README.md."""

import argparse
import re
import subprocess
import sys
import xml.etree.ElementTree as ElementTree
from pathlib import Path

LEDGER = "apps/orbit/tests/behaviors.tsv"
APPROVED = "apps/orbit/tests/approved-changes.md"
COLUMNS = "id source behavior security pr state runs_on note".split()
SECURITY = set(
    "none approval-pinning auth dedup encryption isolation offline-expiry revocation".split()
)
RUNS_ON = set(
    "vectors contract connector harness tooling web desktop apple android".split()
)


def parse(text: str) -> tuple[list[dict[str, str]], list[str]]:
    header, *lines = text.splitlines() or [""]
    if header.split("\t") != COLUMNS:
        return [], [f"The first line must hold the columns {' '.join(COLUMNS)}"]
    rows, errors = [], []
    for number, line in enumerate(lines, 2):
        cells = line.split("\t")
        if len(cells) == len(COLUMNS):
            rows.append(dict(zip(COLUMNS, cells)))
        else:
            errors.append(
                f"Line {number}: {len(cells)} columns instead of {len(COLUMNS)}"
            )
    return rows, errors


def test_names(state: str) -> list[str]:
    """Split `test:a test:b c` into `a` and `b c`. Return nothing for other states."""
    if not state.startswith("test:"):
        return []
    return [part.removeprefix("test:") for part in re.split(r" (?=test:)", state)]


def check_rows(rows: list[dict[str, str]], approved: set[str]) -> list[str]:
    errors, seen = [], set()
    for row in rows:
        name, state = row["id"], row["state"]
        if not re.fullmatch(r"[A-Z]{3}-\d{3}", name):
            errors.append(f"{name!r} is not an id like STU-001")
        if name in seen:
            errors.append(f"{name}: id is used twice")
        seen.add(name)
        if not row["source"] or not row["behavior"]:
            errors.append(f"{name}: source and behavior are required")
        if row["security"] not in SECURITY:
            errors.append(f"{name}: unknown security class {row['security']!r}")
        if not set(row["runs_on"].split(",")) <= RUNS_ON:
            errors.append(f"{name}: unknown place in runs_on {row['runs_on']!r}")
        for owner in row["pr"].split(","):
            if not re.fullmatch(r"0[1-9]|[12]\d|3[0-5]", owner):
                errors.append(f"{name}: owner PR {owner!r} is not between 01 and 35")
        if state.startswith("removed:"):
            if state.removeprefix("removed:") not in approved:
                errors.append(f"{name}: {state} names no item of {APPROVED}")
        elif state != "open" and not all(test_names(state) or [""]):
            errors.append(f"{name}: unknown state {state!r}")
    return errors


def check_base(rows: list[dict[str, str]], base: list[dict[str, str]]) -> list[str]:
    now = {row["id"]: row["state"] for row in rows}
    errors = []
    for row in base:
        name, before = row["id"], row["state"]
        if name not in now:
            errors.append(f"{name}: the row vanished, it was {before}")
        elif now[name] == "open" and before != "open":
            errors.append(f"{name}: the row is open again, it was {before}")
    return errors


def read_report(path: Path) -> tuple[set[str], set[str]]:
    """Return the names of passed and of failed tests."""
    passed: set[str] = set()
    failed: set[str] = set()
    if path.suffix == ".xml":
        for case in ElementTree.parse(path).iter("testcase"):
            name = "::".join(filter(None, (case.get("classname"), case.get("name"))))
            outcomes = {child.tag for child in case}
            if outcomes & {"failure", "error"}:
                failed.add(name)
            elif "skipped" not in outcomes:
                passed.add(name)
        return passed, failed
    binary = ""
    for line in path.read_text(encoding="utf-8").splitlines():
        if match := re.match(r"\s*Running .*\(.*?([^/\\]+)-[0-9a-f]{16}\S*\)$", line):
            binary = match[1]
        elif match := re.match(r"\s*Doc-tests (\S+)$", line):
            binary = match[1]
        elif match := re.match(
            r"test (.+?)(?: - should panic)? \.\.\. (ok|FAILED)$", line
        ):
            (passed if match[2] == "ok" else failed).add(f"{binary}::{match[1]}")
    return passed, failed


def check_reports(rows: list[dict[str, str]], reports: list[Path]) -> list[str]:
    errors = []
    passed: set[str] = set()
    failed: set[str] = set()
    for path in reports:
        try:
            good, bad = read_report(path)
        except (OSError, UnicodeDecodeError, ElementTree.ParseError) as error:
            errors.append(f"Cannot read report {path}: {error}")
            continue
        if not good:
            errors.append(f"Report {path} holds no passed test")
        passed |= good
        failed |= bad
    for row in rows:
        for name in test_names(row["state"]):
            if name in failed:
                errors.append(f"{row['id']}: test {name} failed")
            elif name not in passed:
                errors.append(f"{row['id']}: test {name} did not pass in any report")
    return errors


def base_ledger(root: Path, revision: str) -> str | None:
    def git(*args: str) -> str:
        return subprocess.run(
            ["git", "-C", str(root), *args],
            check=True,
            stdout=subprocess.PIPE,
            encoding="utf-8",
        ).stdout

    base = git("merge-base", "HEAD", revision).strip()
    if not git("ls-tree", "--name-only", base, "--", LEDGER):
        return None
    return git("show", f"{base}:{LEDGER}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "reports", nargs="*", type=Path, help="JUnit XML or saved cargo test output"
    )
    parser.add_argument(
        "--base", help="revision whose merge base with HEAD is compared"
    )
    parser.add_argument("--final", action="store_true", help="refuse open rows")
    parser.add_argument(
        "--root", type=Path, default=Path(__file__).resolve().parents[1]
    )
    args = parser.parse_args()

    rows, errors = parse((args.root / LEDGER).read_text(encoding="utf-8"))
    approved = set(
        re.findall(r"^\| ([AB]\d+) \|", (args.root / APPROVED).read_text("utf-8"), re.M)
    )
    errors += check_rows(rows, approved)
    if args.base:
        try:
            text = base_ledger(args.root, args.base)
        except subprocess.CalledProcessError:
            errors.append(f"Cannot read the merge base with {args.base}")
        else:
            if text is None:
                print(f"The merge base with {args.base} has no ledger yet")
            else:
                errors += check_base(rows, parse(text)[0])
    errors += check_reports(rows, args.reports)
    still_open = [row["id"] for row in rows if row["state"] == "open"]
    if args.final and still_open:
        errors.append(f"{len(still_open)} rows are open: {' '.join(still_open)}")
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"{len(rows)} behaviors, {len(still_open)} open")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
