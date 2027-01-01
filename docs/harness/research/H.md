# H. Multi-agent orchestration

Keep one agent as the baseline. Offer a coordinator that can split independent reads, collect evidence and retain sole authority over shared writes. Decide per workload whether the extra calls pay off.

## Evidence and status

- [Anthropic engineering, 2025-06-13](https://www.anthropic.com/research/multi-agent-research-system) describes shipped Research. A lead assigned parallel searches and waited for the group. One slow worker could delay everyone. Engineers reported checkpoints and retries in production. They described asynchronous scheduling as future work at publication. Their internal 90.2% improvement compared an Opus 4 lead plus Sonnet 4 workers with solo Opus 4. Their roughly 15-fold token estimate used ordinary chat as the baseline. These comparisons cannot establish a cost-adjusted gain.
- [AWS Korea, 2026-02-03](https://aws.amazon.com/ko/blogs/tech/multi-agent-operations-for-airline-agentcore-service/) illustrates an airline assistant routing booking, mileage and policy requests through specialized agents with access controls. This vendor walkthrough shows how to separate responsibilities. It supplies no evidence of airline production reliability.
- [Towards a Science of Scaling Agent Systems, revised 2026-04-08](https://arxiv.org/abs/2512.08296) compared 260 configurations across six benchmarks under controlled budgets. Reported effects ranged from a gain of 80.8% on separable financial reasoning to a loss of 70% on sequential planning. The predictive model explained only part of the variance. Avoid universal routing thresholds.
- [Why Do Multi-Agent LLM Systems Fail?, revised 2025-10-26](https://arxiv.org/abs/2503.13657) developed a taxonomy through analysis of 150 traces and released over 1,600 annotated traces across seven frameworks. Separate specification errors, disagreement between agents and failures to verify or stop when diagnosing a run. Trace labels do not establish production incidence.

## Proposed Rust contracts and acceptance tests

| Scenario and value | State and operations | Failure injection and observable outcome |
|---|---|---|
| Compare many suppliers faster | Spawn scoped jobs with parent and job IDs, source partitions, deadline and reserved token allowance. Join by job ID with evidence references and coverage status. | Stall one job and deliver another result twice. Return partial coverage by deadline, identify the gap and count each source once. Late results cannot change the delivered answer. |
| Combine fare rules and mileage without duplicating a booking | Pass caller scope and read permissions to specialists. Coordinator checks quote version and records authorized intent with a stable operation ID before booking. | Drop the reply after the provider accepts. Resume and reconcile by ID. Verify one booking. If the provider cannot confirm or deduplicate, report uncertain status and stop automatic retries. |
| Preserve order in dependent planning | Track prerequisites, state version, remaining shared budget and terminal reason. Permit cancellation and bounded reassignment. | Change a prerequisite while a worker runs. Reject its stale proposal. Force repeated disagreement and verify spending stops at the cap with unresolved claims visible. |

For each service, replay matched tasks with one agent and with split work under equal total budgets. Measure verified completion, missing evidence, duplicate effects, total cost and p95 latency including retries. Keep parallelism only where the measured benefit warrants the cost.

Confidence is high that workload matters and moderate that these contracts transfer across services. Current private scheduling details and live failure rates remain unknown. No firsthand production observations or user anecdotes underpin these recommendations. Firecrawl retrieved all four sources without fallback.
