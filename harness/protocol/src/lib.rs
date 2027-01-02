//! What an app and the harness send each other. Both sides build these types from here.
mod token;

pub use token::{Call, Claims, MAX_LIFETIME_SECONDS, SigningKey, Token, public_key, sign};

use serde::{Deserialize, Serialize};

pub const MAX_BODY_BYTES: usize = 100_000;
/// Optional. The harness refuses the request when it differs from the space of the token.
pub const SPACE_HEADER: &str = "x-intelligence-space";
/// The run key: 32 bytes in base64url without padding. The harness uses it and never stores it.
pub const SEAL_HEADER: &str = "x-intelligence-seal";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRun {
    pub goal: String,
    pub route: Option<String>,
    /// The harness continues this run on its own. It has no run key then, so the run is stored
    /// readable. Every other run needs the seal header.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
}

/// A change of an existing run, sent as `POST /runs/{id}/{action}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Enqueue,
    Step,
    Approve,
    Reject,
    Receipt,
    Cancel,
    Retry,
    Steer,
    Compact,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Self::Enqueue => "enqueue",
            Self::Step => "step",
            Self::Approve => "approve",
            Self::Reject => "reject",
            Self::Receipt => "receipt",
            Self::Cancel => "cancel",
            Self::Retry => "retry",
            Self::Steer => "steer",
            Self::Compact => "compact",
        }
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// The name under which the harness stores the data of one space of an app.
///
/// An app id has no underscore, so the first one always ends the app id and no two pairs of app
/// and space share a name.
pub fn space_id(app: &str, space: &str) -> Option<String> {
    let id = format!("{app}_{space}");
    (valid_app(app) && !space.is_empty() && valid_id(&id)).then_some(id)
}

fn valid_app(app: &str) -> bool {
    app.len() <= 16
        && app.starts_with(|c: char| c.is_ascii_lowercase())
        && app
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_pairs_of_app_and_space_share_a_name() {
        assert_eq!(space_id("notes", "a_b").as_deref(), Some("notes_a_b"));
        assert_eq!(space_id("notes_a", "b"), None);
        assert_eq!(space_id("notes", &"a".repeat(58)).unwrap().len(), 64);
        for (app, space) in [
            ("", "a"),
            ("Notes", "a"),
            ("1notes", "a"),
            ("notes", ""),
            ("notes", "a/b"),
            ("notes", "a.b"),
            ("notes", "한글"),
        ] {
            assert_eq!(space_id(app, space), None, "{app} {space}");
        }
        assert_eq!(space_id("notes", &"a".repeat(59)), None);
        assert_eq!(space_id(&"a".repeat(17), "a"), None);
    }

    #[test]
    fn identifiers_cannot_leave_a_path_segment() {
        for id in ["", ".", "..", "a/b", "a%2Fb", "a\\b", "你好"] {
            assert!(!valid_id(id));
        }
    }
}
