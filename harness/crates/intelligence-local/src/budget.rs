use super::*;
use intelligence_database::local_store::budget::{self as store, Ledger};
use std::collections::HashMap;

#[derive(Debug)]
pub struct GoalLimit;
impl std::fmt::Display for GoalLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Goal stopped or allowance exhausted")
    }
}
impl std::error::Error for GoalLimit {}

pub struct Budget {
    pub(crate) workspace: Workspace,
    pub(crate) review: bool,
    daily: i64,
    ceiling: i64,
    rates: HashMap<String, (u64, u64)>,
}
impl Budget {
    pub fn new(
        workspace: Workspace,
        daily: i64,
        ceiling: i64,
        rates: HashMap<String, (u64, u64)>,
        review: bool,
    ) -> Result<Self> {
        ensure!(
            [daily, ceiling]
                .into_iter()
                .all(|n| (1..=1_000_000_000_000).contains(&n)),
            "Invalid spending limits"
        );
        ensure!(
            rates.values().all(|&(a, b)| a.max(b) <= 1_000_000_000),
            "Invalid price"
        );
        Ok(Self {
            workspace,
            daily,
            ceiling,
            rates,
            review,
        })
    }
    fn ledger(&self) -> Ledger {
        if self.review {
            Ledger::Review
        } else {
            Ledger::Run
        }
    }
    pub async fn goal_spend(db: &mut sqlx::SqliteConnection, goal: &str) -> Result<i64> {
        Ok(store::goal_spend_on_connection(db, goal).await?)
    }
    pub async fn reserve(&self, run: &str, version: i64) -> Result<()> {
        let day = self.workspace.now() as i64 / 86400;
        let tx = begin_write(&self.workspace.db).await?;
        if !self.review
            && let Some((goal, cap, state)) = store::run_goal(&tx, run).await?
            && (state != "active"
                || store::goal_spend(&tx, &goal)
                    .await?
                    .saturating_add(self.ceiling)
                    > cap)
        {
            return Err(GoalLimit.into());
        }
        let ledger = self.ledger();
        let spent = ledger.daily_spend(&tx, day).await?;
        ensure!(
            spent <= self.daily - self.ceiling,
            "Daily spending allowance exhausted"
        );
        ensure!(
            ledger.reserve(&tx, run, version, day, self.ceiling).await?,
            "Attempt already reserved. Reconcile its outcome before retrying."
        );
        tx.commit().await?;
        Ok(())
    }
    pub async fn settle(&self, run: &str, before: &Value, after: &Value) -> Result<()> {
        let usage = after["run"]["usage"].as_array().context("Missing usage")?;
        if usage.len()
            != before["run"]["usage"]
                .as_array()
                .context("Missing prior usage")?
                .len()
                + 1
        {
            return Ok(());
        }
        let entry = &usage[usage.len() - 1];
        let (Some(&(a, b)), Some(p), Some(c)) = (
            entry["model"].as_str().and_then(|m| self.rates.get(m)),
            entry["prompt_tokens"].as_u64(),
            entry["completion_tokens"].as_u64(),
        ) else {
            return Ok(());
        };
        let actual =
            i64::try_from((p as u128 * a as u128 + c as u128 * b as u128).div_ceil(1_000_000))?;
        let version = before["version"].as_i64().context("Missing version")?;
        self.ledger()
            .settle(&self.workspace.db, run, version, actual)
            .await?;
        Ok(())
    }
}
