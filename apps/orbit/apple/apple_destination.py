"""Select a simulator eligible for the package scheme on a hosted macOS runner.

Usage: apple_destination.py <file>, which then holds the choice as shell exports.
"""

import os
import re
import shlex
import subprocess
import sys
from pathlib import Path


def simulator(output):
    available = False
    candidates = []
    for line in output.splitlines():
        if line.strip().startswith(
            ("Available destinations for ", "Destinations compatible with ")
        ):
            available = True
        elif line.strip().startswith(
            ("Ineligible destinations for ", "Destinations incompatible with ")
        ):
            break
        elif available:
            fields = dict(re.findall(r"(\w+)\s*:\s*([^,}]+)", line))
            device = fields.get("id", "").strip()
            if (
                fields.get("platform", "").strip() == "iOS Simulator"
                and "error" not in fields
                and re.fullmatch(
                    r"[\da-fA-F]{8}(?:-[\da-fA-F]{4}){3}-[\da-fA-F]{12}", device
                )
            ):
                candidates.append((fields.get("name", "").startswith("iPhone"), device))
    return max(candidates)[1] if candidates else None


def developer_dirs():
    yield Path(
        subprocess.check_output(["xcode-select", "-p"], text=True).strip()
    ).resolve()
    for app in sorted(Path("/Applications").glob("Xcode*.app"), reverse=True):
        if "beta" not in app.name.lower():
            yield (app / "Contents/Developer").resolve()


def main():
    for developer in dict.fromkeys(developer_dirs()):
        print(f"Checking {developer}", flush=True)
        env = dict(os.environ, DEVELOPER_DIR=str(developer))
        version = subprocess.run(
            ["xcodebuild", "-version"],
            check=False,
            env=env,
            text=True,
            stdout=subprocess.PIPE,
        )
        print(version.stdout, flush=True)
        if version.returncode or not re.match(r"Xcode 27(?:\.|\s|$)", version.stdout):
            continue
        # CoreSimulator may still be registering runtimes on the first query.
        for _ in range(2):
            result = subprocess.run(
                [
                    "xcodebuild",
                    "-scheme",
                    "IntelligenceApple",
                    "-sdk",
                    "iphonesimulator",
                    "-showdestinations",
                ],
                check=False,
                env=env,
                stdout=subprocess.PIPE,
                text=True,
            )
            device = simulator(result.stdout)
            if result.returncode == 0 and device:
                print(f"Using iOS Simulator {device}")
                with open(sys.argv[1], "w") as output:
                    print(
                        f"export DEVELOPER_DIR={shlex.quote(str(developer))}",
                        file=output,
                    )
                    print(f"export APPLE_SIMULATOR={device}", file=output)
                return
            print(result.stdout, file=sys.stderr)
        subprocess.run(
            ["xcrun", "simctl", "list", "devices", "available"], check=False, env=env
        )
    raise SystemExit("No eligible iOS simulator found for IntelligenceApple")


if __name__ == "__main__":
    main()
