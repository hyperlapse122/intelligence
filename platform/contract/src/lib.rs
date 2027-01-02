//! The storage contract. Every case is one async function over a [`World`]. The same code runs in
//! the native runner against PostgreSQL and inside workerd against D1.
//!
//! To add a case, write the function and name it in the `cases` of its module. `controls` lists
//! guards: the runner removes each from the database, and the case must then end in a violation.
mod bench;
mod fixture;
mod identity;
mod imports;
mod issuer;
mod killed;
mod lab;
mod lost;
mod owed;
mod publication;
mod sessions;
mod storage;
mod tokens;
mod world;

pub use fixture::{DOCUMENT, LIST, NOTE, NOTES, SOURCE, SOURCES, TASK, guards_without, schema};
pub use publication::{ANN, claim, put, query, readers};
pub use world::{Case, Check, Fail, World, conflict, refused, same};

/// Every case, in the order of a run.
pub fn cases() -> Vec<Case> {
    [
        storage::cases(),
        publication::cases(),
        owed::cases(),
        imports::cases(),
        tokens::cases(),
        sessions::cases(),
        lost::cases(),
        identity::cases(),
    ]
    .concat()
}
/// Measurements at the limits. Not part of a normal run.
pub fn benches() -> Vec<Case> {
    bench::cases()
}
/// Three parts around a process that dies: endless work, a look at its progress, the recovery.
pub fn kill_cases() -> Vec<Case> {
    killed::cases()
}
pub fn find(name: &str) -> Option<Case> {
    [cases(), benches(), kill_cases()]
        .concat()
        .into_iter()
        .find(|case| case.name == name)
}
