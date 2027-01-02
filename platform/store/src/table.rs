/// A right that an app checks for, such as reading sources. Apps declare their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feature(pub &'static str);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Int,
    Text,
    /// Bytes. D1 keeps them as base64 text, because it returns a BLOB as an array of numbers.
    Blob,
    /// Milliseconds since 1970. The value may come from anywhere.
    Time,
    /// Milliseconds since 1970, written only as "database time plus n seconds".
    Deadline,
}

#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub name: &'static str,
    pub kind: Kind,
    pub null: bool,
}
impl Column {
    pub const fn new(name: &'static str, kind: Kind) -> Self {
        Self {
            name,
            kind,
            null: false,
        }
    }
    pub const fn nullable(name: &'static str, kind: Kind) -> Self {
        Self {
            name,
            kind,
            null: true,
        }
    }
}

#[derive(Debug)]
pub struct Index {
    pub name: &'static str,
    /// Name `space` too where the query has one.
    pub columns: &'static [&'static str],
    /// Only rows where this column is set.
    pub present: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Single rows with a version that the store counts.
    Versioned,
    /// Items or chunks of a [`crate::staged::Collection`]. Only its steps and queries reach them.
    Staged,
}

/// Which rows of a space a person may read or change.
#[derive(Debug)]
pub enum RowRule {
    /// Every row.
    Space,
    /// Rows whose access list names the person. `set` is the column with the id of the list, and
    /// `list` has the key (list id, person). A row without a list has no readers.
    Readers {
        set: &'static str,
        list: &'static Table,
    },
}

/// One table. Every table also has the column `space`, the first part of its primary key.
#[derive(Debug)]
pub struct Table {
    pub name: &'static str,
    pub key: &'static [Column],
    pub columns: &'static [Column],
    pub layout: Layout,
    pub rule: RowRule,
    /// Features that may read the table or use it in a guard.
    pub read: &'static [Feature],
    /// Features that may also change it.
    pub write: &'static [Feature],
    pub indexes: &'static [Index],
}
impl Table {
    /// A table of single rows that every reader of the space may see.
    pub const fn new(
        name: &'static str,
        key: &'static [Column],
        columns: &'static [Column],
        read: &'static [Feature],
        write: &'static [Feature],
    ) -> Self {
        Self {
            name,
            key,
            columns,
            layout: Layout::Versioned,
            rule: RowRule::Space,
            read,
            write,
            indexes: &[],
        }
    }
    pub fn column(&self, name: &str) -> Option<&'static Column> {
        self.key.iter().chain(self.columns).find(|c| c.name == name)
    }
}
