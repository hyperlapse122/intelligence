# Intelligence

Intelligence is a Rust workspace for a federated knowledge system, personal
workflows and an agent harness. The first library, `intelligence-core`, is
reserved for code shared across platforms. It has no runtime dependencies.

## Check a change

Install rustup and Python 3.11 or later. Run these commands at the repository
root. Rustup reads the pinned toolchain and components from
`rust-toolchain.toml` on the first Cargo invocation.

```sh
cargo fmt --all -- --check
python3 scripts/check-workspace.py
python3 scripts/test-workspace.py
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo test --workspace --all-features --locked
```

Pull requests and pushes to main run these checks on Ubuntu with both
default features and all features enabled. Keep `--cap-lints` out of the
workspace Cargo configuration so it cannot weaken inherited lints. Use
`cargo fmt --all` to correct formatting. If a manifest change makes the lockfile
stale, run `cargo check --workspace`, review the root Cargo.lock diff and commit
it with the manifest. Fix any Clippy diagnostic or failing test before pushing.

## Add a library

Create a directory such as `crates/intelligence-knowledge/src` with a
`lib.rs` inside it. Put this Cargo.toml next to the src directory.

```toml
[package]
name = "intelligence-knowledge"
edition.workspace = true
publish.workspace = true

[lints]
workspace = true
```

The root glob picks up the new crate. The publish line inherits the root's
`false` value. The lints section applies the workspace ban on unsafe code.
If the policy check names a manifest, check both settings in that file.
Declare shared dependencies under `[workspace.dependencies]` at the root
and opt in from each consumer. Run `cargo check --workspace` and the checks
above before committing.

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
