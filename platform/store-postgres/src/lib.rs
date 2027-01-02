//! The store on PostgreSQL.
use platform_identity::{Io, Rows, Sealed, Store};
use platform_store::{
    Column, Kind, Row, Select, StoreError, Value,
    sql::{self, Dialect, Param, Stmt},
};
use sqlx::postgres::{PgArguments, PgConnectOptions, PgPool, PgPoolOptions, PgRow};
use sqlx::query::Query;
use sqlx::{AssertSqlSafe, Postgres, Row as _};
use std::str::FromStr as _;

#[derive(Clone)]
pub struct PgStore(PgPool);
impl PgStore {
    pub async fn connect(url: &str, connections: u32) -> Result<Self, StoreError> {
        // Every query of this port follows an index. A new source is not in the statistics yet, and
        // without these settings the planner would read or sort all of it for each page or step.
        let options = PgConnectOptions::from_str(url).map_err(error)?.options(
            ["sort", "bitmapscan", "hashjoin", "mergejoin", "seqscan"]
                .map(|plan| (format!("enable_{plan}"), "off")),
        );
        PgPoolOptions::new()
            .max_connections(connections)
            .connect_with(options)
            .await
            .map(Self)
            .map_err(error)
    }
}

/// An error before the commit: nothing was written.
fn error(e: sqlx::Error) -> StoreError {
    let sqlx::Error::Database(e) = e else {
        return StoreError::Unavailable(e.to_string());
    };
    if let Some(guard) = e.constraint().and_then(sql::failed_guard) {
        return StoreError::Conflict(guard);
    }
    if e.is_unique_violation() {
        return StoreError::Conflict("absent");
    }
    // The message may quote stored values, the code never does.
    StoreError::Unavailable(format!("SQLSTATE {}", e.code().unwrap_or_default()))
}
/// An error of the commit itself. Without an answer from the server the outcome is open.
fn commit_error(e: sqlx::Error) -> StoreError {
    match e {
        sqlx::Error::Database(_) => error(e),
        _ => StoreError::Unknown,
    }
}
fn prepare(stmt: Stmt) -> Query<'static, Postgres, PgArguments> {
    let query = sqlx::query(AssertSqlSafe(stmt.sql));
    stmt.params.into_iter().fold(query, |q, param| match param {
        Param::Int(v) => q.bind(v),
        Param::Text(v) => q.bind(v),
    })
}
fn decode(row: &PgRow, columns: &[Column]) -> Result<Row, sqlx::Error> {
    let cell = |(i, column): (usize, &Column)| {
        let value = match column.kind {
            Kind::Int | Kind::Time | Kind::Deadline => row.try_get::<Option<i64>, _>(i)?.into(),
            Kind::Text => row.try_get::<Option<String>, _>(i)?.into(),
            Kind::Blob => row.try_get::<Option<Vec<u8>>, _>(i)?.into(),
        };
        Ok((column.name, value))
    };
    let cells: Result<Vec<(&'static str, Value)>, sqlx::Error> =
        columns.iter().enumerate().map(cell).collect();
    Ok(cells?.into_iter().collect())
}

impl Store for PgStore {
    fn read(&self, selects: Vec<Select>) -> Io<'_, Rows> {
        Box::pin(async move {
            // READ COMMITTED gives every statement its own snapshot, so a head and a page could
            // belong to different generations.
            let begin = "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY";
            let mut tx = self.0.begin_with(begin).await.map_err(error)?;
            let mut sets = Vec::with_capacity(selects.len());
            for select in &selects {
                let query = sql::select(Dialect::Postgres, select)?;
                let rows = prepare(query.stmt)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(error)?;
                let rows = rows.iter().map(|row| decode(row, &query.columns));
                sets.push(rows.collect::<Result<_, _>>().map_err(error)?);
            }
            tx.commit().await.map_err(error)?;
            Ok(sets)
        })
    }

    fn commit(&self, commit: Sealed) -> Io<'_, ()> {
        Box::pin(async move {
            let statements = commit.statements(Dialect::Postgres)?;
            let mut tx = self.0.begin().await.map_err(error)?;
            for stmt in statements {
                // Dropping `tx` on an error rolls back.
                prepare(stmt).execute(&mut *tx).await.map_err(error)?;
            }
            tx.commit().await.map_err(commit_error)
        })
    }
}
