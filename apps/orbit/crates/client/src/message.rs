use crate::{reply::Reply, state::*};
use orbit_rules::{goal::GoalError, merge::MergeError};
use orbit_types::{
    Command, DraftHead, EventDraft, PersonId, RequestId, Resolution, Revision, Space,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What the platform supplies with every event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Env {
    /// Unix milliseconds.
    pub now: i64,
    /// A new random id for a write that this event may create.
    pub id: RequestId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// The issuer confirmed the person, or the app starts with a stored sign-in.
    SignedIn {
        person: PersonId,
        #[serde(default)]
        saved: Option<Saved>,
    },
    SignedOut,
    /// The time passed [`Client::next_deadline`], or the app came back to the front.
    Tick,
    ConnectionLost,
    /// Exchange changes for one space, or for every space on the device.
    Sync {
        space: Option<Space>,
    },
    /// `epoch` and `call` are those of the [`Effect::Send`] that this answers.
    Reply {
        space: Space,
        epoch: u64,
        call: u64,
        reply: Reply,
    },
    /// The answer to [`Effect::Unseal`].
    Unsealed {
        space: Space,
        epoch: u64,
        unsent: Box<Unsent>,
    },
    /// An answer or a search result of the server arrived. `epoch` is from when it was asked.
    /// Without [`Effect::ShowAnswer`] or [`Effect::HoldAnswer`] it is thrown away.
    Answered {
        space: Space,
        epoch: u64,
        evidence: Revision,
    },
    /// The activity poll reported the current evidence.
    EvidenceSeen {
        space: Space,
        epoch: u64,
        evidence: Revision,
    },
    EditDraft {
        space: Space,
        /// What the editor held before this change: the text, and the revision that
        /// [`crate::Replica::draft`] gave with the text that the person started from.
        shown: DraftHead,
        text: String,
    },
    /// `question` is the request id of the draft whose conflict was on screen, and `head` is the
    /// revision of the other version. An answer to any other question is refused.
    ResolveDraft {
        space: Space,
        question: RequestId,
        head: Revision,
        resolution: Resolution,
    },
    DiscardDraft {
        space: Space,
    },
    /// The person has seen the list of past merges up to the one with the id `last`.
    MergeSeen {
        space: Space,
        last: RequestId,
    },
    QueueGoal {
        space: Space,
        title: String,
        query: String,
        #[serde(default)]
        events: Vec<EventDraft>,
        /// The queued goal that this one corrects.
        #[serde(default)]
        replaces: Option<RequestId>,
    },
    DiscardGoal {
        space: Space,
        id: RequestId,
    },
}

/// The parts found on the device at the start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub person: PersonId,
    pub spaces: BTreeMap<Space, SavedSpace>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSpace {
    pub rows: Option<Rows>,
    pub index: Option<Index>,
    pub unsent: Held,
}

/// Carried out in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Answer with [`Event::Reply`] and the same space, epoch and call.
    Send {
        epoch: u64,
        call: u64,
        command: Command,
    },
    /// Encrypt and replace the stored part. Unsent edits have their own key.
    Store {
        space: Space,
        part: StoredPart,
    },
    /// Delete the key first, then the data. An interrupted deletion continues at the next start.
    Erase {
        target: EraseTarget,
        /// Edits that the server never confirmed and that are now gone.
        lost_edits: usize,
    },
    /// Close the key of the unsent edits. They stay stored.
    Seal {
        space: Space,
        edits: usize,
    },
    /// The server confirmed the access. Read the unsent edits and answer with
    /// [`Event::Unsealed`].
    Unseal {
        space: Space,
        epoch: u64,
    },
    /// Show the newest answer.
    ShowAnswer {
        space: Space,
    },
    /// Keep the newest answer off the screen until [`Effect::ShowAnswer`].
    HoldAnswer {
        space: Space,
    },
    /// Remove answers and search results from the screen, and throw away an answer that is held.
    HideAnswers {
        space: Space,
    },
    /// The event changed nothing.
    Refused {
        space: Space,
        reason: RefusedEvent,
    },
    SignInRequired,
    SyncEnded {
        space: Space,
        /// Something failed that may work later.
        retry: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredPart {
    Rows(Box<Rows>),
    Index(Box<Index>),
    /// Keep the count readable without the key. It is needed when the edits are erased.
    Unsent {
        edits: usize,
        unsent: Box<Unsent>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EraseTarget {
    Account,
    Space(Space),
    Rows(Space),
    Index(Space),
    Unsent(Space),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusedEvent {
    /// The lease ended, or the space was never synchronized.
    NotReadable,
    /// The policy switched the feature off.
    NotAllowed,
    Goal(GoalError),
    /// Only the personal space has calendars.
    EventsInTeam,
    QueueFull,
    /// The goal was sent or removed.
    Gone,
    /// The goal was sent and it is not known whether the server accepted it. It is sent again
    /// unchanged until the server says so.
    Busy,
    /// The question that was answered is not open. Another one may be.
    NoConflict,
    Merge(MergeError),
}
