//! A trusted host provisions one stable storage namespace per user.
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use std::{collections::BTreeMap, fmt};
use subtle::ConstantTimeEq;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Space<'a>(&'a str);

impl<'a> Space<'a> {
    pub fn id(self) -> &'a str {
        self.0
    }
}

#[derive(Clone)]
pub struct Directory(BTreeMap<String, String>);

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl Directory {
    pub fn authenticate(&self, authorization: &str) -> Option<Space<'_>> {
        let supplied = authorization.strip_prefix("Bearer ")?;
        let mut found = None;
        for (id, expected) in &self.0 {
            if bool::from(expected.as_bytes().ct_eq(supplied.as_bytes())) {
                found = Some(Space(id));
            }
        }
        found
    }
}

impl<'de> Deserialize<'de> for Directory {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = Directory;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a private space directory")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Directory, M::Error> {
                let mut entries = BTreeMap::new();
                let mut used = std::collections::BTreeSet::new();
                while let Some((id, token)) = map.next_entry::<String, String>()? {
                    if !valid_id(&id)
                        || token.len() < 32
                        || !token.bytes().all(|b| b.is_ascii_graphic())
                        || !used.insert(token.clone())
                        || entries.insert(id, token).is_some()
                    {
                        return Err(de::Error::custom(
                            "Invalid or duplicate space or credential",
                        ));
                    }
                }
                if entries.is_empty() {
                    return Err(de::Error::custom("Empty space directory"));
                }
                Ok(Directory(entries))
            }
        }
        d.deserialize_map(Entries)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessError {
    Unauthorized,
    Mismatch,
}

impl Directory {
    /// The optional owner assertion can only narrow access to the authenticated space.
    pub fn authorize(
        &self,
        authorization: &str,
        expected: Option<&[u8]>,
    ) -> Result<Space<'_>, AccessError> {
        let space = self
            .authenticate(authorization)
            .ok_or(AccessError::Unauthorized)?;
        if expected.is_some_and(|owner| owner != space.id().as_bytes()) {
            return Err(AccessError::Mismatch);
        }
        Ok(space)
    }
}

/// Accept one quoted, non-negative decimal revision on either host.
pub fn revision<T: std::str::FromStr>(header: &str) -> Option<T> {
    let value = header.strip_prefix('"')?.strip_suffix('"')?;
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}
