//! Who may do what, checked next to the data.
//!
//! A host owns a [`Store`]. A use case gets an [`Access`] instead: one principal, one space and one
//! feature. It refuses everything outside them, and it is the only way to commit, because only this
//! crate can build a [`Sealed`] commit.
mod access;
pub mod jobs;
mod publication;
mod store;

pub use access::{Access, Error, Intent, RECEIPT, Receipt};
pub use publication::{Body, Change, Position, Publisher};
pub use store::{Io, Rows, Sealed, Store};
