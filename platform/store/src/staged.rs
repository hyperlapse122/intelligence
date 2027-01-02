//! Staged publication. A publisher writes the next generation of a source in bounded batches, and
//! one small commit on the head row makes it visible. An item is visible at generation g when it
//! was added at or before g and not removed by g.
use crate::value::{fits, fits_index, fits_int, fits_text};
use crate::{Column, Index, Key, Kind, Row, Space, StoreError, Table, Value, limits};
use std::collections::HashSet;

/// The tables of one kind of source. Declare it and its tables as `static`, because rights are
/// registered by address and a `const` may have another one at every use. Build each [`Table`] with
/// the columns of this module. `head` and `stage` are versioned, `item` and `chunk` are staged. The
/// version of a head row is its fence, and the version of a stage row counts its batches.
#[derive(Debug)]
pub struct Collection {
    pub head: &'static Table,
    pub stage: &'static Table,
    pub item: &'static Table,
    pub chunk: &'static Table,
}

pub const SOURCE_KEY: &[Column] = &[Column::new("source", Kind::Text)];
pub const HEAD: &[Column] = &[
    Column::new("generation", Kind::Int),
    // Readers below this generation start again.
    Column::new("floor", Kind::Int),
    Column::new("holder", Kind::Text),
    Column::new("lease_until", Kind::Deadline),
    // Of the batches that made this generation. Tells a publisher whether its commit arrived.
    Column::new("digest", Kind::Text),
    // State of the app, such as the cursor of the provider.
    Column::nullable("sealed", Kind::Blob),
];
pub const STAGE: &[Column] = &[
    Column::new("generation", Kind::Int),
    Column::new("fence", Kind::Int),
    Column::new("digest", Kind::Text),
];
pub const ITEM_KEY: &[Column] = &[
    Column::new("source", Kind::Text),
    Column::new("item_key", Kind::Text),
    Column::new("added_gen", Kind::Int),
];
pub const ITEM: &[Column] = &[
    Column::nullable("removed_gen", Kind::Int),
    Column::new("digest", Kind::Text),
    Column::nullable("readers", Kind::Text),
    Column::new("size", Kind::Int),
    Column::new("chunks", Kind::Int),
    // Set when the item has no chunks.
    Column::nullable("sealed", Kind::Blob),
];
pub const CHUNK_KEY: &[Column] = &[
    Column::new("source", Kind::Text),
    Column::new("item_key", Kind::Text),
    Column::new("added_gen", Kind::Int),
    Column::new("idx", Kind::Int),
];
pub const CHUNK: &[Column] = &[Column::new("sealed", Kind::Blob)];

/// The indexes of an item table: `<name>_added` and `<name>_removed`.
pub const fn item_indexes(added: &'static str, removed: &'static str) -> [Index; 2] {
    [
        Index {
            name: added,
            columns: &["space", "source", "added_gen", "item_key"],
            present: None,
        },
        Index {
            name: removed,
            columns: &["space", "source", "removed_gen", "item_key"],
            present: Some("removed_gen"),
        },
    ]
}

impl Collection {
    pub fn head_key(&self, space: &Space, source: &str) -> Key {
        Key::new(self.head, space, [source])
    }
    pub fn stage_key(&self, space: &Space, source: &str) -> Key {
        Key::new(self.stage, space, [source])
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub key: String,
    pub digest: String,
    /// The id of the access list. `None` means that nobody may read it, if the table has lists.
    pub readers: Option<String>,
    pub size: i64,
    pub chunks: i64,
    pub sealed: Option<Vec<u8>>,
}
#[derive(Clone, Debug)]
pub struct Chunk {
    pub key: String,
    pub index: i64,
    pub sealed: Vec<u8>,
}

/// One row that a step writes, in the order of the changes.
#[derive(Clone, Debug)]
pub enum Entry {
    Item(Item),
    Chunk(Chunk),
    /// The key is not visible in the generation of the step.
    Removed(String),
}
impl Entry {
    /// An item or a removal replaces every row that its key already has in the generation. So no
    /// row of that key may come before it in the same step.
    pub fn joins<'a>(&'a self, keys: &mut HashSet<&'a str>) -> bool {
        match self {
            Self::Item(Item { key, .. }) | Self::Removed(key) => keys.insert(key),
            Self::Chunk(chunk) => {
                keys.insert(&chunk.key);
                true
            }
        }
    }
    /// Bytes of the row in a statement, at most. Refuses a row that no step could ever write.
    pub fn size(&self, space: &Space, source: &str) -> Result<usize, StoreError> {
        let (key, texts, numbers, body) = match self {
            Self::Item(i) => (
                &i.key,
                [i.digest.as_str(), i.readers.as_deref().unwrap_or_default()],
                [i.size, i.chunks],
                i.sealed.as_deref(),
            ),
            Self::Chunk(c) => (&c.key, [""; 2], [c.index, 0], Some(c.sealed.as_slice())),
            Self::Removed(key) => (key, [""; 2], [0; 2], None),
        };
        // Pages and feeds start behind the empty key.
        fits(!key.is_empty())?;
        fits_index([space.as_str(), source, key])?;
        for text in [space.as_str(), source, key].into_iter().chain(texts) {
            fits_text(text)?;
        }
        for number in numbers {
            fits_int(number)?;
        }
        let body = body.map_or(0, |b| b.len().div_ceil(3) * 4);
        // Four numbers of up to 20 digits, and the punctuation.
        let texts = [space.as_str(), source, key].into_iter().chain(texts);
        let size = body + texts.map(limits::json_bytes).sum::<usize>() + 100;
        if size > limits::ROW_BYTES {
            return Err(StoreError::TooLarge("row"));
        }
        Ok(size)
    }
}

/// What a publisher holds. Every step checks it and renews it for `seconds`.
#[derive(Clone, Debug)]
pub struct Lease {
    pub holder: String,
    pub fence: i64,
    pub seconds: u32,
}

/// One bounded step of the holder of the lease. Only a publisher of `platform-identity` can commit
/// one, because a step on its own does not know which generation is open.
#[derive(Clone, Debug)]
pub struct SetMove {
    pub collection: &'static Collection,
    pub space: Space,
    pub source: String,
    pub lease: Lease,
    pub step: Step,
}
#[derive(Clone, Debug)]
pub enum Step {
    /// Writes rows for an unpublished generation. The last write of a key wins.
    Write { generation: i64, rows: Vec<Entry> },
    /// Deletes rows that an earlier publisher added to an unpublished generation.
    Drop { generation: i64, keys: Vec<String> },
    /// Takes back its removals. Runs after every added row is gone, or a key has two rows.
    Restore { generation: i64, keys: Vec<String> },
    /// Checks that nothing of the unpublished generation is left.
    Clean { generation: i64 },
    /// Deletes dead versions of these keys at or below the floor.
    Sweep { keys: Vec<String> },
}

/// Reads of staged tables. `Access` pins the generation.
#[derive(Clone, Debug)]
pub struct Query {
    pub collection: &'static Collection,
    pub space: Space,
    pub source: String,
    /// As in [`crate::Keyed::reader`]. Only a publisher reads staged, marked and dead rows without.
    pub reader: Option<String>,
    pub what: What,
}
#[derive(Clone, Debug)]
pub enum What {
    /// Visible items in key order, without their bodies.
    Page {
        generation: i64,
        after: String,
        limit: u32,
    },
    /// Some visible items with their bodies.
    Items { generation: i64, keys: Vec<String> },
    /// Chunks of a visible item, from `from` on. Each row also has the number that the item
    /// declares, and an item without any such chunk gives one row without `idx`.
    Chunks {
        generation: i64,
        key: String,
        from: i64,
        limit: u32,
    },
    /// Items that are new or changed after generation `from`, as seen at `to`.
    Added {
        from: i64,
        to: i64,
        after: (i64, String),
        limit: u32,
    },
    /// Keys that the reader saw at `from` and no longer sees at `to`.
    Removed {
        from: i64,
        to: i64,
        after: (i64, String),
        limit: u32,
    },
    /// Keys and chunk counts of rows added for an unpublished generation.
    Staged { generation: i64, limit: u32 },
    /// Keys of rows removed for an unpublished generation.
    Marked { generation: i64, limit: u32 },
    /// Keys and chunk counts of rows that no reader above the floor can see.
    Dead { limit: u32 },
}
impl What {
    /// The generations that must still be readable, oldest and newest. `None` for the publisher.
    pub fn pinned(&self) -> Option<(i64, i64)> {
        match self {
            Self::Page { generation, .. }
            | Self::Items { generation, .. }
            | Self::Chunks { generation, .. } => Some((*generation, *generation)),
            Self::Added { from, to, .. } | Self::Removed { from, to, .. } => Some((*from, *to)),
            Self::Staged { .. } | Self::Marked { .. } | Self::Dead { .. } => None,
        }
    }
}

/// The first head row of a source, held by its creator.
pub fn first_head(holder: &str, seconds: u32) -> Row {
    Row::new()
        .set("generation", 0)
        .set("floor", 0)
        .set("holder", holder)
        .set("lease_until", Value::InSeconds(seconds))
        .set("digest", "")
}
