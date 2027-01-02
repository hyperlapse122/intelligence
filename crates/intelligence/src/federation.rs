pub mod agent;
mod retrieval;
pub use retrieval::{Embedder, EmbeddingIndex, Ranked};
mod sources;
use super::{Data, Error, Host, MemoryEntry, valid_id};
use serde::{Deserialize, Serialize};
pub use sources::Sources;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Reader,
    Editor,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    value: String,
    revision: u64,
    author: String,
}

#[derive(Default)]
struct Grants(BTreeMap<String, BTreeMap<String, Access>>);

impl Grants {
    fn role(&self, id: &str, person: &str) -> Option<Access> {
        self.0.get(id)?.get(person).copied()
    }

    fn set(&mut self, id: &str, person: &str, access: Option<Access>) -> Result<(), Error> {
        if !valid_id(id) || !valid_id(person) {
            return Err(Error::Invalid);
        }
        if let Some(role) = access {
            self.0
                .entry(id.into())
                .or_default()
                .insert(person.into(), role);
        } else if let Some(members) = self.0.get_mut(id) {
            members.remove(person);
        }
        Ok(())
    }
}

pub struct Teams {
    notes: BTreeMap<String, BTreeMap<String, Note>>,
    grants: Grants,
}

impl Teams {
    pub fn open(snapshot: &str) -> Result<Self, Error> {
        Ok(Self {
            notes: serde_json::from_str(snapshot).map_err(|_| Error::Invalid)?,
            grants: Grants::default(),
        })
    }

    pub fn snapshot(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.notes)
    }

    pub fn set_access(
        &mut self,
        team: &str,
        person: &str,
        access: Option<Access>,
    ) -> Result<(), Error> {
        self.grants.set(team, person, access)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope<'a> {
    Personal,
    Team(&'a str),
}

#[derive(Debug)]
pub enum Hit<'a> {
    Imported {
        scope: Scope<'a>,
        source: &'a str,
        generation: u64,
        item: &'a crate::Item,
    },
    Personal(MemoryEntry<'a>),
    Team {
        team: &'a str,
        key: &'a str,
        value: &'a str,
        revision: u64,
        author: &'a str,
    },
}

pub struct Brain<'a> {
    person: &'a str,
    personal: Option<&'a Data>,
    teams: &'a mut Teams,
}

impl Host {
    pub fn brain<'a>(
        &'a self,
        authorization: &str,
        teams: &'a mut Teams,
    ) -> Result<Brain<'a>, Error> {
        let person = self
            .directory
            .authenticate(authorization)
            .ok_or(Error::Unauthorized)?
            .id();
        Ok(Brain {
            person,
            personal: self.spaces.get(person),
            teams,
        })
    }
}

impl Brain<'_> {
    fn access(&self, team: &str) -> Result<Access, Error> {
        self.teams
            .grants
            .role(team, self.person)
            .ok_or(Error::Unauthorized)
    }

    pub fn put_team(
        &mut self,
        team: &str,
        key: &str,
        expected: u64,
        value: &str,
    ) -> Result<u64, Error> {
        if self.access(team)? != Access::Editor {
            return Err(Error::Unauthorized);
        }
        if !valid_id(key) || value.len() > 16384 {
            return Err(Error::Invalid);
        }
        let current = self.teams.notes.get(team).and_then(|notes| notes.get(key));
        if current.map_or(0, |note| note.revision) != expected {
            return Err(Error::Conflict);
        }
        let revision = expected.checked_add(1).ok_or(Error::Conflict)?;
        self.teams.notes.entry(team.into()).or_default().insert(
            key.into(),
            Note {
                value: value.into(),
                revision,
                author: self.person.into(),
            },
        );
        Ok(revision)
    }

    pub fn search(
        &self,
        scopes: &[Scope<'_>],
        query: &str,
        limit: usize,
    ) -> Result<Vec<Hit<'_>>, Error> {
        self.search_selected(None, scopes, query, limit.min(64))
    }

    pub fn search_with_sources<'a>(
        &'a self,
        sources: &'a Sources,
        scopes: &[Scope<'_>],
        query: &str,
        limit: usize,
    ) -> Result<Vec<Hit<'a>>, Error> {
        self.search_selected(Some(sources), scopes, query, limit.min(64))
    }

    fn search_selected<'a>(
        &'a self,
        sources: Option<&'a Sources>,
        scopes: &[Scope<'_>],
        query: &str,
        limit: usize,
    ) -> Result<Vec<Hit<'a>>, Error> {
        for scope in scopes {
            if let Scope::Team(team) = scope {
                self.access(team)?;
            }
        }
        let mut seen = BTreeSet::new();
        let mut hits = Vec::new();
        for &scope in scopes {
            if hits.len() == limit {
                break;
            }
            if !seen.insert(scope) {
                continue;
            }
            let remaining = limit - hits.len();
            match scope {
                Scope::Personal => {
                    if let Some(data) = self.personal {
                        hits.extend(data.matches(query).take(remaining).map(Hit::Personal));
                    }
                }
                Scope::Team(id) => {
                    if let Some((team, notes)) = self.teams.notes.get_key_value(id) {
                        hits.extend(
                            notes
                                .iter()
                                .filter(|(k, n)| k.contains(query) || n.value.contains(query))
                                .take(remaining)
                                .map(|(key, n)| Hit::Team {
                                    team,
                                    key,
                                    value: &n.value,
                                    revision: n.revision,
                                    author: &n.author,
                                }),
                        );
                    }
                }
            }
            if let Some(sources) = sources {
                sources.hits(self.person, scope, query, limit - hits.len(), &mut hits);
            }
        }
        Ok(hits)
    }
}
