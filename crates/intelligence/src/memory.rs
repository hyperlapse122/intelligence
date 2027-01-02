use super::{Data, Error, Session, valid_id};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemorySource {
    #[default]
    Unknown,
    User,
    Operation {
        session: String,
        operation: String,
    },
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Metadata {
    revision: u64,
    source: MemorySource,
}

#[derive(Debug, Serialize)]
pub struct MemoryEntry<'a> {
    pub key: &'a str,
    pub value: &'a str,
    pub revision: u64,
    pub source: &'a MemorySource,
}

impl Data {
    pub(super) fn matches<'a>(&'a self, query: &str) -> impl Iterator<Item = MemoryEntry<'a>> {
        self.memory
            .iter()
            .filter(move |(k, v)| k.contains(query) || v.contains(query))
            .map(|(k, v)| self.entry(k, v))
    }

    pub(super) fn revision(&self, key: &str) -> u64 {
        self.metadata.get(key).map_or(0, |m| m.revision)
    }

    fn entry<'a>(&'a self, key: &'a str, value: &'a str) -> MemoryEntry<'a> {
        MemoryEntry {
            key,
            value,
            revision: self.revision(key),
            source: self
                .metadata
                .get(key)
                .map_or(&MemorySource::Unknown, |m| &m.source),
        }
    }

    pub(super) fn update(
        &mut self,
        key: &str,
        value: Option<&str>,
        source: MemorySource,
    ) -> Result<(), Error> {
        if !valid_id(key) || value.is_some_and(|v| v.len() > 16384) {
            return Err(Error::Invalid);
        }
        let revision = self.revision(key).checked_add(1).ok_or(Error::Conflict)?;
        self.metadata
            .insert(key.into(), Metadata { revision, source });
        if let Some(value) = value {
            self.memory.insert(key.into(), value.into());
        } else {
            self.memory.remove(key);
        }
        Ok(())
    }
}

impl Session<'_> {
    pub fn remember(&mut self, key: &str, value: &str) -> Result<(), Error> {
        self.data.update(key, Some(value), MemorySource::User)
    }
    pub fn inspect(&self, key: &str) -> Option<MemoryEntry<'_>> {
        let (key, value) = self.data.memory.get_key_value(key)?;
        Some(self.data.entry(key, value))
    }
    /// Literal, case-sensitive matches in key order, capped at 64 entries.
    pub fn search(&self, query: &str, limit: usize) -> Vec<MemoryEntry<'_>> {
        self.data.matches(query).take(limit.min(64)).collect()
    }
    pub fn correct(&mut self, key: &str, revision: u64, value: &str) -> Result<(), Error> {
        self.edit(key, revision, Some(value))
    }
    /// Remove the live value. Prior turns may still contain it.
    pub fn forget(&mut self, key: &str, revision: u64) -> Result<(), Error> {
        self.edit(key, revision, None)
    }
    fn edit(&mut self, key: &str, revision: u64, value: Option<&str>) -> Result<(), Error> {
        if self.data.revision(key) != revision {
            return Err(Error::Conflict);
        }
        if !self.data.memory.contains_key(key) {
            return Err(Error::Missing);
        }
        self.data.update(key, value, MemorySource::User)
    }

    pub(super) fn search_output(
        &self,
        query: &str,
        observed: &mut Vec<(String, u64)>,
    ) -> Result<String, Error> {
        const MAX_BYTES: usize = 8192;
        let mut output = String::from("[");
        for mut hit in self.search(query, 64) {
            let mut item = serde_json::to_string(&hit).map_err(|_| Error::Invalid)?;
            if output.len() + item.len() + 2 > MAX_BYTES {
                if output.len() > 1 {
                    break;
                }
                hit.value = &hit.value[..hit.value.floor_char_boundary(1024)];
                let mut preview = serde_json::to_value(&hit).map_err(|_| Error::Invalid)?;
                preview["truncated"] = true.into();
                item = preview.to_string();
                if item.len() + 2 > MAX_BYTES {
                    break;
                }
            }
            if output.len() > 1 {
                output.push(',');
            }
            observed.push((hit.key.to_owned(), hit.revision));
            output.push_str(&item);
        }
        output.push(']');
        Ok(output)
    }
}
