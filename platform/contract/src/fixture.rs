//! The tables of an imaginary app.
use crate::world::{Fail, World};
use platform_identity::{
    Access, Store,
    jobs::{self, Job, Task},
    tables,
};
use platform_store::{
    Column, Feature, Index, Key, Kind, Layout, RowRule, Space, Table,
    sql::{self, Dialect},
    staged::{self, Collection},
};

pub const NOTES: Feature = Feature("notes");
pub const SOURCES: Feature = Feature("sources");
const BOTH: &[Feature] = &[NOTES, SOURCES];

const ID: &[Column] = &[Column::new("id", Kind::Text)];
pub static NOTE: Table = Table::new(
    "note",
    ID,
    &[
        Column::nullable("text", Kind::Text),
        Column::nullable("number", Kind::Int),
        Column::nullable("sealed", Kind::Blob),
        Column::nullable("until", Kind::Time),
    ],
    &[NOTES],
    &[NOTES],
);
/// The same features as `note`, but not a table of the task.
pub static DIARY: Table = Table::new("diary", ID, &[], &[NOTES], &[NOTES]);
/// Notes may read it, and only sources may change it.
pub static GRANT: Table = Table::new("source_grant", ID, &[], BOTH, &[SOURCES]);
pub static LIST: Table = Table::new(
    "reader",
    &[
        Column::new("list", Kind::Text),
        Column::new("person", Kind::Text),
    ],
    &[],
    BOTH,
    BOTH,
);
const LISTED: RowRule = RowRule::Readers {
    set: "readers",
    list: &LIST,
};
pub static DOCUMENT: Table = Table {
    rule: LISTED,
    ..Table::new(
        "document",
        ID,
        &[
            Column::nullable("readers", Kind::Text),
            Column::new("text", Kind::Text),
        ],
        &[NOTES],
        &[NOTES],
    )
};
/// Named like tables of the task, with fewer checks than those have.
pub static FAKE_DOCUMENT: Table = Table {
    name: "document",
    read: BOTH,
    write: BOTH,
    rule: RowRule::Space,
    ..DOCUMENT
};
static FAKE_ITEM: Table = Table {
    name: "item",
    rule: RowRule::Space,
    ..ITEM
};
pub static FAKE_SOURCE: Collection = Collection {
    item: &FAKE_ITEM,
    ..SOURCE
};
pub static LINE: Table = Table::new(
    "line",
    &[
        Column::new("list", Kind::Text),
        Column::new("number", Kind::Int),
    ],
    &[],
    &[NOTES],
    &[NOTES],
);

pub static HEAD: Table = Table::new(
    "source_head",
    staged::SOURCE_KEY,
    staged::HEAD,
    &[SOURCES],
    &[SOURCES],
);
static STAGE: Table = Table::new(
    "source_stage",
    staged::SOURCE_KEY,
    staged::STAGE,
    &[SOURCES],
    &[SOURCES],
);
static ITEM_INDEXES: [Index; 2] = staged::item_indexes("item_added", "item_removed");
static ITEM: Table = Table {
    layout: Layout::Staged,
    rule: LISTED,
    indexes: &ITEM_INDEXES,
    ..Table::new(
        "item",
        staged::ITEM_KEY,
        staged::ITEM,
        &[SOURCES],
        &[SOURCES],
    )
};
static CHUNK: Table = Table {
    layout: Layout::Staged,
    ..Table::new(
        "chunk",
        staged::CHUNK_KEY,
        staged::CHUNK,
        &[SOURCES],
        &[SOURCES],
    )
};
pub static SOURCE: Collection = Collection {
    head: &HEAD,
    stage: &STAGE,
    item: &ITEM,
    chunk: &CHUNK,
};

pub static RECORD_HEAD: Table = Table::new("record_head", ID, &[], &[NOTES], &[NOTES]);
pub static RECORD: Table = Table::new(
    "record",
    ID,
    &[
        Column::new("digest", Kind::Text),
        Column::new("body", Kind::Text),
    ],
    &[NOTES],
    &[NOTES],
);
pub static BODY: Table = Table::new(
    "record_body",
    ID,
    &[Column::new("sealed", Kind::Blob)],
    &[NOTES],
    &[NOTES],
);

pub static TASK: Task = Task {
    name: "contract",
    tables: &[
        &NOTE,
        &GRANT,
        &LIST,
        &DOCUMENT,
        &LINE,
        &RECORD_HEAD,
        &RECORD,
        &BODY,
    ],
    collections: &[&SOURCE],
};

/// A second worker, which leaves the jobs of [`TASK`] alone.
pub static WATCH: Task = Task {
    name: "watch",
    tables: &[],
    collections: &[&SOURCE],
};
/// Plays the part of time: it ends a lease early. A real task never names a head as its table.
pub static CLOCK: Task = Task {
    name: "clock",
    tables: &[&HEAD],
    collections: &[],
};

/// Tables of identity as somebody with the database in hand sees them. No access of an app can.
pub mod opened {
    use super::{BOTH, RowRule, Table, Task, tables};
    macro_rules! opened {
        ($($name:ident)+) => {
            $(pub static $name: Table = Table { read: BOTH, write: BOTH, rule: RowRule::Space, ..tables::$name };)+
            /// Every one of them.
            pub static ALL: Task = Task {
                name: "opened",
                tables: &[$(&$name),+],
                collections: &[],
            };
        };
    }
    opened! { DATA_KEY SUBJECT PERSON MEMBER POLICY SIGN_IN SESSION DEVICE FLOW WINDOW AUDIT_HEAD AUDIT }
}

/// Two kinds of work that nothing else in the suite does.
pub static RETIRED: Task = Task {
    name: "retired",
    tables: &[],
    collections: &[],
};
pub static MAIL: Task = Task {
    name: "mail",
    tables: &[],
    collections: &[],
};

/// The statements that create the database.
pub fn schema(dialect: Dialect) -> Vec<String> {
    let staged: [&Table; 4] = [&HEAD, &STAGE, &ITEM, &CHUNK];
    let tables = [TASK.tables, &staged, &[&DIARY], &tables::ALL].concat();
    sql::schema(dialect, &tables)
        .split_inclusive(";\n")
        .map(Into::into)
        .collect()
}

/// Claims a new job of `task` in `space`, which opens an access.
pub async fn rights(
    store: &dyn Store,
    space: &Space,
    id: &str,
    task: &'static Task,
) -> Result<Job, Fail> {
    jobs::ensure(store, space, id, task, 0).await?;
    let claimed = jobs::claim(store, &[task], "contract", 3600, 1000).await?;
    claimed
        .into_iter()
        .find(|job| job.id == id && job.space == *space)
        .ok_or_else(|| Fail::Broken("the new job was not claimed".into()))
}
impl World<'_> {
    pub fn space(&self, name: &str) -> Space {
        Space::new(format!("{name}-{}", self.run))
    }
    pub async fn rights(&self, space: &Space) -> Result<Job, Fail> {
        rights(self.store, space, "rights", &TASK).await
    }
}
pub fn note(access: &Access<'_>, id: &str) -> Key {
    Key::new(&NOTE, access.space(), [id])
}

/// Replaces `commit_guard`, without the CHECK of one guard. So a control removes a protection in
/// the database, and the code under test has no switch for it.
pub fn guards_without(dialect: Dialect, guard: Option<&str>) -> Vec<String> {
    let mut create = schema(dialect).pop().unwrap_or_default();
    if let Some(guard) = guard {
        create = create.replace(
            &format!(" CONSTRAINT guard_{guard} CHECK ({guard} = 1)"),
            "",
        );
    }
    vec!["DROP TABLE commit_guard".into(), create]
}
