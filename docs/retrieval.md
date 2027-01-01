# Federated retrieval

Use `Brain::retrieve` for ranked results. The original `search` methods
still perform literal matching in the requested scope order.

## Query a live collection

The trusted application supplies the directory, grants and paths. Load each
configured feed before each query so an update or withdrawal takes effect.
A failed load hides the previous contents. Propagate the error to the caller
if the source is required. Live feeds are excluded from `Sources::snapshot`.
After restart, reload them from the [reader](../apps/orbit/README.md).

```rust,no_run
use intelligence::{Access, Error, Host, Scope, Sources, Teams, WordVectors};
use std::{io::BufReader, fs::File, path::Path};

# fn query(host: &Host, teams: &mut Teams, authorization: &str, key: &[u8; 32]) -> Result<(), Error> {
let model = WordVectors::load(BufReader::new(
    File::open("/srv/brain/models/words.vec").map_err(|_| Error::Missing)?
))?;
let mut sources = Sources::open("{}")?;
sources.set_access("notes", "ada", Some(Access::Reader))?;
sources.load_live("notes", "person:ada", Path::new("/srv/brain/private/notes.feed"), key)?;
let brain = host.brain(authorization, teams)?;
let results = brain.retrieve(&sources, &[Scope::Personal], "열차", 10, Some(&model))?;
# Ok(())
# }
```

Load the model once at startup. Supply a licensed word2vec text file with a
vocabulary size and dimension header. No weights ship with the library.
The local model averages normalized vectors for known tokens. Unknown tokens
contribute nothing. Pass `None` for keyword-only ranking or implement
`Embedder` for another model. It receives the query and every authorized
candidate's title and text. Use a model approved for all selected content.
No text leaves the process with the built-in implementation.

## Ranking and access

The caller selects scopes for the intended audience. The host authenticates
the person. Before scoring, the library checks all requested teams and
excludes sources without a current grant. The same checks apply to live
and manually imported data. Search results never trigger a tool or job.

The lexical score counts distinct case-insensitive query terms in titles
and bodies, weighting titles more heavily. Exact titles and body phrases
earn a bonus. The semantic score is positive cosine similarity. Each score
produces a global rank. Ties share a rank. Reciprocal rank fusion adds
`1 / (60 + rank)` for each matching channel. An item can match either one.
A stable ordering resolves ties independently of the input scope order.
Only then does the library return the requested number of hits, up to 64.
Each result retains the original hit and its source, revision or generation,
citation where available, both optional ranks and the combined score.

## Reuse document vectors

`retrieve` recomputes vectors. Keep an `EmbeddingIndex::new(1024)` per user
and call `brain.retrieve_indexed(&sources, &scopes, "열차", 10, ("v1", &model), &mut index)?`
to reuse unchanged vectors. Change the version when replacing the model.
The in-memory cache has a 16 MiB budget and still scans eligible candidates.
It can hold private text. Drop it on logout. No vector index is stored in PostgreSQL.

## Personal follow-up

After the user selects a personal imported hit, call
`session.remind(&sources, "trip", source, &item.id, generation, due)?`
with a Unix timestamp in seconds. Read `session.due_reminders(&sources, now)`
after refreshing grants and feeds. The reminder references the current item.
Revoked or missing items stay hidden and may reappear if access returns.
Use `session.dismiss_reminder("trip")` to remove it. The host stores IDs
and deadlines. No document body is copied into a prompt or executed.
