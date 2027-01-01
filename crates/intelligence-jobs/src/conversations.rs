//! Recover conversation timers and drive one session while holding its database lock.
use crate::{Budget, BudgetError};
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
    Http(reqwest::Error),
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

impl From<reqwest::Error> for Error {
    fn from(v: reqwest::Error) -> Self {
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
    client: reqwest::Client,
    endpoint: String,
    token: String,
    tenant: String,
    route: String,
}

impl Conversations {
    pub fn new(
        pool: PgPool,
        budget: Budget,
        endpoint: String,
        token: String,
        tenant: String,
        route: String,
    ) -> Result<Self, Error> {
        let url = reqwest::Url::parse(&endpoint).map_err(|_| Error::Protocol)?;
        if url.scheme() != "https"
            && !(url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1")))
        {
            return Err(Error::Protocol);
        }
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(90))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            pool,
            budget,
            client,
            endpoint: endpoint.trim_end_matches('/').into(),
            token,
            tenant,
            route,
        })
    }

    pub async fn initialize(&self) -> Result<(), Error> {
        intelligence_database::jobs(&self.pool, &self.tenant).await?;
        let row = store::owner(
            &postgres_connection(&self.pool),
            &self.endpoint,
            &self.route,
        )
        .await?;
        if row.endpoint != self.endpoint || row.route != self.route || row.principal.is_some() {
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
            || !valid(&self.tenant)
            || input.trim().is_empty()
            || input.len() > 8192
            || due.is_some_and(|d| !(0..=253402300799).contains(&d))
        {
            return Err(Error::Protocol);
        }
        let identity = format!("[\"{}\", \"{}\", \"{}\"]", self.tenant, session, operation);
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
        let url = format!("{}/runs/{}", self.endpoint, run);
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.token)
            .header("X-Intelligence-Space", &self.tenant)
            .json(&json!({"goal":goal,"route":self.route}))
            .send()
            .await?;
        let mut view: Value = if response.status() == reqwest::StatusCode::CONFLICT {
            self.client
                .get(&url)
                .bearer_auth(&self.token)
                .header("X-Intelligence-Space", &self.tenant)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?
        } else {
            response.error_for_status()?.json().await?
        };
        if view["run"]["messages"][1]["content"] != goal
            || view["run"]["route"]["alias"].as_str().unwrap_or("default") != self.route
        {
            return Err(Error::Protocol);
        }
        crate::history::record(&self.pool, &run, &view).await?;
        while view["run"]["status"] == "Ready" {
            session::check(lock).await?;
            let version = view["version"].as_i64().ok_or(Error::Protocol)?;
            let pending = view["run"]["pending"].as_array().ok_or(Error::Protocol)?;
            let metered = pending.is_empty() || pending[0]["name"] == "delegate";
            if metered {
                let day = job_store::day(&postgres_connection(&self.pool)).await?;
                self.budget.reserve(&run, version, day).await?;
            }
            let before = view.clone();
            view = self
                .client
                .post(format!("{url}/step"))
                .bearer_auth(&self.token)
                .header("X-Intelligence-Space", &self.tenant)
                .header("If-Match", format!("\"{version}\""))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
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
