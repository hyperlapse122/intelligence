"""Check that every local path in build files and documents names a tracked file.

Reads Dockerfiles, their ignore files, Compose files, CI workflows, the XcodeGen
project, Gradle files, the pnpm workspace, package.json scripts and Markdown links.
"""

import json
import re
import subprocess
import sys
from pathlib import Path, PurePosixPath
from posixpath import normpath
from urllib.parse import unquote

REQUIRED = (
    "harness/cloud/package.json",
    "apps/orbit/apple/project.yml",
    "apps/orbit/apple/Widget/OrbitWidget.swift",
    "apps/orbit/android/settings.gradle.kts",
    "apps/orbit/android/build.gradle.kts",
    "apps/orbit/android/src/main/AndroidManifest.xml",
    "apps/orbit/android/gradlew",
    "apps/orbit/apple/Orbit/App.swift",
    "apps/orbit/apple/verify.sh",
    "apps/orbit/legacy/pyproject.toml",
    "apps/orbit/legacy/uv.lock",
    "apps/orbit/legacy/workspace.py",
    "apps/orbit/legacy/crates/intelligence-life-host/Cargo.toml",
    "apps/orbit/dotnet/Intelligence.sln",
    "apps/orbit/dotnet/Intelligence.Mip/Intelligence.Mip.csproj",
    "apps/orbit/apple/IntelligenceApple/Package.swift",
    "apps/orbit/legacy/deploy/install.sh",
)
DEPLOYMENT_FOLDERS = ("harness/deploy/", "apps/orbit/legacy/deploy/")
DEPLOYMENT_SUFFIXES = {
    ".md",
    ".yaml",
    ".yml",
    ".Dockerfile",
    ".dockerignore",
    ".service",
    ".timer",
    ".sh",
}
SCRIPT_FILE = re.compile(r"[\w.*-]+\.(?:py|sh|m?[jt]s|toml|sln|csproj|txt|json|ya?ml)")
LOCAL_PATH = re.compile(r"[\w.*-]+(?:/[\w.*-]+)+/?")


def command_paths(script: str, directory: str):
    """Yield (directory, path) for each local path in shell commands."""
    for command in re.split(r"&&|\|\||[;|\n]", script.replace("\\\n", " ")):
        words = [word.strip("\"'") for word in command.split()]
        if words[:1] == ["cd"] and len(words) == 2:
            yield directory, words[1]
            directory = normpath(f"{directory}/{words[1]}")
            continue
        # `unittest discover -s scripts -p test_x.py` names a file in scripts.
        start = "."
        if "discover" in words and "-s" in words:
            start = words[words.index("-s") + 1]
            yield directory, start
        for before, word in zip(["", *words], words):
            if before == "--out-dir":
                continue
            if LOCAL_PATH.fullmatch(word):
                yield directory, word
            elif SCRIPT_FILE.fullmatch(word):
                yield directory, f"{start}/{word}"


def workflow_paths(text: str):
    for job in re.split(r"(?m)^(?=  [\w-]+:$)", text):
        yield from job_paths(job)


def job_paths(text: str):
    default = re.search(r"defaults:\n +run:\n +working-directory: *(\S+)", text)
    for step in re.split(r"(?m)^(?= *- )", text):
        step = re.sub(r"^( *)- ", r"\1  ", step)
        for action in re.findall(r"uses: *(\./\S+)", step):
            yield ".", action
        directory = default[1] if default else "."
        if place := re.search(r"working-directory: *(\S+)", step):
            directory = place[1]
            yield ".", directory
        if run := re.search(r"(?m)^( *)run: *(.*)\n?((?:\1 +.*\n?|\s*\n)*)", step):
            block = run[2] in {"|", "|-", ">", ">-"}
            yield from command_paths(run[3] if block else run[2], directory)


def pnpm_paths(text: str):
    packages = re.search(r"(?m)^packages:\n((?: +- .*\n?)+)", text)
    for line in packages[1].splitlines() if packages else ():
        yield line.split("- ", 1)[1].strip("\"' ") + "/package.json"


def xcodegen_paths(text: str):
    parents: list[tuple[int, str]] = []
    for line in text.splitlines():
        match = re.match(r"( *(?:- )*)(?:(\w+):)? *(.*)$", line)
        indent, key, value = len(match[1]), match[2], match[3].strip("\"'")
        while parents and parents[-1][0] >= indent:
            parents.pop()
        parent = parents[-1][1] if parents else ""
        if key:
            parents.append((indent, key))
        if key == "sources" and value:
            yield from (item.strip(" \"'") for item in value.strip("[]").split(","))
        elif key is None and value and parent == "sources":
            yield value
        # XcodeGen writes the files named under info and entitlements.
        elif key == "path" and parent not in {"info", "entitlements"}:
            yield value


def gradle_paths(text: str):
    calls = r"\b(?:file|files|fileTree|srcDirs?|from|includeBuild)\(([^()]*)\)"
    for arguments in re.findall(calls, text):
        yield from re.findall(r'"([^"$]+)"', arguments)
    for arguments in re.findall(r"\binclude\(([^()]*)\)", text):
        for project in re.findall(r'"([^"$]+)"', arguments):
            yield project.strip(":").replace(":", "/")


def dockerfile_paths(text: str):
    for line in text.replace("\\\n", " ").splitlines():
        match = re.match(r"\s*(?:COPY|ADD)\s+((?:--\S+\s+)*)(.+)", line)
        if match and "--from=" not in match[1]:
            words = match[2]
            yield from (json.loads(words) if words[0] == "[" else words.split())[:-1]


def compose_paths(text: str):
    """Yield (context, Dockerfile) for each build mapping."""
    for _, short, block in re.findall(
        r"(?m)^( *)build: *(\S*)\n((?:\1 +.*\n?)*)", text
    ):
        keys = dict(re.findall(r"(?m)^ *(context|dockerfile): *(\S+)", block))
        yield keys.get("context", short or "."), keys.get("dockerfile", "Dockerfile")


def glob_matches(pattern: str, names: set[str]) -> bool:
    """Match like a shell: only ** crosses a directory."""
    parts = re.split(r"(\*\*/|\*\*|\*)", pattern)
    special = {"**/": "(?:.*/)?", "**": ".*", "*": "[^/]*"}
    regex = re.compile("".join(special.get(part, re.escape(part)) for part in parts))
    return any(regex.fullmatch(name) for name in names)


def markdown_paths(text: str):
    text = re.sub(r"(?ms)^ *(```|~~~).*?^ *\1", "", text)
    text = re.sub(r"`[^`\n]*`", "", text)
    links = re.findall(r"\]\(\s*<?([^)\s>]+)", text)
    links += re.findall(r"(?m)^ {0,3}\[[^\]]+\]: *<?([^\s>]+)", text)
    for link in links:
        path = unquote(re.split(r"[#?]", link)[0])
        if path and not re.match(r"[a-zA-Z][\w+.-]*:|//", link):
            yield path


def paths_in(name: str, text: str):
    """Yield (directory, path) for each local path in a file."""
    file = PurePosixPath(name)
    here = str(file.parent)
    if file.name.endswith("Dockerfile"):
        # Both images are built from the repository root.
        return [(".", path) for path in dockerfile_paths(text)]
    if file.name.endswith(".dockerignore"):
        return [(".", line[1:]) for line in text.split() if line.startswith("!")]
    if re.fullmatch(r"(?:docker-)?compose\.ya?ml", file.name):
        found = []
        for context, dockerfile in compose_paths(text):
            found += [(here, context), (normpath(f"{here}/{context}"), dockerfile)]
        return found
    if file.match(".github/workflows/*"):
        return list(workflow_paths(text))
    if file.name == "pnpm-workspace.yaml":
        return [(here, path) for path in pnpm_paths(text)]
    if file.name == "project.yml":
        return [(here, path) for path in xcodegen_paths(text)]
    if file.name.endswith((".gradle.kts", ".gradle")):
        return [(here, path) for path in gradle_paths(text)]
    if file.name == "package.json":
        scripts = json.loads(text).get("scripts", {}).values()
        return [pair for script in scripts for pair in command_paths(script, here)]
    if file.suffix == ".md":
        return [
            (".", path.lstrip("/")) if path.startswith("/") else (here, path)
            for path in markdown_paths(text)
        ]
    return []


def main() -> None:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).parents[1])
    listing = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z"], check=True, stdout=subprocess.PIPE
    )
    files = {
        name
        for name in listing.stdout.decode().split("\0")
        if name and (root / name).is_file()
    }
    known = files | {
        str(parent) for name in files for parent in PurePosixPath(name).parents
    }

    errors = [f"Missing project file {name}" for name in REQUIRED if name not in files]
    for name in sorted(files):
        file = PurePosixPath(name)
        if (
            name.startswith(DEPLOYMENT_FOLDERS)
            and file.name != "Dockerfile"
            and file.suffix not in DEPLOYMENT_SUFFIXES
        ):
            errors.append(f"Move application files out of deployment assets: {name}")
        if file.suffix not in {
            ".md",
            ".yml",
            ".yaml",
            ".json",
            ".kts",
            ".gradle",
            ".dockerignore",
            ".Dockerfile",
        } and not file.name.endswith("Dockerfile"):
            continue
        for directory, path in paths_in(name, (root / name).read_text("utf-8")):
            target = normpath(f"{directory}/{path}")
            if target not in known and not (
                "*" in target and glob_matches(target, known)
            ):
                errors.append(f"{name}: {path} does not exist")
    if errors:
        raise SystemExit("\n".join(errors))


if __name__ == "__main__":
    main()
