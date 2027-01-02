//! The store on Cloudflare D1.
#![cfg(target_arch = "wasm32")]
use platform_identity::{Io, Rows, Sealed, Store};
use platform_store::{
    Column, Kind, Row, Select, StoreError, Value,
    sql::{self, Dialect, Param, Stmt},
};
use serde_json::{Map, Value as Json};
use worker::{D1Database, D1Result, send::SendFuture, wasm_bindgen::JsValue};

/// Without a D1 session every query runs on the primary, so a read never sees an old replica.
pub struct D1Store(D1Database);
impl D1Store {
    pub fn new(database: D1Database) -> Self {
        Self(database)
    }
    /// One batch is one transaction, for reads too.
    async fn batch(&self, statements: Vec<Stmt>) -> Result<Vec<D1Result>, worker::Error> {
        // D1 refuses an empty batch.
        if statements.is_empty() {
            return Ok(Vec::new());
        }
        let statements = statements.into_iter().map(|stmt| {
            #[expect(clippy::cast_precision_loss, reason = "the store checks the range")]
            let params = stmt.params.into_iter().map(|param| match param {
                Param::Int(v) => JsValue::from_f64(v as f64),
                Param::Text(v) => v.into(),
            });
            let params: Vec<JsValue> = params.collect();
            self.0.prepare(stmt.sql).bind(&params)
        });
        let statements = statements.collect::<Result<_, _>>()?;
        self.0.batch(statements).await
    }
}

/// D1 reports errors as text. This is the only place that reads it.
fn answer(text: &str) -> Option<StoreError> {
    if let Some(guard) = sql::failed_guard(text) {
        Some(StoreError::Conflict(guard))
    } else if text.contains("UNIQUE constraint failed") {
        Some(StoreError::Conflict("absent"))
    } else if text.contains("SQLITE_TOOBIG") {
        Some(StoreError::TooLarge("row"))
    } else if text.contains("SQLITE_") {
        // The database itself refused the batch.
        Some(StoreError::Unavailable(text.into()))
    } else {
        None
    }
}

fn decode(result: &D1Result, columns: &[Column]) -> Result<Vec<Row>, StoreError> {
    let bad = || StoreError::Unavailable("a D1 row does not match its table".into());
    let rows: Vec<Map<String, Json>> = result.results().map_err(|_| bad())?;
    let cell = |row: &Map<String, Json>, column: &Column| {
        let value = match (row.get(column.name).ok_or_else(bad)?, column.kind) {
            (Json::Null, _) => Value::Null,
            (Json::String(v), Kind::Text) => v.as_str().into(),
            (Json::String(v), Kind::Blob) => Dialect::decode(v)?.into(),
            (Json::Number(v), Kind::Int | Kind::Time | Kind::Deadline) => {
                // JavaScript has one number type, so an integer may arrive as a float.
                #[expect(clippy::cast_possible_truncation, reason = "writes check the range")]
                let float = || v.as_f64().map(|v| v as i64);
                v.as_i64().or_else(float).ok_or_else(bad)?.into()
            }
            _ => return Err(bad()),
        };
        Ok((column.name, value))
    };
    rows.iter()
        .map(|row| columns.iter().map(|c| cell(row, c)).collect())
        .collect()
}

impl Store for D1Store {
    fn read(&self, selects: Vec<Select>) -> Io<'_, Rows> {
        Box::pin(SendFuture::new(async move {
            let (mut statements, mut columns) = (Vec::new(), Vec::new());
            for select in &selects {
                let query = sql::select(Dialect::Sqlite, select)?;
                statements.push(query.stmt);
                columns.push(query.columns);
            }
            let results = self.batch(statements).await.map_err(|e| {
                let text = e.to_string();
                answer(&text).unwrap_or(StoreError::Unavailable(text))
            })?;
            let sets = results.iter().zip(&columns);
            sets.map(|(result, columns)| decode(result, columns))
                .collect()
        }))
    }

    fn commit(&self, commit: Sealed) -> Io<'_, ()> {
        Box::pin(SendFuture::new(async move {
            let statements = commit.statements(Dialect::Sqlite)?;
            match self.batch(statements).await {
                Ok(_) => Ok(()),
                // Anything else may be a reply that was lost on the way back.
                Err(e) => Err(answer(&e.to_string()).unwrap_or(StoreError::Unknown)),
            }
        }))
    }
}
