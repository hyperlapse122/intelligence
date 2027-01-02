use serde::{Deserialize, Serialize};
use std::fmt;

/// The text is not a valid id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidId;

impl fmt::Display for InvalidId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid id")
    }
}

impl std::error::Error for InvalidId {}

macro_rules! text_id {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidId;

            fn try_from(text: String) -> Result<Self, InvalidId> {
                if text.is_empty() { Err(InvalidId) } else { Ok(Self(text)) }
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.0
            }
        }
    )+};
}

text_id! {
    PersonId,
    TeamId,
    DocumentId,
    /// Names one row of the replica, whatever its collection.
    RowKey,
    /// Opaque. Two revisions are equal or different, never older or newer.
    Revision,
    /// Opaque position in a change feed.
    Cursor,
}

/// 32 lowercase hexadecimal digits. The client makes one for each write, and the server uses it
/// to recognise a write that it has already committed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RequestId(String);

impl RequestId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RequestId {
    type Error = InvalidId;

    fn try_from(text: String) -> Result<Self, InvalidId> {
        let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if text.len() == 32 && text.bytes().all(hex) {
            Ok(Self(text))
        } else {
            Err(InvalidId)
        }
    }
}

impl From<RequestId> for String {
    fn from(id: RequestId) -> String {
        id.0
    }
}

/// Where data lives. On the wire it is `personal` or `team:<id>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Space {
    Personal,
    Team(TeamId),
}

impl TryFrom<String> for Space {
    type Error = InvalidId;

    fn try_from(text: String) -> Result<Self, InvalidId> {
        match text.strip_prefix("team:") {
            Some(team) => Ok(Self::Team(team.to_owned().try_into()?)),
            None if text == "personal" => Ok(Self::Personal),
            None => Err(InvalidId),
        }
    }
}

impl From<Space> for String {
    fn from(space: Space) -> String {
        match space {
            Space::Personal => "personal".into(),
            Space::Team(team) => format!("team:{}", team.0),
        }
    }
}
