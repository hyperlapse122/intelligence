//! Transactional budget reservations for tenant-local PostgreSQL job databases.
use intelligence_database::{
    job_store::{self, budget},
    orm::DbErr,
    postgres_connection,
};
use sqlx::PgPool;

#[derive(Debug)]
pub enum BudgetError {
    Invalid,
    Exhausted,
    AlreadyReserved,
    GoalLimit,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for BudgetError {
    fn from(value: sqlx::Error) -> Self {
        Self::Database(value)
    }
}

impl From<DbErr> for BudgetError {
    fn from(error: DbErr) -> Self {
        Self::Database(job_store::sqlx_error(error))
    }
}

#[derive(Clone)]
pub struct Budget {
    pool: PgPool,
    daily: i64,
    ceiling: i64,
    rates: std::collections::BTreeMap<String, [i64; 2]>,
}

impl Budget {
    pub fn new(pool: PgPool, daily: i64, ceiling: i64) -> Result<Self, BudgetError> {
        if !(1..=1_000_000_000_000).contains(&daily) || !(1..=1_000_000_000_000).contains(&ceiling)
        {
            return Err(BudgetError::Invalid);
        }
        Ok(Self {
            pool,
            daily,
            ceiling,
            rates: Default::default(),
        })
    }

    /// Rates are micro-units per million prompt and completion tokens.
    pub fn with_rates(
        mut self,
        rates: std::collections::BTreeMap<String, [i64; 2]>,
    ) -> Result<Self, BudgetError> {
        if rates
            .values()
            .flatten()
            .any(|rate| !(0..=1_000_000_000).contains(rate))
        {
            return Err(BudgetError::Invalid);
        }
        self.rates = rates;
        Ok(self)
    }

    /// Unknown model prices or incomplete usage retain the full reservation.
    pub async fn settle_response(
        &self,
        run: &str,
        version: i64,
        before: &serde_json::Value,
        after: &serde_json::Value,
    ) -> Result<bool, BudgetError> {
        let Some(prior) = before["run"]["usage"].as_array() else {
            return Ok(false);
        };
        let Some(usage) = after["run"]["usage"].as_array() else {
            return Ok(false);
        };
        if usage.len() != prior.len() + 1 {
            return Ok(false);
        }
        let item = &usage[usage.len() - 1];
        let Some(model) = item["model"].as_str() else {
            return Ok(false);
        };
        let Some([prompt_rate, completion_rate]) = self.rates.get(model) else {
            return Ok(false);
        };
        let (Some(prompt), Some(completion)) = (
            item["prompt_tokens"].as_i64(),
            item["completion_tokens"].as_i64(),
        ) else {
            return Ok(false);
        };
        self.settle_usage(
            run,
            version,
            prompt,
            completion,
            *prompt_rate,
            *completion_rate,
        )
        .await
    }

    /// The pool must connect directly to one tenant's database with search_path=agent_jobs.
    pub async fn initialize(&self) -> Result<(), BudgetError> {
        intelligence_database::job_tables(&self.pool).await?;
        Ok(())
    }

    /// Reserve once before dispatch. Unsettled reservations survive process death.
    pub async fn reserve(&self, run: &str, version: i64, day: i64) -> Result<(), BudgetError> {
        if run.is_empty() || version < 0 || day < 0 {
            return Err(BudgetError::Invalid);
        }
        let tx = job_store::begin(&postgres_connection(&self.pool)).await?;
        if let Some((cap, state, used)) = budget::goal_limit(&tx, run).await?
            && (state != "active"
                || used.checked_add(self.ceiling).ok_or(BudgetError::Invalid)? > cap)
        {
            return Err(BudgetError::GoalLimit);
        }
        if budget::reserved(&tx, run, version).await? {
            return Err(BudgetError::AlreadyReserved);
        }
        let spent = budget::spent(&tx, day).await?;
        if spent
            .checked_add(self.ceiling)
            .ok_or(BudgetError::Invalid)?
            > self.daily
        {
            return Err(BudgetError::Exhausted);
        }
        budget::reserve(&tx, run, version, day, self.ceiling).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Convert token usage and prices per million tokens to micro-units.
    pub async fn settle_usage(
        &self,
        run: &str,
        version: i64,
        prompt: i64,
        completion: i64,
        prompt_rate: i64,
        completion_rate: i64,
    ) -> Result<bool, BudgetError> {
        if [prompt, completion, prompt_rate, completion_rate]
            .iter()
            .any(|v| *v < 0)
            || prompt_rate > 1_000_000_000
            || completion_rate > 1_000_000_000
        {
            return Err(BudgetError::Invalid);
        }
        let amount = (i128::from(prompt) * i128::from(prompt_rate)
            + i128::from(completion) * i128::from(completion_rate)
            + 999_999)
            / 1_000_000;
        self.settle(
            run,
            version,
            i64::try_from(amount).map_err(|_| BudgetError::Invalid)?,
        )
        .await
    }

    /// Settle only once, keeping an unknown charge reserved until reconciliation.
    pub async fn settle(&self, run: &str, version: i64, actual: i64) -> Result<bool, BudgetError> {
        if actual < 0 {
            return Err(BudgetError::Invalid);
        }
        Ok(budget::settle(&postgres_connection(&self.pool), run, version, actual).await?)
    }
}

pub mod conversations;
mod history;
pub mod jobs;
pub mod worker;
