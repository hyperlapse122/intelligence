# E · Automation and recovery

**Keep three operations separate.** Reconstructing decisions from history should issue no external calls. Retrying a failed action should preserve its logical identity. Starting a fresh run can repeat completed actions and needs explicit intent.

## Evidence

Checked 2027-01-01 via Firecrawl. No fallback pages. High confidence in the documented features below. No live runs, independent reliability measurements or marketing claims used.

- [n8n Wait](https://docs.n8n.io/integrations/builtin/core-nodes/n8n-nodes-base.wait/) supports execution-specific resume URLs and optional webhook authentication. An approval can arrive after the worker leaves. Timed waits under 65 seconds stay in process, so a short demo cannot establish recovery after a restart.
- [Zapier Classic replay](https://help.zapier.com/hc/en-us/articles/19220226086797-What-is-replay) (updated 2026-12-08) distinguishes failed-step recovery from replaying a whole run. In its example, retrying the spreadsheet write skips the email already sent. Significant edits can prevent replay.
- [Make backoff](https://help.make.com/exponential-backoff) retries connection and module timeout errors. Enabling incomplete executions changes the delay schedule. A timeout alone cannot tell the caller whether the provider committed a write.
- [Temporal Activities](https://docs.temporal.io/activities) recommends idempotent external work because attempts can repeat. A [Korean developer explanation](https://velog.io/@hyeon-labo/Temporal) describes workers rebuilding workflow state from recorded events. This is secondary commentary, with no production outcome data.

## Proposed Rust contracts and tests

These are design inferences. Test through a persistent store and a provider simulator with an independent record of accepted writes.

| Scenario and value | Required state and interface | Observable test |
|---|---|---|
| Resume an approval without holding a worker | Persist tenant, run, wait ID, action digest, authorized reviewer and deadline. Atomically consume the wait on approval or expiry. | Restart while waiting. Reject a different reviewer. Race approval against expiry and redeliver the callback. Only one outcome wins and only approval permits dispatch. |
| Repair a partial export without resending mail | Store workflow revision, step inputs, completion receipts and run ancestry. Expose separate retry and fresh-run operations. | Fail the row write after mail succeeds. Retry and count one mail and one row. Refuse an incompatible revision before dispatch. |
| Recover a booking after a lost response | Give the connector a stable operation key, lookup capability, error class, next attempt time and retry budget. | Drop the response after acceptance. Reconcile or retry with the same key and verify one booking. Without either provider guarantee, pause for review. Stop transient retries at the budget. |
| Recover a model-driven decision after deployment | Journal model results, tool outcomes, timer events and decision version. Replay recorded results before scheduling pending work. | Restart after a recorded model choice with the model offline. Preserve the choice and dispatch only the pending action. |

**Limit.** Local history cannot guarantee a single remote write. Verify each provider’s key retention window and lookup consistency before enabling unattended retries. The sources do not establish those guarantees across connectors.
