use crate::{Cursor, DocumentId, Feature, PersonId, RequestId, Revision, RowKey, Space, TeamId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The body of `POST /v1/commands`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub space: Space,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Answered with a [`DeltaPage`].
    Delta { cursor: Option<Cursor> },
    /// Answered with an [`IndexPage`].
    IndexDelta { cursor: Option<Cursor> },
    /// Answered with the new [`DraftHead`].
    SaveDraft(SaveDraft),
    /// Answered with [`Submitted`].
    SubmitGoal(SubmitGoal),
}

/// The server repeats the merge of `base`, `text` and the draft at `expected`, applies the
/// resolution and refuses with [`ErrorCode::Conflict`] when `expected` is no longer the head. It
/// looks for the request id first, because a client sends the same save again after a lost answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveDraft {
    pub request_id: RequestId,
    pub expected: Revision,
    pub base: Revision,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

/// How a person settled a draft that two people changed in the same place. A whole version is also
/// valid where the server finds nothing to ask, because the client may have asked for another
/// reason. Picks are not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    /// The complete local version.
    Mine,
    /// The complete version of the other device or person.
    Theirs,
    /// One pick for each choice, in order.
    Picks(Vec<Pick>),
    /// A whole draft written by the person.
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pick {
    Mine,
    Theirs,
    Combined,
    /// Replaces the lines of the choice. An empty text removes them.
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubmitGoal {
    pub request_id: RequestId,
    pub title: String,
    pub query: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<EventDraft>,
}

/// A calendar event that the person asks to create. Times are Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDraft {
    pub target: String,
    pub title: String,
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Submitted {
    pub id: RequestId,
}

/// A part of the changes since the cursor. Pages are applied together when `more` is false, and
/// the other fields describe the space at the last page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeltaPage {
    pub cursor: Cursor,
    /// The client drops every earlier row. Needed when a feature returns, because the client
    /// dropped its rows when the feature ended.
    pub reset: bool,
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub upserts: Vec<Row>,
    #[serde(default)]
    pub deleted: Vec<RowKey>,
    pub person: PersonId,
    /// Every team the person may read, whatever the space of the request.
    pub teams: BTreeSet<TeamId>,
    pub features: BTreeSet<Feature>,
    pub limits: Limits,
    /// Changes when anything an answer may rest on changes.
    pub evidence: Revision,
    pub draft: DraftHead,
    /// IANA name of the person's zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    /// Calendars that accept events. The value is the calendar an alias stands for.
    #[serde(default)]
    pub targets: BTreeMap<String, String>,
    /// A source could not be read, so the agenda may miss entries.
    #[serde(default)]
    pub agenda_incomplete: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub key: RowKey,
    pub collection: Collection,
    pub value: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Collection {
    Agenda,
    Approvals,
    Goals,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftHead {
    pub revision: Revision,
    pub text: String,
}

/// Limits that the operator sets and a person cannot raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub events: u32,
    pub budget: u32,
    pub offline_seconds: u32,
}

/// A part of the changes of the offline search index, paged like [`DeltaPage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexPage {
    pub cursor: Cursor,
    pub reset: bool,
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub upserts: Vec<Document>,
    #[serde(default)]
    pub deleted: Vec<DocumentId>,
    /// A source could not be read, so a search may miss documents.
    #[serde(default)]
    pub partial: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub id: DocumentId,
    pub source: String,
    pub title: String,
    pub text: String,
    /// Unix seconds.
    pub updated: i64,
    pub vector: Vec<f64>,
}

/// The body of every refusal is `{"error": "<code>"}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The sign-in ended. Nothing was revoked.
    SignInRequired,
    /// The person or device may not do this, or no longer exists.
    Denied,
    Conflict,
    Invalid,
    RateLimited,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub error: ErrorCode,
}
