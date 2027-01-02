"""Check that every local path in build files and documents names a tracked file.

Reads Dockerfiles, their ignore files, Compose files, CI workflows, app.toml files,
the XcodeGen project, Gradle files, the pnpm workspace, package.json scripts and
Markdown links.
"""

from __future__ import annotations

import json
import re
from pathlib import PurePosixPath
from posixpath import normpath
from urllib.parse import unquote

from owners import Repository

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
WORKSPACE = re.compile(r"^\$\{?GITHUB_WORKSPACE\}?(?:/|$)")
COMPOSE_FILE = re.compile(r"(?:docker-)?compose(?:\.[\w-]+)*\.ya?ml")
# Their commands can run a file that an earlier command builds.
COMMAND_FILES = ("app.toml", "package.json")


def command_paths(script: str, directory: str):
    """Yield (directory, path) for each local path in shell commands.

    A directory that starts with a variable is unknown, except the workspace.
    """
    for command in re.split(r"&&|\|\||[;|\n]", script.replace("\\\n", " ")):
        words = [word.strip("\"'") for word in command.split()]
        unknown = directory.startswith("$")
        if words[:1] == ["cd"] and len(words) == 2:
            path = WORKSPACE.sub("", words[1])
            if path != words[1]:
                directory, unknown = ".", False
            if unknown or path.startswith("$"):
                directory = "$"
                continue
            yield directory, path
            directory = normpath(f"{directory}/{path}")
            continue
        # `unittest discover -s scripts -p test_x.py` names a file in scripts.
        start = "."
        if "discover" in words and "-s" in words and not unknown:
            start = words[words.index("-s") + 1]
            yield directory, start
        for before, word in zip(["", *words], words):
            path = WORKSPACE.sub("", word)
            if before == "--out-dir":
                continue
            if path != word:
                if re.fullmatch(r"[\w.*/-]+", path):
                    yield ".", path
            elif unknown:
                continue
            elif LOCAL_PATH.fullmatch(word):
                yield directory, word
            elif SCRIPT_FILE.fullmatch(word):
                yield directory, f"{start}/{word}"


def workflow_paths(text: str):
    for job in re.split(r"(?m)^(?=  [\w-]+:$)", text):
        yield from job_paths(job)


def job_paths(text: str):
    text = re.sub(r"\$\{\{\s*github\.workspace\s*\}\}", "$GITHUB_WORKSPACE", text)
    # Any other ${{ }} is a place outside of the repository or a value from app.toml.
    text = re.sub(r"\$\{\{.*?\}\}", "$EXPRESSION", text)
    default = re.search(r"defaults:\n +run:\n +working-directory: *(\S+)", text)
    for step in re.split(r"(?m)^(?= *- )", text):
        step = re.sub(r"^( *)- ", r"\1  ", step)
        for action in re.findall(r"uses: *(\./\S+)", step):
            yield ".", action
        place = re.search(r"working-directory: *(\S+)", step)
        directory = WORKSPACE.sub("", (place or default or [0, "."])[1]) or "."
        if place and not directory.startswith("$"):
            yield ".", directory
        if run := re.search(r"(?m)^( *)run: *(.*)\n?((?:\1 +.*\n?|\s*\n)*)", step):
            block = run[2] in {"|", "|-", ">", ">-"}
            yield from command_paths(run[3] if block else run[2], directory)


def pnpm_paths(text: str):
    packages = re.search(r"(?m)^packages:\n((?: +- .*\n?)+)", text)
    for line in packages[1].splitlines() if packages else ():
        yield line.split("- ", 1)[1].strip("\"' ")


def app_paths(text: str):
    import tomllib  # The Python of Xcode has no tomllib and never gets here.

    for job in tomllib.loads(text).get("jobs", {}).values():
        yield from command_paths(job.get("run", ""), ".")


def source_paths(value: str):
    """Read `Orbit`, `[Orbit, Kit]` and `[Orbit, {path: Kit, type: file}]`."""
    for entry in re.findall(r"\{[^}]*\}|[^,\[\]{}]+", value):
        if entry.startswith("{"):
            entry = (re.findall(r"\bpath: *([^,}]+)", entry) or [""])[0]
        if entry := entry.strip("\"' "):
            yield entry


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
        if key == "sources" or (key is None and parent == "sources"):
            yield from source_paths(value)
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
    if COMPOSE_FILE.fullmatch(file.name):
        found = []
        for context, dockerfile in compose_paths(text):
            found += [(here, context), (normpath(f"{here}/{context}"), dockerfile)]
        return found
    if file.match(".github/workflows/*"):
        return list(workflow_paths(text))
    if file.name == "app.toml":
        return list(app_paths(text))
    if file.name == "pnpm-workspace.yaml":
        # A pattern is where the packages of the next app will be.
        return [
            (here, f"{path}/package.json")
            for path in pnpm_paths(text)
            if "*" not in path
        ]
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


def check_packages(repo: Repository) -> None:
    """Refuse a package that `pnpm install` and its lockfile would skip in silence."""
    workspace = "pnpm-workspace.yaml"
    patterns = list(pnpm_paths(repo.read(workspace))) if workspace in repo.files else []
    for name in repo.named("/package.json"):
        folder = str(PurePosixPath(name).parent)
        if name.startswith(("apps/", "examples/", "harness/")) and not any(
            glob_matches(pattern, {folder}) for pattern in patterns
        ):
            repo.error(f"{name}: no pattern in {workspace} matches this folder")


def check(repo: Repository) -> None:
    check_packages(repo)
    files = set(repo.files)
    known = files | {
        str(parent) for name in files for parent in PurePosixPath(name).parents
    }
    for name in repo.files:
        file = PurePosixPath(name)
        if (
            name.startswith(DEPLOYMENT_FOLDERS)
            and file.name != "Dockerfile"
            and file.suffix not in DEPLOYMENT_SUFFIXES
        ):
            repo.error(f"Move application files out of deployment assets: {name}")
        if file.suffix not in {
            ".md",
            ".yml",
            ".yaml",
            ".json",
            ".toml",
            ".kts",
            ".gradle",
            ".dockerignore",
            ".Dockerfile",
        } and not file.name.endswith("Dockerfile"):
            continue
        for directory, path in paths_in(name, repo.read(name)):
            target = normpath(f"{directory}/{path}")
            if target in known or ("*" in target and glob_matches(target, known)):
                continue
            if file.name not in COMMAND_FILES or not repo.ignored(target):
                repo.error(f"{name}: {path} does not exist")
