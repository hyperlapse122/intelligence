# Scoped graph projections

`replace(config, scope, stamp, batches)` atomically publishes an encrypted graph from `(edges, truncated)` batches. A failed iterator leaves the previous generation intact. `page(config, scope, stamp, body)` returns a neighborhood response, or `None` when the stamp is absent. `discard` removes only the matching stamp; `stats` reports node and edge counts for a scope.

Callers must enforce workspace membership and feature permissions, validate corpus and ACL freshness, and choose the scope and stamp. These functions do not authorize requests. The database sees scoped keyed tokens, graph size and connectivity; names and edge payloads are encrypted. Substring filtering scans encrypted names with bounded application memory. Ordinals preserve extraction order and self-loops count once. A transaction holds a scope-specific graph lock during replacement but never the life-state lock. The graph is a rebuildable projection, not an authoritative source.

On first use, the coordinator drops legacy embedded graphs and builds from authorized documents in windows of 200, extracting 20 at a time. It checks the corpus stamp, permissions and evidence again before returning a result. The browser sends the generation received with the first page on subsequent requests. A changed generation returns HTTP 409 and the user can restart from the first page.

Neighborhoods return up to 16 edges and 50 candidate names. Reasoning streams encrypted edges once per hop and follows positive links from mentioned subjects. At 1,000 selected edges it returns no evidence and marks the result truncated. Narrow the question or reduce hops. Rust still reads source data to validate access. Page memory measurements exclude the source host and database.

## Export and aggregation

Graph requests now return pages. Consumers that previously read a single response must follow the cursor. The workspace actions are `graph`, `consolidate` and `interests`. Use `index` for `graph` in the Python coordinator.

```python
import advanced

for record in advanced.stream(app, "consolidate", team="eng", limit=100):
    if record["type"] == "evidence":
        stage_edge(record["edge"], record["new_source"])
    elif record["type"] == "memory":
        stage_summary(record)
    elif record["type"] == "end" and not record["source_truncated"]:
        publish_staged_export()
```

The iterator checks permissions on every request. When calling the API directly, pass the previous response's `next_after` as `after` with its `generation`, the same action and the same scope. Stop when `next_after` is null. A generation mismatch invalidates the entire export. Write to a private staging destination and publish only after the iterator finishes. Each page contains up to 200 records and at most 2 MiB of decoded edge JSON before response formatting. An oversized record fails the request. The `truncated` flag covers both additional pages and incomplete source extraction.

The encrypted group index exposes equality of normalized triples, names and citations within a scope to the database. The first read after upgrading rebuilds it.
Use `advanced.stream` for automatic aggregation. It reads one bounded page at a time and keeps one group in progress. The default action, `index`, emits an `edge` record for every edge. For `consolidate`, each `evidence` record contains one edge. The first edge for each distinct citation within a fact sets `new_source` to true. A single `memory` record closes the group with its subject, predicate, object, evidence_count, source_count and corroborated flag. The same case-folded triple can span any number of pages. For `interests`, a single `interest` record gives each scored name and its total weight. Each citation contributes once per name. Decay uses the first page's time. Changes to local observations invalidate the continuation.

`advanced.ndjson` takes the same arguments and yields one UTF-8 byte string per line. Both iterators finish with an `end` record. Discard the export if that record is missing. If `source_truncated` is true, extraction omitted data even though all pages arrived.

For manual paging, `advanced.pages` yields page-local memory fragments with indexes into the same page's evidence, or additive weights by name. Always pass the most recent generation and cursor together. The interest generation changes with the cursor.
