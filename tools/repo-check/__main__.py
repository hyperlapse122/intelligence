"""Check who uses what in this repository, and prepare the CI jobs of its apps.

Examples:
  python3 tools/repo-check check                 every check that runs on Linux
  python3 tools/repo-check check rust kotlin     some checks
  python3 tools/repo-check check swift           on a Mac with Xcode and XcodeGen
  python3 tools/repo-check jobs                  the CI matrix of all apps, as JSON
  python3 tools/repo-check filter apps/orbit /tmp/orbit
                                                 a copy of what one app may use
"""

from __future__ import annotations

import argparse
import json
import sys
from importlib import import_module
from pathlib import Path

from owners import Repository

ON_LINUX = ("paths", "apps", "files", "rust", "typescript", "kotlin", "dotnet")


def main() -> int:
    parser = argparse.ArgumentParser(
        prog="repo-check",
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument(
        "--root", type=Path, default=Path(__file__).resolve().parents[2]
    )
    commands = parser.add_subparsers(dest="command", required=True)
    check = commands.add_parser("check", help="report every violation")
    check.add_argument(
        "names", nargs="*", metavar="name", help=", ".join((*ON_LINUX, "swift"))
    )
    commands.add_parser("jobs", help="print the CI matrix")
    copy = commands.add_parser("filter", help="copy the allowed inputs of one owner")
    copy.add_argument("owner", help="harness, platform, or the folder of an app")
    copy.add_argument("destination", type=Path, help="new folder")
    copy.add_argument(
        "--rust",
        action="store_true",
        help="also reduce Cargo.lock offline, after `cargo fetch --locked` in this checkout",
    )
    args = parser.parse_args()

    if args.command == "check":
        if unknown := set(args.names) - {*ON_LINUX, "swift"}:
            parser.error(f"unknown check {', '.join(sorted(unknown))}")
    repo = Repository(args.root)
    if args.command == "check":
        for name in args.names or ON_LINUX:
            import_module(name).check(repo)
    elif args.command == "jobs":
        print(json.dumps({"include": import_module("apps").jobs(repo)}))
    else:
        import_module("filter").copy(repo, args.owner, args.destination, args.rust)
    if repo.errors:
        print("\n".join(repo.errors), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
