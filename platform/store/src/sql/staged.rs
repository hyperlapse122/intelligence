//! SQL for the steps and queries of [`crate::staged`].
use super::{Builder, Dialect, Query, Stmt, outputs, page};
use crate::staged::{self, CHUNK, Entry, ITEM, SetMove, Step, What};
use crate::{Column, Kind, Layout, StoreError, Value, limits};
use serde_json::Value as Json;
use std::collections::HashSet;
use std::fmt::Write;

/// `i` is visible at generation `g`. `+ 0` keeps both planners on the primary key. Otherwise they
/// may choose the index by generation and read every earlier row.
fn visible(alias: &str, g: &str) -> String {
    format!(
        "{alias}.added_gen + 0 <= {g} AND ({alias}.removed_gen IS NULL OR {alias}.removed_gen > {g})"
    )
}

pub(super) fn select(dialect: Dialect, query: &staged::Query) -> Result<Query, StoreError> {
    let item = query.collection.item;
    let chunk = query.collection.chunk;
    if item.layout != Layout::Staged || chunk.layout != Layout::Staged {
        return Err(StoreError::Invalid("items and chunks are staged tables"));
    }
    let reader = query.reader.as_deref();
    let mut b = Builder::new(dialect);
    let source = format!(
        "i.space = {} AND i.source = {}",
        b.text(query.space.as_str())?,
        b.text(&query.source)?
    );
    let key = Column::new("item_key", Kind::Text);
    let added = Column::new("added_gen", Kind::Int);
    let chunks = Column::new("chunks", Kind::Int);
    let generation = Column::new("generation", Kind::Int);
    // Everything but the body, and then the body.
    let (facts, body) = (&ITEM[1..5], ITEM[5]);
    let mut facts = [&[key, added], facts].concat();
    // A publisher clears away rows that it may not show, so it names no reader.
    let listed = |b: &mut Builder| match reader {
        Some(_) => b.readable(item, "i", reader),
        None => Ok(String::new()),
    };

    let (columns, from) = match &query.what {
        What::Page {
            generation,
            after,
            limit,
        } => {
            let (g, after) = (b.int(*generation)?, b.text(after)?);
            let rule = b.readable(item, "i", reader)?;
            let limit = b.int(page(*limit)?)?;
            let from = format!(
                "{} i WHERE {source} AND i.item_key > {after} AND {}{rule} ORDER BY i.item_key LIMIT {limit}",
                item.name,
                visible("i", &g)
            );
            (facts, from)
        }
        What::Items { generation, keys } => {
            if keys.len() > limits::PAGE as usize {
                return Err(StoreError::TooLarge("page"));
            }
            let g = b.int(*generation)?;
            let among = b.among("i.item_key", keys)?;
            let rule = b.readable(item, "i", reader)?;
            facts.push(body);
            let from = format!(
                "{} i WHERE {source} AND {among} AND {}{rule} ORDER BY i.item_key",
                item.name,
                visible("i", &g)
            );
            (facts, from)
        }
        What::Chunks {
            generation,
            key,
            from,
            limit,
        } => {
            let (g, key, first) = (b.int(*generation)?, b.text(key)?, b.int(*from)?);
            let rule = b.readable(item, "i", reader)?;
            let limit = b.int(page(*limit)?)?;
            // The outer join keeps the number of declared chunks when none is stored.
            let columns = vec![Column::nullable("idx", Kind::Int), CHUNK[0]];
            let sql = format!(
                "SELECT {}, i.chunks AS chunks FROM {} i LEFT JOIN {} c ON c.space = i.space AND c.source = i.source AND c.item_key = i.item_key AND c.added_gen = i.added_gen AND c.idx >= {first} WHERE {source} AND i.item_key = {key} AND {}{rule} ORDER BY c.idx LIMIT {limit}",
                outputs(dialect, "c", &columns),
                item.name,
                chunk.name,
                visible("i", &g)
            );
            return Ok(Query {
                stmt: b.done(sql),
                columns: [columns, vec![chunks]].concat(),
            });
        }
        What::Added {
            from: old,
            to,
            after,
            limit,
        } => {
            // The cursor alone bounds the range. With `added_gen > old` as a second condition
            // SQLite seeks to `old` and reads all earlier pages again.
            let to = b.int(*to)?;
            let (g, key) = cursor(&mut b, *old, after)?;
            let rule = b.readable(item, "i", reader)?;
            let limit = b.int(page(*limit)?)?;
            let from = format!(
                "{} i WHERE {source} AND i.added_gen <= {to} AND (i.removed_gen IS NULL OR i.removed_gen > {to}) AND (i.added_gen, i.item_key) > ({g}, {key}){rule} ORDER BY i.added_gen, i.item_key LIMIT {limit}",
                item.name
            );
            (facts, from)
        }
        What::Removed {
            from: old,
            to,
            after,
            limit,
        } => {
            let (old_g, to) = (b.int(*old)?, b.int(*to)?);
            let (g, key) = cursor(&mut b, *old, after)?;
            // The reader saw the old row and sees no new one: it is gone, or its readers changed.
            let (saw, sees) = (
                b.readable(item, "i", reader)?,
                b.readable(item, "n", reader)?,
            );
            let limit = b.int(page(*limit)?)?;
            // A count, not NOT EXISTS: PostgreSQL turns that into a join of every row with every row.
            let sql = format!(
                "SELECT i.item_key AS item_key, i.removed_gen AS generation FROM {0} i WHERE {source} AND i.added_gen + 0 <= {old_g} AND i.removed_gen <= {to} AND (i.removed_gen, i.item_key) > ({g}, {key}){saw} AND (SELECT count(*) FROM {0} n WHERE n.space = i.space AND n.source = i.source AND n.item_key = i.item_key AND {1}{sees}) = 0 ORDER BY i.removed_gen, i.item_key LIMIT {limit}",
                item.name,
                visible("n", &to)
            );
            return Ok(Query {
                stmt: b.done(sql),
                columns: vec![Column::new("item_key", Kind::Text), generation],
            });
        }
        What::Staged { generation, limit } => {
            let (g, limit) = (b.int(*generation)?, b.int(page(*limit)?)?);
            let rule = listed(&mut b)?;
            let from = format!(
                "{} i WHERE {source} AND i.added_gen = {g}{rule} ORDER BY i.item_key LIMIT {limit}",
                item.name
            );
            (vec![key, chunks], from)
        }
        What::Marked { generation, limit } => {
            let (g, limit) = (b.int(*generation)?, b.int(page(*limit)?)?);
            let rule = listed(&mut b)?;
            let from = format!(
                "{} i WHERE {source} AND i.removed_gen = {g}{rule} ORDER BY i.item_key LIMIT {limit}",
                item.name
            );
            (vec![key], from)
        }
        What::Dead { limit } => {
            let limit = b.int(page(*limit)?)?;
            let rule = listed(&mut b)?;
            let from = format!(
                "{} i WHERE {source} AND i.removed_gen <= (SELECT h.floor FROM {} h WHERE {}){rule} ORDER BY i.removed_gen, i.item_key LIMIT {limit}",
                item.name,
                query.collection.head.name,
                source.replace("i.", "h.")
            );
            (vec![key, chunks], from)
        }
    };
    let sql = format!("SELECT {} FROM {from}", outputs(dialect, "i", &columns));
    Ok(Query {
        stmt: b.done(sql),
        columns,
    })
}
/// Starts behind everything of generation `old`.
fn cursor(
    b: &mut Builder,
    old: i64,
    after: &(i64, String),
) -> Result<(String, String), StoreError> {
    Ok(if after.0 > old {
        (b.int(after.0)?, b.text(&after.1)?)
    } else {
        (b.int(old.saturating_add(1))?, b.text("")?)
    })
}

/// Adds the guards of a step to `guards` and its writes to `writes`. The caller guards the lease.
pub(super) fn step(
    dialect: Dialect,
    step: &SetMove,
    guards: &mut Vec<Stmt>,
    writes: &mut Vec<Stmt>,
) -> Result<(), StoreError> {
    let c = step.collection;
    let (item, chunk) = (c.item.name, c.chunk.name);
    let start = || -> Result<_, StoreError> {
        let mut b = Builder::new(dialect);
        b.text(step.space.as_str())?;
        b.text(&step.source)?;
        let one = match dialect {
            Dialect::Postgres => "space = $1 AND source = $2",
            Dialect::Sqlite => "space = ?1 AND source = ?2",
        };
        Ok((b, one))
    };
    // `+ 0` as in `visible`.
    let delete_added = |generation: i64, keys: &[String], writes: &mut Vec<Stmt>| {
        for table in [chunk, item] {
            let (mut b, source) = start()?;
            let g = b.int(generation)?;
            let among = b.among("item_key", keys)?;
            writes.push(b.done(format!(
                "DELETE FROM {table} WHERE {source} AND added_gen + 0 = {g} AND {among}"
            )));
        }
        Ok::<_, StoreError>(())
    };
    let mut forbid_mine = |generation: i64| {
        // A late copy of this message must not touch what the same publisher staged since.
        let (mut b, source) = start()?;
        let (g, fence) = (b.int(generation)?, b.int(step.lease.fence)?);
        guards.push(b.done(format!(
            "INSERT INTO commit_guard (abandoned) SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM {} WHERE {source} AND generation = {g} AND fence < {fence})",
            c.stage.name
        )));
        Ok::<_, StoreError>(())
    };
    match &step.step {
        Step::Write { generation, rows } => {
            let named = named(step, rows)?;
            if !named.is_empty() {
                delete_added(*generation, &named, writes)?;
                let (mut b, source) = start()?;
                let g = b.int(*generation)?;
                let among = b.among("item_key", &named)?;
                writes.push(b.done(format!(
                    "UPDATE {item} SET removed_gen = {g} WHERE {source} AND removed_gen IS NULL AND {among}"
                )));
            }
            insert_rows(dialect, step, *generation, rows, writes)?;
        }
        Step::Drop { generation, keys } => {
            forbid_mine(*generation)?;
            delete_added(*generation, keys, writes)?;
        }
        Step::Restore { generation, keys } => {
            forbid_mine(*generation)?;
            let (mut b, source) = start()?;
            let g = b.int(*generation)?;
            let among = b.among("item_key", keys)?;
            writes.push(b.done(format!(
                "UPDATE {item} SET removed_gen = NULL WHERE {source} AND removed_gen = {g} AND {among}"
            )));
        }
        Step::Clean { generation } => {
            forbid_mine(*generation)?;
            for column in ["added_gen", "removed_gen"] {
                let (mut b, source) = start()?;
                let g = b.int(*generation)?;
                guards.push(b.done(format!(
                    "INSERT INTO commit_guard (clean) SELECT 0 WHERE EXISTS (SELECT 1 FROM {item} WHERE {source} AND {column} = {g})"
                )));
            }
        }
        Step::Sweep { keys } => {
            // The floor comes from the head, so this can never delete a row that a reader sees.
            // COALESCE keeps SQLite off the index by `removed_gen`, which it reads from the start.
            let (mut b, source) = start()?;
            let floor = format!("(SELECT floor FROM {} WHERE {source})", c.head.name);
            let among = b.among("item_key", keys)?;
            writes.push(b.done(format!(
                "DELETE FROM {chunk} WHERE {source} AND {among} AND (SELECT count(*) FROM {item} i WHERE i.space = {chunk}.space AND i.source = {chunk}.source AND i.item_key = {chunk}.item_key AND i.added_gen = {chunk}.added_gen AND i.removed_gen + 0 <= {floor}) > 0"
            )));
            let (mut b, source) = start()?;
            let among = b.among("item_key", keys)?;
            writes.push(b.done(format!(
                "DELETE FROM {item} WHERE {source} AND COALESCE(removed_gen, 9007199254740991) <= {floor} AND {among}"
            )));
        }
    }
    let (mut b, source) = start()?;
    let seconds = b.int(step.lease.seconds.into())?;
    writes.push(b.done(format!(
        "UPDATE {} SET lease_until = {} + {seconds} * 1000 WHERE {source}",
        c.head.name,
        dialect.now()
    )));
    Ok(())
}

/// The keys of the items and removals. Their old rows go first.
fn named(step: &SetMove, rows: &[Entry]) -> Result<Vec<String>, StoreError> {
    let (mut keys, mut named) = (HashSet::new(), Vec::new());
    for row in rows {
        row.size(&step.space, &step.source)?;
        if !row.joins(&mut keys) {
            return Err(StoreError::Invalid("a step replaces a key before its rows"));
        }
        match row {
            Entry::Item(item) => named.push(item.key.clone()),
            Entry::Removed(key) => named.push(key.clone()),
            Entry::Chunk(_) => {}
        }
    }
    Ok(named)
}
fn insert_rows(
    dialect: Dialect,
    step: &SetMove,
    generation: i64,
    rows: &[Entry],
    writes: &mut Vec<Stmt>,
) -> Result<(), StoreError> {
    let blob = |bytes: &[u8]| super::cell(&Value::Blob(bytes.to_vec()));
    let row = |key: &str, more: Vec<Json>| {
        let (space, source) = (step.space.as_str(), step.source.as_str());
        let mut cells = vec![space.into(), source.into(), key.into(), generation.into()];
        cells.extend(more);
        cells
    };
    let (mut items, mut chunks) = (Vec::new(), Vec::new());
    for entry in rows {
        match entry {
            Entry::Item(i) => items.push(row(
                &i.key,
                vec![
                    i.digest.as_str().into(),
                    i.readers.as_deref().into(),
                    i.size.into(),
                    i.chunks.into(),
                    i.sealed.as_deref().map_or(Json::Null, blob),
                ],
            )),
            Entry::Chunk(c) => chunks.push(row(&c.key, vec![c.index.into(), blob(&c.sealed)])),
            Entry::Removed(_) => {}
        }
    }
    let c = step.collection;
    let item_columns = [staged::ITEM_KEY, &ITEM[1..]].concat();
    let chunk_columns = [staged::CHUNK_KEY, CHUNK].concat();
    for (table, columns, rows) in [
        (c.item.name, item_columns, items),
        (c.chunk.name, chunk_columns, chunks),
    ] {
        let (mut names, mut cells) = (String::from("space"), dialect.cell(0, Kind::Text));
        for (i, column) in columns.iter().enumerate() {
            _ = write!(names, ", {}", column.name);
            _ = write!(cells, ", {}", dialect.cell(i + 1, column.kind));
        }
        for json in super::pack(rows)? {
            let mut b = Builder::new(dialect);
            let rows = b.rows(json);
            writes.push(b.done(format!(
                "INSERT INTO {table} ({names}) SELECT {cells} FROM {rows}"
            )));
        }
    }
    Ok(())
}
