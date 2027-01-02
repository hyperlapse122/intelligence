//! Guarded storage for PostgreSQL and D1.
//!
//! An app describes each table as a `static` [`Table`]. Rights are registered by address, and a
//! `const` may have another address at every use. A use case reads with a [`Select`], decides, and
//! builds one [`Plan`] of guards and writes. Only `platform-identity` can turn a plan into a commit.
//! No SQL crosses this port: [`sql`] is the one place that knows both dialects.
pub mod limits;
pub mod sql;
pub mod staged;
mod table;
mod value;

pub use table::{Column, Feature, Index, Kind, Layout, RowRule, Table};
pub use value::{Key, Row, Space, Value};

/// What to do with the key column that follows the prefix.
#[derive(Clone, Debug)]
pub enum Next {
    All,
    Last,
    After(Value),
    /// Only for the last key column, so each key names at most one row.
    In(Vec<String>),
}

/// Rows of one table and space: equality on a prefix of the key, then [`Next`].
#[derive(Clone, Debug)]
pub struct Keyed {
    pub key: Key,
    pub next: Next,
    /// Empty means every column. The version is always included.
    pub columns: Vec<&'static str>,
    /// The person whose access list applies. Required for a table with [`RowRule::Readers`].
    pub reader: Option<String>,
    /// Only rows whose time in this column is later than database time.
    pub current: Option<&'static str>,
    pub limit: u32,
}
impl Keyed {
    pub fn one(key: Key) -> Self {
        Self::first(key, 1)
    }
    pub fn first(prefix: Key, limit: u32) -> Self {
        Self {
            key: prefix,
            next: Next::All,
            columns: Vec::new(),
            reader: None,
            current: None,
            limit,
        }
    }
    pub fn last(prefix: Key) -> Self {
        Self {
            next: Next::Last,
            ..Self::one(prefix)
        }
    }
    pub fn after(prefix: Key, value: impl Into<Value>, limit: u32) -> Self {
        Self {
            next: Next::After(value.into()),
            ..Self::first(prefix, limit)
        }
    }
    pub fn among(prefix: Key, keys: Vec<String>) -> Self {
        let limit = u32::try_from(keys.len()).unwrap_or(u32::MAX);
        Self {
            next: Next::In(keys),
            ..Self::first(prefix, limit)
        }
    }
    #[must_use]
    pub fn only(mut self, columns: &[&'static str]) -> Self {
        self.columns = columns.to_vec();
        self
    }
    #[must_use]
    pub fn readable_by(mut self, person: impl Into<String>) -> Self {
        self.reader = Some(person.into());
        self
    }
    #[must_use]
    pub fn current(mut self, until: &'static str) -> Self {
        self.current = Some(until);
        self
    }
}

#[derive(Clone, Debug)]
pub enum Select {
    Keyed(Keyed),
    Staged(staged::Query),
    /// Rows of every space whose `time` and `lease` are both over by database time, and whose
    /// `of` column holds one of `among`. The limit counts only these.
    Due {
        table: &'static Table,
        of: &'static str,
        among: Vec<String>,
        time: &'static str,
        lease: &'static str,
        limit: u32,
    },
    /// Rows of every space whose `time` is over by database time.
    Over {
        table: &'static Table,
        time: &'static str,
        limit: u32,
    },
}
impl From<Keyed> for Select {
    fn from(keyed: Keyed) -> Self {
        Self::Keyed(keyed)
    }
}

/// A precondition of a commit, checked in the same transaction as the writes.
#[derive(Clone, Debug)]
pub enum Guard {
    /// The row is at this version.
    Version(Key, i64),
    /// There is no such row.
    Absent(Key),
    /// The time in this column is later than database time.
    Before(Key, &'static str),
    /// The time in this column is over by database time.
    Expired(Key, &'static str),
    /// `holder` holds the lease with this fence, and it has not expired.
    Lease {
        key: Key,
        holder: String,
        fence: i64,
    },
    /// The access list of the row names this person.
    Reader(Key, String),
    /// This column holds this number.
    Value(Key, &'static str, i64),
}
impl Guard {
    pub fn key(&self) -> &Key {
        match self {
            Self::Version(key, _)
            | Self::Absent(key)
            | Self::Before(key, _)
            | Self::Expired(key, _)
            | Self::Lease { key, .. }
            | Self::Reader(key, _)
            | Self::Value(key, ..) => key,
        }
    }
}

/// A write with its own precondition. Versions start at 1 and grow by 1.
#[derive(Clone, Debug)]
pub enum Op {
    /// The key must be free.
    Insert(Key, Row),
    /// The row must be at this version. Only the named columns change.
    Update(Key, i64, Row),
    /// The row must be at this version. A key that is used again starts at version 1, so use new
    /// keys where an old reference could come back.
    Delete(Key, i64),
    /// Adds one to the `used` of a window that lasts until `until`, and starts a new window of
    /// `seconds` when there is none or it is over. Fails as `room` when `max` are used. Parallel
    /// counts wait for each other and none is lost.
    Count { key: Key, max: i64, seconds: u32 },
}

/// Guards and writes that take effect together or not at all.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub guards: Vec<Guard>,
    pub ops: Vec<Op>,
}
impl Plan {
    pub fn new() -> Self {
        Self::default()
    }
    #[must_use]
    pub fn guard(mut self, guard: Guard) -> Self {
        self.guards.push(guard);
        self
    }
    #[must_use]
    pub fn insert(mut self, key: Key, row: Row) -> Self {
        self.ops.push(Op::Insert(key, row));
        self
    }
    #[must_use]
    pub fn update(mut self, key: Key, version: i64, row: Row) -> Self {
        self.ops.push(Op::Update(key, version, row));
        self
    }
    #[must_use]
    pub fn delete(mut self, key: Key, version: i64) -> Self {
        self.ops.push(Op::Delete(key, version));
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// This guard failed, one of [`sql::GUARDS`]. Nothing was written.
    Conflict(&'static str),
    /// A limit of [`limits`] would be broken. Nothing was written.
    TooLarge(&'static str),
    /// The plan or select does not fit its tables. Nothing was sent.
    Invalid(&'static str),
    /// The database did not answer. Nothing was written.
    Unavailable(String),
    /// The reply was lost. The commit may have been applied.
    Unknown,
}
impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(guard) => write!(f, "the guard `{guard}` failed"),
            Self::TooLarge(limit) => write!(f, "too large: {limit}"),
            Self::Invalid(why) => write!(f, "invalid plan: {why}"),
            Self::Unavailable(why) => write!(f, "the database is unavailable: {why}"),
            Self::Unknown => f.write_str("the outcome of the commit is unknown"),
        }
    }
}
impl std::error::Error for StoreError {}
