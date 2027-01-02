use crate::state::period;
use orbit_types::{Cursor, RequestId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The request that waits for an answer. A space has at most one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenCall {
    pub id: u64,
    pub call: Call,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Call {
    Delta,
    IndexDelta,
    SaveDraft,
    SubmitGoal(RequestId),
}

/// One exchange with the server: rows, the draft, each goal once, then the index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Round {
    pub open: Option<OpenCall>,
    pub rows_due: bool,
    /// The server accepted or refused something, so the rows are read once more at the end.
    pub rows_stale: bool,
    pub index_due: bool,
    pub saves_left: u8,
    pub tried: BTreeSet<RequestId>,
    /// Somebody asked for another exchange while this one ran.
    pub again: bool,
    pub retry: bool,
}

/// Another device can win the race for the draft a few times. Then the next round tries again.
const SAVES_PER_ROUND: u8 = 3;

impl Round {
    pub(crate) fn full() -> Self {
        Self {
            rows_due: true,
            index_due: true,
            ..Self::only_unsent()
        }
    }

    pub(crate) fn only_unsent() -> Self {
        Self {
            open: None,
            rows_due: false,
            rows_stale: false,
            index_due: false,
            saves_left: SAVES_PER_ROUND,
            tried: BTreeSet::new(),
            again: false,
            retry: false,
        }
    }
}

/// Pages that arrived so far. They become visible together. With an offline period a lost
/// connection does not discard them, but they have their own deadline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Staged<K: Ord, V> {
    pub reset: bool,
    pub cursor: Cursor,
    pub upserts: BTreeMap<K, V>,
    pub deleted: BTreeSet<K>,
    /// When the first page arrived, in Unix milliseconds.
    pub since: i64,
    /// The shortest period of the pages.
    pub offline_seconds: u32,
}

pub(crate) struct Page<K, V> {
    pub reset: bool,
    pub cursor: Cursor,
    pub more: bool,
    pub upserts: Vec<(K, V)>,
    pub deleted: Vec<K>,
    pub received: i64,
    pub offline_seconds: u32,
}

pub(crate) enum Progress<K: Ord, V> {
    Complete(Staged<K, V>),
    More,
    /// The page does not continue what the client has.
    Invalid,
}

/// Adds a page. `has_data` says whether the client has rows that changes can apply to.
pub(crate) fn stage<K: Ord + Clone, V>(
    staged: &mut Option<Staged<K, V>>,
    page: Page<K, V>,
    has_data: bool,
) -> Progress<K, V> {
    let before = staged.take();
    let stands_still = page.more && before.as_ref().is_some_and(|s| s.cursor == page.cursor);
    let mut next = match before {
        Some(before) if !page.reset => before,
        None if !page.reset && !has_data => return Progress::Invalid,
        _ => Staged {
            reset: page.reset,
            cursor: page.cursor.clone(),
            upserts: BTreeMap::new(),
            deleted: BTreeSet::new(),
            since: page.received,
            offline_seconds: page.offline_seconds,
        },
    };
    if stands_still {
        return Progress::Invalid;
    }
    next.cursor = page.cursor;
    next.offline_seconds = next.offline_seconds.min(page.offline_seconds);
    for key in page.deleted {
        next.upserts.remove(&key);
        next.deleted.insert(key);
    }
    for (key, value) in page.upserts {
        next.deleted.remove(&key);
        next.upserts.insert(key, value);
    }
    if page.more {
        *staged = Some(next);
        Progress::More
    } else {
        Progress::Complete(next)
    }
}

impl<K: Ord, V> Staged<K, V> {
    /// Without a period, the pages leave with the first failed request instead.
    pub(crate) fn deadline(&self) -> Option<i64> {
        let period = period(self.offline_seconds);
        (period > 0).then_some(self.since + period)
    }

    /// Returns whether an existing entry was replaced or removed.
    pub(crate) fn apply(self, rows: &mut BTreeMap<K, V>) -> bool {
        let mut replaced = self.reset;
        if self.reset {
            rows.clear();
        }
        for key in &self.deleted {
            replaced |= rows.remove(key).is_some();
        }
        for (key, value) in self.upserts {
            replaced |= rows.insert(key, value).is_some();
        }
        replaced
    }
}
