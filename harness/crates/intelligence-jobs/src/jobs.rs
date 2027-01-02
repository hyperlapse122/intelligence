//! PostgreSQL detached group persistence and exclusive ownership.
use intelligence_database::{
    job_store::{
        self, detached,
        session::{self, Lock},
    },
    orm::DbErr,
    postgres_connection,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, pool::PoolConnection};

#[derive(Debug)]
pub enum Error {
    Database(sqlx::Error),
    Http,
    /// The run was deleted or expired.
    Gone,
    Invalid,
    Changed,
    Ownership,
    Interrupted,
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Self::Database(e)
    }
}

impl From<DbErr> for Error {
    fn from(error: DbErr) -> Self {
        Self::Database(job_store::sqlx_error(error))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Terms {
    pub owner: Vec<Option<String>>,
    pub goals: Vec<String>,
    pub objective: String,
    pub timeout: i64,
    pub idle: i64,
}

pub struct Jobs {
    pool: PgPool,
    owner: Vec<Option<String>>,
}
pub struct Claim {
    pub connection: PoolConnection<Postgres>,
    pub generation: i64,
    pub group: String,
    pub terms: Terms,
    pub state: String,
    /// What the last checkpoint saved for each run. An answer is final.
    pub statuses: serde_json::Map<String, Value>,
}

impl Claim {
    pub(crate) fn group_terms(&self) -> Result<String, Error> {
        let [_, endpoint, principal, route] = self.terms.owner.as_slice() else {
            return Err(Error::Ownership);
        };
        let mut parts = vec![
            serde_json::json!(endpoint),
            serde_json::json!(principal),
            serde_json::json!(self.terms.goals),
            serde_json::json!(self.terms.objective),
        ];
        if route.as_deref() != Some("default") {
            parts.push(serde_json::json!(route));
        }
        intelligence_core::journal::encode(&parts).map_err(|_| Error::Invalid)
    }
}
impl Jobs {
    pub fn new(pool: PgPool, owner: Vec<Option<String>>) -> Self {
        Self { pool, owner }
    }
    pub async fn initialize(&self) -> Result<(), Error> {
        let tenant = self
            .owner
            .first()
            .and_then(Option::as_deref)
            .ok_or(Error::Ownership)?;
        intelligence_database::jobs(&self.pool, tenant).await?;
        Ok(())
    }
    pub async fn submit(&self, key: &str, terms: &Terms) -> Result<(), Error> {
        if !valid(key)
            || terms.owner != self.owner
            || terms.goals.is_empty()
            || terms.goals.len() > 8
            || terms.idle < 1
            || terms.timeout < terms.idle
            || terms.timeout > 604800
            || terms
                .goals
                .iter()
                .chain(std::iter::once(&terms.objective))
                .any(|s| s.trim().is_empty() || s.len() > 8000)
        {
            return Err(Error::Invalid);
        }
        let serialized = serde_json::to_string(terms).map_err(|_| Error::Invalid)?;
        let db = postgres_connection(&self.pool);
        detached::submit(&db, key, &serialized, terms.timeout as f64).await?;
        let existing = detached::find(&db, key)
            .await?
            .ok_or(sqlx::Error::RowNotFound)?
            .terms;
        let existing: Terms = serde_json::from_str(&existing).map_err(|_| Error::Invalid)?;
        if &existing != terms {
            return Err(Error::Changed);
        }
        Ok(())
    }
    pub async fn claim(&self, key: &str) -> Result<Option<Claim>, Error> {
        let row = detached::find(&postgres_connection(&self.pool), key)
            .await?
            .ok_or(Error::Invalid)?;
        let terms: Terms = serde_json::from_str(&row.terms).map_err(|_| Error::Invalid)?;
        if terms.owner != self.owner {
            return Err(Error::Ownership);
        }
        let identity =
            intelligence_core::journal::encode(&(&self.owner, key)).map_err(|_| Error::Invalid)?;
        let group = format!("job_{:x}", Sha256::digest(identity.as_bytes()))[..52].to_owned();
        let Some(mut connection) = session::try_lock(&self.pool, Lock::Job, &group).await? else {
            return Ok(None);
        };
        let (generation, state, statuses) = session::claim(&mut connection, key).await?;
        let statuses = serde_json::from_str(statuses.as_deref().unwrap_or("{}"))
            .map_err(|_| Error::Invalid)?;
        Ok(Some(Claim {
            connection,
            generation,
            group,
            terms,
            state,
            statuses,
        }))
    }
    pub async fn checkpoint(
        &self,
        key: &str,
        claim: &mut Claim,
        statuses: Option<&Value>,
        progressed: bool,
    ) -> Result<(), Error> {
        let tx = job_store::begin(&postgres_connection(&self.pool)).await?;
        session::check(&mut claim.connection).await?;
        let row = detached::lock(&tx, key)
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        let generation = row.generation.ok_or(Error::Invalid)?;
        let state = row.state;
        let deadline = row.deadline.ok_or(Error::Invalid)?;
        let progress = row.progress.ok_or(Error::Invalid)?;
        let now = job_store::now(&tx).await?;
        if serde_json::from_str::<Terms>(&row.terms).map_err(|_| Error::Invalid)? != claim.terms {
            return Err(Error::Changed);
        }
        if generation != claim.generation
            || !matches!(state.as_str(), "ready" | "waiting" | "paused")
        {
            return Err(Error::Interrupted);
        }
        if now >= deadline || (state != "paused" && now - progress >= claim.terms.idle as f64) {
            detached::transition(&tx, key, "expired", false).await?;
            tx.commit().await?;
            return Err(Error::Interrupted);
        }
        if state == "paused" {
            return Err(Error::Interrupted);
        }
        let terms = claim.group_terms()?;
        if !detached::register_group(&tx, &claim.group, &terms).await? {
            return Err(Error::Changed);
        }
        if progressed {
            detached::progress(&tx, key, now).await?;
        }
        if let Some(statuses) = statuses {
            let completed = statuses
                .get(&claim.group)
                .and_then(|s| s.get("Completed"))
                .is_some();
            let failed = statuses.as_object().is_some_and(|values| {
                values
                    .values()
                    .any(|v| v == "Cancelled" || v == "Exhausted" || v == "Expired")
            });
            let state = if completed {
                "completed"
            } else if failed {
                "failed"
            } else {
                "waiting"
            };
            detached::statuses(&tx, key, state, statuses.to_string(), now).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// Saves the answer of a run and leaves the rest of the job alone, which may have been paused
    /// or stopped during the step.
    pub async fn save_answer(
        &self,
        key: &str,
        claim: &mut Claim,
        run: &str,
        status: &Value,
    ) -> Result<(), Error> {
        let tx = job_store::begin(&postgres_connection(&self.pool)).await?;
        let row = detached::lock(&tx, key)
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;
        session::check(&mut claim.connection).await?;
        // Each control adds one generation, and so does the claim of another worker.
        let stopped = matches!(row.state.as_str(), "paused" | "cancelled" | "expired");
        if row.generation != Some(claim.generation + i64::from(stopped)) {
            return Err(Error::Interrupted);
        }
        let mut statuses = claim.statuses.clone();
        statuses.insert(run.into(), status.clone());
        let progress = row.progress.ok_or(Error::Invalid)?;
        let serialized = serde_json::to_string(&statuses).map_err(|_| Error::Invalid)?;
        detached::statuses(&tx, key, &row.state, serialized, progress).await?;
        tx.commit().await?;
        claim.statuses = statuses;
        Ok(())
    }
    pub async fn control(&self, key: &str, action: &str) -> Result<(), Error> {
        let tx = job_store::begin(&postgres_connection(&self.pool)).await?;
        let row = detached::lock(&tx, key).await?.ok_or(Error::Invalid)?;
        let terms: Terms = serde_json::from_str(&row.terms).map_err(|_| Error::Invalid)?;
        if terms.owner != self.owner {
            return Err(Error::Ownership);
        }
        match (action, row.state.as_str()) {
            ("pause", "ready" | "waiting") => {
                detached::transition(&tx, key, "paused", false).await?
            }
            ("resume", "paused") => detached::transition(&tx, key, "ready", true).await?,
            ("cancel", "ready" | "waiting" | "paused") => {
                detached::transition(&tx, key, "cancelled", false).await?
            }
            ("ack", "completed") => detached::acknowledge_completed(&tx, key).await?,
            // Other terminal states need explicit reconciliation before acknowledgement.
            _ => return Err(Error::Invalid),
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn release(&self, mut claim: Claim) -> Result<(), Error> {
        session::unlock(&mut claim.connection, Lock::Job, &claim.group)
            .await
            .map_err(|_| Error::Interrupted)
    }
}
fn valid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
