# Operator workspace files

Configure a private SQLite database for each tenant. Give the caller only the virtual names the operator selected. A name identifies a database record. The tools never resolve it against the host filesystem.

Set `files` to an absolute SQLite path and `file_paths` to the exact virtual paths allowed. Extract a selected attachment with `intelligence_storage::files::extract_text`.

Show the operator the exact operation, arguments, before and after values and unified diff. The values distinguish an empty file from a deletion. After approval, dispatch the approved request with the same tenant configuration and a unique operation key.

Call `files::execute` only after approval and use a stable receipt key.

The caller owns authorization and approval. A preview grants no access and reserves no revision. If the path leaves the allowlist or its contents change before commit, prepare a new review. Allow at most 128 paths of 200 UTF-8 bytes each.

## Tool contract

All arguments are strings. Results are JSON text. Invalid requests and stale revisions raise `ValueError`.

| Tool | Arguments | Result |
| --- | --- | --- |
| `file_list` | None | All allowed paths and current revisions, including unused names |
| `file_read` | `path` | Path, revision and text value, or a null value for a missing file |
| `file_write` | `path`, `revision`, `value` | Path and new revision |
| `file_delete` | `path`, `revision` | Path and new revision with a deletion record |
| `file_restore` | `path`, `revision`, `source` | Path and new revision copied from the same path's source checkpoint |

Each path starts at revision `"0"`. Every successful mutation appends an immutable checkpoint. To undo deletion at revision `"3"`, restore `source="2"` with `revision="3"`. This creates revision `"4"`. Deletion retains old text in the database. Backups and retention must account for that history.

A transaction checks the current revision and saves the mutation and operation receipt together. Replaying the same key and mutation returns its original receipt. Changing the mutation under that key fails. Reads always see current state.

## Document import

Supply bytes selected by the operator to `extract`. The filename only selects the parser. Treat extracted text as untrusted input. Check it before publication or use in prompts.

- UTF-8 text supports TXT, Markdown with the MD extension, CSV, TSV and JSON.
- DOCX extracts main document text with paragraph breaks, tabs and line breaks.
- XLSX includes sheet names, cell addresses and raw values. It skips hidden sheets, hidden rows and formula cells. It can include hidden columns. Formatting, dates and formulas do not render as they would in a spreadsheet.
- Imports accept up to 2 MiB of input. Office archives allow 256 entries and 8 MiB of expanded content. The parser rejects document type declarations and reads only internal parts in memory. Text exceeding 8,192 UTF-8 bytes fails without truncation.

In `harness`, run `cargo test --locked -p intelligence-storage` for local checks.

## Delegate a draft

The following Rust functions run inside the trusted operator process. They are absent from the model tool registry. The operator selects up to 16 allowlisted paths, pins their current revisions and chooses checks before handing any text to a delegate. Use a separate selection for each delegate. Only pass files that the delegate may read and propose changes to.

Pin the selected revisions before sending text to the delegate.

Send the selected inputs to the delegate. Keep the selection ID with the originating task. Accept only a mapping of selected paths to proposed replacement strings. The operator supplies the stored ID to the staging function.

Review proposed edits against the pinned content.

The built-in checks are `nonempty`, `json` and `no-trailing-space`. They inspect the resulting text for each selected path, including unchanged inputs. The checker runs no shell commands or submitted code. An empty checks mapping skips validation beyond the normal text and scope limits.

Show the operator the pinned `files`, proposed `edits`, `diffs`, `checks` and `results`. Record approval for the exact draft ID shown. Keep that ID and the operation key under operator control. The ID identifies stored content. The caller must authenticate the reviewer and authorize this operation. After explicit approval, call the following function with the reviewed ID.

Use `Files::apply_review` with the approved ID and a fresh operation key.

The transaction reloads the stored draft, checks the current tenant and allowlist, rejects failed checks and compares every selected input against its pinned version. A competing edit invalidates the draft even if it touched only an unchanged input. All new checkpoints and the operation receipt commit together. Replaying a committed operation returns its original revision map. Reusing its key for a different draft or single-file mutation fails.

Selections and drafts persist in the tenant database, including full text and rejected proposals. Apply the same retention and access controls as for checkpoints.

## Move a file

Use `stage_move(config, source, destination, source_revision, destination_revision)` to preview the move. Supply both current revisions, including the latest deletion revision for a previously used destination. The source must exist and the destination must be empty. Review the move and call `apply_draft` with the approved move ID and a fresh operation key. The move commits a source deletion and destination write together. Old checkpoints stay under their original paths.
