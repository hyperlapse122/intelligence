//! The only place that writes SQL, for both dialects.
//!
//! Every write and guard is set-based: its rows travel in one JSON parameter. So one row and 500
//! rows take the same path, and D1 never meets its limit of 100 parameters.
mod staged;

use crate::{
    Column, Guard, Key, Keyed, Kind, Layout, Next, Op, Plan, Row, RowRule, Select, StoreError,
    Table, Value, limits,
    staged::SetMove,
    value::{fits_index, fits_int, fits_text},
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Postgres,
    Sqlite,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Param {
    Int(i64),
    Text(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stmt {
    pub sql: String,
    pub params: Vec<Param>,
}

/// One column each in `commit_guard`, with a CHECK named `guard_<name>`. A guard that fails inserts
/// 0, which aborts the whole transaction or batch. On D1 nothing else can stop a batch half-way.
pub const GUARDS: [&str; 12] = [
    "access",
    "audit",
    "version",
    "absent",
    "before",
    "expired",
    "lease",
    "reader",
    "value",
    "room",
    "abandoned",
    "clean",
];
/// Finds the failed guard in the text or constraint name of a database error.
pub fn failed_guard(error: &str) -> Option<&'static str> {
    // PostgreSQL also names the relation `commit_guard`, which has no such prefix.
    GUARDS.into_iter().find(|name| {
        error
            .split_once(&format!("guard_{name}"))
            .is_some_and(|(_, rest)| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
    })
}

impl Dialect {
    /// Database time in milliseconds. `now()` is wrong on PostgreSQL: it is the start of the
    /// transaction, so a commit that waited for a lock would compare a lease with an old time.
    fn now(self) -> &'static str {
        match self {
            Self::Postgres => "CAST(extract(epoch FROM clock_timestamp()) * 1000 AS BIGINT)",
            Self::Sqlite => "CAST(unixepoch('subsec') * 1000 AS INTEGER)",
        }
    }
    /// Column `i` of the JSON row `j`.
    fn cell(self, i: usize, kind: Kind) -> String {
        let text = match self {
            Self::Postgres => format!("(j.value->>{i})"),
            Self::Sqlite => format!("json_extract(j.value, '$[{i}]')"),
        };
        match (self, kind) {
            (_, Kind::Int | Kind::Time | Kind::Deadline) => format!("CAST({text} AS BIGINT)"),
            (Self::Postgres, Kind::Blob) => format!("decode({text}, 'base64')"),
            _ => text,
        }
    }
    fn output(self, alias: &str, column: &Column) -> String {
        format!("{alias}.{0} AS {0}", column.name)
    }
    fn column_type(self, kind: Kind) -> &'static str {
        match (self, kind) {
            (Self::Postgres, Kind::Int | Kind::Time | Kind::Deadline) => "BIGINT",
            (Self::Sqlite, Kind::Int | Kind::Time | Kind::Deadline) => "INTEGER",
            (Self::Postgres, Kind::Blob) => "BYTEA",
            // The order of SQLite, so cursors and pages agree on both databases.
            (Self::Postgres, Kind::Text) => "TEXT COLLATE \"C\"",
            (Self::Sqlite, Kind::Text | Kind::Blob) => "TEXT",
        }
    }
    /// Bytes as an adapter of this dialect returns them: D1 keeps base64 text.
    pub fn decode(text: &str) -> Result<Vec<u8>, StoreError> {
        BASE64
            .decode(text)
            .map_err(|_| StoreError::Invalid("stored bytes are not base64"))
    }
}

struct Builder {
    dialect: Dialect,
    stmt: Stmt,
}
impl Builder {
    fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            stmt: Stmt {
                sql: String::new(),
                params: Vec::new(),
            },
        }
    }
    fn bind(&mut self, param: Param) -> String {
        self.stmt.params.push(param);
        let n = self.stmt.params.len();
        match self.dialect {
            Dialect::Postgres => format!("${n}"),
            Dialect::Sqlite => format!("?{n}"),
        }
    }
    fn int(&mut self, value: i64) -> Result<String, StoreError> {
        fits_int(value)?;
        Ok(self.bind(Param::Int(value)))
    }
    fn text(&mut self, value: &str) -> Result<String, StoreError> {
        fits_text(value)?;
        Ok(self.bind(Param::Text(value.into())))
    }
    fn value(&mut self, value: &Value) -> Result<String, StoreError> {
        match value {
            Value::Int(v) => self.int(*v),
            Value::Text(v) => self.text(v),
            _ => Err(StoreError::Invalid("a key holds numbers and text only")),
        }
    }
    /// The rows of a JSON array as `j`.
    fn rows(&mut self, rows: String) -> String {
        let bind = self.bind(Param::Text(rows));
        match self.dialect {
            Dialect::Postgres => format!("jsonb_array_elements({bind}::text::jsonb) AS j(value)"),
            Dialect::Sqlite => format!("json_each({bind}) AS j"),
        }
    }
    /// `column` is one of `keys`. On PostgreSQL this must be an index condition and not a join: a
    /// new source is not in the statistics, and the planner would read all of it for each batch.
    fn among(&mut self, column: &str, keys: &[String]) -> Result<String, StoreError> {
        for key in keys {
            fits_text(key)?;
        }
        let bind = self.bind(Param::Text(Json::from(keys).to_string()));
        Ok(match self.dialect {
            Dialect::Postgres => format!(
                "{column} = ANY (ARRAY(SELECT jsonb_array_elements_text({bind}::text::jsonb)))"
            ),
            Dialect::Sqlite => format!("{column} IN (SELECT value FROM json_each({bind}))"),
        })
    }
    /// Limits `alias` to rows that `reader` may see.
    fn readable(
        &mut self,
        table: &Table,
        alias: &str,
        reader: Option<&str>,
    ) -> Result<String, StoreError> {
        let RowRule::Readers { set, list } = &table.rule else {
            return Ok(String::new());
        };
        let reader = reader.ok_or(StoreError::Invalid("the table needs a reader"))?;
        let (id, person) = list_key(list)?;
        let bind = self.text(reader)?;
        Ok(format!(
            " AND EXISTS (SELECT 1 FROM {} r WHERE r.space = {alias}.space AND r.{id} = {alias}.{set} AND r.{person} = {bind})",
            list.name
        ))
    }
    fn done(mut self, sql: String) -> Stmt {
        self.stmt.sql = sql;
        self.stmt
    }
}
fn list_key(list: &Table) -> Result<(&'static str, &'static str), StoreError> {
    match list.key {
        [id, person] => Ok((id.name, person.name)),
        _ => Err(StoreError::Invalid(
            "an access list has the key (id, person)",
        )),
    }
}

/// The version of a versioned table as a column.
const VERSION: Column = Column::new("version", Kind::Int);

/// A query and the columns of its rows.
pub struct Query {
    pub stmt: Stmt,
    pub columns: Vec<Column>,
}

pub fn select(dialect: Dialect, select: &Select) -> Result<Query, StoreError> {
    let query = compile_select(dialect, select)?;
    limits::check(std::slice::from_ref(&query.stmt))?;
    Ok(query)
}
fn compile_select(dialect: Dialect, select: &Select) -> Result<Query, StoreError> {
    match select {
        Select::Keyed(keyed) => select_keyed(dialect, keyed),
        Select::Staged(query) => staged::select(dialect, query),
        Select::Due {
            table,
            of,
            among,
            time,
            lease,
            limit,
        } => {
            let columns = every_column(table);
            let (time, lease) = (time_column(table, time)?, time_column(table, lease)?);
            let mut b = Builder::new(dialect);
            let of = table.column(of).filter(|c| c.kind == Kind::Text);
            let of = of.ok_or(StoreError::Invalid("the table has no such text"))?;
            let among = b.among(&format!("t.{}", of.name), among)?;
            let limit = b.int(page(*limit)?)?;
            let now = dialect.now();
            let sql = format!(
                "SELECT {} FROM {} t WHERE {among} AND t.{time} <= {now} AND t.{lease} <= {now} ORDER BY t.{time} LIMIT {limit}",
                outputs(dialect, "t", &columns),
                table.name
            );
            Ok(Query {
                stmt: b.done(sql),
                columns,
            })
        }
        Select::Over { table, time, limit } => {
            let columns = every_column(table);
            let time = time_column(table, time)?;
            let mut b = Builder::new(dialect);
            let limit = b.int(page(*limit)?)?;
            let sql = format!(
                "SELECT {} FROM {} t WHERE t.{time} <= {} ORDER BY t.{time} LIMIT {limit}",
                outputs(dialect, "t", &columns),
                table.name,
                dialect.now()
            );
            Ok(Query {
                stmt: b.done(sql),
                columns,
            })
        }
    }
}
/// The columns of a select over every space.
fn every_column(table: &Table) -> Vec<Column> {
    let mut columns = vec![Column::new("space", Kind::Text)];
    columns.extend(table.key.iter().chain(table.columns));
    columns.push(VERSION);
    columns
}
fn page(limit: u32) -> Result<i64, StoreError> {
    if limit > limits::PAGE {
        return Err(StoreError::TooLarge("page"));
    }
    Ok(limit.into())
}
fn outputs(dialect: Dialect, alias: &str, columns: &[Column]) -> String {
    let all: Vec<_> = columns.iter().map(|c| dialect.output(alias, c)).collect();
    all.join(", ")
}
fn time_column(table: &Table, name: &str) -> Result<&'static str, StoreError> {
    table
        .column(name)
        .filter(|c| matches!(c.kind, Kind::Time | Kind::Deadline))
        .map(|c| c.name)
        .ok_or(StoreError::Invalid("the table has no such time"))
}

fn select_keyed(dialect: Dialect, keyed: &Keyed) -> Result<Query, StoreError> {
    let table = versioned(keyed.key.table)?;
    let parts = &keyed.key.parts;
    if parts.len() > table.key.len() {
        return Err(StoreError::Invalid("the key has too many parts"));
    }
    let mut columns = Vec::new();
    for name in &keyed.columns {
        let column = table.column(name);
        columns.push(*column.ok_or(StoreError::Invalid("the table has no such column"))?);
    }
    if columns.is_empty() {
        columns.extend(table.key.iter().chain(table.columns));
    }
    columns.push(VERSION);

    let mut b = Builder::new(dialect);
    let mut filter = format!("t.space = {}", b.text(keyed.key.space.as_str())?);
    for (part, column) in parts.iter().zip(table.key) {
        part.check(column)?;
        _ = write!(filter, " AND t.{} = {}", column.name, b.value(part)?);
    }
    let rest = &table.key[parts.len()..];
    let mut direction = "";
    match (&keyed.next, rest.first()) {
        (Next::All, _) => {}
        (Next::Last, Some(_)) => direction = " DESC",
        (Next::After(value), Some(column)) => {
            value.check(column)?;
            _ = write!(filter, " AND t.{} > {}", column.name, b.value(value)?);
        }
        // With more key columns behind it, a list of keys could find more rows than its limit.
        (Next::In(keys), Some(column)) if column.kind == Kind::Text && rest.len() == 1 => {
            let among = b.among(&format!("t.{}", column.name), keys)?;
            _ = write!(filter, " AND {among}");
        }
        _ => return Err(StoreError::Invalid("the key has no such next part")),
    }
    if let Some(until) = keyed.current {
        let until = time_column(table, until)?;
        _ = write!(filter, " AND t.{until} > {}", dialect.now());
    }
    filter += &b.readable(table, "t", keyed.reader.as_deref())?;
    let order: Vec<_> = rest
        .iter()
        .map(|c| format!("t.{}{direction}", c.name))
        .collect();
    let order = if order.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", order.join(", "))
    };
    let limit = b.int(page(keyed.limit)?)?;
    let sql = format!(
        "SELECT {} FROM {} t WHERE {filter}{order} LIMIT {limit}",
        outputs(dialect, "t", &columns),
        table.name
    );
    Ok(Query {
        stmt: b.done(sql),
        columns,
    })
}

fn versioned(table: &'static Table) -> Result<&'static Table, StoreError> {
    if table.layout == Layout::Versioned {
        Ok(table)
    } else {
        Err(StoreError::Invalid("a staged table has its own steps"))
    }
}
/// The cells of a complete key: space, then the parts.
fn key_cells(key: &Key) -> Result<Vec<Json>, StoreError> {
    if key.parts.len() != key.table.key.len() {
        return Err(StoreError::Invalid("the key is not complete"));
    }
    fits_text(key.space.as_str())?;
    fits_index(key_texts(key))?;
    let mut cells = vec![Json::from(key.space.as_str())];
    for (part, column) in key.parts.iter().zip(key.table.key) {
        part.check(column)?;
        cells.push(cell(part));
    }
    Ok(cells)
}
fn key_texts(key: &Key) -> impl Iterator<Item = &str> {
    let parts = key.parts.iter().filter_map(Value::as_text);
    parts.chain([key.space.as_str()])
}
fn cell(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Int(v) => (*v).into(),
        Value::Text(v) => v.as_str().into(),
        Value::Blob(v) => BASE64.encode(v).into(),
        Value::InSeconds(v) => (*v).into(),
    }
}
/// `t.space = <cell 0> AND t.<key 1> = <cell 1> ...`. The space comes from the row too. As a
/// constant it would let PostgreSQL choose the index prefix and read the whole space.
fn key_match(dialect: Dialect, table: &Table, alias: &str) -> String {
    let mut out = format!("{alias}space = {}", dialect.cell(0, Kind::Text));
    for (i, column) in table.key.iter().enumerate() {
        let cell = dialect.cell(i + 1, column.kind);
        _ = write!(out, " AND {alias}{} = {cell}", column.name);
    }
    out
}

/// JSON arrays of `rows`, each small enough for one parameter.
fn pack(rows: Vec<Vec<Json>>) -> Result<Vec<String>, StoreError> {
    let mut out: Vec<String> = Vec::new();
    for row in rows {
        let row = Json::from(row).to_string();
        if row.len() + 2 > limits::ROW_BYTES {
            return Err(StoreError::TooLarge("row"));
        }
        match out.last_mut() {
            Some(last) if last.len() + row.len() + 2 <= limits::ROW_BYTES => {
                last.push(',');
                last.push_str(&row);
            }
            _ => out.push(format!("[{row}")),
        }
    }
    out.iter_mut().for_each(|json| json.push(']'));
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Test {
    Version,
    Absent,
    Before(&'static str),
    Expired(&'static str),
    Lease,
    Reader,
    Value(&'static str),
    Room,
}
/// The JSON rows of one statement, and the table they belong to.
type Group = (Option<&'static Table>, Vec<Vec<Json>>);
/// Guards of one kind on one table run as one statement. By guard name, table name and test.
#[derive(Default)]
struct Guards(BTreeMap<(&'static str, &'static str, Test), Group>);
impl Guards {
    fn add(
        &mut self,
        name: Option<&'static str>,
        key: &Key,
        test: Test,
        more: Vec<Json>,
    ) -> Result<(), StoreError> {
        let table = versioned(key.table)?;
        let own = match test {
            Test::Version => "version",
            Test::Absent => "absent",
            Test::Before(_) => "before",
            Test::Expired(_) => "expired",
            Test::Lease => "lease",
            Test::Reader => "reader",
            Test::Value(_) => "value",
            Test::Room => "room",
        };
        let mut cells = key_cells(key)?;
        cells.extend(more);
        let group = self
            .0
            .entry((name.unwrap_or(own), table.name, test))
            .or_default();
        group.0 = Some(table);
        group.1.push(cells);
        Ok(())
    }
    fn guard(&mut self, name: Option<&'static str>, guard: &Guard) -> Result<(), StoreError> {
        match guard {
            Guard::Version(key, version) => {
                fits_int(*version)?;
                self.add(name, key, Test::Version, vec![(*version).into()])
            }
            Guard::Absent(key) => self.add(name, key, Test::Absent, vec![]),
            Guard::Before(key, column) => {
                let column = time_column(key.table, column)?;
                self.add(name, key, Test::Before(column), vec![])
            }
            Guard::Expired(key, column) => {
                let column = time_column(key.table, column)?;
                self.add(name, key, Test::Expired(column), vec![])
            }
            Guard::Lease { key, holder, fence } => {
                time_column(key.table, "lease_until")?;
                fits_text(holder)?;
                fits_int(*fence)?;
                let more = vec![holder.as_str().into(), (*fence).into()];
                self.add(name, key, Test::Lease, more)
            }
            Guard::Reader(key, person) => {
                fits_text(person)?;
                self.add(name, key, Test::Reader, vec![person.as_str().into()])
            }
            Guard::Value(key, column, number) => {
                let column = key.table.column(column).filter(|c| c.kind == Kind::Int);
                let column = column.ok_or(StoreError::Invalid("the table has no such number"))?;
                fits_int(*number)?;
                let test = Test::Value(column.name);
                self.add(name, key, test, vec![(*number).into()])
            }
        }
    }
    fn compile(self, dialect: Dialect, out: &mut Vec<Stmt>) -> Result<(), StoreError> {
        for ((name, _, test), (table, rows)) in self.0 {
            let Some(table) = table else { continue };
            let n = table.key.len() + 1;
            let now = dialect.now();
            let mut row = format!(
                "SELECT 1 FROM {} t WHERE {}",
                table.name,
                key_match(dialect, table, "t.")
            );
            let must_exist = match test {
                Test::Absent | Test::Room => "",
                _ => "NOT ",
            };
            match test {
                Test::Version => {
                    _ = write!(row, " AND t.version = {}", dialect.cell(n, Kind::Int));
                }
                Test::Absent => {}
                Test::Value(column) => {
                    _ = write!(row, " AND t.{column} = {}", dialect.cell(n, Kind::Int));
                }
                Test::Room => {
                    let max = dialect.cell(n, Kind::Int);
                    _ = write!(row, " AND t.until > {now} AND t.used >= {max}");
                }
                Test::Before(column) => _ = write!(row, " AND t.{column} > {now}"),
                Test::Expired(column) => _ = write!(row, " AND t.{column} <= {now}"),
                Test::Lease => {
                    let (holder, fence) =
                        (dialect.cell(n, Kind::Text), dialect.cell(n + 1, Kind::Int));
                    _ = write!(
                        row,
                        " AND t.holder = {holder} AND t.version = {fence} AND t.lease_until > {now}"
                    );
                }
                Test::Reader => {
                    let RowRule::Readers { set, list } = &table.rule else {
                        return Err(StoreError::Invalid("the table has no access list"));
                    };
                    let (id, person) = list_key(list)?;
                    // The list row is not a key of this plan. The lock makes a revocation wait.
                    let lock = match dialect {
                        Dialect::Postgres => " FOR SHARE OF r",
                        Dialect::Sqlite => "",
                    };
                    row = format!(
                        "SELECT 1 FROM {} t JOIN {} r ON r.space = t.space AND r.{id} = t.{set} WHERE {} AND r.{person} = {}{lock}",
                        table.name,
                        list.name,
                        key_match(dialect, table, "t."),
                        dialect.cell(n, Kind::Text)
                    );
                }
            }
            for json in pack(rows)? {
                let mut b = Builder::new(dialect);
                let rows = b.rows(json);
                out.push(b.done(format!(
                    "INSERT INTO commit_guard ({name}) SELECT 0 WHERE EXISTS (SELECT 1 FROM {rows} WHERE {must_exist}EXISTS ({row}))"
                )));
            }
        }
        Ok(())
    }
}

/// PostgreSQL locks every key of the plan first and in one order. Each later statement then takes
/// its snapshot after the locks. They are advisory, because an absent row cannot be locked, and
/// they fall into 64 buckets per table and space, because 500 keys would fill the lock table.
#[derive(Default)]
struct Locks(BTreeMap<i64, bool>);
impl Locks {
    fn add(&mut self, key: &Key, exclusive: bool) -> Result<(), StoreError> {
        let hash = |bytes: &[u8]| {
            let digest = Sha256::digest(bytes);
            i64::from_be_bytes(std::array::from_fn(|i| digest[i]))
        };
        let area = hash(format!("{}\0{}", key.table.name, key.space.as_str()).as_bytes());
        let row = hash(Json::from(key_cells(key)?).to_string().as_bytes());
        *self.0.entry(area & !63 | row & 63).or_default() |= exclusive;
        Ok(())
    }
    fn compile(self) -> Stmt {
        let locks: Vec<_> = self
            .0
            .into_iter()
            .map(|(id, x)| Json::from(vec![Json::from(id.to_string()), x.into()]))
            .collect();
        Stmt {
            sql: "SELECT CASE WHEN exclusive THEN pg_advisory_xact_lock(id)::text ELSE pg_advisory_xact_lock_shared(id)::text END FROM (SELECT (value->>0)::bigint AS id, (value->>1)::boolean AS exclusive FROM jsonb_array_elements($1::text::jsonb) ORDER BY 1) l".into(),
            params: vec![Param::Text(Json::from(locks).to_string())],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    Delete,
    Update,
    Insert,
    Count,
}
/// The changed columns in table order, and whether each is a time from now.
type Shape = Vec<(usize, bool)>;
#[derive(Default)]
struct Writes(BTreeMap<(&'static str, Change, Shape), Group>);
impl Writes {
    fn add(&mut self, kind: Change, key: &Key, row: Option<&Row>) -> Result<(), StoreError> {
        let table = versioned(key.table)?;
        let mut cells = key_cells(key)?;
        let mut shape = Shape::new();
        if let Some(row) = row {
            for (i, column) in table.columns.iter().enumerate() {
                match row.get(column.name) {
                    Some(value) => {
                        value.check(column)?;
                        cells.push(cell(value));
                        shape.push((i, matches!(value, Value::InSeconds(_))));
                    }
                    None if kind == Change::Insert && !column.null => {
                        return Err(StoreError::Invalid("a new row needs every column"));
                    }
                    None => {}
                }
            }
            if shape.len() != row.columns().len() {
                return Err(StoreError::Invalid("the table has no such column"));
            }
            let indexed = |name: &str| table.indexes.iter().any(|i| i.columns.contains(&name));
            let more = row.columns().iter().filter(|(name, _)| indexed(name));
            fits_index(key_texts(key).chain(more.filter_map(|(_, v)| v.as_text())))?;
        }
        let group = self.0.entry((table.name, kind, shape)).or_default();
        group.0 = Some(table);
        group.1.push(cells);
        Ok(())
    }
    fn count(&mut self, key: &Key, seconds: u32) -> Result<(), StoreError> {
        let table = versioned(key.table)?;
        let mut cells = key_cells(key)?;
        cells.push(seconds.into());
        let group = self
            .0
            .entry((table.name, Change::Count, Shape::new()))
            .or_default();
        group.0 = Some(table);
        group.1.push(cells);
        Ok(())
    }
    fn compile(self, dialect: Dialect, out: &mut Vec<Stmt>) -> Result<(), StoreError> {
        for ((name, kind, shape), (table, rows)) in self.0 {
            let Some(table) = table else { continue };
            let first = table.key.len() + 1;
            let values: Vec<_> = shape
                .iter()
                .enumerate()
                .map(|(at, (i, from_now))| {
                    let column = &table.columns[*i];
                    let cell = dialect.cell(first + at, column.kind);
                    let value = if *from_now {
                        format!("{} + {cell} * 1000", dialect.now())
                    } else {
                        cell
                    };
                    (column.name, value)
                })
                .collect();
            for json in pack(rows)? {
                let mut b = Builder::new(dialect);
                let rows = b.rows(json);
                let sql = match kind {
                    Change::Count => {
                        let keys: Vec<_> = table.key.iter().map(|c| c.name).collect();
                        let cells: Vec<_> = table
                            .key
                            .iter()
                            .enumerate()
                            .map(|(i, c)| dialect.cell(i + 1, c.kind))
                            .collect();
                        let (now, keys) = (dialect.now(), keys.join(", "));
                        let space = dialect.cell(0, Kind::Text);
                        let until = format!("{now} + {} * 1000", dialect.cell(first, Kind::Int));
                        // SQLite reads `ON` as a join without the WHERE.
                        format!(
                            "INSERT INTO {name} (space, {keys}, used, until, version) SELECT {space}, {}, 1, {until}, 1 FROM {rows} WHERE true ON CONFLICT (space, {keys}) DO UPDATE SET used = CASE WHEN {name}.until <= {now} THEN 1 ELSE {name}.used + 1 END, until = CASE WHEN {name}.until <= {now} THEN excluded.until ELSE {name}.until END, version = {name}.version + 1",
                            cells.join(", ")
                        )
                    }
                    Change::Delete => {
                        let keys: Vec<_> = table.key.iter().map(|c| c.name).collect();
                        let cells: Vec<_> = (0..first)
                            .map(|i| {
                                let kind = if i == 0 {
                                    Kind::Text
                                } else {
                                    table.key[i - 1].kind
                                };
                                dialect.cell(i, kind)
                            })
                            .collect();
                        format!(
                            "DELETE FROM {name} WHERE (space, {}) IN (SELECT {} FROM {rows})",
                            keys.join(", "),
                            cells.join(", ")
                        )
                    }
                    Change::Update => {
                        let sets: String =
                            values.iter().map(|(c, v)| format!("{c} = {v}, ")).collect();
                        format!(
                            "UPDATE {name} SET {sets}version = {name}.version + 1 FROM {rows} WHERE {}",
                            key_match(dialect, table, &format!("{name}."))
                        )
                    }
                    Change::Insert => {
                        let mut names = vec!["space"];
                        names.extend(table.key.iter().map(|c| c.name));
                        names.extend(values.iter().map(|(c, _)| *c));
                        let mut cells = vec![dialect.cell(0, Kind::Text)];
                        cells.extend(
                            table
                                .key
                                .iter()
                                .enumerate()
                                .map(|(i, c)| dialect.cell(i + 1, c.kind)),
                        );
                        cells.extend(values.iter().map(|(_, v)| v.clone()));
                        format!(
                            "INSERT INTO {name} ({}, version) SELECT {}, 1 FROM {rows}",
                            names.join(", "),
                            cells.join(", ")
                        )
                    }
                };
                out.push(b.done(sql));
            }
        }
        Ok(())
    }
}

/// The statements of one commit, in order, for one transaction or one D1 batch. A failing guard of
/// `access` is reported as `access`, one of `audit` or its writes as `audit`. `step` runs after the
/// writes of the plan.
pub fn commit(
    dialect: Dialect,
    access: &[Guard],
    audit: &Plan,
    plan: &Plan,
    step: Option<&SetMove>,
) -> Result<Vec<Stmt>, StoreError> {
    let (mut locks, mut guards, mut writes) =
        (Locks::default(), Guards::default(), Writes::default());
    for (name, list) in [
        (Some("access"), access),
        (Some("audit"), audit.guards.as_slice()),
        (None, plan.guards.as_slice()),
    ] {
        for guard in list {
            guards.guard(name, guard)?;
            locks.add(guard.key(), false)?;
        }
    }
    let mut written = HashSet::new();
    let audited = audit.ops.iter().map(|op| (Some("audit"), op));
    for (name, op) in audited.chain(plan.ops.iter().map(|op| (None, op))) {
        let key = match op {
            Op::Insert(key, row) => {
                guards.guard(name, &Guard::Absent(key.clone()))?;
                writes.add(Change::Insert, key, Some(row))?;
                key
            }
            Op::Update(key, version, row) => {
                guards.guard(name, &Guard::Version(key.clone(), *version))?;
                writes.add(Change::Update, key, Some(row))?;
                key
            }
            Op::Delete(key, version) => {
                guards.guard(name, &Guard::Version(key.clone(), *version))?;
                writes.add(Change::Delete, key, None)?;
                key
            }
            Op::Count { key, max, seconds } => {
                let number = |name| key.table.column(name).is_some_and(|c| c.kind == Kind::Int);
                if !number("used") || time_column(key.table, "until").is_err() {
                    return Err(StoreError::Invalid("the table counts nothing"));
                }
                fits_int(*max)?;
                guards.add(name, key, Test::Room, vec![(*max).into()])?;
                writes.count(key, *seconds)?;
                key
            }
        };
        locks.add(key, true)?;
        // The second write of a key would meet the first one and break the version count.
        if !written.insert((key.table.name, Json::from(key_cells(key)?).to_string())) {
            return Err(StoreError::Invalid("a plan writes a key once"));
        }
    }
    if let Some(step) = step {
        let key = step.collection.head_key(&step.space, &step.source);
        locks.add(&key, true)?;
        let lease = Guard::Lease {
            key,
            holder: step.lease.holder.clone(),
            fence: step.lease.fence,
        };
        guards.guard(None, &lease)?;
    }
    let mut out = Vec::new();
    if dialect == Dialect::Postgres {
        out.push(locks.compile());
    }
    guards.compile(dialect, &mut out)?;
    let mut steps = Vec::new();
    if let Some(step) = step {
        staged::step(dialect, step, &mut out, &mut steps)?;
    }
    writes.compile(dialect, &mut out)?;
    out.append(&mut steps);
    limits::check(&out)?;
    Ok(out)
}

/// The DDL of `tables` and of `commit_guard`, which every database needs.
pub fn schema(dialect: Dialect, tables: &[&Table]) -> String {
    let end = match dialect {
        Dialect::Postgres => ")",
        Dialect::Sqlite => ") STRICT",
    };
    let mut out = String::new();
    for table in tables {
        let mut lines = vec![format!(
            "  space {} NOT NULL",
            dialect.column_type(Kind::Text)
        )];
        let version = (table.layout == Layout::Versioned).then_some(&VERSION);
        for column in table.key.iter().chain(table.columns).chain(version) {
            let null = if column.null { "" } else { " NOT NULL" };
            lines.push(format!(
                "  {} {}{null}",
                column.name,
                dialect.column_type(column.kind)
            ));
        }
        let key: Vec<_> = table.key.iter().map(|c| c.name).collect();
        lines.push(format!("  PRIMARY KEY (space, {})", key.join(", ")));
        _ = writeln!(
            out,
            "CREATE TABLE {} (\n{}\n{end};",
            table.name,
            lines.join(",\n")
        );
        for index in table.indexes {
            let only = index
                .present
                .map_or(String::new(), |c| format!(" WHERE {c} IS NOT NULL"));
            _ = writeln!(
                out,
                "CREATE INDEX {} ON {} ({}){only};",
                index.name,
                table.name,
                index.columns.join(", ")
            );
        }
    }
    let int = dialect.column_type(Kind::Int);
    let guards: Vec<_> = GUARDS
        .iter()
        .map(|g| format!("  {g} {int} CONSTRAINT guard_{g} CHECK ({g} = 1)"))
        .collect();
    _ = writeln!(
        out,
        "-- Always empty. A failed guard inserts 0 and aborts the commit.\nCREATE TABLE commit_guard (\n{}\n{end};",
        guards.join(",\n")
    );
    out
}
