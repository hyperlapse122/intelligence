use std::collections::BTreeMap;
use std::sync::Arc;

use sea_orm::{
    Database, DatabaseConnection, DbBackend, DbErr, ProxyDatabaseTrait, ProxyExecResult, ProxyRow,
    RuntimeErr, Statement, Value,
};
use wasm_bindgen_futures::JsFuture;
use worker::D1Database;
use worker::js_sys::{Array, Number, Object, Reflect};
use worker::send::SendFuture;
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::worker_sys::types::{D1Database as D1Binding, D1Result};

const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// Connect SeaORM to a Workers D1 binding for individual SQLite statements.
pub async fn connect(db: D1Database) -> Result<DatabaseConnection, DbErr> {
    Database::connect_proxy(DbBackend::Sqlite, Arc::new(Box::new(D1Proxy(db)))).await
}

#[derive(Debug)]
struct D1Proxy(D1Database);

impl D1Proxy {
    async fn run(&self, statement: Statement) -> Result<D1Result, String> {
        let args = statement
            .values
            .into_iter()
            .flat_map(|values| values.0)
            .map(bind_value)
            .collect::<Result<Vec<_>, _>>()?;
        // The workers-rs prepare wrapper unwraps JS exceptions. Use its fallible binding.
        let binding = self.0.as_ref().unchecked_ref::<D1Binding>();
        let mut prepared = binding.prepare(&statement.sql).map_err(js_error)?;
        if !args.is_empty() {
            prepared = prepared
                .bind(args.into_iter().collect())
                .map_err(js_error)?;
        }
        let result: D1Result = JsFuture::from(prepared.run().map_err(js_error)?)
            .await
            .map_err(js_error)?
            .unchecked_into();
        if !result.success().map_err(js_error)? {
            return Err(result
                .error()
                .map_err(js_error)?
                .unwrap_or_else(|| "D1 statement failed".into()));
        }
        Ok(result)
    }
}

#[async_trait::async_trait]
impl ProxyDatabaseTrait for D1Proxy {
    async fn query(&self, statement: Statement) -> Result<Vec<ProxyRow>, DbErr> {
        let query_error = |message| DbErr::Query(RuntimeErr::Internal(message));
        let result = SendFuture::new(self.run(statement))
            .await
            .map_err(query_error)?;
        let rows = result.results().map_err(js_error).map_err(query_error)?;
        rows.iter()
            .flat_map(Array::iter)
            .map(|row| decode_row(row).map_err(query_error))
            .collect()
    }

    async fn execute(&self, statement: Statement) -> Result<ProxyExecResult, DbErr> {
        let exec_error = |message| DbErr::Exec(RuntimeErr::Internal(message));
        let result = SendFuture::new(self.run(statement))
            .await
            .map_err(exec_error)?;
        let meta = result.meta().map_err(js_error).map_err(exec_error)?;
        let changes = meta_integer(&meta, "changes").map_err(exec_error)?;
        let rows_affected = u64::try_from(changes)
            .map_err(|_| exec_error("D1 returned a negative change count".into()))?;
        let last_insert_id = meta_integer(&meta, "last_row_id").map_err(exec_error)?;
        Ok(ProxyExecResult::new(last_insert_id as u64, rows_affected))
    }

    async fn ping(&self) -> Result<(), DbErr> {
        self.query(Statement::from_string(DbBackend::Sqlite, "SELECT 1"))
            .await
            .map(|_| ())
    }
}

fn bind_value(value: Value) -> Result<JsValue, String> {
    if value == value.as_null() {
        return Ok(JsValue::NULL);
    }
    let js = match value {
        Value::Bool(Some(value)) => JsValue::from_bool(value),
        Value::TinyInt(Some(value)) => JsValue::from_f64(value.into()),
        Value::SmallInt(Some(value)) => JsValue::from_f64(value.into()),
        Value::Int(Some(value)) => JsValue::from_f64(value.into()),
        Value::TinyUnsigned(Some(value)) => JsValue::from_f64(value.into()),
        Value::SmallUnsigned(Some(value)) => JsValue::from_f64(value.into()),
        Value::Unsigned(Some(value)) => JsValue::from_f64(value.into()),
        Value::BigInt(Some(value)) if (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&value) => {
            JsValue::from_f64(value as f64)
        }
        Value::BigUnsigned(Some(value)) if value <= MAX_SAFE_INTEGER as u64 => {
            JsValue::from_f64(value as f64)
        }
        Value::BigInt(_) | Value::BigUnsigned(_) => {
            return Err("D1 integer parameter exceeds the JavaScript safe integer range".into());
        }
        Value::Float(Some(value)) if value.is_finite() => JsValue::from_f64(value.into()),
        Value::Double(Some(value)) if value.is_finite() => JsValue::from_f64(value),
        Value::Float(_) | Value::Double(_) => {
            return Err("D1 real parameter must be finite".into());
        }
        Value::String(Some(value)) => JsValue::from_str(&value),
        _ => return Err("Unsupported D1 parameter type".into()),
    };
    Ok(js)
}

fn decode_row(row: JsValue) -> Result<ProxyRow, String> {
    let object = row
        .dyn_into::<Object>()
        .map_err(|_| "D1 returned a row that is not an object")?;
    let mut columns = BTreeMap::new();
    for entry in Object::entries(&object).iter() {
        let entry = entry.unchecked_into::<Array>();
        let name = entry.get(0).as_string().ok_or("D1 column has no name")?;
        let value = decode_value(&name, entry.get(1))?;
        columns.insert(name, value);
    }
    Ok(ProxyRow::new(columns))
}

fn decode_value(column: &str, value: JsValue) -> Result<Value, String> {
    if value.is_null() {
        return Ok(Value::String(None));
    }
    if let Some(text) = value.as_string() {
        return Ok(text.into());
    }
    if let Some(boolean) = value.as_bool() {
        return Ok(boolean.into());
    }
    if let Some(number) = value.as_f64().filter(|number| number.is_finite()) {
        if Number::is_safe_integer(&value) {
            let integer = number as i64;
            // SeaORM's SQLite paginator reads its COUNT(*) alias as i32.
            if column == "num_items" {
                return i32::try_from(integer)
                    .map(Value::from)
                    .map_err(|_| "D1 count exceeds SeaORM's SQLite i32 range".into());
            }
            return Ok(integer.into());
        }
        if number.fract() != 0.0 {
            return Ok(number.into());
        }
        return Err(format!(
            "D1 integer column {column:?} exceeds the JavaScript safe integer range"
        ));
    }
    Err(format!("Unsupported D1 value in column {column:?}"))
}

fn meta_integer(meta: &Object, field: &str) -> Result<i64, String> {
    let value = Reflect::get(meta, &JsValue::from_str(field)).map_err(js_error)?;
    if value.is_undefined() || value.is_null() {
        return Ok(0);
    }
    match value.as_f64() {
        Some(number) if Number::is_safe_integer(&value) => Ok(number as i64),
        _ => Err(format!("D1 metadata field {field:?} is not a safe integer")),
    }
}

fn js_error(value: JsValue) -> String {
    worker::Error::from(value).to_string()
}
