use intelligence_core::journal::encode;
use intelligence_database::{job_store, postgres_connection};
use serde_json::{Value, json};
use sqlx::PgPool;

pub async fn record(pool: &PgPool, run: &str, view: &Value) -> Result<(), sqlx::Error> {
    let state = &view["run"];
    let invalid = || sqlx::Error::Protocol("invalid run snapshot".into());
    let version = view["version"].as_i64().ok_or_else(invalid)?;
    let messages = state["messages"].as_array().ok_or_else(invalid)?;
    let omitted = state["omitted_messages"].as_i64().unwrap_or(0);
    let status = &state["status"];
    let encoded_status = encode(status).map_err(|_| invalid())?;
    let answer = status
        .get("Completed")
        .map(|a| json!({"role":"assistant","content":a}));
    let mut entries = Vec::new();
    for (i, message) in messages.iter().chain(answer.iter()).enumerate() {
        let position = (i as i64)
            .checked_add(if i < 2 { 0 } else { omitted })
            .ok_or_else(invalid)?;
        entries.push((position, encode(message).map_err(|_| invalid())?));
    }
    job_store::record_history(
        &postgres_connection(pool),
        run,
        version,
        encoded_status,
        state["tokens"].as_i64().unwrap_or(0),
        entries,
    )
    .await
    .map_err(job_store::sqlx_error)
}
