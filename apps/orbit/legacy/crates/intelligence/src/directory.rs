//! The people of an embedded host and their credentials.
use intelligence_core::space::valid_id;
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use std::{collections::BTreeMap, fmt};
use subtle::ConstantTimeEq;

pub(crate) struct Directory(BTreeMap<String, String>);

impl Directory {
    pub(crate) fn authenticate(&self, authorization: &str) -> Option<&str> {
        let supplied = authorization.strip_prefix("Bearer ")?;
        let mut found = None;
        for (id, expected) in &self.0 {
            if bool::from(expected.as_bytes().ct_eq(supplied.as_bytes())) {
                found = Some(id.as_str());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_bind_one_space() {
        let token = "a".repeat(32);
        let other = "b".repeat(32);
        for input in [
            format!(r#"{{"one":"{token}","two":"{token}"}}"#),
            format!(r#"{{"one":"{token}","one":"{other}"}}"#),
            format!(r#"{{"../two":"{token}"}}"#),
            r#"{"one":"short"}"#.into(),
        ] {
            assert!(serde_json::from_str::<Directory>(&input).is_err());
        }
        let input = format!(r#"{{"one":"{token}","two":"{other}"}}"#);
        let directory: Directory = serde_json::from_str(&input).unwrap();
        let who = |authorization: &str| directory.authenticate(authorization);
        assert_eq!(who(&format!("Bearer {token}")), Some("one"));
        assert!(who(&token).is_none());
        assert!(who(&format!("Bearer {token}b")).is_none());
    }
}
