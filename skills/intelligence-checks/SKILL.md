---
name: intelligence-checks
description: Choose and run local checks for Intelligence changes spanning Rust crates, Orbit, Cloud Workers, native clients, or deployment files.
---

From the repository root, map every changed path to its owner in
`docs/orbit-architecture.md`. Include both sides of a changed contract.

- For moved files, build files, CI workflows, Markdown links or changes under
  `harness/deploy/` or `apps/orbit/legacy/deploy/`, run
  `python3 tools/repo-check check paths`. It reads tracked files, so `git add` new
  files first.
- For a new dependency, import, included file or symbolic link between folders,
  run `python3 tools/repo-check check`. It needs Node.js, Java 21, the .NET SDK and
  `pnpm install`. On a Mac, also run `python3 tools/repo-check check swift`.
- For a behavior listed in `apps/orbit/tests/behaviors.tsv`, run
  `python3 scripts/check_ledger.py --base origin/main`.
- For Rust, read the affected Cargo.toml and run `cargo test --locked -p <package>`.
  Harness crates are a separate Cargo workspace, so run it in `harness` for them.
  For workspace-wide changes, follow “Check a change” in the root README.md.
  Set up the reader environment described there before running live tests.
- For Orbit, Workers and native clients, use the local verification column
  in the ownership table. Follow the linked guide for platform prerequisites.

Report which checks ran, any failures, and which platforms remain unverified.
