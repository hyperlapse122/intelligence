use crate::{Error, secret};
use platform_store::Space;
use platform_vault::Entropy;

/// The id of a person, team or device: 1 to 64 characters of `[A-Za-z0-9_-]`. So it needs no
/// escaping in a key, a header or a path, and has no separator that could name something else.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Id(String);
impl Id {
    pub fn parse(text: &str) -> Result<Self, Error> {
        let fits = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        if (1..=64).contains(&text.len()) && text.bytes().all(fits) {
            Ok(Self(text.into()))
        } else {
            Err(Error::Forbidden("id"))
        }
    }
    pub(crate) fn random(entropy: &dyn Entropy) -> Result<Self, Error> {
        Ok(Self(secret::random::<16>(entropy)?))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub(crate) fn space(&self) -> Space {
        Space::new(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_has_1_to_64_plain_characters() {
        let longest = "x".repeat(64);
        for good in ["a", "A-z_09", longest.as_str()] {
            assert_eq!(Id::parse(good).map(|id| id.0), Ok(good.into()));
        }
        let long = "x".repeat(65);
        for bad in [
            "",
            " a",
            "a\n",
            "a.b",
            "a/b",
            "a:b",
            "a\0",
            "é",
            "가",
            long.as_str(),
        ] {
            assert_eq!(Id::parse(bad), Err(Error::Forbidden("id")), "{bad:?}");
        }
    }
}
