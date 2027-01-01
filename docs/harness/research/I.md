# I. Why people stopped, switched or took over

Checked 2027-01-01. Firecrawl retrieved all four pages without fallback. These are firsthand accounts, including one reporter's trial. Confidence is high about what the authors reported. None establishes frequency, current product behavior or a verified root cause. The proposed Rust interfaces and tests below are design inferences.

## An unattended schedule drove a user away

[GPTers, Korean, 2026-03-22](https://www.gpters.org/dev/post/stopped-interviewing-employees-hired-ALM17xVtpKPneNQ). A solo operator reported a KRW 100,000 overnight charge after testing an OpenClaw schedule, then immediately uninstalled it. They later returned, described using existing subscriptions and built a dashboard to check what agents did. This was temporary abandonment. The post provides no billing breakdown or guarantee of subscription coverage.

Give the scheduler a persistent spending ledger per account and job. Reserve estimated maximum cost before dispatch and reconcile against provider usage. When prices are unknown, bound calls or pause. Test two concurrent jobs competing for one remaining allowance, then restart the worker. Only one dispatch should reach the provider and the ledger should explain the pause.

## A news monitor produced unusable clips

[DigitalToday, Korean, 2026-02-19](https://www.digitaltoday.co.kr/news/articleView.html?idxno=631678). A reporter scheduled half-hourly AI news updates to Telegram. A summary arrived in English without outlet, link or publication time. Tightening the prompt yielded a missing search key error in a later session. The report cannot establish why search availability changed.

Persist the requested language and required source fields with each schedule. Check search availability in the executing session and validate each item before publication. Test a fresh session with search unavailable and another with missing timestamps. Neither should publish a purportedly complete digest. Record distinct reasons so the operator can restore access or adjust source coverage. Field validation alone cannot establish factual accuracy.

## A developer replaced automatic learning with explicit jobs

[100x Engineering, English, 2026-07-18](https://newsletter.aiengineer.co/p/why-i-stopped-using-hermes-and-openclaw). The author stopped using Hermes and OpenClaw. They specifically attributed stale tool references, an incorrect permanent stack preference and proliferation of one-off skills to Hermes. Their replacement used scheduled prompts and previous run results to avoid duplicate stories. The author promotes their own approach and provides no comparative trial.

Separate job history from user-approved preferences. Store origin, scope and revocation state with remembered claims. Test a one-off Rails discussion followed by a different project and a corrected preference. Resume from an old checkpoint. The revoked preference must stay absent while the news job still skips previously delivered links.

## A terminal exit changed what a developer could resume

[Claude Code issue 22882, English, 2026-02-03](https://github.com/anthropics/claude-code/issues/22882). The reporter described losing detail at roughly 11% context use after closing a terminal with background work active. They suggested manually stopping tasks or requesting a detailed summary first. The issue is closed as not planned and locked. Closure supplies no proof of a fix or of the workaround's effectiveness.

Keep task outcomes and outstanding instructions in a durable run record independent of conversation summaries. Test closing a client mid-task and reconnecting. Verify that the original constraint remains available, the interrupted task has an accurate state and reconnecting causes no duplicate dispatch. If the remote outcome is unknown, expose that uncertainty until reconciliation.
