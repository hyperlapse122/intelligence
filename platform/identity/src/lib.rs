//! Who may do what, checked next to the data.
//!
//! A host owns a [`Store`]. A use case gets an [`Access`] instead: one principal, one space and one
//! feature. It refuses everything outside them, and it is the only way to commit, because only this
//! crate can build a [`Sealed`] commit.
//!
//! [`Identity`] turns the proof of an issuer into a [`Person`], who opens an access. Stored jobs
//! open one for the system or for a source.
mod access;
mod audit;
mod code_flow;
mod device;
mod id;
pub mod jobs;
mod people;
mod publication;
mod secret;
mod service;
mod store;
mod sweep;
pub mod tables;
mod token;
mod web;

pub use access::{Access, Error, Intent, RECEIPT, Receipt};
pub use audit::{Entry, History};
pub use device::{ApiRequest, Device, Registration};
pub use id::Id;
pub use people::{Person, Requested};
pub use publication::{Body, Change, Position, Published, Publisher};
pub use secret::Secret;
pub use service::{Host, Http, HttpRequest, HttpResponse, Identity, Settings, Unreachable};
pub use store::{Io, Rows, Sealed, Store};
pub use sweep::sweep;
pub use token::Issuer;
pub use web::{Redirect, WebRequest, WebSession};
