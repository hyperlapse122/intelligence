//! What a client knows while it is offline, and what it still has to send.
//!
//! One synchronous reducer holds the rows, the search index, the unsent edits and the leases.
//! The platform sends the requests, stores the parts and asks again with an [`Event`]. It also
//! supplies the time and a random id, so the same events always give the same result.

mod address;
mod draft;
mod message;
mod outbox;
mod reduce;
mod replica;
mod reply;
mod rights;
mod state;
mod sync;

pub use address::{InvalidAddress, command_url};
pub use draft::{Basis, Change, DraftEdit, MergeState, Outgoing};
pub use message::*;
pub use outbox::QueuedGoal;
pub use reduce::reduce;
pub use reply::{Failure, Reply, read_reply};
pub use state::*;
pub use sync::{Call, OpenCall, Round, Staged};
