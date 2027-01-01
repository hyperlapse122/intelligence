# Scoped reasoning and automation

Use the authenticated [Personal coordinator](life.md). Omit team for personal
data. Supply a configured team ID to every call for a team workflow.

```python
import goals

index = app.advanced({"action": "index"}, team="eng")
answer = app.advanced({"action": "reason", "query": "Alice", "hops": 4}, team="eng")
facts = app.advanced({"action": "consolidate"}, team="eng")
goals.submit(app, "atlas-review", "review: Alice", team="eng")
report = goals.run(app, "atlas-review")
```

A [goal](goals.md) dispatches reasoning, consolidation and recommendation
steps. Each step uses its own permissions. Only an explicit personal change
can produce an approval request. Scheduled runs retain metadata, so run
interactively to receive evidence. No scheduled goal sends a report.

The coordinator loads authorized documents from Rust, releases the database
lock for [extraction](claims.md) and [reasoning](reasoner.md), then checks
permissions, versions, byte spans and the corpus again before publication.
The [graph store](graph_store.md) encrypts each account and scope separately.
Consolidation derives facts from the current projection on demand. A changed manifest rebuilds the scope on demand. Use refresh=true
to force extraction. Each batch covers 20 documents, 16,000 characters per
field and 200 claims. Check truncated before treating coverage as complete.
Model-proposed predicates can be wrong even with exact quotes. Inspect evidence
before decisions. Consolidation groups identical triples by distinct citations
and retains alternatives. It never replaces personal notes.

Resolving a citation records an interest signal with a 30-day half-life.
Up to 4,096 citation fingerprints per scope affect traversal order. Explicit
ratings take precedence per document. Inspect with action interests and clear
with reset_learning. Disable learn to stop recording and applying signals.

Set policy_file to an operator-owned JSON file. Replace it atomically.
Example policy for disabling team model use and individual learning follows.

```json
{"defaults": {}, "people": {"ada": {"learn": false}}, "teams": {"eng": {"ai": false}}}
```

Features default to enabled within membership, feed and document grants.
Any denial wins. New permissions are index, reason, consolidate, learn and
goals. The optional ai endpoint receives authorized document fields and
queries. Use a trusted endpoint and a timeout in seconds from 1 to 120
(default 10). Without configuration, processing stays local.
Use app.audit_log(team="eng", after=0, limit=100) for the encrypted
[long-term log](life_store.md). The Rust history still holds 512 recent
decisions. Keep independent checkpoints to detect database rollback.
