# F. Computer use across four coding agents

**Recommendation.** Give each task an explicit right to control a particular desktop or app. Keep the right to publish evidence separate. A service that reconciles invoices in a desktop app needs both boundaries just as much as a coding agent testing a fix.

## Evidence

Checked 2027-01-01. Dates on undated manuals below are access dates. Firecrawl fetched all six pages without fallback. High confidence in documented capabilities. These are vendor descriptions. No live runs, independent measurements or user reports establish reliability, availability by account or time saved.

- **Codex.** The [Korean launch post, 2026-04-16](https://openai.com/ko-KR/index/codex-for-almost-everything/) promoted concurrent background work with a separate pointer. The [desktop manual, accessed 2027-01-01](https://developers.openai.com/codex/app/computer-use) now describes ChatGPT desktop with a Codex entry point. Windows requires foreground control. For a report export while the operator works, discover the actual control mode before scheduling. A background promise cannot travel across platforms.
- **Claude Code.** The [CLI manual, accessed 2027-01-01](https://code.claude.com/docs/en/computer-use) describes macOS app-specific permissions. A browser can be view-only and an IDE click-only through this channel. Background use requires macOS 15+ and Claude Code 2.1.340+. A native layout check can reveal clipping that compilation misses. Track observe, click and type independently, including whether the operator granted full control.
- **Cursor.** The [launch demo, 2026-02-24](https://cursor.com/en-US/blog/agent-computer-use) shows remote review. The page now identifies Cursor as Grok Build. The [cloud manual, accessed 2027-01-01](https://cursor.com/docs/cloud-agent/capabilities) describes isolated desktops, screenshots, video and logs, with optional embedding in GitHub descriptions. Reviewers can inspect a changed workflow without local setup. A recording proves only the path shown. Bind it to the tested revision and keep publication opt-in.
- **Devin.** The [session manual, accessed 2027-01-01](https://docs.devin.ai/work-with-devin/devin-session-tools) describes human browser intervention for authentication and advises pausing before IDE edits. An approved profile snapshot can carry browser state into future sessions. A support operator could complete an interactive step and return the task. Separate temporary takeover from durable profile consent. The manual does not establish atomic exclusion of competing inputs.

## Proposed Rust contracts and acceptance tests

These are design inferences. Start with a disposable desktop for unattended work. Reserve shared devices for tasks that need local state.

| Contract | Test at the service boundary |
|---|---|
| A device lease records owner, generation, target app and allowed actions. | Transfer control while an input is queued. The old input never reaches the app. Resume only after a fresh observation of the operator's changes. |
| An adapter reports foreground requirements and supported actions. | Request a background export on a foreground-only host. The job waits without stealing focus. A view-only grant never permits typing. |
| A task journal records intended effect, destination and independently observed receipt. | Disconnect after submitting an invoice. Reconcile against the destination before retrying. If the result remains unknown, show that uncertainty and avoid a duplicate submission. |
| Evidence records run, revision, audience and retention. Profile persistence requires separate consent. | Change the revision after recording. Review shows the evidence as stale. A private recording stays out of the public review and a fresh session starts without the previous profile by default. |

Confidence is moderate that these contracts transfer across services. Measure takeover latency, duplicate effects and reviewer detection of incomplete runs before relying on unattended operation.
