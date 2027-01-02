# Intelligence

The repository is being restructured. See the [target architecture and delivery plan](docs/architecture/README.md).

See [project boundaries and builds](docs/orbit-architecture.md), [Workflow Studio](apps/orbit/legacy/workspace.md), [Android app](apps/orbit/android/README.md), [iOS and macOS apps](apps/orbit/apple/README.md), [Apple collection package](apps/orbit/apple/IntelligenceApple/README.md) and [.NET](apps/orbit/dotnet/README.md).

For Intelligence Orbit, see [organization sign-in](apps/orbit/legacy/organization.md), [configuration checks and recovery](apps/orbit/legacy/readiness.md) and [graph storage](apps/orbit/legacy/graph_store.md).

See [knowledge agents](apps/orbit/legacy/docs/knowledge-agent.md) for scoped questions, preferences, graph evidence and proactive recommendations.

Intelligence is a set of Rust workspaces for a federated knowledge system, personal
workflows and an agent harness. The portable Rust core runs on native servers and Cloudflare Workers.
It serializes conversation and tool state with Serde.

See [personal workflows](apps/orbit/legacy/docs/life.md), [automation](apps/orbit/legacy/life.md), [live sources](apps/orbit/legacy/README.md) and [federated retrieval](apps/orbit/legacy/docs/retrieval.md) for the embedded knowledge system.

Before running the Rust integration tests, activate a Python 3.11+ environment
with the reader dependencies. The live tests invoke its `python3` executable.

```sh
python3 -m venv /tmp/intelligence-reader-env
. /tmp/intelligence-reader-env/bin/activate
python -m pip install -r apps/orbit/legacy/requirements.txt
```

## Project skills

[T3 Code](https://github.com/pingdotgg/t3code/blob/main/docs/user/t3-json.md)
runs the setup action in [t3.json](t3.json) when it creates a worktree.
T3 skips setup when an agent creates a worktree below Full access. In that
case, in existing checkouts, or after `git worktree add`, run the same command
at the repository root. Use Node.js 26 with npm. The first run needs npm registry
access unless the CLI is cached. External skills also require Git and access
to GitHub.

```sh
sh scripts/install-skills.sh
```

The script runs `dotagents install` and skips the Git fetch for pinned commits
already in `~/.local/dotagents`. Running `dotagents install` directly gives the
same result but contacts GitHub for every entry.

Keep `--project` on every [dotagents](https://github.com/getsentry/dotagents)
command. The default scope is your home directory. Codex reads
`.agents/skills/`. Claude Code uses the same files through the generated
`.claude/skills` symlink.

The project includes `intelligence-checks` for local verification,
`rust-best-practices` for the Rust workspaces, `swift-concurrency` for Apple
clients and `testing-setup` for Android tests. Orbit uses `python-type-safety`
and `uv-package-manager`. The .NET wrapper uses `csharp-refactoring`,
`dotnet-breaking-changes` and `msbuild` for its public API and SDK targets.

For interface work, start with `visual-design-foundations` for typography,
spacing and color, `design-system-patterns` for tokens and themes,
`accessibility-compliance` for accessible interactions and `improve-animations`
for motion reviews. Use `mobile-ios-design` and `swiftui-ui-patterns` for
SwiftUI, and `mobile-android-design` for Jetpack Compose and Material 3.
Use `create-design-md` to document the existing interface in `DESIGN.md`
or update it after design changes. Use `brand` for brand voice, visual
identity, asset guidelines and consistency reviews. The source of
truth is the [brand guidelines](docs/brand-guidelines.md), and the
[brand book](docs/brand-book.html) shows them rendered. Open it in a browser
from a checkout. Logos and design tokens live in [assets](assets).

The planned desktop and web clients have guidance for Tauri v2 development,
IPC, windows and plugin permissions. The React skills cover TanStack Router,
Start, Table v9 state and DB. Use `tanstack-query` for server state and
caching, `tanstack-form` for validation and field state, and `tanstack-virtual`
for large lists. Use `router-query` for Query integration with Router. These entries
install guidance only. They do not add application dependencies.

The `cloudflare/skills` entry uses `name = "*"` to install every skill at
the pinned commit. Review additions and removals before changing its `ref`.

- To update the checks, edit [the source](skills/intelligence-checks/SKILL.md)
  and rerun setup in each existing worktree.
- To add a local skill, create `skills/NAME/SKILL.md` and declare it in
  [agents.toml](agents.toml) following the existing entry. Run setup.
- To add an external skill, copy an external `[[skills]]` entry. Set `name`,
  `source` (OWNER/REPO) and `ref` (the full reviewed commit SHA). Set `path`
  when the skill lives outside the standard directories. Explicit entries
  also work for repositories where `add` selects plugins first.
- To update an external skill, review the upstream changes, replace `ref`,
  rerun setup and check `resolved_commit` in `agents.lock`.
- To remove a declaration, run
  `npx --yes @sentry/dotagents@3.5.0 --project remove NAME`.

Commit the manifest and local sources together. Git pins the local skill.
Dotagents regenerates the ignored `agents.lock` in each worktree.
Leave generated installations out of Git.

## Agent harness

See [worker handoff](docs/migration-review.md) and [SeaORM migrations](harness/crates/intelligence-database/README.md).
Start with [the Rust crate and private user spaces](apps/orbit/legacy/crates/intelligence/README.md).

See the [operator guide](docs/runs.md), [Cloudflare configuration](harness/cloud/README.md)
and [native service](harness/deploy/README.md). The [feature matrix](docs/parity.md)
tracks the remaining gaps against the two reference implementations. This is
an integration build. It has no messaging channels or production deployment.
See [embedded harness scenarios and evidence](harness/docs/README.md).

## Check a change

Install rustup, Node.js 26 and Docker. There are two Cargo workspaces, one at
the repository root and one in `harness`, each with its own lockfile. Run these
commands at the repository root, then again in `harness` for a harness change.
Rustup reads the pinned toolchain and components from `rust-toolchain.toml` on
the first Cargo invocation.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo test --workspace --all-features --locked
```

Check who uses what, the manifests of both workspaces and the paths in build files
and documents. This needs Python 3.11 or later, Node.js, Java 21 and a .NET SDK. It
reads tracked files, so `git add` new files first. Add `swift` on a Mac with Xcode
and XcodeGen. The [ownership rules](docs/architecture/README.md#ownership-rules)
explain what an app may use.

```sh
pnpm install --frozen-lockfile --filter repo-check
python3 tools/repo-check check
```

The Cloudflare Worker is a pnpm project. Its [guide](harness/cloud/README.md)
covers the build and the local tests. The pnpm version is pinned in `package.json`.

Pull requests and pushes to main run these checks on Ubuntu with both
default features and all features enabled. Keep `--cap-lints` out of the
Cargo configuration of both workspaces so it cannot weaken inherited lints. Use
`cargo fmt --all` to correct formatting. If a manifest change makes the lockfile
stale, run `cargo check --workspace` in the workspace of that manifest (the
repository root or `harness`), review the Cargo.lock diff and commit it with the
manifest. Fix any Clippy diagnostic or failing test before pushing.

## Add a library

Create a directory such as `harness/crates/intelligence-knowledge/src` with a
`lib.rs` inside it. Put this Cargo.toml next to the src directory.

```toml
[package]
name = "intelligence-knowledge"
edition.workspace = true
publish.workspace = true

[lints]
workspace = true
```

The glob in `harness/Cargo.toml` picks up the new crate. The publish line inherits
the workspace's `false` value. The lints section applies the workspace ban on unsafe code.
If the policy check names a manifest, check both settings in that file.
Declare shared dependencies under `[workspace.dependencies]` in that file
and opt in from each consumer. Run `cargo check --workspace` in `harness`
and the checks above before committing.

## Platform boundaries

Keep server runtimes, UniFFI bindings, Tauri commands and optional WebAssembly
bindings in their own crates as those targets arrive. They can depend on
portable libraries. Keep platform SDKs out of the portable dependency graph.
SwiftUI and Jetpack Compose will consume generated bindings. The desktop
and web clients will use React and TanStack Router.

## Commit, pull request and issue titles

Use Conventional Commits for all three. Start with a lowercase type, an
optional scope in parentheses, an optional breaking-change marker (`!`),
a colon, one space and a description. Examples include `fix(api): handle empty responses`
and `feat(sync)!: replace the wire format`.

Allowed types are `build`, `chore`, `ci`, `docs`, `feat`, `fix`, `perf`,
`refactor`, `revert`, `style` and `test`. A scope cannot contain spaces
or parentheses. The title check fails on invalid pull requests. For issues,
the workflow adds a fallback `chore: ` prefix to an invalid title. Edit the
title to use a more specific type when appropriate.

The [verification record](docs/verification.md) distinguishes local testing,
simulated provider responses, packaging checks and remaining release gaps.

See the [operator guide](docs/runs.md) for persistent conversation queues,
[approval policy](docs/policy.md) for principal grants, [extensions](docs/extensions.md)
for MCP OAuth, and [tracing](docs/tracing.md) for runtime diagnostics.
The [한국AI통신 bridge](docs/voice.md) supports ElevenLabs announcements and live OpenAI Realtime dialogue through the BYOK gateway.

The operator supports [verified goals](docs/runs.md#verified-goals),
[budgeted skill review](docs/learning.md#budgeted-review-after-completion)
and [booking evidence](docs/voice.md#booking-evidence).

See [scoped reasoning](apps/orbit/legacy/advanced.md) and [worker installation](apps/orbit/legacy/deploy/installation.md).

[How to run the Intelligence Orbit workspace](apps/orbit/legacy/workspace.md)
