# Scoped knowledge agents

A request selects one personal space or one team. The host authenticates
the caller, supplies the policy and grants, and reloads each live feed
before the request. An agent uses only that scope's current notes and
authorized documents. Its graph and answers are computed locally. No
model, vector weights or background indexing service is required.

## Embedded Rust

```rust
use intelligence::{Host, Teams, Sources, Scope, Error, agent::{Request, Response}};
# fn main() -> Result<(), Error> {
let mut host = Host::open(r#"{"ada":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#, "{}")?;
let mut teams = Teams::open("{}")?;
let sources = Sources::open("{}")?;
let auth = "Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
let mut agent = host.agent(auth, &mut teams, Scope::Personal, &[])?;
agent.run(&sources, Request::Remember {
    key: "launch".into(), expected: 0, value: "Project Atlas ships Friday.".into()
})?;
let Response::Answer(answer) = agent.run(&sources, Request::Ask {
    query: "When does Atlas ship?".into(), limit: 2
})? else { unreachable!() };
assert_eq!(answer.evidence[0].quote, "Project Atlas ships Friday.");
# Ok(())
# }
```

For a team, use `Scope::Team("eng")` and supply the current
[team and source grants](federation.md). Readers can query and rate results.
Only team editors can write shared notes. Personal changes check the
expected revision, including on deletion. Team deletion is unsupported.
After forgetting a personal note, its revision advances. Reuse the returned
revision to create a replacement. A previous snapshot or conversation may
still contain the old value.

The final argument to `Host::agent` is a list of denied features. Empty
means all features are available subject to grants. Construct the agent
with current operator policy for every request. Keep mutable Host, Teams
and Sources private. A feature flag applies to the agent entry point.
The trusted host can still call its underlying APIs directly.

## Personal automation and team feeds

[Build the private runner](../apps/orbit/life.md) and configure
`Personal` with the authenticated person's own token and database.
The runner persists the Rust snapshot in encrypted PostgreSQL. Each
configured personal feed participates by default. Use `"knowledge": false`
on a feed to exclude it from agent queries and recommendations.
The separate `extract` flag controls date extraction.

Add the following section to the operator configuration for read-only
team feeds. The account must be listed in `members`, the feed must belong
to `team:eng`, and each item must grant that person access. Keep this
configuration outside caller control and reload it when membership changes.

```json
{
  "teams": {
    "eng": {
      "members": ["ada"],
      "permissions": {"feedback": false},
      "feeds": {
        "design": {"path": "/srv/brain/eng/design.feed", "key_env": "ENG_KEY"}
      }
    }
  }
}
```

The Python bridge uses a read-only team grant for these feeds. Shared
team notes managed by the embedded application require its Rust Teams
instance. The personal agent never imports team results into life operations.

```python
question = {"action": "ask", "query": "Atlas 출시일", "limit": 2}
personal = app.knowledge(question)
team = app.knowledge(question, team="eng")
if not personal["answer"]["abstained"]:
    evidence = personal["answer"]["evidence"][0]
    ref = evidence["citation"]
    source = app.knowledge({"action": "resolve", "citation": ref})["document"]
    raw = source[evidence["field"]].encode("utf-8")
    assert raw[evidence["start"]:evidence["end"]].decode() == evidence["quote"]
    app.knowledge({"action": "feedback", "citation": ref, "signal": "useful"})
graph = app.knowledge({"action": "graph", "query": "Atlas", "limit": 12})
suggestions = app.knowledge({"action": "recommend", "limit": 5})
audit = app.knowledge({"action": "audit", "after": 0})
```

Request limits are 1 through 64. The seven feature names are `ask`,
`graph`, `recommend`, `resolve`, `feedback`, `memory` and `audit`.
Set false in the existing `permissions` map to disable a feature. Team
settings can only narrow access. Disabling `read` blocks this entire API.
Disabling `local` prevents explicit memory changes. For personal memory
use `{"action":"remember","key":"book","expected":0,"value":"TODO: return book"}`
and `{"action":"forget","key":"book","expected":1}` after explicit user input.
Never map source text or model output directly to mutation requests.

## Evidence and limits

- Graph queries use ranked documents. An empty graph query uses stable
  source order. The extractor recognizes handles, project tags, English
  and Korean project labels, wiki links, and explicit owner or assignee
  fields. Co-mentions do not imply ownership. Names are surface forms.
  Two people with the same name can coincide. The parser scans the first
  256 KiB per field, accepts labels up to 512 bytes, keeps 128 mentions
  per document and limits co-mention edges to 4,096. Check `truncated`.
- Answers quote the best lexical passage and at most one other passage
  sharing an explicit person or project mention. Both quotes carry a
  versioned citation and half-open UTF-8 byte range. A join shows shared
  context. It cannot establish causality or resolve contradictory claims.
  No matching terms yields `abstained: true`. Re-resolve citations before
  displaying saved answers. A changed version or withdrawn grant invalidates
  the old reference. Previously delivered copies cannot be recalled.
- Feedback is private to the person and scope. `useful` breaks answer ties
  and suggests related documents. `dismiss` hides that version from
  suggestions and lowers its tie priority. `reset` clears the rating.
  Feedback is keyed by a fingerprint of the exact citation. Disabling
  feedback suppresses personalization. A new feed generation needs new
  feedback. No automatic model training occurs.
- Personal daily and weekly reports include up to five suggestions by
  default. A configured notification endpoint receives these excerpts.
  Turn off `recommend` to omit them. The summary model does not receive
  these additional suggestions. Action lines and related documents are
  advisory and never run tools or create tasks.
- Audit records retain the latest 512 decisions per authenticated person
  and scope, with sequence, UTC seconds, feature and outcome. The report
  excludes the current audit read. The records contain no queries or bodies.
  Persist the host snapshot after allowed and denied requests. Failures
  before agent dispatch, such as invalid credentials or unreadable feeds,
  are outside this log. It is a bounded operational history, not an
  immutable compliance archive.

See [advanced reasoning and long-term audit](../apps/orbit/advanced.md) for the PostgreSQL coordinator.
