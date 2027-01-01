use crate::{Session, Status};
use std::collections::BTreeSet;

pub struct Pending<'a> {
    pub session: &'a str,
    pub operation: &'a str,
    pub due: u64,
    pub version: u64,
    /// None until the host starts this occurrence with next.
    pub status: Option<&'a Status>,
}

impl Session<'_> {
    /// All outstanding occurrences in submission order, including blocked followers.
    pub fn pending(&self) -> impl Iterator<Item = Pending<'_>> {
        self.data
            .turns
            .iter()
            .filter(|t| !t.withdrawn && !t.finished())
            .map(|t| Pending {
                session: &t.session,
                operation: &t.operation,
                due: t.due,
                version: t.version,
                status: t.run.as_ref().map(|run| &run.status),
            })
    }

    /// Earliest timer for a session without an active run. Resume active work separately.
    pub fn next_wake(&self) -> Option<u64> {
        let busy: BTreeSet<_> = self
            .pending()
            .filter(|p| p.status.is_some())
            .map(|p| p.session)
            .collect();
        self.pending()
            .filter(|p| !busy.contains(p.session))
            .map(|p| p.due)
            .min()
    }
}
