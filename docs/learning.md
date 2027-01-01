# Skill proposals

Set `learning.directory` in the operator-owned runner configuration to an
absolute state directory dedicated to one tenant. The store records the
configured `tenant` and rejects access under another tenant. Existing pins stay in
`skills`, with a `path` and SHA-256 digest for each approved `SKILL.md` file.
The learning directory holds pending reviews, activation history and the
content of approved versions. Keep it under operator control.

The `skill_propose` tool accepts a skill `name` and the full replacement
`content`. It returns a proposal ID. Proposals are recorded against the current
skill version and leave the active skill unchanged. Names accept up to 64
letters, digits, underscores or hyphens. Content accepts up to 16 KiB of UTF-8.
Submitting the same proposal again with the same operation key returns the
existing proposal ID.

The approval API is available to the operator's Rust process.

Open `intelligence_learning::ProposalStore::open(&config).await?`. List pending proposals and inspect the chosen ID.

After reviewing the complete content or diff, call `store.approve(proposal)` to
activate the proposal, or `store.reject(proposal)` to close it. Approval returns
an activation revision. If the active skill changed since submission, review a
new proposal built against the current version.

Use `store.history(name)` to find the active revision and earlier versions.
Call `store.rollback(name, previous_proposal, latest)` to
restore an earlier approved version. Supply `None` in place of the previous
proposal to restore the configured pin, or remove the learned activation if no
configured pin exists. A rollback adds a history entry and returns its revision.

Use `intelligence_learning::approved_config(&config).await?` when calling the
[extension adapter](extensions.md) to discover or read skills. The resulting
configuration overlays active versions and pins their expected SHA-256
digests. The extension adapter checks the digest on every read.

## Budgeted review after completion

Enable review only for an answer and a skill cleared for provider processing.
Use the authenticated BYOK-only intelligence gateway. The tool-free request
includes the completed answer and current skill text. It omits the transcript
and tool results. The review may still contain sensitive material.

Use `intelligence_learning::Reviews` with a separate review budget and a host-supplied inference callback.

Use `after_success(run_id, "guide")` for an already completed workspace run.
Rates must cover the actual returned model ID. The review ledger reserves
the per-call estimate separately from normal model work. Unknown usage and
interrupted responses retain their reservation. Never retry a reserved call
without first reconciling its outcome. A saved response can be replayed
without another model request. An unchanged skill or no lesson yields no
proposal. A changed skill base blocks stale proposals. Review, approve or
reject the draft using the existing operator controls. The model has no
activation permission.

## Consolidate pending proposals

Select two to eight original proposal IDs and call
`draft = store.consolidate(ids)`. The store combines independent line edits
against one active skill revision and collapses identical edits. Conflicting
changes require manual review. No model call is made. Reordering the same IDs
returns the same pending draft. Inspect its `sources` and `diff` before approval.

Rejecting the draft leaves the originals available. Approving it rechecks the
base and every source in one transaction. A rejected source blocks activation.
The originals then appear under `store.list("merged")`. Use the existing
revision-checked rollback to restore an earlier approved version.
