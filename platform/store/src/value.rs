use crate::{Column, Kind, StoreError, Table, limits};

/// The person, team or system area that owns a row.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Space(String);
impl Space {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
    /// Database time plus this many seconds. Only for writes.
    InSeconds(u32),
}
impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::Text(v.into())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}
impl From<Vec<u8>> for Value {
    fn from(v: Vec<u8>) -> Self {
        Self::Blob(v)
    }
}
impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        v.map_or(Self::Null, Into::into)
    }
}
/// JavaScript numbers are exact up to here, and D1 takes its parameters from JavaScript.
const EXACT: i64 = 9_007_199_254_740_991;
/// The one answer to a value that either database would refuse, change or lose. Permanent.
const UNFIT: StoreError = StoreError::Invalid("a value does not fit its column");
pub(crate) fn fits(is: bool) -> Result<(), StoreError> {
    if is { Ok(()) } else { Err(UNFIT) }
}
pub(crate) fn fits_int(v: i64) -> Result<(), StoreError> {
    fits((-EXACT..=EXACT).contains(&v))
}
/// PostgreSQL has no NUL in text.
pub(crate) fn fits_text(v: &str) -> Result<(), StoreError> {
    fits(!v.contains('\0'))
}
/// All text of one index entry together.
pub(crate) fn fits_index<'a>(texts: impl IntoIterator<Item = &'a str>) -> Result<(), StoreError> {
    fits(texts.into_iter().map(str::len).sum::<usize>() <= limits::KEY_BYTES)
}
impl Value {
    pub(crate) fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(v) => Some(v),
            _ => None,
        }
    }
    pub(crate) fn check(&self, column: &Column) -> Result<(), StoreError> {
        match (self, column.kind) {
            (Self::Null, _) => fits(column.null),
            (Self::Int(v), Kind::Int | Kind::Time) => fits_int(*v),
            (Self::Text(v), Kind::Text) => fits_text(v),
            (Self::Blob(_), Kind::Blob) | (Self::InSeconds(_), Kind::Time | Kind::Deadline) => {
                Ok(())
            }
            _ => Err(UNFIT),
        }
    }
}

/// A row, or a prefix of a key for a [`crate::Keyed`] select.
#[derive(Clone, Debug)]
pub struct Key {
    pub table: &'static Table,
    pub space: Space,
    pub parts: Vec<Value>,
}
impl Key {
    pub fn new<V: Into<Value>>(
        table: &'static Table,
        space: &Space,
        parts: impl IntoIterator<Item = V>,
    ) -> Self {
        Self {
            table,
            space: space.clone(),
            parts: parts.into_iter().map(Into::into).collect(),
        }
    }
}

/// Named values. A read returns the selected columns and `version`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row(Vec<(&'static str, Value)>);
impl Row {
    pub fn new() -> Self {
        Self::default()
    }
    #[must_use]
    pub fn set(mut self, column: &'static str, value: impl Into<Value>) -> Self {
        self.0.push((column, value.into()));
        self
    }
    pub fn columns(&self) -> &[(&'static str, Value)] {
        &self.0
    }
    pub fn get(&self, column: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|(name, _)| *name == column)
            .map(|c| &c.1)
    }
    pub fn int(&self, column: &str) -> Result<i64, StoreError> {
        match self.get(column) {
            Some(Value::Int(v)) => Ok(*v),
            _ => Err(StoreError::Invalid("the row has no such number")),
        }
    }
    pub fn text(&self, column: &str) -> Result<&str, StoreError> {
        match self.get(column) {
            Some(Value::Text(v)) => Ok(v),
            _ => Err(StoreError::Invalid("the row has no such text")),
        }
    }
    pub fn blob(&self, column: &str) -> Result<&[u8], StoreError> {
        match self.get(column) {
            Some(Value::Blob(v)) => Ok(v),
            _ => Err(StoreError::Invalid("the row has no such bytes")),
        }
    }
    pub fn version(&self) -> Result<i64, StoreError> {
        self.int("version")
    }
}
impl FromIterator<(&'static str, Value)> for Row {
    fn from_iter<T: IntoIterator<Item = (&'static str, Value)>>(columns: T) -> Self {
        Self(columns.into_iter().collect())
    }
}
