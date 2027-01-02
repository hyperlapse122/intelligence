# Import knowledge into a personal or team space

See [live readers](../apps/orbit/README.md) for scheduled and event-driven collection, and [retrieval](retrieval.md) for hybrid search.

The embedded library accepts complete exports. The host reads files or
obtains authorized responses and passes text to the adapters. No adapter
opens a path, calls a service or schedules work.

## Import a team repository

```rust
use intelligence::{Access, Batch, Error, Hit, Host, Scope, Sources, Teams};

# fn main() -> Result<(), Error> {
let host = Host::open(r#"{"ada":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#, "{}")?;
let mut teams = Teams::open("{}")?;
let mut sources = Sources::open("{}")?;
teams.set_access("design", "ada", Some(Access::Editor))?;
sources.set_access("bugs", "ada", Some(Access::Editor))?;

let brain = host.brain("Bearer aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", &mut teams)?;
let team = Scope::Team("design");
let issues = r#"[{"number":7,"title":"Launch","body":"Friday"}]"#;
brain.refresh(&mut sources, team, "bugs", 1, Batch::github("example/app", issues)?)?;
let hits = brain.search_with_sources(&sources, &[team], "Friday", 10)?;
assert!(matches!(&hits[..], [Hit::Imported { item, .. }]
    if item.citation == "https://github.com/example/app/issues/7"));
# Ok(())
# }
```

## Choose the input

- `Batch::documents(&[("notes/plan.md", "Launch on Friday")])` accepts path
  labels and UTF-8 text. Use a different source ID for each document root.
- `Batch::github("example/app", issues)` accepts a JSON array of issues
  from one repository. Each issue has a number, title and nullable body.
- `Batch::slack("example", "C123", messages)` accepts a JSON array of
  messages from one channel, such as
  `[{"ts":"1700000000.000001","text":"Launch on Friday"}]`.

Each batch accepts up to 1,024 unique items. Text is limited to 65,536 bytes
per item and JSON input to 8 MiB. Document paths must be relative. Use a
workspace subdomain and six fractional timestamp digits for Slack.

## Publish and revoke

Use a globally unique source ID. A trusted operator grants access separately
for each source. The first successful refresh binds the ID to a person or
team and an origin. Verify the intended destination and upstream permissions
before granting access. Split exports with different audiences into separate
sources. An editor needs edit access to both the source and its destination.
Personal scope always refers to the authenticated person.

Supply a positive generation and the **entire** collection. Missing records
are deleted. Never pass a partial page, a failed fetch or a single day's
messages as a complete replacement. A higher generation with an empty
collection clears the source. Repeating the same generation and content is
safe. Older or conflicting versions fail. Save `Sources::snapshot()`
atomically after success, even after clearing a source. It contains plaintext
and the last generation. Restore it with `Sources::open` and restore current
grants separately. Use a single writer.

Pass `None` to `set_access` to revoke a grant. Upstream permission changes
require the operator to update grants or refresh content. Search skips
sources without a grant and rejects a request for any unauthorized team.
Within each selected scope, notes precede imported items ordered by source
and item ID. All hits share the 64-result limit. Existing `Brain::search`
and personal memory tools never include imports. Treat imported text as
untrusted data and keep combined results private to the caller.
