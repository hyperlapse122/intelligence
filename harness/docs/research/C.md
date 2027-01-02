# C. Autonomous agents

Checked 2027-01-01. All links below use that access date unless a publication date appears. Firecrawl retrieved all six pages. No fallback. I observed public documentation and product pages only. No live runs, user reports or independent studies support reliability estimates here.

## OpenClaw

[Scheduled delivery](https://docs.openclaw.ai/automation/cron-jobs/delivery) distinguishes a successful run from a failed required delivery. Execution stays OK, completion fails, and execution backoff stays unchanged. An empty successful summary can suppress the webhook. [Retry policy](https://docs.openclaw.ai/concepts/retry) separately permits one resend of an unconfirmed final chat reply after restart. A second missing confirmation can end silently. High confidence in these documented distinctions. The chat rule does not establish webhook retry behavior.

**Rust proposal.** A nightly reconciliation can post ledger changes before its report fails to arrive. Persist the occurrence ID, execution result, artifact reference and per-destination delivery attempts separately. Let the delivery adapter distinguish suppressed, confirmed, definitely unsent and unknown outcomes. Replay only the report when safe. An absent acknowledgment cannot prove that the recipient saw nothing.

**Test.** After a committed ledger update, fail the required report destination. Restart and recover delivery. Assert one ledger entry and a visible delivery failure until confirmation. An empty report under a suppression policy should produce no delivery attempt.

## Manus

The [Korean automation page](https://www.manus.im/ko/features/automations) advertises filing Gmail invoices in Drive and logging rows in Sheets. It describes inspecting failed runs, pausing, editing and testing before resumption. This is a vendor scenario. The [v2 webhook contract](https://open.manus.ai/docs/v2/webhooks-overview) gives stronger evidence for a distinct behavior. A stopped task can ask a question or finish. Answer a question with `task.sendMessage`. The question ID differs from the notification ID and supplies no send idempotency guarantee. High confidence in the API distinction. Product automation use of this API and atomicity across apps remain unknown.

**Rust proposal.** Keep an awaiting-input state with the provider task ID, pending question, deduplicated notification IDs and completed effects keyed by source document. A missing invoice category can pause work without losing the uploaded file. Reconcile uncertain writes before retrying.

**Test.** Deliver the same question twice after upload, restart, then answer once. Expect one pending question, no early completion, one stored file and one row after successful continuation. Check both destinations independently.

## Lindy

The [July 30, 2025 launch](https://www.lindy.ai/blog/lindy-3-0) marketed cloud computer use. It offers no proof of current browser coverage. [Current integration guidance](https://docs.lindy.ai/integrations/overview) documents shared Slack writes. The requester or a workspace owner or admin can approve once. A member's persistent allowance applies personally. An owner's or admin's persistent allowance applies workspace-wide. High confidence for shared Slack. Personal chats and routines can use different rules. Self-approval cannot satisfy a two-person review requirement.

**Rust proposal.** For a CRM change requested in Slack, distinguish the requester, approver and connected account. Bind consent to the workspace, record, proposed change and policy revision. Recheck permissions before execution. Keep permanent policy changes separate from single-use decisions so a routine edit cannot grant future access.

**Test.** Reject a bystander's approval. Change the record after consent and require a fresh decision. Replay the accepted decision and verify a single CRM mutation. A member's persistent allowance must leave another member's request pending.

## Shared priority

Persist execution, pending questions, authorization and delivery independently. On restart, each adapter should report which effects it can verify. When the destination offers neither deduplication nor lookup, expose an uncertain result for review. Retrying the entire task can duplicate a completed external action.
