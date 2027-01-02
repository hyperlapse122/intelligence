use super::{Access, Brain, Error, Grants, Hit, Scope};
use crate::{Batch, Item, valid_id};
use aes_gcm::{
    Aes256Gcm,
    aead::{AeadInOut, KeyInit},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
enum Owner {
    Person(String),
    Team(String),
}

impl Owner {
    fn matches(&self, person: &str, scope: Scope<'_>) -> bool {
        match (self, scope) {
            (Self::Person(id), Scope::Personal) => id == person,
            (Self::Team(id), Scope::Team(team)) => id == team,
            _ => false,
        }
    }

    fn scope(&self) -> Scope<'_> {
        match self {
            Self::Person(_) => Scope::Personal,
            Self::Team(team) => Scope::Team(team),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Collection {
    owner: Owner,
    generation: u64,
    batch: Batch,
    #[serde(skip)]
    windows: BTreeMap<String, [u64; 2]>,
    #[serde(skip)]
    readers: Option<BTreeMap<String, Vec<String>>>,
}

impl Collection {
    fn visible(&self, person: &str, item: &str) -> bool {
        self.readers.as_ref().is_none_or(|acl| {
            acl.get(item)
                .is_some_and(|ids| ids.iter().any(|id| id == person))
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Feed {
    source: String,
    owner: String,
    identity: String,
    expires: u64,
    generation: u64,
    items: BTreeMap<String, CalendarItem>,
    readers: BTreeMap<String, Vec<String>>,
    #[serde(rename = "cursor")]
    _cursor: Option<String>,
}

#[derive(Deserialize)]
struct CalendarItem {
    #[serde(flatten)]
    item: Item,
    window: Option<[u64; 2]>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(u64::MAX, |elapsed| elapsed.as_secs())
}

#[doc = include_str!("../../../../docs/knowledge-sources.md")]
pub struct Sources {
    collections: BTreeMap<String, Collection>,
    grants: Grants,
    live: BTreeMap<String, (Collection, u64)>,
}

impl Sources {
    pub fn open(snapshot: &str) -> Result<Self, Error> {
        Ok(Self {
            collections: serde_json::from_str(snapshot).map_err(|_| Error::Invalid)?,
            grants: Grants::default(),
            live: BTreeMap::new(),
        })
    }

    /// Further restrict a loaded feed for this host request. Never grants source access.
    pub fn exclude_live_documents(&mut self, source: &str, ids: &[String]) -> Result<(), Error> {
        let (collection, _) = self.live.get_mut(source).ok_or(Error::Missing)?;
        let readers = collection.readers.as_mut().ok_or(Error::Unauthorized)?;
        for id in ids {
            readers.remove(id);
        }
        Ok(())
    }

    /// Reload an operator-owned feed before querying. An unsuccessful read hides its previous contents.
    pub fn load_live(
        &mut self,
        source: &str,
        owner: &str,
        path: &std::path::Path,
        key: &[u8; 32],
    ) -> Result<(), Error> {
        if let Some((_, expires)) = self.live.get_mut(source) {
            *expires = 0;
        }
        let file = std::fs::File::open(path).map_err(|_| Error::Missing)?;
        use std::io::Read;
        let mut envelope = Vec::new();
        let max = 256 * 1024 * 1024 + 32;
        file.take(max + 1)
            .read_to_end(&mut envelope)
            .map_err(|_| Error::Invalid)?;
        if envelope.len() < 32 || envelope.len() as u64 > max || !envelope.starts_with(b"IBF1") {
            return Err(Error::Invalid);
        }
        let (header, body) = envelope.split_at_mut(16);
        let (plain, tag) = body.split_at_mut(body.len() - 16);
        let nonce = header[4..].try_into().map_err(|_| Error::Invalid)?;
        let tag = (&*tag).try_into().map_err(|_| Error::Invalid)?;
        Aes256Gcm::new(key.into())
            .decrypt_inout_detached(nonce, b"IBF1feed:v1", (&mut *plain).into(), tag)
            .map_err(|_| Error::Unauthorized)?;
        let feed: Feed = serde_json::from_slice(plain).map_err(|_| Error::Invalid)?;
        if feed.owner != owner || feed.source != source {
            return Err(Error::Unauthorized);
        }
        let owner = match owner.split_once(':') {
            Some(("person", id)) if valid_id(id) => Owner::Person(id.to_owned()),
            Some(("team", id)) if valid_id(id) => Owner::Team(id.to_owned()),
            _ => return Err(Error::Invalid),
        };
        if !valid_id(source)
            || feed.generation == 0
            || feed.identity.is_empty()
            || feed.items.len() > 100_000
            || feed.readers.keys().ne(feed.items.keys())
            || feed.readers.values().flatten().any(|id| !valid_id(id))
            || feed.items.iter().any(|(key, record)| {
                let item = &record.item;
                record
                    .window
                    .is_some_and(|[start, end]| start >= end || end > 253402300799)
                    || key.is_empty()
                    || key.len() > 4096
                    || key != &item.id
                    || item.text.len() > 4 * 1024 * 1024
                    || item.title.len() > 65536
                    || item.citation.is_empty()
                    || item.citation.len() > 8192
            })
        {
            return Err(Error::Invalid);
        }
        if feed.expires <= now() {
            return Err(Error::Missing);
        }
        if self.collections.contains_key(source) {
            return Err(Error::Conflict);
        }
        let windows = feed
            .items
            .iter()
            .filter_map(|(id, r)| Some((id.clone(), r.window?)))
            .collect();
        let batch = Batch {
            origin: feed.identity,
            items: feed.items.into_iter().map(|(id, r)| (id, r.item)).collect(),
        };
        if let Some((old, _)) = self.live.get(source)
            && (old.owner != owner
                || old.batch.origin != batch.origin
                || old.generation > feed.generation
                || (old.generation == feed.generation
                    && (old.batch != batch
                        || old.windows != windows
                        || old.readers.as_ref() != Some(&feed.readers))))
        {
            return Err(Error::Conflict);
        }
        self.live.insert(
            source.to_owned(),
            (
                Collection {
                    owner,
                    generation: feed.generation,
                    windows,
                    readers: Some(feed.readers),
                    batch,
                },
                feed.expires,
            ),
        );
        Ok(())
    }

    pub fn snapshot(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.collections)
    }

    pub fn set_access(
        &mut self,
        source: &str,
        person: &str,
        access: Option<Access>,
    ) -> Result<(), Error> {
        self.grants.set(source, person, access)
    }

    pub(crate) fn calendar<'a>(
        &'a self,
        person: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a Item, [u64; 2])> {
        let clock = now();
        self.live
            .iter()
            .filter(move |(id, (c, expires))| {
                *expires > clock
                    && c.owner.matches(person, Scope::Personal)
                    && self.grants.role(id, person).is_some()
            })
            .flat_map(move |(source, (c, _))| {
                c.windows
                    .iter()
                    .filter(move |(id, _)| c.visible(person, id))
                    .map(move |(id, window)| (source.as_str(), &c.batch.items[id], *window))
            })
    }

    pub(super) fn lease_valid(&self, source: &str) -> bool {
        self.live
            .get(source)
            .is_none_or(|(_, expiry)| *expiry > now())
    }

    pub(crate) fn personal_item(
        &self,
        person: &str,
        source: &str,
        id: &str,
    ) -> Option<(&Item, u64)> {
        self.grants.role(source, person)?;
        let collection = self.collections.get(source).or_else(|| {
            let (collection, expires) = self.live.get(source)?;
            (*expires > now()).then_some(collection)
        })?;
        if !collection.owner.matches(person, Scope::Personal) || !collection.visible(person, id) {
            return None;
        }
        Some((collection.batch.items.get(id)?, collection.generation))
    }

    pub(super) fn hits<'a>(
        &'a self,
        person: &str,
        scope: Scope<'_>,
        query: &str,
        remaining: usize,
        hits: &mut Vec<Hit<'a>>,
    ) {
        let clock = (!self.live.is_empty()).then(now).unwrap_or_default();
        let live = self
            .live
            .iter()
            .filter_map(|(key, (c, expires))| (*expires > clock).then_some((key, c)));
        let matches = self
            .collections
            .iter()
            .chain(live)
            .filter(|(id, c)| {
                c.owner.matches(person, scope) && self.grants.role(id, person).is_some()
            })
            .flat_map(|(source, c)| {
                c.batch
                    .items
                    .values()
                    .filter(|item| {
                        c.visible(person, &item.id)
                            && (item.title.contains(query)
                                || item.text.contains(query)
                                || item.id.contains(query))
                    })
                    .map(move |item| Hit::Imported {
                        scope: c.owner.scope(),
                        source,
                        generation: c.generation,
                        item,
                    })
            });
        hits.extend(matches.take(remaining));
    }
}

impl Brain<'_> {
    pub fn refresh(
        &self,
        sources: &mut Sources,
        scope: Scope<'_>,
        source: &str,
        generation: u64,
        batch: Batch,
    ) -> Result<(), Error> {
        if sources.grants.role(source, self.person) != Some(Access::Editor) {
            return Err(Error::Unauthorized);
        }
        let owner = match scope {
            Scope::Personal => Owner::Person(self.person.into()),
            Scope::Team(team) if self.access(team)? == Access::Editor => Owner::Team(team.into()),
            Scope::Team(_) => return Err(Error::Unauthorized),
        };
        if sources.live.contains_key(source) {
            return Err(Error::Conflict);
        }
        if generation == 0 {
            return Err(Error::Invalid);
        }
        if let Some(current) = sources.collections.get(source) {
            if current.owner != owner {
                return Err(Error::Unauthorized);
            }
            if current.batch.origin != batch.origin || generation < current.generation {
                return Err(Error::Conflict);
            }
            if generation == current.generation {
                return if current.batch == batch {
                    Ok(())
                } else {
                    Err(Error::Conflict)
                };
            }
        }
        sources.collections.insert(
            source.into(),
            Collection {
                owner,
                generation,
                windows: BTreeMap::new(),
                readers: None,
                batch,
            },
        );
        Ok(())
    }
}

impl crate::Session<'_> {
    /// Current unexpired, personally owned items for a configured extraction source.
    pub fn personal_documents<'a>(
        &'a self,
        sources: &'a Sources,
        source: &str,
    ) -> impl Iterator<Item = (u64, &'a Item)> {
        let person = self.person;
        sources
            .live
            .get(source)
            .filter(|(c, expires)| {
                *expires > now()
                    && c.owner.matches(person, Scope::Personal)
                    && sources.grants.role(source, person).is_some()
            })
            .into_iter()
            .flat_map(move |(c, _)| {
                c.batch
                    .items
                    .values()
                    .filter(move |item| c.visible(person, &item.id))
                    .map(move |item| (c.generation, item))
            })
    }
}
