//! Local SQLite state shared with existing operator workspaces.
use anyhow::{Context, Result, ensure};
use intelligence_database::{
    orm::DatabaseConnection,
    sqlite_connection,
    storage::{begin_write, workspace::claim_owner},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
mod budget;
mod conversations;
mod jobs;
mod worker;
pub use budget::*;
pub use conversations::*;
pub use jobs::*;
pub use worker::*;

#[derive(Clone)]
pub struct Workspace {
    pool: SqlitePool,
    db: DatabaseConnection,
    history: Arc<intelligence_storage::Workspace>,
    identity: Arc<()>,
    path: PathBuf,
    tenant: String,
    clock: Arc<dyn Fn() -> f64 + Send + Sync>,
}
impl Workspace {
    pub async fn open(path: impl AsRef<Path>, tenant: &str) -> Result<Self> {
        ensure!(!tenant.is_empty(), "Missing tenant");
        let path = path.as_ref().to_owned();
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .busy_timeout(Duration::from_secs(10)),
        )
        .await?;
        intelligence_database::sqlite(&pool).await?;
        let db = sqlite_connection(&pool);
        let tx = begin_write(&db).await?;
        let owner = claim_owner(&tx, tenant).await?;
        ensure!(owner == tenant, "Workspace belongs to another tenant");
        tx.commit().await?;
        Ok(Self {
            history: Arc::new(
                intelligence_storage::Workspace::from_pool(pool.clone(), tenant)
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?,
            ),
            identity: Arc::new(()),
            pool,
            db,
            path,
            tenant: tenant.into(),
            clock: Arc::new(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs_f64()
            }),
        })
    }
    pub fn history(&self) -> &intelligence_storage::Workspace {
        &self.history
    }
    pub fn with_clock(mut self, clock: impl Fn() -> f64 + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }
    fn now(&self) -> f64 {
        (self.clock)()
    }
}
fn valid_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text))
}
/// Match json.dumps separators for stable IDs and persisted prompts.
fn array(parts: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", parts.into_iter().collect::<Vec<_>>().join(", "))
}
fn quote(s: &str) -> String {
    Value::String(s.into()).to_string()
}
impl Workspace {
    pub fn tenant(&self) -> &str {
        &self.tenant
    }
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }
    pub fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.identity, &other.identity)
    }
}
impl Budget {
    pub fn review_workspace(&self) -> Option<&Workspace> {
        self.review.then_some(&self.workspace)
    }
}
