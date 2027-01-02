use super::{Embedder, Error, Hit, Scope, cosine_similarity, text, vector};
use std::collections::BTreeMap;

const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Document<T> {
    team: Option<T>,
    source: Option<T>,
    id: T,
}

impl Document<&str> {
    fn owned(&self) -> Document<String> {
        Document {
            team: self.team.map(str::to_owned),
            source: self.source.map(str::to_owned),
            id: self.id.into(),
        }
    }
}

impl Document<String> {
    fn borrowed(&self) -> Document<&str> {
        Document {
            team: self.team.as_deref(),
            source: self.source.as_deref(),
            id: &self.id,
        }
    }
}

fn document<'a>(hit: &Hit<'a>) -> Document<&'a str> {
    match hit {
        Hit::Personal(note) => Document {
            team: None,
            source: None,
            id: note.key,
        },
        Hit::Team { team, key, .. } => Document {
            team: Some(team),
            source: None,
            id: key,
        },
        Hit::Imported {
            scope,
            source,
            item,
            ..
        } => Document {
            team: match scope {
                Scope::Personal => None,
                Scope::Team(team) => Some(team),
            },
            source: Some(source),
            id: &item.id,
        },
    }
}

type Key = (Document<String>, String);

struct Cached {
    title: String,
    body: String,
    vector: Box<[f64]>,
    bytes: usize,
}

/// In-memory document vectors for indexed retrieval.
///
/// Each query with a positive limit keeps only unchanged documents visible to
/// that request. Switching people or receiving an authorization error discards
/// previous entries. If the cache fills, remaining documents are still scored.
pub struct EmbeddingIndex {
    person: String,
    entries: BTreeMap<Key, Cached>,
    max_entries: usize,
    bytes: usize,
}

impl EmbeddingIndex {
    /// Limit the number of cached document and model pairs. A zero capacity
    /// disables caching. Retained keys, text and vectors also have a byte cap.
    pub fn new(max_entries: usize) -> Self {
        Self {
            person: String::new(),
            entries: BTreeMap::new(),
            max_entries,
            bytes: 0,
        }
    }

    pub(super) fn retain(&mut self, person: &str, hits: &[Hit<'_>]) {
        if self.person != person {
            self.entries.clear();
            self.bytes = 0;
            person.clone_into(&mut self.person);
        }
        if self.entries.is_empty() {
            return;
        }
        let current: BTreeMap<_, _> = hits.iter().map(|hit| (document(hit), text(hit))).collect();
        self.entries.retain(|(id, _), entry| {
            let keep =
                current.get(&id.borrowed()) == Some(&(entry.title.as_str(), entry.body.as_str()));
            if !keep {
                self.bytes -= entry.bytes;
            }
            keep
        });
    }

    pub(super) fn cosine(
        &mut self,
        model_id: &str,
        model: &dyn Embedder,
        hit: &Hit<'_>,
        title: &str,
        body: &str,
        query: &[f64],
    ) -> Result<f64, Error> {
        let id = document(hit);
        let key = (id.owned(), model_id.to_owned());
        if let Some(entry) = self.entries.get(&key) {
            return cosine_similarity(query, &entry.vector);
        }

        let vector = vector(model, &format!("{title}\n{body}"))?;
        let score = cosine_similarity(query, &vector)?;
        let bytes = size_of::<(Key, Cached)>()
            + id.team.map_or(0, str::len)
            + id.source.map_or(0, str::len)
            + id.id.len()
            + model_id.len()
            + title.len()
            + body.len()
            + size_of_val(vector.as_slice());
        if self.entries.len() < self.max_entries && bytes <= MAX_BYTES - self.bytes {
            self.entries.insert(
                key,
                Cached {
                    title: title.into(),
                    body: body.into(),
                    vector: vector.into_boxed_slice(),
                    bytes,
                },
            );
            self.bytes += bytes;
        }
        Ok(score)
    }
}
