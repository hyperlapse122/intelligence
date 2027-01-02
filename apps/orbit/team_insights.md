# Team insights

Send a workspace request with a team name and an operation.

```json
{"action":"team_insights","team":"eng","op":"pre","query":"Atlas"}
```

The optional query matches a substring in a document title or body, ignoring case. Use a meeting title to narrow a brief or a project name to find decisions. Each result has an `op` and an `items` array. Each content item has a `kind`, `title`, `text` and `citation`. Pass the citation to `resolve` with the same team.

| Operation | What it returns |
| --- | --- |
| `map` | Active team contacts, relationships and document excerpts |
| `pre` | Agenda, prior decisions, tasks, risks, contacts and background |
| `post` | Recorded outcomes, decisions, action items and dependencies |
| `decisions` | Decisions and superseding entries in matching documents |
| `risks` | Explicit blockers and dependencies. A missing contact in the visible corpus flags a dependency for review. |
| `onboarding` | Numbered reading path through guides, sources, contacts, decisions and tasks |
| `policy` | Effective permissions for the caller in this team |
| `audit` | Up to 100 team insight events for the current administrator in this team. Pass the last `sequence` as `after` for the next page. |

## Writing source notes

Use one labeled entry or relationship per line. Keep older decisions in the source if readers need the history. Include dates and owners in the entry itself.

```text
Guide: Read the Atlas deployment checklist
Atlas | owner | Ada
Atlas | depends on | Billing
Agenda: Review the launch date
Decision: 2027-01-02 Ship Atlas on Friday
Action: Ada confirms Billing readiness by Thursday
Summary: Launch depends on Billing readiness
```

The extractor uses local rules. It matches contacts to active member IDs without regard to case. A missing contact can reflect limited access. The views create no tasks, change no calendars and retain no separate decision history.

## Access and audit

The six content views require read, AI, analysis, ask, index, graph, resolve and reason permissions. Central, team and personal restrictions all apply. The host checks feed readers and directory exclusions. The service verifies the corpus stamp and permissions again before returning content. It sends no data to model providers.

The encrypted audit log records the operation, time and outcome for the caller and team. It omits queries and excerpts. Administrators with audit permission can inspect their own team insight events. The service never combines logs across people.

## Optional model report

Enable `ai.team_reports` on the account and select AI summary when
requesting a content report (`synthesize: true`). Both choices are
required. Orbit sends at most 24 excerpts of 800 characters to the
configured model. Personal records, policy reports and audit events
are excluded. The server verifies the index and exact quotation and
attaches the original citation itself. The model selects and ranks findings.
The report quotes each complete selected item from the local report to
preserve context. It never publishes model paraphrases.
Invalid model output leaves the local report intact. A change in access
or evidence while the model runs blocks delivery of the report.
