use crate::{
    draft::{DraftEdit, Outgoing},
    outbox::QueuedGoal,
    sync::{Round, Staged},
};
use orbit_rules::{limit::MAX_OFFLINE_SECONDS, merge::Notice, search};
use orbit_types::{
    Cursor, Document, DocumentId, DraftHead, Feature, Limits, PersonId, RequestId, Revision, Row,
    RowKey, Space, TeamId,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Client {
    /// The epoch of the next replica. Epochs are never used twice, so an answer to an earlier
    /// account or space finds no replica.
    pub next_epoch: u64,
    pub account: Option<Account>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub person: PersonId,
    pub spaces: BTreeMap<Space, Replica>,
}

/// Everything the device holds for one space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Replica {
    pub epoch: u64,
    /// The last request reached the server. Without an offline period, rows exist only then.
    pub online: bool,
    pub rows: Option<Rows>,
    pub index: Option<Index>,
    pub unsent: Held,
    /// The server reported other evidence than the rows have. Until a delta says what is true,
    /// no answer is shown.
    pub is_evidence_open: bool,
    pub answer: Option<Answer>,
    pub staged_rows: Option<Staged<RowKey, Row>>,
    pub staged_index: Option<Staged<DocumentId, Document>>,
    pub round: Option<Round>,
    /// The number of the next request. Numbers are never used twice, so a repeated or late answer
    /// finds no request.
    pub next_call: u64,
}

/// Downloaded data. It is unreadable and erased when the lease ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rows {
    /// When the server last confirmed the access, in Unix milliseconds.
    pub validated: i64,
    pub cursor: Cursor,
    pub rows: BTreeMap<RowKey, Row>,
    pub teams: BTreeSet<TeamId>,
    pub features: BTreeSet<Feature>,
    pub limits: Limits,
    pub evidence: Revision,
    pub draft: DraftHead,
    pub zone: Option<String>,
    pub targets: BTreeMap<String, String>,
    pub agenda_incomplete: bool,
}

/// Names one entry of the list of past merges. One event can list several.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeId {
    /// The random id of the event that listed it.
    pub event: RequestId,
    pub number: usize,
}

/// A text, a merge or a decision that the editor has left behind. Saving `mine` or `theirs` again
/// restores that version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PastMerge {
    pub id: MergeId,
    pub mine: String,
    pub theirs: String,
    pub notices: Vec<Notice>,
}

/// The offline search index. Refreshing the rows does not extend its lease.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub updated: i64,
    /// The offline period when the index was updated.
    pub offline_seconds: u32,
    /// Changes when a document was replaced or removed, not when one was added.
    pub revision: u64,
    pub cursor: Cursor,
    pub partial: bool,
    pub documents: BTreeMap<DocumentId, Document>,
}

/// What the person wrote and the server has not confirmed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unsent {
    /// The save of the draft that the server has to answer first.
    pub outgoing: Option<Outgoing>,
    /// What the person wrote after that.
    pub draft: Option<DraftEdit>,
    pub goals: Vec<QueuedGoal>,
    /// Oldest first. Only [`crate::Event::MergeSeen`] removes them. They are not edits, but they
    /// hold both versions and share the key and the end of the edits.
    pub merges: Vec<PastMerge>,
}

/// Unsent edits outlive the lease of the downloaded rows, but only as a number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Held {
    Open(Box<Unsent>),
    Sealed { edits: usize },
}

/// The newest answer of the server and what it was based on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub evidence: Revision,
    /// Otherwise it is held until a delta confirms its evidence.
    pub is_shown: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub documents: Vec<Document>,
    /// Some sources are missing in the index.
    pub partial: bool,
    /// The results have to leave the screen at this time.
    pub until: i64,
}

impl Default for Held {
    fn default() -> Self {
        Self::Open(Box::default())
    }
}

impl Unsent {
    pub fn edits(&self) -> usize {
        self.goals.len() + usize::from(self.outgoing.is_some() || self.draft.is_some())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.edits() == 0 && self.merges.is_empty()
    }
}

impl Held {
    pub fn edits(&self) -> usize {
        match self {
            Self::Open(unsent) => unsent.edits(),
            Self::Sealed { edits } => *edits,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Open(unsent) if unsent.is_empty())
    }
}

pub(crate) fn period(seconds: u32) -> i64 {
    i64::from(seconds.min(MAX_OFFLINE_SECONDS)) * 1000
}

impl Rows {
    pub fn period(&self) -> i64 {
        period(self.limits.offline_seconds)
    }

    pub fn deadline(&self) -> i64 {
        self.validated + self.period()
    }
}

impl Index {
    fn deadline(&self, rows: &Rows) -> i64 {
        rows.deadline()
            .min(self.updated + period(self.offline_seconds).min(rows.period()))
    }
}

impl Replica {
    pub(crate) fn new(epoch: u64) -> Self {
        Self {
            epoch,
            online: false,
            rows: None,
            index: None,
            unsent: Held::default(),
            is_evidence_open: false,
            answer: None,
            staged_rows: None,
            staged_index: None,
            round: None,
            next_call: 0,
        }
    }

    /// The text for the editor and the head it contains, if it was merged. Every
    /// [`crate::Event::EditDraft`] says which of these texts the person changed.
    pub fn draft(&self, now: i64) -> Option<DraftHead> {
        let rows = self.readable(now)?;
        let Held::Open(unsent) = &self.unsent else {
            return None;
        };
        Some(unsent.shown(&rows.draft))
    }

    /// The rows, unless their lease ended or the clock is before it began.
    pub fn readable(&self, now: i64) -> Option<&Rows> {
        self.rows.as_ref().filter(|rows| {
            if rows.period() == 0 {
                self.online
            } else {
                (rows.validated..rows.deadline()).contains(&now)
            }
        })
    }

    pub(crate) fn index_deadline(&self) -> Option<i64> {
        Some(self.index.as_ref()?.deadline(self.rows.as_ref()?))
    }

    /// Until when results of the server may stay on screen.
    pub fn answer_deadline(&self, now: i64) -> Option<i64> {
        self.readable(now).map(Rows::deadline)
    }

    /// Searches the documents on the device. `None` means that there is no usable index.
    pub fn search(&self, query: &str, now: i64) -> Option<Found> {
        let index = self.index.as_ref()?;
        let until = index.deadline(self.readable(now)?);
        (index.updated..until).contains(&now).then(|| Found {
            documents: search::rank(query, index.documents.values())
                .into_iter()
                .cloned()
                .collect(),
            partial: index.partial,
            until,
        })
    }
}

impl Client {
    pub fn replica(&self, space: &Space) -> Option<&Replica> {
        self.account.as_ref()?.spaces.get(space)
    }

    /// Teams that can be opened now. A team can have a longer offline period than the personal
    /// space, and then only the teams on the device are known.
    pub fn teams(&self, now: i64) -> BTreeSet<TeamId> {
        let Some(account) = &self.account else {
            return BTreeSet::new();
        };
        if let Some(rows) = account
            .spaces
            .get(&Space::Personal)
            .and_then(|personal| personal.readable(now))
        {
            return rows.teams.clone();
        }
        account
            .spaces
            .iter()
            .filter(|(_, replica)| replica.readable(now).is_some())
            .filter_map(|(space, _)| match space {
                Space::Team(team) => Some(team.clone()),
                Space::Personal => None,
            })
            .collect()
    }

    /// When the platform has to send [`crate::Event::Tick`].
    pub fn next_deadline(&self) -> Option<i64> {
        let spaces = self
            .account
            .iter()
            .flat_map(|account| account.spaces.values());
        spaces
            .flat_map(|replica| {
                let rows = replica.rows.as_ref().filter(|rows| rows.period() > 0);
                [
                    rows.map(Rows::deadline),
                    replica.index_deadline(),
                    replica.staged_rows.as_ref().and_then(Staged::deadline),
                    replica.staged_index.as_ref().and_then(Staged::deadline),
                ]
            })
            .flatten()
            .min()
    }
}
