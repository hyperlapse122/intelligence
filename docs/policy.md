# External tool approvals

A trusted operator can require an authenticated principal and a short-lived approval for every external tool dispatched through `Runner.execute_approved`. Existing runners keep their prior behavior when the operator supplies neither a policy nor a principal.

This check runs in the Rust operator process. The server still accepts signed app requests directly, including server-side tool approvals and receipts. Keep app keys, approval keys, adapter credentials and low-level clients inside the trusted service. Give users access only through the authenticated operator flow.

## Configure the operator

Bind each runner to one space and the subject returned by the application's authentication layer. Resolve the space, endpoint, app key, configuration and approval key together. `tenant` in the rules and the configuration is the full name of the space, `<app>_<space>`. Never take the principal or grants from model arguments. Use a separate random approval key of at least 32 bytes per space.

The trusted rules loader returns a fresh snapshot on each call. For example, this policy lets Alice approve writes for 60 seconds and reads for five minutes. Bob can approve reads only.

```json
{
  "tenant": "notes_demo",
  "version": "42",
  "grants": {
    "alice": {"file_write": 60, "file_read": 300},
    "bob": {"file_read": 300}
  }
}
```

Use whole seconds between 1 and 86,400. Missing principals and tools have no grant. Change the version on every policy update, including rollbacks. Update the version when changing resources outside the configuration, such as credentials resolved through environment variables or a mutable image tag.

Create a `Policy::new` per space with its approval key and a closure that reloads the current rules. Bind the authenticated principal to a `Review`.

## Review and dispatch

Show the operator the complete pending action, destination and relevant settings. On explicit acceptance, issue an approval against that exact snapshot. Keep the approval within the operator service. Pass the current trusted configuration at dispatch. Configuration and review snapshots must contain JSON-compatible values.

Call `policy.issue(&review).await?` followed by `journal.execute(&runner, &policy, &review, &approval).await?`.

The signature binds the principal, endpoint, run ID, complete review snapshot, operator configuration, effective skill pins for skill reads and lists, rules, issue time and expiry. A change to any bound value requires fresh review. The operator checks the signature and current grants on entry, before the server claim and immediately before dispatch. The deadline limits dispatch. Expiry cannot stop a call already in progress.

The server's version check prevents another claim of the same pending version. The local journal joins `operator_approvals` to `receipts` by `key`. A failed final check leaves the run in External with an empty receipt. An interrupted external call can leave the same record. Inspect the service outcome before resolving the run. Never redispatch solely because a receipt is empty.

In `harness`, run `cargo test --locked -p intelligence-integrations` for local checks.

## Recover a claimed effect

Read the current External snapshot with the authenticated runner. Use the
original tenant journal and a reviewer with the current grant
`reconcile:<tool>`, for example `"reconcile:file_write": 60`. The positive
grant is checked synchronously at recovery and again before delivery. Recovery
does not create a reusable approval.

Use `Journal::recover` with the latest claim and reviewer identity.

A saved output is submitted against the exact claimed version. The adapter
is never invoked by recovery. If the output is missing, first make sure the
dispatch has stopped and check the authoritative provider record. Only a
different principal may then supply `finding="..."` with the confirmed result.
The journal records the reviewer and time. A failed delivery can be retried
without supplying the finding again. The original result cannot be overwritten.

If the outcome remains uncertain, leave the claim parked. If the process
died before the journal recorded the approval or the original operator had no
policy, this helper cannot establish the authorizing identity. Use manual
reconciliation in those cases.
