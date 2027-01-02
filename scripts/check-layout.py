"""Check project entrypoints and the deployment-only boundary from a source tree."""

from pathlib import Path

root = Path(__file__).resolve().parents[1]
required = (
    "apps/cloud/package.json",
    "apps/apple/project.yml",
    "apps/apple/Widget/OrbitWidget.swift",
    "apps/android/settings.gradle.kts",
    "apps/android/build.gradle.kts",
    "apps/android/src/main/AndroidManifest.xml",
    "apps/android/gradlew",
    "apps/apple/Orbit/App.swift",
    "apps/apple/verify.sh",
    "apps/orbit/pyproject.toml",
    "apps/orbit/uv.lock",
    "apps/orbit/workspace.py",
    "crates/intelligence-life-host/Cargo.toml",
    "dotnet/Intelligence.sln",
    "dotnet/Intelligence.Mip/Intelligence.Mip.csproj",
    "packages/IntelligenceApple/Package.swift",
    "deploy/sources/install.sh",
)
errors = [
    f"Missing project file {name}" for name in required if not (root / name).is_file()
]
for path in (root / "deploy").rglob("*"):
    if not path.is_file():
        continue
    if path.name == "Dockerfile" or path.suffix in {
        ".md",
        ".yaml",
        ".yml",
        ".Dockerfile",
        ".dockerignore",
        ".service",
        ".timer",
        ".sh",
    }:
        continue
    errors.append(
        f"Move application files out of deployment assets: {path.relative_to(root)}"
    )
if errors:
    raise SystemExit("\n".join(errors))
