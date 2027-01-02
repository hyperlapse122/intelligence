//! Bounds of one batch. They hold on both databases, so a plan that passes on PostgreSQL also
//! fits D1 (<https://developers.cloudflare.com/d1/platform/limits/>). Local D1 does not enforce
//! all of them.
use crate::StoreError;
use crate::sql::{Param, Stmt};

/// Bound parameters of one statement.
pub const PARAMS: usize = 100;
/// Bytes of one SQL statement.
pub const SQL_BYTES: usize = 100_000;
/// Bytes of one value or row.
pub const ROW_BYTES: usize = 2_000_000;
/// Text of one key with its space, and of the indexed columns of its row. PostgreSQL refuses an
/// index entry over about 2,700 bytes, and D1 takes any.
pub const KEY_BYTES: usize = 2_000;
/// Statements of one batch. D1 stops a batch after 30 seconds.
pub const STATEMENTS: usize = 200;
/// SQL and parameters of one batch.
pub const BATCH_BYTES: usize = 8_000_000;
/// Rows of one page or one list of keys.
pub const PAGE: u32 = 1_000;

/// Bytes of a text in the JSON of a parameter.
pub fn json_bytes(text: &str) -> usize {
    serde_json::Value::from(text).to_string().len()
}

pub fn check(batch: &[Stmt]) -> Result<(), StoreError> {
    let over = |is: bool, what| {
        if is {
            Err(StoreError::TooLarge(what))
        } else {
            Ok(())
        }
    };
    over(batch.len() > STATEMENTS, "statements")?;
    let mut bytes = 0;
    for stmt in batch {
        over(stmt.params.len() > PARAMS, "parameters")?;
        over(stmt.sql.len() > SQL_BYTES, "sql")?;
        bytes += stmt.sql.len();
        for param in &stmt.params {
            let size = match param {
                Param::Int(_) => 8,
                Param::Text(text) => text.len(),
            };
            over(size > ROW_BYTES, "row")?;
            bytes += size;
        }
    }
    over(bytes > BATCH_BYTES, "batch")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_limit_holds_at_its_edge() {
        let stmt = |sql: usize, params: usize, value: usize| Stmt {
            sql: "x".repeat(sql),
            params: vec![Param::Text("x".repeat(value)); params],
        };
        for fits in [
            vec![stmt(SQL_BYTES, 1, 1)],
            vec![stmt(1, PARAMS, 1)],
            vec![stmt(1, 1, ROW_BYTES)],
            vec![stmt(1, 0, 0); STATEMENTS],
            vec![stmt(0, 1, ROW_BYTES); 4],
        ] {
            assert_eq!(check(&fits), Ok(()));
        }
        for (over, what) in [
            (vec![stmt(SQL_BYTES + 1, 1, 1)], "sql"),
            (vec![stmt(1, PARAMS + 1, 1)], "parameters"),
            (vec![stmt(1, 1, ROW_BYTES + 1)], "row"),
            (vec![stmt(1, 0, 0); STATEMENTS + 1], "statements"),
            (vec![stmt(1, 1, ROW_BYTES); 4], "batch"),
        ] {
            assert_eq!(check(&over), Err(StoreError::TooLarge(what)));
        }
    }
}
