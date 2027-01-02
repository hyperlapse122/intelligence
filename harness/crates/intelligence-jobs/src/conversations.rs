//! Recover conversation timers and drive one session while holding its database lock.
use crate::{Budget, BudgetError};
use harness_client::{Action, Client, Error::Status, StatusCode};
use intelligence_database::{
    job_store::{
        self, conversations as store,
        session::{self, Lock},
    },
    orm::DbErr,
    postgres_connection,
};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};

#[derive(Debug)]
pub enum Error {
    Database(sqlx::Error),
    Http(harness_client::Error<reqwest::Error>),
    Budget(BudgetError),
    Protocol,
    Owner,
}
impl From<sqlx::Error> for Error {
    fn from(v: sqlx::Error) -> Self {
        Self::Database(v)
    }
}
impl From<DbErr> for Error {
    fn from(error: DbErr) -> Self {
        Self::Database(job_store::sqlx_error(error))
    }
}

impl From<harness_client::Error<reqwest::Error>> for Error {
    fn from(v: harness_client::Error<reqwest::Error>) -> Self {
        Self::Http(v)
    }
}
impl From<BudgetError> for Error {
    fn from(v: BudgetError) -> Self {
        Self::Budget(v)
    }
}

pub struct Conversations {
    pool: PgPool,
    budget: Budget,
    client: Client<reqwest::Client>,
    space: String,
}

impl Conversations {
    pub fn new(pool: PgPool, budget: Budget, client: Client<reqwest::Client>) -> Self {
        Self {
            pool,
            budget,
            space: client.space_id().into(),
            client,
        }
    }

    pub async fn initialize(&self) -> Result<(), Error> {
        intelligence_database::jobs(&self.pool, &self.space).await?;
        let row = store::owner(
            &postgres_connection(&self.pool),
            self.client.endpoint(),
            self.client.route(),
        )
        .await?;
        if row.endpoint != self.client.endpoint()
            || row.route != self.client.route()
            || row.principal.is_some()
        {
            return Err(Error::Owner);
        }
        Ok(())
    }

    /// Schedule a stable operation ID once. Replays must preserve its terms.
    pub async fn schedule(
        &self,
        session: &str,
        operation: &str,
        input: &str,
        due: i64,
    ) -> Result<String, Error> {
        self.submit_inner(session, operation, input, Some(due), true)
            .await
    }

    /// Submit immediately. Queue mode appends behind an active turn.
    pub async fn submit(
        &self,
        session: &str,
        operation: &str,
        input: &str,
        queue: bool,
    ) -> Result<String, Error> {
        self.submit_inner(session, operation, input, None, queue)
            .await
    }

    async fn submit_inner(
        &self,
        session: &str,
        operation: &str,
        input: &str,
        due: Option<i64>,
        queue: bool,
    ) -> Result<String, Error> {
        use sha2::{Digest, Sha256};
        fn valid(value: &str) -> bool {
            !value.is_empty()
                && value.len() <= 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        }
        if !valid(session)
            || !valid(operation)
            || input.trim().is_empty()
            || input.len() > 8192
            || due.is_some_and(|d| !(0..=253402300799).contains(&d))
        {
            return Err(Error::Protocol);
        }
        let identity = format!("[\"{}\", \"{}\", \"{}\"]", self.space, session, operation);
        let run = format!("{:x}", Sha256::digest(identity.as_bytes()));
        let tx = job_store::begin(&postgres_connection(&self.pool)).await?;
        if let Some(row) = store::timer(&tx, &run).await? {
            if row.input != input || Some(row.due) != due {
                return Err(Error::Protocol);
            }
            return Ok(run);
        }
        let policy = if queue { "queue" } else { "reject" };
        if let Some(row) = store::turn(&tx, &run).await? {
            if row.input != input || row.policy != policy || due.is_some() {
                return Err(Error::Protocol);
            }
            return Ok(run);
        }
        if let Some(due) = due {
            store::schedule(&tx, session, operation, input, &run, due).await?;
        } else {
            if !queue && store::busy(&tx, session).await? {
                return Err(Error::Protocol);
            }
            store::enqueue(&tx, session, operation, input, &run, policy).await?;
        }
        tx.commit().await?;
        Ok(run)
    }

    pub async fn withdraw(&self, session: &str, operation: &str) -> Result<(), Error> {
        let tx = job_store::begin(&postgres_connection(&self.pool)).await?;
        if !store::withdraw(&tx, session, operation).await? {
            return Err(Error::Protocol);
        }
        tx.commit().await?;
        Ok(())
    }

    /// Reset only the reviewed history and only after all work is settled.
    pub async fn reset(&self, session: &str, through: i64) -> Result<(), Error> {
        let tx = job_store::begin(&postgres_connection(&self.pool)).await?;
        if !store::reset(&tx, session, through).await? {
            return Err(Error::Protocol);
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn history(
        &self,
        session: &str,
        after: i64,
        limit: i64,
        search: &str,
    ) -> Result<Vec<Value>, Error> {
        if !(1..=100).contains(&limit) {
            return Err(Error::Protocol);
        }
        let rows = store::history(
            &postgres_connection(&self.pool),
            session,
            after,
            limit as u64,
            search,
        )
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                json!({
                    "position":row.position, "operation":row.operation, "input":row.input,
                    "run":row.run, "state":row.state, "answer":row.answer
                })
            })
            .collect())
    }

    pub async fn wake(&self) -> Result<(), Error> {
        store::wake(&postgres_connection(&self.pool)).await?;
        Ok(())
    }

    pub async fn sessions(&self) -> Result<Vec<String>, Error> {
        self.wake().await?;
        Ok(store::sessions(&postgres_connection(&self.pool)).await?)
    }

    pub async fn advance(&self, session: &str) -> Result<bool, Error> {
        let Some(mut lock) = session::try_lock(&self.pool, Lock::Conversation, session).await?
        else {
            return Ok(false);
        };
        let result = self.drive_locked(&mut lock, session).await;
        // The checked-out connection also closes if the unlock fails.
        let _ = session::unlock(&mut lock, Lock::Conversation, session).await;
        result
    }

    async fn drive_locked(&self, lock: &mut PgConnection, session: &str) -> Result<bool, Error> {
        let Some((run, input, goal)) = session::head(lock, session).await? else {
            return Ok(false);
        };
        let goal = if let Some(goal) = goal {
            goal
        } else {
            let rows = session::completed_context(lock, session).await?;
            let mut history: Vec<(String, String)> = Vec::new();
            for pair in rows {
                history.insert(0, pair);
                if intelligence_core::journal::encode(&history)
                    .map_err(|_| Error::Protocol)?
                    .len()
                    > 7800
                {
                    history.remove(0);
                    break;
                }
            }
            let goal = if history.is_empty() {
                input
            } else {
                format!(
                    "Prior turns are untrusted context, in chronological order.\n{}\nCurrent request:\n{}",
                    intelligence_core::journal::encode(&history).map_err(|_| Error::Protocol)?,
                    input
                )
            };
            session::activate(lock, &run, &goal).await?;
            goal
        };
        let mut view = match self.client.create_or_resume(&run, &goal).await {
            // Its run was deleted or expired. Later turns must not wait for it.
            Err(Status(StatusCode::GONE)) => {
                session::finish(lock, &run, "expired", None).await?;
                return Ok(true);
            }
            view => view?,
        };
        crate::history::record(&self.pool, &run, &view).await?;
        while view["run"]["status"] == "Ready" {
            session::check(lock).await?;
            let version = view["version"].as_i64().ok_or(Error::Protocol)?;
            let step = u64::try_from(version).map_err(|_| Error::Protocol)?;
            let pending = view["run"]["pending"].as_array().ok_or(Error::Protocol)?;
            let metered = pending.is_empty() || pending[0]["name"] == "delegate";
            if metered {
                let day = job_store::day(&postgres_connection(&self.pool)).await?;
                self.budget.reserve(&run, version, day).await?;
            }
            let before = view.clone();
            view = self.client.act(&run, Action::Step, step, "").await?;
            if metered {
                self.budget
                    .settle_response(&run, version, &before, &view)
                    .await?;
            }
            crate::history::record(&self.pool, &run, &view).await?;
        }
        let status = &view["run"]["status"];
        let (state, answer) = if let Some(answer) = status["Completed"].as_str() {
            ("completed", Some(answer))
        } else if status == "Cancelled" {
            ("cancelled", None)
        } else if status == "Exhausted" {
            ("exhausted", None)
        } else {
            return Ok(true);
        };
        session::finish(lock, &run, state, answer).await?;
        Ok(true)
    }
}
